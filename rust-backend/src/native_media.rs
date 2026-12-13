// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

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
use tokio::sync::{Semaphore, mpsc};
use uuid::Uuid;

use crate::audio::{self, PCM_BLOCK_FRAMES, SourceRegion};
use crate::catalog::Catalog;
use crate::library::Library;
use crate::native_render::fingerprint;
use crate::server::{Reply, error, invalid_request, reply_json};
use crate::sqlite::{Connection, Parameter::*};

static STREAMS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(6)));

const WAVEFORM_POINTS: usize = 2000;
const WAVEFORM_CACHE_CAPACITY: usize = 512;
const WAVEFORM_VERSION: &str = "rust-1";
const PLAYBACK_CACHE_LIMIT: u64 = 512 * 1024 * 1024;
const PLAYBACK_CACHE_FILES: usize = 128;

pub(crate) fn artwork(path: &Path) -> Reply {
    match crate::ffmpeg::cover(path) {
        Ok(Some(cover)) => {
            use std::fmt::Write as _;
            let mut metadata = String::new();
            for character in cover.info.to_string().chars() {
                if character.is_ascii() {
                    metadata.push(character);
                } else {
                    for unit in character.encode_utf16(&mut [0; 2]) {
                        write!(metadata, "\\u{unit:04x}").expect("Writing a string");
                    }
                }
            }
            let mut response =
                crate::server::response(StatusCode::OK, "image/png", Bytes::from(cover.bytes));
            response.headers_mut().insert(
                "x-soundbot-artwork",
                metadata.parse().expect("ASCII artwork metadata"),
            );
            response
        }
        Ok(None) => crate::server::response(StatusCode::NO_CONTENT, "image/png", Bytes::new()),
        Err(failure) => {
            eprintln!("Cannot read embedded audio artwork: {failure:#}");
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "artwork_unavailable",
                "无法读取封面",
            )
        }
    }
}

pub fn details(path: &Path) -> Result<Value> {
    let stat = fs::metadata(path)?;
    let source = audio::native_probe(path)?;
    let depth = source["codec"].as_str().and_then(|codec| {
        let pcm = codec.strip_prefix("pcm_")?.get(1..)?;
        let digits: String = pcm.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    let modified = crate::import::unix_nanoseconds(stat.modified()?) as f64 / 1_000_000_000.0;
    let wav = source["format"] == "wav";
    let mut fields = if wav {
        crate::wave_metadata::details(path).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };
    let channels = source["channels"].as_u64();
    let layout = match channels {
        Some(1) => Some("mono"),
        Some(2) => Some("stereo"),
        _ => None,
    };
    let bits = depth.map(u64::from).or(source["bit_depth"].as_u64());
    let bit_rate = source["bit_rate"]
        .as_u64()
        .or_else(|| Some(source["sample_rate"].as_u64()? * channels? * u64::from(depth?)));
    let container = source["container"].as_str().or(source["format"].as_str());
    fields["file"] = json!({"size":stat.len(),"modified_at":modified});
    fields["audio"] = json!({
        "container":container,"codec":source["codec"],"duration":source["duration"],
        "sample_rate":source["sample_rate"],"channels":channels,"channel_layout":layout,
        "bit_depth":bits,"bit_rate":bit_rate,"audio_streams":source["audio_streams"].as_u64().unwrap_or(1)
    });
    let container_tags = source.get("container_tags").unwrap_or(&source["tags"]);
    let stream_tags = source
        .get("stream_tags")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let embedded = if wav {
        json!(crate::wave_metadata::embedded_tags(path).unwrap_or_default())
    } else {
        let mut tags = container_tags.as_object().cloned().unwrap_or_default();
        tags.retain(|name, _| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "metadata_block_picture" | "coverart" | "coverartmime" | "covr" | "wm/picture"
            )
        });
        json!(tags)
    };
    fields["tags"] = json!({"container":container_tags,"stream":stream_tags,"embedded":embedded});
    Ok(fields)
}

