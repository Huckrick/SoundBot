// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream::poll_fn};
use http_body_util::{BodyExt, StreamBody};
use hyper::{
    Response, StatusCode,
    body::{Bytes, Frame},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::catalog::Catalog;
use crate::server::{Reply, error, reply_json};

static PREVIEWS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));

#[derive(Deserialize)]
struct Clip {
    file_id: Option<String>,
    middleware_token: Option<String>,
    wwise_token: Option<String>,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    offset: f64,
    duration: f64,
    #[serde(default)]
    gain: f64,
    #[serde(default)]
    fade_in: f64,
    #[serde(default)]
    fade_out: f64,
    fade_in_curve: Option<String>,
    fade_out_curve: Option<String>,
    #[serde(default)]
    fade_in_shape: f64,
    #[serde(default)]
    fade_out_shape: f64,
    #[serde(default)]
    pan: Vec<(f64, f64)>,
    #[serde(default)]
    effects: Vec<Value>,
}

#[derive(Deserialize)]
struct Track {
    clips: Vec<Clip>,
    #[serde(default)]
    gain: f64,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    solo: bool,
    channels: Option<usize>,
    #[serde(default)]
    effects: Vec<Value>,
    #[serde(default)]
    auto_crossfade: bool,
    crossfade_curve: Option<String>,
    #[serde(default)]
    crossfade_shape: f64,
    #[serde(default)]
    crossfade_overrides: Vec<(usize, usize, String)>,
    #[serde(default)]
    crossfade_override_shapes: Vec<(usize, usize, f64)>,
}

#[derive(Deserialize)]
struct Preview {
    project_id: String,
    tracks: Vec<Track>,
    rate: Option<u32>,
    channels: Option<u16>,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    master_effects: Vec<Value>,
    #[serde(default)]
    include_tail: bool,
}

#[derive(Deserialize)]
struct Delivery {
    project_id: String,
    directory: PathBuf,
    clip: Clip,
    rate: Option<u32>,
    channels: Option<u16>,
    bits: Option<u8>,
    name: Option<String>,
    source_fingerprint: Option<String>,
}

struct WavePlan {
    request: Vec<u8>,
    minimum: u32,
    maximum: u32,
    rate: u32,
    channels: u16,
    bits: u8,
}

impl WavePlan {
    fn write(self, output: &mut (impl Write + Seek)) -> Result<u64> {
        let start = output.stream_position()?;
        output.write_all(&[0; 44])?;
        crate::mix::write_pcm(self.request.as_slice(), output)?;
        let bytes: u32 = output
            .stream_position()?
            .checked_sub(start + 44)
            .context("Invalid WAV output position")?
            .try_into()?;
        ensure!(
            (self.minimum..=self.maximum).contains(&bytes)
                && bytes.is_multiple_of(u32::from(self.channels) * u32::from(self.bits / 8)),
            "Incomplete WAV render"
        );
        if !bytes.is_multiple_of(2) {
            output.write_all(&[0])?;
        }
        let end = output.stream_position()?;
        output.seek(SeekFrom::Start(start))?;
        output.write_all(&crate::audio::wav_header(
            self.rate,
            self.channels,
            self.bits,
            bytes,
        )?)?;
        output.seek(SeekFrom::Start(end))?;
        Ok(end - start)
    }
}

fn time_frames(seconds: f64, rate: u32) -> Result<u64> {
    ensure!(
        seconds.is_finite() && (0.0..=86_400.0).contains(&seconds),
        "Invalid timeline time"
    );
    Ok((seconds * f64::from(rate)).round_ties_even() as u64)
}

fn gain_db(gain: f64) -> Result<f64> {
    ensure!(
        gain.is_finite() && (-120.0..=24.0).contains(&gain),
        "Invalid gain"
    );
    Ok(10_f64.powf(gain / 20.0))
}

pub fn fingerprint(path: &Path) -> Result<String> {
    let stat = fs::metadata(path)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(format!(
            "{}:{}",
            stat.len(),
            crate::import::unix_nanoseconds(stat.modified()?)
        ))
    ))
}

