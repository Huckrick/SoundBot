// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::ffmpeg::{Loudness, PcmFilter};
use crate::reverb::Reverb;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Eq,
    Compressor,
    Normalize,
    Reverb,
    Vst3,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
}

#[derive(Clone, Deserialize)]
struct Band {
    shape: Shape,
    frequency: f64,
    #[serde(default)]
    gain: f64,
    #[serde(default = "default_q")]
    q: f64,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn default_q() -> f64 {
    0.707
}
fn enabled() -> bool {
    true
}

#[derive(Clone, Deserialize)]
pub struct Effect {
    kind: Kind,
    #[serde(default)]
    values: BTreeMap<String, f64>,
    #[serde(default)]
    bands: Vec<Band>,
    native_plugin: Option<crate::vst::Plugin>,
    plugin_id: Option<String>,
}

impl Effect {
    fn value(&self, key: &str, min: f64, max: f64) -> Result<f64> {
        self.values
            .get(key)
            .copied()
            .filter(|value| (min..=max).contains(value))
            .with_context(|| format!("Invalid {key} effect parameter"))
    }

    fn filters(
        &self,
        rate: u32,
        output: &mut Vec<(&'static CStr, CString)>,
        levels: Option<&Loudness>,
    ) -> Result<()> {
        let mut push = |name, args| -> Result<()> {
            output.push((name, CString::new(args)?));
            Ok(())
        };
        match self.kind {
            Kind::Eq if !self.bands.is_empty() => {
                ensure!(
                    self.values.is_empty() && self.bands.len() <= 8,
                    "Invalid EQ band list"
                );
                for band in &self.bands {
                    ensure!(
                        (20.0..=20_000.0).contains(&band.frequency)
                            && (-24.0..=24.0).contains(&band.gain)
                            && (0.1..=18.0).contains(&band.q),
                        "Invalid EQ band"
                    );
                    if !band.enabled {
                        continue;
                    }
                    let frequency = band.frequency.min(f64::from(rate) * 0.49);
                    let (name, options) = match band.shape {
                        Shape::Bell => (c"equalizer", format!("t=q:w={}:g={}", band.q, band.gain)),
                        Shape::LowShelf => (c"bass", format!("t=s:w=1:g={}", band.gain)),
                        Shape::HighShelf => (c"treble", format!("t=s:w=1:g={}", band.gain)),
                        Shape::LowCut => (c"highpass", format!("t=q:w={}", band.q)),
                        Shape::HighCut => (c"lowpass", format!("t=q:w={}", band.q)),
                    };
                    push(name, format!("f={frequency}:{options}"))?;
                }
            }
            Kind::Eq => {
                ensure!(self.values.len() == 2, "Invalid EQ parameters");
                let low = self.value("low", -12.0, 12.0)?;
                let high = self.value("high", -12.0, 12.0)?;
                let high_frequency = (f64::from(rate) * 0.4).min(4200.0);
                push(c"bass", format!("f=160:g={low}"))?;
                push(c"treble", format!("f={high_frequency}:g={high}"))?;
            }
            Kind::Compressor => {
                ensure!(
                    self.values.len() == 2 && self.bands.is_empty(),
                    "Invalid compressor parameters"
                );
                let threshold = 10_f64.powf(self.value("threshold", -48.0, 0.0)? / 20.0);
                let ratio = self.value("ratio", 1.0, 12.0)?;
                push(
                    c"acompressor",
                    format!("threshold={threshold}:ratio={ratio}:attack=12:release=180"),
                )?;
            }
            Kind::Normalize => {
                ensure!(
                    self.values.len() == 2 && self.bands.is_empty(),
                    "Invalid normalization parameters"
                );
                let target = self.value("target", -24.0, -12.0)?;
                let peak = self.value("peak", -6.0, 0.0)?;
                let levels = levels.context("Missing dry loudness measurement")?;
                if let Some(true_peak) = levels.true_peak {
                    let gain = levels
                        .integrated
                        .filter(|loudness| *loudness > -70.0)
                        .map_or(0.0, |loudness| target - loudness);
                    let ratio = 10_f64.powf(gain.min(peak - true_peak) / 20.0);
                    push(c"volume", format!("volume={ratio}:precision=float"))?;
                }
            }
            Kind::Reverb => bail!("Reverb is unavailable in this render"),
            Kind::Vst3 => bail!("VST3 is unavailable in the native preview"),
        }
        Ok(())
    }
}

pub fn needs_measurement(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect.kind, Kind::Normalize))
}

