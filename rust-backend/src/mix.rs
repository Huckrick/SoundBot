// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{Result, ensure};
use serde::Deserialize;

use crate::audio::{PCM_BLOCK_FRAMES, SourceRegion, write_pcm_block};
use crate::ffmpeg::{Loudness, PcmMeter};
use crate::native_effects::{self, Chain, Effect};

const MAX_REQUEST_BYTES: u64 = 512 * 1024;

#[derive(Deserialize)]
struct Mix {
    rate: u32,
    channels: usize,
    start: u64,
    frames: usize,
    tracks: Vec<Track>,
    bits: Option<u8>,
    #[serde(default)]
    native_media: bool,
    #[serde(default)]
    master_effects: Vec<Effect>,
    #[serde(default)]
    skip_frames: u64,
    tail_from: Option<u64>,
}

#[derive(Clone, Deserialize)]
struct Track {
    clips: Vec<Clip>,
    gain: f32,
    channels: Option<usize>,
    auto_crossfade: bool,
    crossfade_curve: Curve,
    #[serde(default)]
    crossfade_shape: f64,
    crossfade_overrides: Vec<(usize, usize, Curve)>,
    #[serde(default)]
    crossfade_override_shapes: Vec<(usize, usize, f64)>,
    #[serde(default)]
    effects: Vec<Effect>,
}

#[derive(Clone, Deserialize)]
struct Clip {
    path: PathBuf,
    start: u64,
    frames: u64,
    source_start: u64,
    gain: f32,
    fade_in: Option<u64>,
    fade_out: Option<u64>,
    fade_in_curve: Curve,
    fade_out_curve: Curve,
    #[serde(default)]
    fade_in_shape: f64,
    #[serde(default)]
    fade_out_shape: f64,
    pan: Vec<(f64, f64)>,
    #[serde(default)]
    effects: Vec<Effect>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Curve {
    Linear,
    EqualPower,
    EaseIn,
    EaseOut,
    Smooth,
    Off,
}

impl Curve {
    fn shape(self, progress: f64) -> f64 {
        match self {
            Self::EqualPower => (progress * std::f64::consts::FRAC_PI_2).sin(),
            Self::EaseIn => progress * progress,
            Self::EaseOut => progress * (2.0 - progress),
            Self::Smooth => (progress * progress) * (3.0 - 2.0 * progress),
            Self::Linear | Self::Off => progress,
        }
    }

    fn shape_with(self, progress: f64, tension: f64) -> f64 {
        let base = self.shape(progress.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if !tension.is_finite() || tension.abs() < 1e-6 {
            return base;
        }
        let clamped = tension.clamp(-1.0, 1.0);
        base.powf(4.0_f64.powf(-clamped))
    }
}

#[derive(Clone, Copy)]
struct Crossfade {
    start: u64,
    end: u64,
    fade_in: bool,
    curve: Curve,
    shape: f64,
}

impl Crossfade {
    fn scale(self, frame: u64) -> f64 {
        let blend = (frame - self.start) as f64 / (self.end - self.start - 1).max(1) as f64;
        if self.fade_in {
            return self.curve.shape_with(blend, self.shape);
        }
        if matches!(self.curve, Curve::EqualPower) || (self.shape.is_finite() && self.shape.abs() >= 1e-6) {
            return self.curve.shape_with(1.0 - blend, self.shape);
        }
        1.0 - self.curve.shape(blend)
    }
}

struct RenderClip {
    clip: Clip,
    end: u64,
    region: SourceRegion,
    crossfades: Vec<Crossfade>,
    effects: Option<Chain>,
}

struct RenderTrack {
    clips: Vec<RenderClip>,
    gain: f32,
    input_channels: usize,
    channels: usize,
    apply_pan: bool,
    effects: Option<Chain>,
}

impl Track {
    fn with_untrimmed_sources(&self, render_start: u64) -> Self {
        let mut track = self.clone();
        for clip in &mut track.clips {
            clip.source_start = clip
                .source_start
                .saturating_sub(render_start.saturating_sub(clip.start));
        }
        track
    }