struct Waveform {
    asset: String,
    project: String,
    fingerprint: String,
    peaks: Vec<f32>,
    rate: u32,
    channels: u16,
    duration: f64,
}

#[derive(Clone)]
pub struct Media {
    library: Library,
    waveforms: Arc<Mutex<VecDeque<Waveform>>>,
    playback_dir: PathBuf,
    playback: Arc<Mutex<()>>,
}

impl Media {
    pub(crate) fn cleanup(
        &self,
        requested: Option<&std::collections::HashSet<&str>>,
    ) -> Result<Vec<Value>> {
        let _guard = self
            .playback
            .lock()
            .map_err(|_| anyhow::anyhow!("Playback cache unavailable"))?;
        let root = &self.playback_dir;
        let mut files = Vec::new();
        match root.symlink_metadata() {
            Ok(info) => ensure!(info.is_dir(), "Invalid playback cache directory"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(files),
            Err(error) => return Err(error.into()),
        }
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(files),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let owned_name = entry.file_name().to_str().is_some_and(|name| {
                name.strip_suffix(".wav")
                    .is_some_and(|key| crate::automation_security::valid_hex(key, 64))
                    || name
                        .strip_prefix('.')
                        .and_then(|name| name.strip_suffix(".part"))
                        .is_some_and(|key| crate::automation_security::valid_hex(key, 32))
            });
            if !owned_name {
                continue;
            }
            let file = crate::cleanup::entry(&path, "试听转换缓存", true, requested)?;
            if let Some(file) = file {
                files.push(file);
            }
        }
        Ok(files)
    }

    pub fn new(library: Library) -> Self {
        let playback_dir = library.playback_cache();
        Self {
            library,
            waveforms: Arc::default(),
            playback_dir,
            playback: Arc::new(Mutex::new(())),
        }
    }

    pub fn playback_source(&self, asset: &str, path: &Path) -> Result<Value> {
        let identity = fingerprint(path)?;
        let (mode, path) = if crate::import::requires_playback_transcode(path) {
            ("transcoded_wav", self.playback_wav(path, &identity)?)
        } else {
            ("original", path.to_owned())
        };
        Ok(
            json!({"file_id":asset,"path":crate::library::display_path(&path)?,
            "mode":mode,"source_fingerprint":identity}),
        )
    }

    fn playback_wav(&self, path: &Path, identity: &str) -> Result<PathBuf> {
        let cache = &self.playback_dir;
        let key = format!(
            "{:x}",
            Sha256::digest(format!(
                "1:{}:{identity}",
                crate::library::display_path(path)?
            ))
        );
        let target = cache.join(format!("{key}.wav"));
        {
            let _guard = self
                .playback
                .lock()
                .map_err(|_| anyhow::anyhow!("Playback cache unavailable"))?;
            fs::create_dir_all(cache)?;
            if let Ok(stat) = target.symlink_metadata()
                && stat.is_file()
                && stat.len() > 44
                && stat.len() <= PLAYBACK_CACHE_LIMIT
            {
                let _ = File::open(&target).and_then(|file| file.set_modified(SystemTime::now()));
                return Ok(target);
            }
        }

        // Perform the expensive FFmpeg decode/transcode outside the playback cache lock.
        let stage = cache.join(format!(".{}.part", Uuid::new_v4().simple()));
        let result = (|| {
            write_playback_wav(path, &stage)?;
            ensure!(
                identity == fingerprint(path)?,
                "Source changed during playback preparation"
            );
            let _guard = self
                .playback
                .lock()
                .map_err(|_| anyhow::anyhow!("Playback cache unavailable"))?;
            if let Err(rename_error) = fs::rename(&stage, &target) {
                if target
                    .symlink_metadata()
                    .is_ok_and(|stat| stat.is_file() && stat.len() > 44)
                {
                    let _ = fs::remove_file(&stage);
                } else {
                    return Err(rename_error.into());
                }
            }
            prune_playback_cache(cache, &target)?;
            Ok(target)
        })();
        if result.is_err() {
            let _ = fs::remove_file(stage);
        }
        result
    }