fn clip_plan(clip: &Clip, path: &Path, rate: u32, origin: u64) -> Result<Value> {
    ensure!(
        clip.pan.len() <= 32
            && clip
                .pan
                .iter()
                .all(|(x, y)| (0.0..=1.0).contains(x) && (-1.0..=1.0).contains(y)),
        "Invalid pan points"
    );
    ensure!(
        clip.pan.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "Unsorted pan points"
    );
    let source = crate::audio::native_probe(path)?;
    ensure!(
        source["sample_rate"].as_u64() == Some(u64::from(rate)) || crate::ffmpeg::available()?,
        "Resampling is unavailable in the Rust preview"
    );
    let source_duration = source["duration"]
        .as_f64()
        .context("Missing source duration")?;
    let available = source_duration - clip.offset;
    ensure!(
        available > 0.0 && clip.duration > 0.0 && clip.duration <= available + 0.005,
        "Clip is outside the source duration"
    );
    let start = time_frames(clip.start, rate)?;
    let frames = time_frames(clip.duration.min(available), rate)?;
    ensure!(frames > 0, "Clip must contain at least one sample");
    let source_start = time_frames(
        clip.offset + origin.saturating_sub(start) as f64 / f64::from(rate),
        rate,
    )?;
    let fade_in = time_frames(clip.fade_in, rate)?;
    let fade_out = time_frames(clip.fade_out, rate)?;
    let fade_in_shape = if clip.fade_in_shape.is_finite() {
        clip.fade_in_shape.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let fade_out_shape = if clip.fade_out_shape.is_finite() {
        clip.fade_out_shape.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    Ok(json!({
        "path":path,"start":start,"frames":frames,"source_start":source_start,
        "gain":gain_db(clip.gain)?,"fade_in":(fade_in>0).then_some(fade_in),"fade_out":(fade_out>0).then_some(fade_out),
        "fade_in_curve":clip.fade_in_curve.as_deref().unwrap_or("linear"),"fade_out_curve":clip.fade_out_curve.as_deref().unwrap_or("linear"),
        "fade_in_shape":fade_in_shape,"fade_out_shape":fade_out_shape,
        "pan":clip.pan,"effects":clip.effects
    }))
}

struct Window {
    output_start: u64,
    mix_start: u64,
    dry_end: u64,
    stop: u64,
}

fn plan(
    rate: u32,
    channels: u16,
    bits: u8,
    window: Window,
    tracks: Vec<Value>,
    master_effects: Vec<Value>,
    max_bytes: u32,
) -> Result<WavePlan> {
    ensure!(
        (8_000..=384_000).contains(&rate)
            && matches!(channels, 1 | 2)
            && matches!(bits, 16 | 24)
            && window.stop > window.output_start,
        "Invalid WAV output"
    );
    let frame_bytes = channels * u16::from(bits / 8);
    let minimum: u32 =
        (window.dry_end.saturating_sub(window.output_start) * u64::from(frame_bytes)).try_into()?;
    let maximum: u32 = ((window.stop - window.output_start) * u64::from(frame_bytes)).try_into()?;
    ensure!(maximum <= max_bytes, "WAV output exceeds the size limit");
    let tail_from = (window.dry_end < window.stop).then_some(window.dry_end);
    let request = serde_json::to_vec(&json!({
        "rate":rate,"channels":channels,"start":window.mix_start,
        "frames":window.stop - window.mix_start,"skip_frames":window.output_start - window.mix_start,
        "tracks":tracks,"bits":bits,"native_media":true,"master_effects":master_effects,"tail_from":tail_from
    }))?;
    Ok(WavePlan {
        request,
        minimum,
        maximum,
        rate,
        channels,
        bits,
    })
}

fn mix_plan(
    catalog: &Catalog,
    mut request: Preview,
    bits: u8,
    max_bytes: u32,
    limit_seconds: f64,
    source: Option<(&str, &Path)>,
) -> Result<WavePlan> {
    ensure!(
        !request.tracks.is_empty()
            && request.tracks.len() <= 32
            && request
                .tracks
                .iter()
                .map(|track| track.clips.len())
                .sum::<usize>()
                <= 128,
        "Unsupported timeline size"
    );
    let rate = request.rate.unwrap_or(48_000);
    for effect in &mut request.master_effects {
        crate::vst::resolve(catalog, effect)?;
    }
    let channels = request.channels.unwrap_or(2);
    let origin = time_frames(request.start, rate)?;
    let solo = request.tracks.iter().any(|track| track.solo && !track.mute);
    let active = |track: &Track| !track.mute && (!solo || track.solo);
    let upstream_tail = request
        .tracks
        .iter()
        .filter(|track| active(track) && !track.clips.is_empty())
        .map(|track| {
            let clip_tail = track
                .clips
                .iter()
                .map(|clip| crate::native_effects::tail_seconds(&clip.effects))
                .max()
                .unwrap_or(0);
            clip_tail + crate::native_effects::tail_seconds(&track.effects)
        })
        .max()
        .unwrap_or(0);
    let tail =
        (upstream_tail + crate::native_effects::tail_seconds(&request.master_effects)).min(30);
    let has_effects = !request.master_effects.is_empty()
        || request
            .tracks
            .iter()
            .filter(|track| active(track))
            .any(|track| {
                !track.effects.is_empty() || track.clips.iter().any(|clip| !clip.effects.is_empty())
            });
    // Warm stateful filters before a seek, but emit only the requested region.
    let mix_start = if has_effects {
        origin.saturating_sub(tail.max(1) * u64::from(rate))
    } else {
        origin
    };
    let mut stop = origin;
    let mut tracks = Vec::new();
    for mut track in request.tracks.into_iter().filter(active) {
        for effect in &mut track.effects {
            crate::vst::resolve(catalog, effect)?;
        }
        let mut clips = Vec::new();
        for mut clip in track.clips {
            for effect in &mut clip.effects {
                crate::vst::resolve(catalog, effect)?;
            }
            let path = match (
                clip.file_id.as_deref(),
                clip.middleware_token.as_deref(),
                clip.wwise_token.as_deref(),
            ) {
                (Some(asset), None, None) => catalog
                    .asset_path(&request.project_id, asset)?
                    .context("Audio source unavailable")?,
                (None, Some(token), None) | (None, None, Some(token)) => source
                    .filter(|(current, _)| token == *current)
                    .map(|(_, path)| path.to_owned())
                    .context("Select the middleware audio source again")?,
                _ => anyhow::bail!("Choose exactly one audio source"),
            };
            let time = time_frames(clip.start + clip.duration, rate)?;
            stop = stop.max(time);
            if time > mix_start || request.include_tail {
                clips.push(clip_plan(&clip, &path, rate, mix_start)?)
            }
        }
        let crossfade_shape = if track.crossfade_shape.is_finite() {
            track.crossfade_shape.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let crossfade_override_shapes: Vec<(usize, usize, f64)> = track
            .crossfade_override_shapes
            .into_iter()
            .filter_map(|(a, b, s)| s.is_finite().then_some((a, b, s.clamp(-1.0, 1.0))))
            .collect();
        tracks.push(json!({
            "clips":clips,"gain":gain_db(track.gain)?,"channels":track.channels,
            "auto_crossfade":track.auto_crossfade,"crossfade_curve":track.crossfade_curve.as_deref().unwrap_or("linear"),
            "crossfade_shape":crossfade_shape,
            "crossfade_overrides":track.crossfade_overrides,"crossfade_override_shapes":crossfade_override_shapes,
            "effects":track.effects
        }));
    }
    let tail = if request.include_tail { tail } else { 0 };
    ensure!(
        stop.saturating_sub(origin) as f64 <= limit_seconds * f64::from(rate),
        "Mix duration exceeds the time limit"
    );
    plan(
        rate,
        channels,
        bits,
        Window {
            output_start: origin,
            mix_start,
            dry_end: stop,
            stop: stop + tail * u64::from(rate),
        },
        tracks,
        request.master_effects,
        max_bytes,
    )
}

pub(crate) fn automation_mix(
    catalog: &Catalog,
    request: Value,
    bits: u8,
    output: &mut (impl Write + Seek),
) -> Result<u64> {
    host_mix(catalog, request, bits, None, 600.0, output)
}

pub(crate) fn host_mix(
    catalog: &Catalog,
    request: Value,
    bits: u8,
    source: Option<(&str, &Path)>,
    limit_seconds: f64,
    output: &mut (impl Write + Seek),
) -> Result<u64> {
    mix_plan(
        catalog,
        serde_json::from_value(request)?,
        bits,
        256 * 1024 * 1024,
        limit_seconds,
        source,
    )?
    .write(output)
}

pub(crate) fn automation_excerpt(
    path: &Path,
    start: f64,
    duration: f64,
    rate: u32,
    channels: u16,
    output: &mut (impl Write + Seek),
) -> Result<u64> {
    let frames = time_frames(duration, rate)?;
    let source_start = time_frames(start, rate)?;
    ensure!(frames > 0, "Empty preview interval");
    // Preserve PCM16 exactly on re-audition, including full-scale transients.
    // Copy only sample data, never source metadata or other RIFF chunks.
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        && let Ok(mut wave) = crate::wave::Wave::open(path)
        && let Ok((format, data)) = wave.pcm()
        && matches!(format.sample, crate::wave::Sample::Integer16)
        && format.rate == rate
        && format.channels == usize::from(channels)
    {
        let stride = format.frame_bytes() as u64;
        let bytes = frames * stride;
        ensure!(bytes + 44 <= 6 * 1024 * 1024, "Preview too large");
        ensure!(
            (source_start + frames) * stride <= data.size,
            "Truncated audio"
        );
        wave.reader
            .seek(SeekFrom::Start(data.offset + source_start * stride))?;
        output.write_all(&crate::audio::wav_header(
            rate,
            channels,
            16,
            bytes.try_into()?,
        )?)?;
        ensure!(
            io::copy(&mut wave.reader.take(bytes), output)? == bytes,
            "Incomplete preview"
        );
        return Ok(bytes + 44);
    }
    let tracks = vec![
        json!({"clips":[{"path":path,"start":0,"frames":frames,"source_start":source_start,
        "gain":1.0,"pan":[],"fade_in_curve":"linear","fade_out_curve":"linear"}],
        "gain":1.0,"channels":channels,"auto_crossfade":false,"crossfade_curve":"linear","crossfade_overrides":[]}),
    ];
    plan(
        rate,
        channels,
        16,
        Window {
            output_start: 0,
            mix_start: 0,
            dry_end: frames,
            stop: frames,
        },
        tracks,
        Vec::new(),
        6 * 1024 * 1024,
    )?
    .write(output)
}

fn publish(catalog: &Catalog, mut request: Delivery) -> Result<Value> {
    ensure!(
        request.directory.is_absolute() && request.directory.is_dir(),
        "Invalid export directory"
    );
    ensure!(request.clip.start == 0.0, "Single clip must start at zero");
    let path = catalog
        .asset_path(
            &request.project_id,
            request
                .clip
                .file_id
                .as_deref()
                .context("An asset ID is required")?,
        )?
        .context("Audio source unavailable")?;
    let initial = fingerprint(&path)?;
    ensure!(
        request
            .source_fingerprint
            .as_ref()
            .is_none_or(|expected| expected == &initial),
        "Source changed before export"
    );
    let source = crate::audio::native_probe(&path)?;
    let rate = request.rate.unwrap_or(
        source["sample_rate"]
            .as_u64()
            .context("Missing source rate")?
            .try_into()?,
    );
    let channels = match request.channels {
        Some(channels) => channels,
        None => source["channels"]
            .as_u64()
            .context("Missing source channels")?
            .clamp(1, 2)
            .try_into()?,
    };
    for effect in &mut request.clip.effects {
        crate::vst::resolve(catalog, effect)?;
    }
    let clip = clip_plan(&request.clip, &path, rate, 0)?;
    let tail = crate::native_effects::tail_seconds(&request.clip.effects) * u64::from(rate);
    let frames = clip["frames"].as_u64().context("Missing render length")?;
    let track = json!({"clips":[clip],"gain":1.0,"channels":null,"auto_crossfade":false,
        "crossfade_curve":"linear","crossfade_overrides":[]});
    let rendered = plan(
        rate,
        channels,
        request.bits.unwrap_or(24),
        Window {
            output_start: 0,
            mix_start: 0,
            dry_end: frames,
            stop: frames + tail,
        },
        vec![track],
        Vec::new(),
        256 * 1024 * 1024,
    )?;
    let stem = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("SoundBot")
        });
    stage_publish(
        &request.directory,
        stem,
        |staging| {
            let length = rendered.write(staging)?;
            ensure!(staging.metadata()?.len() == length, "Incomplete WAV render");
            Ok(())
        },
        || {
            ensure!(
                initial == fingerprint(&path)?,
                "Source changed during export"
            );
            Ok(())
        },
    )
}

pub(crate) fn stage_publish(
    directory: &Path,
    stem: &str,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
    check: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    stage_publish_ext(directory, stem, "wav", write, check)
}

pub(crate) fn stage_publish_ext(
    directory: &Path,
    stem: &str,
    extension: &str,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
    check: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let ext: String = extension
        .trim_start_matches('.')
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(12)
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    let ext = if ext.is_empty() { "wav" } else { ext.as_str() };
    let suffix = format!(".{ext}");
    let stem = stem
        .get(..stem.len().saturating_sub(suffix.len()))
        .filter(|_| stem.to_ascii_lowercase().ends_with(&suffix))
        .unwrap_or(stem);
    let cleaned: String = stem
        .chars()
        .take(120)
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let stem = cleaned.trim_matches([' ', '.']);
    let stem = if stem.is_empty() { "SoundBot" } else { stem };
    let staging_path = directory.join(format!(".soundbot-{}.tmp", Uuid::new_v4().simple()));
    let mut staging = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&staging_path)?;
    let result = (|| {
        write(&mut staging)?;
        staging.sync_all()?;
        drop(staging);
        check()?;
        for index in 0..1_000 {
            let name = if index == 0 {
                format!("{stem}.{ext}")
            } else {
                format!("{stem} ({index}).{ext}")
            };
            let target = directory.join(&name);
            match fs::hard_link(&staging_path, &target) {
                Ok(()) => return Ok(json!({"path":target,"name":name})),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        anyhow::bail!("No unused export filename")
    })();
    let _ = fs::remove_file(&staging_path);
    result
}

pub fn preview(
    catalog: &Catalog,
    content: Value,
    source: Option<(&str, &Path)>,
    warnings: &crate::preview_warnings::Warnings,
) -> Reply {
    let permit = match PREVIEWS.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "preview_busy",
                "正在试听的任务过多",
            );
        }
    };
    let report = content["request_id"]
        .as_str()
        .filter(|id| id.len() <= 36 && Uuid::parse_str(id).is_ok())
        .map(|id| warnings.for_request(id.to_owned()));
    match serde_json::from_value(content)
        .map_err(Into::into)
        .and_then(|request: Preview| {
            let live = request
                .master_effects
                .iter()
                .chain(request.tracks.iter().flat_map(|track| {
                    track
                        .effects
                        .iter()
                        .chain(track.clips.iter().flat_map(|clip| &clip.effects))
                }))
                .any(|effect| effect["plugin_instance"].is_string());
            let render = mix_plan(catalog, request, 16, u32::MAX - 36, 86_400.0, source)?;
            preview_stream(render, permit, report, live)
        }) {
        Ok(reply) => reply,
        Err(failure) => rejected(failure),
    }
}