    fn crossfades(&self) -> Vec<Vec<Crossfade>> {
        let mut fades = vec![Vec::new(); self.clips.len()];
        if !self.auto_crossfade {
            return fades;
        }
        let overrides: HashMap<_, _> = self
            .crossfade_overrides
            .iter()
            .map(|&(left, right, curve)| ((left, right), curve))
            .collect();
        let override_shapes: HashMap<_, _> = self
            .crossfade_override_shapes
            .iter()
            .map(|&(left, right, shape)| ((left, right), shape))
            .collect();
        let mut order: Vec<_> = self.clips.iter().enumerate().collect();
        order.sort_by_key(|(_, clip)| clip.start);
        for pair in order.windows(2) {
            let [(a, left), (b, right)] = pair else {
                unreachable!("two adjacent clips");
            };
            let end = left.start + left.frames;
            let curve = overrides
                .get(&(*a, *b))
                .copied()
                .unwrap_or(self.crossfade_curve);
            let shape = override_shapes
                .get(&(*a, *b))
                .copied()
                .unwrap_or(self.crossfade_shape);
            if left.start < right.start
                && right.start < end
                && end < right.start + right.frames
                && !matches!(curve, Curve::Off)
            {
                fades[*a].push(Crossfade {
                    start: right.start,
                    end,
                    fade_in: false,
                    curve,
                    shape,
                });
                fades[*b].push(Crossfade {
                    start: right.start,
                    end,
                    fade_in: true,
                    curve,
                    shape,
                });
            }
        }
        fades
    }

    fn prepare(
        self,
        rate: u32,
        output_channels: usize,
        start: u64,
        stop: u64,
        native_media: bool,
        tails: bool,
    ) -> Result<RenderTrack> {
        let apply_pan = output_channels == 2 && self.clips.iter().any(|clip| !clip.pan.is_empty());
        let channels = if apply_pan {
            2
        } else {
            self.channels.unwrap_or(output_channels)
        };
        let input_channels = self.channels.unwrap_or(channels);
        ensure!(
            matches!(input_channels, 1 | 2)
                && self.gain.is_finite()
                && self.clips.iter().all(|clip| clip.valid(rate)),
            "Unsupported track parameters"
        );
        let levels = if native_effects::needs_measurement(&self.effects) {
            let mut baseline = self.with_untrimmed_sources(start);
            baseline.effects.clear();
            let track = baseline.prepare(rate, output_channels, 0, stop, native_media, tails)?;
            Some(measure_mix(vec![track], rate, channels, stop)?)
        } else {
            None
        };
        let crossfades = self.crossfades();
        let mut clips = Vec::new();
        for (clip, crossfades) in self.clips.into_iter().zip(crossfades) {
            let end = clip.start
                + clip.frames
                + if tails {
                    u64::from(rate) * native_effects::typed_tail_seconds(&clip.effects)
                } else {
                    0
                };
            if end > start && clip.start < stop && clip.frames > 0 {
                let levels = if native_effects::needs_measurement(&clip.effects) {
                    Some(clip.measure(rate, input_channels, start, end.min(stop), native_media)?)
                } else {
                    None
                };
                let region = SourceRegion::open(
                    &clip.path,
                    clip.source_start,
                    rate,
                    input_channels,
                    native_media,
                )?;
                clips.push(RenderClip {
                    effects: native_effects::chain(
                        rate,
                        input_channels,
                        &clip.effects,
                        levels.as_ref(),
                    )?,
                    clip,
                    end,
                    region,
                    crossfades,
                });
            }
        }
        Ok(RenderTrack {
            clips,
            gain: self.gain,
            input_channels,
            channels,
            apply_pan,
            effects: native_effects::chain(rate, channels, &self.effects, levels.as_ref())?,
        })
    }
}

impl Clip {
    fn measure(
        &self,
        rate: u32,
        channels: usize,
        render_start: u64,
        end: u64,
        general: bool,
    ) -> Result<Loudness> {
        let start = self
            .source_start
            .saturating_sub(render_start.saturating_sub(self.start));
        let mut source = SourceRegion::open(&self.path, start, rate, channels, general)?;
        let mut meter = PcmMeter::new(rate, channels)?;
        let mut samples = vec![0.0; PCM_BLOCK_FRAMES * channels];
        let frames = end.saturating_sub(self.start);
        for position in (0..frames).step_by(PCM_BLOCK_FRAMES) {
            let count = (frames - position).min(PCM_BLOCK_FRAMES as u64) as usize;
            let samples = &mut samples[..count * channels];
            let dry = self.frames.saturating_sub(position).min(count as u64) as usize * channels;
            source.read(&mut samples[..dry])?;
            samples[dry..].fill(0.0);
            for (index, frame) in samples[..dry].chunks_exact_mut(channels).enumerate() {
                let gain = self.envelope(position + index as u64);
                frame.iter_mut().for_each(|sample| *sample *= gain);
            }
            meter.add(samples)?;
        }
        meter.finish()
    }