    pub fn waveform(&self, catalog: &Catalog, project: &str, asset: &str) -> Reply {
        match self.waveform_json(catalog, project, asset, false, WAVEFORM_POINTS) {
            Ok(value) => reply_json(StatusCode::OK, value),
            Err(error_value) => {
                eprintln!("Cannot calculate asset waveform: {error_value:#}");
                error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "audio_preview_failed",
                    "无法读取素材波形",
                )
            }
        }
    }

    pub fn waveform_batch(&self, catalog: &Catalog, content: Value) -> Reply {
        #[derive(Deserialize)]
        struct Batch {
            project_id: Option<String>,
            file_ids: Vec<String>,
            points: Option<usize>,
            #[serde(default)]
            cached_only: bool,
        }
        let Ok(batch) = serde_json::from_value::<Batch>(content) else {
            return invalid_request();
        };
        let points = batch.points.unwrap_or(WAVEFORM_POINTS);
        if !matches!(points, 256 | WAVEFORM_POINTS)
            || batch.file_ids.is_empty()
            || batch.file_ids.len() > 100
        {
            return invalid_request();
        }
        let project = batch.project_id.as_deref().unwrap_or("default");
        let items: Vec<_> = batch.file_ids.iter().map(|asset| {
            match self.waveform_json(catalog,project,asset,batch.cached_only,points) {
                Ok(mut value) => {
                    value["ok"] = Value::Bool(true);
                    value
                }
                Err(_) => json!({"file_id":asset,"ok":false,
                    "error":{"code":if batch.cached_only {"waveform_not_cached"} else {"audio_preview_failed"}}}),
            }
        }).collect();
        reply_json(StatusCode::OK, json!({"project_id":project,"items":items}))
    }

    fn waveform_json(
        &self,
        catalog: &Catalog,
        project: &str,
        asset: &str,
        cached_only: bool,
        points: usize,
    ) -> Result<Value> {
        let path = catalog
            .asset_path(project, asset)?
            .context("The audio source is unavailable")?;
        let identity = fingerprint(&path)?;
        {
            let mut cache = self
                .waveforms
                .lock()
                .map_err(|_| anyhow::anyhow!("Waveform cache unavailable"))?;
            if let Some(index) = cache.iter().position(|waveform| {
                waveform.asset == asset
                    && waveform.project == project
                    && waveform.fingerprint == identity
            }) {
                let waveform = cache
                    .remove(index)
                    .context("Missing waveform cache entry")?;
                let data = waveform.payload(points, true);
                cache.push_back(waveform);
                return Ok(data);
            }
        }
        if let Some(waveform) = self.load_persisted_waveform(project, asset, &path, &identity)? {
            let data = waveform.payload(points, true);
            self.remember_waveform(waveform)?;
            return Ok(data);
        }
        ensure!(!cached_only, "Waveform not cached");
        let (peaks, source) = waveform_samples(&path)?;
        ensure!(
            identity == fingerprint(&path)?,
            "Audio source changed during waveform analysis"
        );
        if let Err(error) = self.persist_waveform(project, asset, &identity, &peaks) {
            eprintln!("Could not persist waveform cache for {asset}: {error:#}");
        }
        let waveform = Waveform {
            asset: asset.to_owned(),
            project: project.to_owned(),
            fingerprint: identity,
            peaks,
            rate: source.rate,
            channels: source.channels,
            duration: source.duration,
        };
        let data = waveform.payload(points, false);
        self.remember_waveform(waveform)?;
        Ok(data)
    }

    fn remember_waveform(&self, waveform: Waveform) -> Result<()> {
        let mut cache = self
            .waveforms
            .lock()
            .map_err(|_| anyhow::anyhow!("Waveform cache unavailable"))?;
        cache.retain(|item| item.asset != waveform.asset || item.project != waveform.project);
        while cache.len() >= WAVEFORM_CACHE_CAPACITY {
            cache.pop_front();
        }
        cache.push_back(waveform);
        Ok(())
    }

    fn load_persisted_waveform(
        &self,
        project: &str,
        asset: &str,
        path: &Path,
        identity: &str,
    ) -> Result<Option<Waveform>> {
        let Ok(db) = Connection::open(self.library.database()) else {
            return Ok(None);
        };
        let rows = db.query_map(
            "SELECT peaks_json, duration, sample_rate, channels
             FROM files
             WHERE project_id = ? AND file_uuid = ?
               AND peaks_json IS NOT NULL
               AND (waveform_fingerprint = ? OR source_fingerprint = ?)
             LIMIT 1",
            &[Text(project), Text(asset), Text(identity), Text(identity)],
            |row| {
                Ok((
                    row.text(0)?,
                    row.real(1).unwrap_or(0.0),
                    row.real(2).unwrap_or(0.0),
                    row.real(3).unwrap_or(0.0),
                ))
            },
        )?;
        let Some((raw_peaks, duration, rate, channels)) = rows.into_iter().next() else {
            return Ok(None);
        };
        let Ok(peaks) = serde_json::from_str::<Vec<f32>>(&raw_peaks) else {
            return Ok(None);
        };
        if peaks.len() != WAVEFORM_POINTS
            || !peaks
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        {
            return Ok(None);
        }
        let (rate, channels, duration) = if (8_000.0..=384_000.0).contains(&rate)
            && (1.0..=64.0).contains(&channels)
            && duration.is_finite()
            && duration > 0.0
        {
            (rate.round() as u32, channels.round() as u16, duration)
        } else {
            let source = Source::probe(path)?;
            (source.rate, source.channels, source.duration)
        };
        Ok(Some(Waveform {
            asset: asset.to_owned(),
            project: project.to_owned(),
            fingerprint: identity.to_owned(),
            peaks,
            rate,
            channels,
            duration,
        }))
    }

    fn persist_waveform(
        &self,
        project: &str,
        asset: &str,
        identity: &str,
        peaks: &[f32],
    ) -> Result<()> {
        let peaks_json = serde_json::to_string(peaks)?;
        let db = self.library.connect()?;
        db.transaction(|| {
            db.query(
                "UPDATE files
                 SET peaks_json = ?,
                     source_fingerprint = ?,
                     waveform_fingerprint = ?,
                     waveform_version = 1,
                     updated_at = CURRENT_TIMESTAMP
                 WHERE project_id = ? AND file_uuid = ?",
                &[
                    Text(&peaks_json),
                    Text(identity),
                    Text(identity),
                    Text(project),
                    Text(asset),
                ],
            )?;
            db.query(
                "INSERT INTO file_artifacts(
                     project_id, file_uuid, kind, state, source_fingerprint,
                     engine_fingerprint, error_code, error_message, updated_at
                 )
                 VALUES (?, ?, 'waveform', 'ready', ?, ?, NULL, NULL, CURRENT_TIMESTAMP)
                 ON CONFLICT(project_id, file_uuid, kind) DO UPDATE SET
                     state = 'ready',
                     source_fingerprint = excluded.source_fingerprint,
                     engine_fingerprint = excluded.engine_fingerprint,
                     error_code = NULL,
                     error_message = NULL,
                     updated_at = CURRENT_TIMESTAMP",
                &[
                    Text(project),
                    Text(asset),
                    Text(identity),
                    Text(WAVEFORM_VERSION),
                ],
            )?;
            Ok(())
        })
    }
}