struct PcmOutput {
    sender: tokio::sync::mpsc::Sender<io::Result<Bytes>>,
    count: u64,
    limit: u64,
    live_seconds_per_byte: Option<f64>,
    started: Option<std::time::Instant>,
}

impl Write for PcmOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.count + bytes.len() as u64 > self.limit {
            return Err(io::Error::other("Preview exceeded its PCM size"));
        }
        if let Some(seconds_per_byte) = self.live_seconds_per_byte {
            let start = self.started.get_or_insert_with(std::time::Instant::now);
            let due = std::time::Duration::from_secs_f64(
                (self.count as f64 * seconds_per_byte - 0.1).max(0.0),
            );
            while let Some(wait) = due.checked_sub(start.elapsed()) {
                if self.sender.is_closed() {
                    return Err(io::Error::from(ErrorKind::BrokenPipe));
                }
                std::thread::sleep(wait.min(std::time::Duration::from_millis(10)));
            }
        }
        self.sender
            .blocking_send(Ok(Bytes::copy_from_slice(bytes)))
            .map_err(|_| io::Error::from(ErrorKind::BrokenPipe))?;
        self.count += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn preview_stream(
    render: WavePlan,
    permit: tokio::sync::OwnedSemaphorePermit,
    report: Option<crate::preview_warnings::Report>,
    live: bool,
) -> Result<Reply> {
    let variable = render.minimum != render.maximum;
    let format = format!("{}/{}", render.rate, render.channels);
    let header = (!variable)
        .then(|| {
            crate::audio::wav_header(render.rate, render.channels, render.bits, render.maximum)
                .map(|bytes| Bytes::copy_from_slice(&bytes))
        })
        .transpose()?;
    let (sender, mut receiver) = tokio::sync::mpsc::channel(3);
    std::thread::Builder::new()
        .name("soundbot-preview".to_owned())
        .spawn(move || {
            let _permit = permit;
            let mut output = PcmOutput {
                sender,
                count: 0,
                limit: u64::from(render.maximum),
                live_seconds_per_byte: live
                    .then_some(1.0 / (f64::from(render.rate) * f64::from(render.channels) * 2.0)),
                started: None,
            };
            let result = crate::preview_warnings::scope(report, || {
                crate::mix::write_pcm(render.request.as_slice(), &mut output)
            })
            .and_then(|_| {
                ensure!(
                    output.count >= u64::from(render.minimum),
                    "Incomplete audio preview"
                );
                Ok(())
            });
            if let Err(failure) = result
                && !output.sender.is_closed()
            {
                let _ = output.sender.blocking_send(Err(io::Error::other(failure)));
            }
        })?;
    let first = receiver
        .blocking_recv()
        .context("The audio preview contained no PCM")??;
    let content_type = if variable {
        "application/octet-stream"
    } else {
        "audio/wav"
    };
    let stream = futures_util::stream::iter(header.into_iter().chain([first]).map(Ok))
        .chain(poll_fn(move |context| receiver.poll_recv(context)))
        .map(|packet| packet.map(Frame::data));
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", content_type)
        .header("cache-control", "no-store");
    if variable {
        response = response.header("x-soundbot-pcm", format);
    }
    Ok(response.body(StreamBody::new(stream).boxed_unsync())?)
}

pub fn export(catalog: &Catalog, content: Value) -> Reply {
    match serde_json::from_value(content)
        .map_err(Into::into)
        .and_then(|request| publish(catalog, request))
    {
        Ok(file) => reply_json(StatusCode::OK, file),
        Err(failure) => rejected(failure),
    }
}

fn rejected(failure: anyhow::Error) -> Reply {
    eprintln!("Native render rejected: {failure}");
    error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "audio_render_failed",
        "无法完成此 WAV 渲染",
    )
}