    fn valid(&self, rate: u32) -> bool {
        let limit = u64::from(rate) * 86_400;
        self.start <= limit
            && self.frames <= limit
            && self.source_start <= 2 * limit
            && self.gain.is_finite()
            && self.path.is_absolute()
            && self.pan.len() <= 32
            && self.pan.iter().all(|&(position, value)| {
                (0.0..=1.0).contains(&position) && (-1.0..=1.0).contains(&value)
            })
            && self.pan.windows(2).all(|points| points[0].0 < points[1].0)
    }

    fn envelope(&self, frame: u64) -> f32 {
        let mut gain = self.gain;
        if let Some(fade) = self.fade_in {
            let progress = (frame as f64 / fade.max(1) as f64).min(1.0);
            gain = (f64::from(gain) * self.fade_in_curve.shape_with(progress, self.fade_in_shape))
                as f32;
        }
        if let Some(fade) = self.fade_out {
            let progress = ((self.frames - 1 - frame) as f64 / fade.max(1) as f64).min(1.0);
            gain = (f64::from(gain)
                * self.fade_out_curve.shape_with(progress, self.fade_out_shape))
                as f32;
        }
        gain
    }

    fn balance(&self, frame: u64) -> f64 {
        let progress = frame as f64 / (self.frames - 1).max(1) as f64;
        let boundary = self.pan.partition_point(|point| point.0 <= progress);
        match boundary {
            0 => self.pan[0].1,
            index if index == self.pan.len() => self.pan[index - 1].1,
            index => {
                let (left, first) = self.pan[index - 1];
                let (right, next) = self.pan[index];
                (next - first) / (right - left) * (progress - left) + first
            }
        }
    }
}

impl RenderTrack {
    fn render(
        &mut self,
        position: u64,
        end: u64,
        track_buffer: &mut [f32],
        clip_buffer: &mut [f32],
    ) -> Result<()> {
        track_buffer.fill(0.0);
        for render in &mut self.clips {
            let begin = position.max(render.clip.start);
            let finish = end.min(render.end);
            if begin >= finish {
                continue;
            }
            let frames = (finish - begin) as usize;
            let samples = &mut clip_buffer[..frames * self.input_channels];
            let dry_frames = render
                .clip
                .start
                .saturating_add(render.clip.frames)
                .saturating_sub(begin)
                .min(frames as u64) as usize;
            let dry = dry_frames * self.input_channels;
            render.region.read(&mut samples[..dry])?;
            samples[dry..].fill(0.0);
            if let Some(filter) = render.effects.as_mut() {
                for (index, frame) in samples[..dry]
                    .chunks_exact_mut(self.input_channels)
                    .enumerate()
                {
                    let gain = render
                        .clip
                        .envelope(begin + index as u64 - render.clip.start);
                    frame.iter_mut().for_each(|sample| *sample *= gain);
                }
                filter.process(samples)?;
            }
            let from = ((begin - position) as usize) * self.channels;
            let target = &mut track_buffer[from..from + frames * self.channels];
            for (index, (source, target)) in samples
                .chunks_exact(self.input_channels)
                .zip(target.chunks_exact_mut(self.channels))
                .enumerate()
            {
                let global = begin + index as u64;
                let local = global - render.clip.start;
                let gain = if render.effects.is_some() || local >= render.clip.frames {
                    1.0
                } else {
                    render.clip.envelope(local)
                };
                let mut sample = [source[0] * gain, source[source.len() - 1] * gain];
                for fade in &render.crossfades {
                    if (fade.start..fade.end).contains(&global) {
                        let scale = fade.scale(global);
                        sample = sample.map(|value| (f64::from(value) * scale) as f32);
                    }
                }
                if self.apply_pan && !render.clip.pan.is_empty() {
                    let balance = render.clip.balance(local);
                    let scales = [
                        (1.0 - balance.max(0.0)).sqrt(),
                        (1.0 - (-balance).max(0.0)).sqrt(),
                    ];
                    for ((destination, value), scale) in target.iter_mut().zip(sample).zip(scales) {
                        *destination = (f64::from(*destination) + f64::from(value) * scale) as f32;
                    }
                } else {
                    for (destination, value) in target.iter_mut().zip(sample) {
                        *destination += value;
                    }
                }
            }
        }
        if let Some(filter) = self.effects.as_mut() {
            track_buffer
                .iter_mut()
                .for_each(|sample| *sample *= self.gain);
            filter.process(track_buffer)?;
        }
        Ok(())
    }
}

pub fn stream(input: impl Read, output: &mut impl Write) -> Result<()> {
    render_request(input, output, true)
}

pub fn write_pcm(input: impl Read, output: &mut impl Write) -> Result<()> {
    render_request(input, output, false)
}

fn render_request(input: impl Read, output: &mut impl Write, signal_first: bool) -> Result<()> {
    let mut payload = Vec::new();
    input
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut payload)?;
    ensure!(
        payload.len() as u64 <= MAX_REQUEST_BYTES,
        "Mix request too large"
    );
    let mix: Mix = serde_json::from_slice(&payload)?;
    let limit = u64::from(mix.rate) * 86_400;
    ensure!(
        (8_000..=384_000).contains(&mix.rate)
            && matches!(mix.channels, 1 | 2)
            && matches!(mix.bits, None | Some(16 | 24))
            && mix.tracks.len() <= 32
            && mix
                .tracks
                .iter()
                .map(|track| track.clips.len())
                .sum::<usize>()
                <= 128
            && mix.frames > 0
            && mix.frames as u64 <= 2 * limit
            && mix.skip_frames < mix.frames as u64
            && mix.start <= limit,
        "Unsupported PCM mix"
    );
    let stop = mix.start + mix.frames as u64;
    let tails = mix.tail_from.is_some();
    ensure!(
        mix.tail_from
            .is_none_or(|dry_end| dry_end < stop && dry_end > mix.start + mix.skip_frames),
        "Invalid audio tail bounds"
    );
    let levels = if native_effects::needs_measurement(&mix.master_effects) {
        let tracks = mix
            .tracks
            .iter()
            .map(|track| {
                track.with_untrimmed_sources(mix.start).prepare(
                    mix.rate,
                    mix.channels,
                    0,
                    stop,
                    mix.native_media,
                    tails,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Some(measure_mix(tracks, mix.rate, mix.channels, stop)?)
    } else {
        None
    };
    let mut tracks = mix
        .tracks
        .into_iter()
        .map(|track| {
            track.prepare(
                mix.rate,
                mix.channels,
                mix.start,
                stop,
                mix.native_media,
                tails,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let mut track_buffer = vec![0.0; PCM_BLOCK_FRAMES * 2];
    let mut clip_buffer = vec![0.0; PCM_BLOCK_FRAMES * 2];
    let mut mixed = vec![0.0; PCM_BLOCK_FRAMES * mix.channels];
    let mut bytes = Vec::with_capacity(mixed.len() * 4);
    let mut master =
        native_effects::chain(mix.rate, mix.channels, &mix.master_effects, levels.as_ref())?;
    let mut waiting = mix.skip_frames;
    let mut quiet = 0_usize;
    let silence = vec![0.0; PCM_BLOCK_FRAMES * mix.channels];
    let mut announced = !signal_first;
    for position in (mix.start..stop).step_by(PCM_BLOCK_FRAMES) {
        let end = (position + PCM_BLOCK_FRAMES as u64).min(stop);
        let frames = (end - position) as usize;
        let block = &mut mixed[..frames * mix.channels];
        sum_block(
            &mut tracks,
            block,
            mix.channels,
            position,
            end,
            &mut track_buffer,
            &mut clip_buffer,
        )?;
        if let Some(filter) = master.as_mut() {
            filter.process(block)?;
        }
        for sample in block.iter_mut() {
            *sample = if sample.is_nan() {
                0.0
            } else {
                sample.clamp(-1.0, 1.0)
            };
        }
        let skip = waiting.min(frames as u64);
        waiting -= skip;
        let mut block = &block[skip as usize * mix.channels..];
        if let Some(dry_end) = mix.tail_from {
            let dry_frames = dry_end
                .saturating_sub(position + skip)
                .min((block.len() / mix.channels) as u64) as usize;
            let tail = &block[dry_frames * mix.channels..];
            let audible = tail
                .chunks_exact(mix.channels)
                .rposition(|frame| frame.iter().any(|sample| sample.abs() >= 0.0001));
            let emit = audible.map_or(0, |index| index + 1) * mix.channels;
            if emit > 0 {
                while quiet > 0 {
                    let count = quiet.min(silence.len());
                    emit_block(output, &silence[..count], &mut bytes, mix.bits)?;
                    quiet -= count;
                }
            }
            quiet += tail.len() - emit;
            block = &block[..dry_frames * mix.channels + emit];
        }
        if block.is_empty() {
            continue;
        }
        if !announced {
            output.write_all(b"\x01")?;
            announced = true;
        }
        emit_block(output, block, &mut bytes, mix.bits)?;
    }
    Ok(())
}

fn emit_block(
    output: &mut impl Write,
    block: &[f32],
    buffer: &mut Vec<u8>,
    bits: Option<u8>,
) -> Result<()> {
    match bits {
        Some(bits) => write_integer_pcm(output, block, buffer, bits),
        None => write_pcm_block(output, block, buffer),
    }
}

fn sum_block(
    tracks: &mut [RenderTrack],
    block: &mut [f32],
    channels: usize,
    position: u64,
    end: u64,
    track_buffer: &mut [f32],
    clip_buffer: &mut [f32],
) -> Result<()> {
    let frames = (end - position) as usize;
    block.fill(0.0);
    for track in tracks {
        let samples = &mut track_buffer[..frames * track.channels];
        track.render(position, end, samples, clip_buffer)?;
        for (source, target) in samples
            .chunks_exact(track.channels)
            .zip(block.chunks_exact_mut(channels))
        {
            let gain = if track.effects.is_some() {
                1.0
            } else {
                track.gain
            };
            let left = source[0] * gain;
            let right = source[source.len() - 1] * gain;
            if channels == 1 && track.channels == 2 {
                target[0] += (left + right) * 0.5;
            } else {
                for (destination, value) in target.iter_mut().zip([left, right]) {
                    *destination += value;
                }
            }
        }
    }
    Ok(())
}

fn measure_mix(
    mut tracks: Vec<RenderTrack>,
    rate: u32,
    channels: usize,
    stop: u64,
) -> Result<Loudness> {
    let mut track_buffer = vec![0.0; PCM_BLOCK_FRAMES * 2];
    let mut clip_buffer = vec![0.0; PCM_BLOCK_FRAMES * 2];
    let mut mixed = vec![0.0; PCM_BLOCK_FRAMES * channels];
    let mut meter = PcmMeter::new(rate, channels)?;
    for position in (0..stop).step_by(PCM_BLOCK_FRAMES) {
        let end = (position + PCM_BLOCK_FRAMES as u64).min(stop);
        let block = &mut mixed[..(end - position) as usize * channels];
        sum_block(
            &mut tracks,
            block,
            channels,
            position,
            end,
            &mut track_buffer,
            &mut clip_buffer,
        )?;
        meter.add(block)?;
    }
    meter.finish()
}

fn write_integer_pcm(
    output: &mut impl Write,
    block: &[f32],
    bytes: &mut Vec<u8>,
    bits: u8,
) -> Result<()> {
    let width = usize::from(bits / 8);
    let full_scale = ((1_u32 << (bits - 1)) - 1) as f32;
    bytes.clear();
    for &sample in block {
        let sample = (sample * full_scale).round_ties_even() as i32;
        bytes.extend_from_slice(&sample.to_le_bytes()[..width]);
    }
    output.write_all(bytes)?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Crossfade, Curve};

    #[test]
    fn curve_shape_with_preserves_endpoints_identity_and_curvature_direction() {
        for curve in [
            Curve::Linear,
            Curve::EqualPower,
            Curve::EaseIn,
            Curve::EaseOut,
            Curve::Smooth,
        ] {
            assert_eq!(curve.shape_with(0.0, 0.0), 0.0);
            assert_eq!(curve.shape_with(1.0, 0.0), 1.0);
            assert_eq!(curve.shape_with(0.0, 0.75), 0.0);
            assert_eq!(curve.shape_with(1.0, 0.75), 1.0);
            assert_eq!(curve.shape_with(0.0, -0.75), 0.0);
            assert_eq!(curve.shape_with(1.0, -0.75), 1.0);
            let neutral = curve.shape(0.5);
            assert!((curve.shape_with(0.5, 0.0) - neutral).abs() < 1e-12);
            let convex = curve.shape_with(0.5, 0.6);
            let concave = curve.shape_with(0.5, -0.6);
            assert!(convex > neutral && neutral > concave);
        }
        let xfade_in = Crossfade {
            start: 0,
            end: 101,
            fade_in: true,
            curve: Curve::EqualPower,
            shape: 0.5,
        };
        let xfade_out = Crossfade {
            start: 0,
            end: 101,
            fade_in: false,
            curve: Curve::EqualPower,
            shape: 0.5,
        };
        assert!((xfade_in.scale(50) - xfade_out.scale(50)).abs() < 1e-12);
        assert!(xfade_in.scale(50) > Curve::EqualPower.shape(0.5));
    }
}