fn write_playback_wav(path: &Path, stage: &Path) -> Result<()> {
    let source = Source::probe(path)?;
    let channels = source.channels.min(2);
    let mut reader = crate::ffmpeg::decode(path, 0, source.rate, usize::from(channels))?;
    let mut output = BufWriter::new(File::create_new(stage)?);
    output.write_all(&[0; 44])?;
    let mut pcm = vec![0.0; PCM_BLOCK_FRAMES * usize::from(channels)];
    let mut size = 0;
    loop {
        let count = reader.read_partial(&mut pcm)?;
        if count == 0 {
            break;
        }
        size += count as u64 * 2;
        ensure!(
            size + 44 <= PLAYBACK_CACHE_LIMIT,
            "Playback audio exceeds the cache limit"
        );
        for sample in &pcm[..count] {
            let integer = (sample.clamp(-1.0, 1.0) * 32767.0).round_ties_even() as i16;
            output.write_all(&integer.to_le_bytes())?;
        }
    }
    ensure!(size > 0, "Decoder returned no audio");
    output.seek(SeekFrom::Start(0))?;
    output.write_all(&audio::wav_header(
        source.rate,
        channels,
        16,
        size.try_into()?,
    )?)?;
    output.flush()?;
    Ok(())
}

fn prune_playback_cache(directory: &Path, protected: &Path) -> Result<()> {
    let mut entries = Vec::new();
    let mut size = fs::metadata(protected)?.len();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("wav") if path != protected => {
                let stat = entry.metadata()?;
                size = size.saturating_add(stat.len());
                entries.push((stat.modified()?, stat.len(), path));
            }
            Some("part") => {
                if let Ok(stat) = entry.metadata()
                    && let Ok(modified) = stat.modified()
                    && SystemTime::now()
                        .duration_since(modified)
                        .is_ok_and(|age| age > std::time::Duration::from_secs(300))
                {
                    let _ = fs::remove_file(path);
                }
            }
            _ => {}
        }
    }
    entries.sort_unstable_by_key(|(modified, ..)| *modified);
    let mut remaining = entries.len() + 1;
    for (_, bytes, path) in entries {
        if size <= PLAYBACK_CACHE_LIMIT && remaining <= PLAYBACK_CACHE_FILES {
            break;
        }
        if fs::remove_file(path).is_ok() {
            size -= bytes;
            remaining -= 1;
        }
    }
    Ok(())
}