pub fn tail_seconds(content: &[serde_json::Value]) -> u64 {
    content
        .iter()
        .map(|effect| match effect["kind"].as_str() {
            Some("vst3") => 12,
            Some("reverb")
                if effect["values"]["mix"]
                    .as_f64()
                    .is_some_and(|mix| mix > 0.0) =>
            {
                8
            }
            _ => 0,
        })
        .sum::<u64>()
        .min(30)
}

pub fn typed_tail_seconds(effects: &[Effect]) -> u64 {
    effects
        .iter()
        .map(|effect| match effect.kind {
            Kind::Vst3 => 12,
            Kind::Reverb if effect.values.get("mix").is_some_and(|mix| *mix > 0.0) => 8,
            _ => 0,
        })
        .sum::<u64>()
        .min(30)
}

enum Stage {
    Filters(PcmFilter),
    Reverb(Box<Reverb>),
    Vst {
        id: String,
        worker: crate::vst::Process,
    },
    Bypassed,
}

pub struct Chain(Vec<Stage>);

impl Chain {
    pub fn process(&mut self, samples: &mut [f32]) -> Result<()> {
        for stage in &mut self.0 {
            match stage {
                Stage::Filters(filter) => filter.process(samples)?,
                Stage::Reverb(reverb) => reverb.process(samples),
                Stage::Vst { id, worker } => {
                    let dry = crate::preview_warnings::enabled().then(|| samples.to_vec());
                    if let Err(error) = worker.process(samples) {
                        if let Some(dry) = dry
                            && crate::preview_warnings::report(id, &error)
                        {
                            samples.copy_from_slice(&dry);
                            *stage = Stage::Bypassed;
                        } else {
                            return Err(error);
                        }
                    }
                }
                Stage::Bypassed => {}
            }
        }
        Ok(())
    }
}

pub fn chain(
    rate: u32,
    channels: usize,
    effects: &[Effect],
    levels: Option<&Loudness>,
) -> Result<Option<Chain>> {
    ensure!(effects.len() <= 12, "Too many effects");
    let mut filters = Vec::new();
    let mut stages = Vec::new();
    for effect in effects {
        if let Kind::Vst3 = effect.kind {
            if !filters.is_empty() {
                stages.push(Stage::Filters(PcmFilter::new(rate, channels, &filters)?));
                filters.clear();
            }
            let plugin = effect
                .native_plugin
                .as_ref()
                .context("Missing registered VST3 plug-in")?;
            let id = effect
                .plugin_id
                .as_deref()
                .context("Missing VST3 identifier")?;
            match crate::vst::Process::start(plugin, rate, channels, &effect.values) {
                Ok(worker) => stages.push(Stage::Vst {
                    id: id.to_owned(),
                    worker,
                }),
                Err(error) if crate::preview_warnings::report(id, &error) => {}
                Err(error) => return Err(error),
            }
        } else if let Kind::Reverb = effect.kind {
            ensure!(
                effect.values.len() == 4 && effect.bands.is_empty(),
                "Invalid reverb parameters"
            );
            let wet = effect.value("mix", 0.0, 100.0)? as f32 / 100.0;
            let size = effect.value("size", 0.0, 100.0)? as f32 / 100.0;
            let damping = effect.value("damping", 0.0, 100.0)? as f32 / 100.0;
            let width = effect.value("width", 0.0, 100.0)? as f32 / 100.0;
            if wet > 0.0 {
                if !filters.is_empty() {
                    stages.push(Stage::Filters(PcmFilter::new(rate, channels, &filters)?));
                    filters.clear();
                }
                stages.push(Stage::Reverb(Box::new(Reverb::new(
                    rate, channels, wet, size, damping, width,
                ))));
            }
        } else {
            effect.filters(rate, &mut filters, levels)?;
        }
    }
    if !filters.is_empty() {
        stages.push(Stage::Filters(PcmFilter::new(rate, channels, &filters)?));
    }
    Ok((!stages.is_empty()).then_some(Chain(stages)))
}