impl Waveform {
    fn payload(&self, points: usize, cached: bool) -> Value {
        let peaks = if points == self.peaks.len() {
            self.peaks.clone()
        } else {
            (0..points)
                .map(|index| {
                    let low = index * self.peaks.len() / points;
                    let high = (index + 1) * self.peaks.len() / points;
                    self.peaks[low..high]
                        .iter()
                        .copied()
                        .fold(0.0_f32, f32::max)
                })
                .collect()
        };
        json!({"file_id":self.asset,"peaks":peaks,"source_fingerprint":self.fingerprint,
            "duration":self.duration,"sample_rate":self.rate,"channels":self.channels,
            "waveform_version":WAVEFORM_VERSION,"cached":cached})
    }
}

struct Source {
    rate: u32,
    channels: u16,
    duration: f64,
    frames: usize,
}

impl Source {
    fn probe(path: &Path) -> Result<Self> {
        let fields = audio::native_probe(path)?;
        let rate: u32 = fields["sample_rate"]
            .as_u64()
            .context("Missing sample rate")?
            .try_into()?;
        let channels: u16 = fields["channels"]
            .as_u64()
            .context("Missing channel count")?
            .try_into()?;
        let duration = fields["duration"]
            .as_f64()
            .context("Missing audio duration")?;
        ensure!(
            (8_000..=384_000).contains(&rate)
                && (1..=64).contains(&channels)
                && duration.is_finite()
                && duration > 0.0
                && duration <= 86_400.0,
            "Audio exceeds native media bounds"
        );
        let frames = (duration * f64::from(rate)).round_ties_even() as usize;
        ensure!(frames > 0, "The source contains no audio frames");
        Ok(Self {
            rate,
            channels,
            duration,
            frames,
        })
    }
}

fn waveform_samples(path: &Path) -> Result<(Vec<f32>, Source)> {
    let source = Source::probe(path)?;
    if source.channels == 1
        && let Ok((peaks, _, _)) = audio::mono_waveform(path, WAVEFORM_POINTS as u32)
    {
        return Ok((peaks, source));
    }
    let channels = usize::from(source.channels.min(2));
    let mut region = SourceRegion::open(path, 0, source.rate, channels, true)?;
    let mut samples = vec![0.0; PCM_BLOCK_FRAMES * channels];
    let bins = WAVEFORM_POINTS.min(source.frames);
    let mut peaks = vec![0.0_f32; bins];
    for position in (0..source.frames).step_by(PCM_BLOCK_FRAMES) {
        let count = (source.frames - position).min(PCM_BLOCK_FRAMES);
        let samples = &mut samples[..count * channels];
        region.read(samples)?;
        for (offset, channel_samples) in samples.chunks_exact(channels).enumerate() {
            let level = (channel_samples.iter().sum::<f32>() / channels as f32).abs();
            let bin = ((position + offset + 1) * bins - 1) / source.frames;
            peaks[bin] = peaks[bin].max(level);
        }
    }
    let maximum = peaks.iter().copied().fold(0.0_f32, f32::max);
    let full = (0..WAVEFORM_POINTS)
        .map(|index| {
            if maximum > 0.0 {
                peaks[index * bins / WAVEFORM_POINTS] / maximum
            } else {
                0.0
            }
        })
        .collect();
    Ok((full, source))
}

pub(crate) fn waveform_file(path: &Path) -> Result<Value> {
    let (peaks, source) = waveform_samples(path)?;
    Ok(
        json!({"peaks":peaks,"sample_rate":source.rate,"channels":source.channels,"duration":source.duration}),
    )
}

pub fn stream(path: PathBuf, offset: f64) -> Reply {
    match open_stream(path, offset) {
        Ok(reply) => reply,
        Err(error_value) => {
            eprintln!("Cannot stream audio: {error_value:#}");
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "audio_preview_failed",
                "无法读取该音频区间",
            )
        }
    }
}

fn open_stream(path: PathBuf, offset: f64) -> Result<Reply> {
    let source = Source::probe(&path)?;
    ensure!(
        offset.is_finite() && offset >= 0.0 && offset < source.duration,
        "Invalid source offset"
    );
    let start = (offset * f64::from(source.rate)).round_ties_even() as usize;
    let frames = source.frames.saturating_sub(start);
    ensure!(frames > 0, "The interval contains no frames");
    let channels = source.channels.min(2);
    let byte_count = (frames as u64 * u64::from(channels) * 2).try_into()?;
    let header = audio::wav_header(source.rate, channels, 16, byte_count)?;
    let permit = Arc::clone(&STREAMS)
        .try_acquire_owned()
        .context("Too many concurrent audio streams")?;
    let (sender, mut receiver) = mpsc::channel::<io::Result<Bytes>>(2);
    std::thread::Builder::new()
        .name("soundbot-pcm".to_owned())
        .spawn(move || {
            let _permit = permit;
            let result = (|| {
                let mut region = SourceRegion::open(
                    &path,
                    start as u64,
                    source.rate,
                    usize::from(channels),
                    true,
                )?;
                if sender
                    .blocking_send(Ok(Bytes::copy_from_slice(&header)))
                    .is_err()
                {
                    return Ok(());
                }
                let mut buffer = vec![0.0; PCM_BLOCK_FRAMES * usize::from(channels)];
                for position in (0..frames).step_by(PCM_BLOCK_FRAMES) {
                    if sender.is_closed() {
                        break;
                    }
                    let count = (frames - position).min(PCM_BLOCK_FRAMES) * usize::from(channels);
                    region.read(&mut buffer[..count])?;
                    let mut integer = Vec::with_capacity(count * 2);
                    for sample in &buffer[..count] {
                        let sample = (sample.clamp(-1.0, 1.0) * 32767.0).round_ties_even() as i16;
                        integer.extend_from_slice(&sample.to_le_bytes());
                    }
                    if sender.blocking_send(Ok(Bytes::from(integer))).is_err() {
                        break;
                    }
                }
                Ok::<_, anyhow::Error>(())
            })();
            if let Err(error) = result {
                let _ = sender.blocking_send(Err(io::Error::other(error)));
            }
        })?;
    let source =
        poll_fn(move |context| receiver.poll_recv(context)).map(|packet| packet.map(Frame::data));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "audio/wav")
        .header("cache-control", "no-store")
        .body(StreamBody::new(source).boxed_unsync())?)
}
