// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicUsize, Ordering},
};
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
use crate::sqlite::Parameter::*;

type FileArtworkCache = Mutex<VecDeque<(String, Option<Arc<crate::ffmpeg::Cover>>)>>;

static STREAMS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(6)));
static FILE_ARTWORK_CACHE: LazyLock<FileArtworkCache> = LazyLock::new(Mutex::default);

const WAVEFORM_POINTS: usize = 2000;
const WAVEFORM_CACHE_CAPACITY: usize = 256;
const FILE_ARTWORK_CACHE_CAPACITY: usize = 2048;
const WAVEFORM_VERSION: &str = "rust-2";
const PLAYBACK_CACHE_LIMIT: u64 = 512 * 1024 * 1024;
const PLAYBACK_CACHE_FILES: usize = 128;

fn lookup_file_artwork(key: &str) -> Option<Option<Arc<crate::ffmpeg::Cover>>> {
    let mut cache = FILE_ARTWORK_CACHE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let pos = cache.iter().position(|(cached_key, _)| cached_key == key)?;
    let entry = cache.remove(pos)?;
    let result = entry.1.clone();
    cache.push_back(entry);
    Some(result)
}

fn remember_file_artwork(key: String, cover: Option<Arc<crate::ffmpeg::Cover>>) {
    let mut cache = FILE_ARTWORK_CACHE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    cache.retain(|(cached_key, _)| cached_key != &key);
    while cache.len() >= FILE_ARTWORK_CACHE_CAPACITY {
        cache.pop_front();
    }
    cache.push_back((key, cover));
}

pub(crate) fn artwork(path: &Path) -> Reply {
    let cache_key = fingerprint(path)
        .ok()
        .map(|fp| format!("{}:{fp}", path.to_string_lossy()));
    let cover_result = if let Some(ref key) = cache_key
        && let Some(cached) = lookup_file_artwork(key)
    {
        Ok(cached)
    } else {
        let loaded = crate::ffmpeg::cover(path);
        if let (Some(key), Ok(cover)) = (cache_key, &loaded) {
            remember_file_artwork(key, cover.clone());
        }
        loaded
    };
    match cover_result {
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
            let mut response = crate::server::response(
                StatusCode::OK,
                "image/png",
                Bytes::copy_from_slice(&cover.bytes),
            );
            response.headers_mut().insert(
                "x-soundbot-artwork",
                metadata.parse().expect("ASCII artwork metadata"),
            );
            if let Ok(hash_value) = cover.hash.parse() {
                response
                    .headers_mut()
                    .insert("x-soundbot-artwork-hash", hash_value);
            }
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

type ChannelPeaks = Vec<Vec<f32>>;

struct Waveform {
    asset: String,
    project: String,
    fingerprint: String,
    peaks: Vec<f32>,
    channel_peaks: Option<ChannelPeaks>,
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

    pub fn waveform_region(
        &self,
        catalog: &Catalog,
        project: &str,
        asset: &str,
        start: f64,
        end: f64,
        points: usize,
    ) -> Reply {
        if !start.is_finite()
            || !end.is_finite()
            || start < 0.0
            || end <= start
            || !(64..=4096).contains(&points)
        {
            return invalid_request();
        }
        match self.waveform_region_json(catalog, project, asset, start, end, points) {
            Ok(value) => reply_json(StatusCode::OK, value),
            Err(error_value) => {
                eprintln!("Cannot calculate zoomed waveform region: {error_value:#}");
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
        let items = self.waveform_batch_items(
            catalog,
            project,
            &batch.file_ids,
            batch.cached_only,
            points,
        );
        reply_json(StatusCode::OK, json!({"project_id":project,"items":items}))
    }

    fn waveform_batch_items(
        &self,
        catalog: &Catalog,
        project: &str,
        file_ids: &[String],
        cached_only: bool,
        points: usize,
    ) -> Vec<Value> {
        struct DbRow {
            path: String,
            canonical_path: String,
            peaks_json: Option<String>,
            duration: f64,
            rate: f64,
            channels: f64,
            waveform_fp: Option<String>,
            source_fp: Option<String>,
        }
        let err_code = if cached_only {
            "waveform_not_cached"
        } else {
            "audio_preview_failed"
        };
        let fail = |asset: &str| json!({"file_id":asset,"ok":false,"error":{"code":err_code}});

        // Fetch all requested rows in ONE pooled SQLite query instead of 2*N separate opens.
        let mut by_uuid: HashMap<String, DbRow> = HashMap::new();
        if let Ok(ids_json) = serde_json::to_string(file_ids)
            && let Ok(db) = catalog.connect()
            && let Ok(rows) = db.query_map(
                "SELECT file_uuid, path, canonical_path, peaks_json, duration, sample_rate,
                        channels, waveform_fingerprint, source_fingerprint
                 FROM files
                 WHERE project_id = ? AND missing = 0
                   AND file_uuid IN (SELECT value FROM json_each(?))",
                &[Text(project), Text(&ids_json)],
                |row| {
                    Ok((
                        row.text(0)?,
                        DbRow {
                            path: row.text(1)?,
                            canonical_path: row.text(2)?,
                            peaks_json: row.optional_text(3)?,
                            duration: row.real(4).unwrap_or(0.0),
                            rate: row.real(5).unwrap_or(0.0),
                            channels: row.real(6).unwrap_or(0.0),
                            waveform_fp: row.optional_text(7)?,
                            source_fp: row.optional_text(8)?,
                        },
                    ))
                },
            )
        {
            for (uuid, record) in rows {
                by_uuid.insert(uuid, record);
            }
        }

        let mut results: Vec<Option<Value>> = vec![None; file_ids.len()];
        let mut to_remember: Vec<Waveform> = Vec::new();
        let mut to_decode: Vec<(usize, String, PathBuf, String)> = Vec::new();

        // Check resolved paths, in-memory LRU cache (single lock), and persisted DB peaks.
        {
            let mut cache = self
                .waveforms
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            for (index, asset) in file_ids.iter().enumerate() {
                let Some(record) = by_uuid.get(asset) else {
                    results[index] = Some(fail(asset));
                    continue;
                };
                let Ok(Some(path)) =
                    catalog.resolve_allowed_path(&record.path, &record.canonical_path)
                else {
                    results[index] = Some(fail(asset));
                    continue;
                };
                let Ok(identity) = fingerprint(&path) else {
                    results[index] = Some(fail(asset));
                    continue;
                };
                if let Some(pos) = cache.iter().position(|waveform| {
                    waveform.asset == *asset
                        && waveform.project == project
                        && waveform.fingerprint == identity
                }) && let Some(waveform) = cache.remove(pos)
                {
                    let mut payload = waveform.payload(points, true);
                    payload["ok"] = Value::Bool(true);
                    cache.push_back(waveform);
                    results[index] = Some(payload);
                    continue;
                }
                let fp_matches = record.waveform_fp.as_deref() == Some(identity.as_str())
                    || record.source_fp.as_deref() == Some(identity.as_str());
                if fp_matches
                    && let Some(raw_peaks) = record.peaks_json.as_deref()
                    && let Ok(Some(waveform)) = parse_persisted_waveform(
                        project,
                        asset,
                        &path,
                        &identity,
                        raw_peaks,
                        record.duration,
                        record.rate,
                        record.channels,
                        cached_only,
                    )
                {
                    let mut payload = waveform.payload(points, true);
                    payload["ok"] = Value::Bool(true);
                    results[index] = Some(payload);
                    to_remember.push(waveform);
                    continue;
                }
                if cached_only {
                    results[index] = Some(fail(asset));
                } else {
                    to_decode.push((index, asset.clone(), path, identity));
                }
            }
        }

        // Decode uncached files in parallel (bounded to 4 threads) outside any lock.
        if !to_decode.is_empty() {
            let decode_one = |index: usize, asset: &str, path: &Path, identity: &str| {
                let outcome = (|| -> Result<Waveform> {
                    let (peaks, channel_peaks, source) = waveform_samples(path)?;
                    ensure!(
                        identity == fingerprint(path)?,
                        "Audio source changed during waveform analysis"
                    );
                    Ok(Waveform {
                        asset: asset.to_owned(),
                        project: project.to_owned(),
                        fingerprint: identity.to_owned(),
                        peaks,
                        channel_peaks,
                        rate: source.rate,
                        channels: source.channels,
                        duration: source.duration,
                    })
                })();
                (index, outcome)
            };

            let decoded: Vec<(usize, Result<Waveform>)> = if to_decode.len() == 1 {
                let (index, ref asset, ref path, ref identity) = to_decode[0];
                vec![decode_one(index, asset, path, identity)]
            } else {
                let workers = std::thread::available_parallelism()
                    .map(usize::from)
                    .unwrap_or(2)
                    .clamp(2, 6)
                    .min(to_decode.len());
                let next = AtomicUsize::new(0);
                let mut collected = Vec::with_capacity(to_decode.len());
                std::thread::scope(|scope| {
                    let handles: Vec<_> = (0..workers)
                        .map(|_| {
                            scope.spawn(|| {
                                let mut local = Vec::new();
                                loop {
                                    let pos = next.fetch_add(1, Ordering::Relaxed);
                                    if pos >= to_decode.len() {
                                        break;
                                    }
                                    let (index, ref asset, ref path, ref identity) = to_decode[pos];
                                    local.push(decode_one(index, asset, path, identity));
                                }
                                local
                            })
                        })
                        .collect();
                    for handle in handles {
                        if let Ok(chunk) = handle.join() {
                            collected.extend(chunk);
                        }
                    }
                });
                collected
            };

            let mut freshly_computed: Vec<Waveform> = Vec::new();
            for (index, outcome) in decoded {
                match outcome {
                    Ok(waveform) => {
                        let mut payload = waveform.payload(points, false);
                        payload["ok"] = Value::Bool(true);
                        results[index] = Some(payload);
                        freshly_computed.push(waveform);
                    }
                    Err(_) => {
                        results[index] = Some(fail(&file_ids[index]));
                    }
                }
            }
            if !freshly_computed.is_empty() {
                if let Err(error) = self.persist_waveforms_batch(&freshly_computed) {
                    eprintln!("Could not persist waveform batch: {error:#}");
                }
                to_remember.extend(freshly_computed);
            }
        }

        if !to_remember.is_empty()
            && let Ok(mut cache) = self.waveforms.lock()
        {
            for waveform in to_remember {
                cache.retain(|item| item.asset != waveform.asset || item.project != waveform.project);
                while cache.len() >= WAVEFORM_CACHE_CAPACITY {
                    cache.pop_front();
                }
                cache.push_back(waveform);
            }
        }

        results
            .into_iter()
            .enumerate()
            .map(|(index, entry)| entry.unwrap_or_else(|| fail(&file_ids[index])))
            .collect()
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
        if let Some(waveform) =
            self.load_persisted_waveform(catalog, project, asset, &path, &identity, cached_only)?
        {
            let data = waveform.payload(points, true);
            self.remember_waveform(waveform)?;
            return Ok(data);
        }
        ensure!(!cached_only, "Waveform not cached");
        let (peaks, channel_peaks, source) = waveform_samples(&path)?;
        ensure!(
            identity == fingerprint(&path)?,
            "Audio source changed during waveform analysis"
        );
        if let Err(error) =
            self.persist_waveform(project, asset, &identity, &peaks, channel_peaks.as_deref())
        {
            eprintln!("Could not persist waveform cache for {asset}: {error:#}");
        }
        let waveform = Waveform {
            asset: asset.to_owned(),
            project: project.to_owned(),
            fingerprint: identity,
            peaks,
            channel_peaks,
            rate: source.rate,
            channels: source.channels,
            duration: source.duration,
        };
        let data = waveform.payload(points, false);
        self.remember_waveform(waveform)?;
        Ok(data)
    }

    fn waveform_region_json(
        &self,
        catalog: &Catalog,
        project: &str,
        asset: &str,
        start: f64,
        end: f64,
        points: usize,
    ) -> Result<Value> {
        let path = catalog
            .asset_path(project, asset)?
            .context("The audio source is unavailable")?;
        let identity = fingerprint(&path)?;
        let source = Source::probe(&path)?;
        let clamped_start = start.clamp(0.0, source.duration);
        let clamped_end = end.clamp(clamped_start, source.duration);
        ensure!(clamped_end > clamped_start, "Empty waveform region");

        let start_frame = ((clamped_start / source.duration) * source.frames as f64)
            .floor()
            .clamp(0.0, source.frames.saturating_sub(1) as f64) as usize;
        let end_frame = ((clamped_end / source.duration) * source.frames as f64)
            .ceil()
            .clamp((start_frame + 1) as f64, source.frames as f64) as usize;
        let region_frames = end_frame.saturating_sub(start_frame);
        ensure!(region_frames > 0, "Empty waveform region");

        let channels = usize::from(source.channels.min(2));
        let mut region =
            SourceRegion::open(&path, start_frame as u64, source.rate, channels, true)?;
        let bins = points.min(region_frames);
        let mut min_env = vec![f32::INFINITY; bins];
        let mut max_env = vec![f32::NEG_INFINITY; bins];
        let mut ch_min = (channels >= 2).then(|| vec![vec![f32::INFINITY; bins]; channels]);
        let mut ch_max = (channels >= 2).then(|| vec![vec![f32::NEG_INFINITY; bins]; channels]);
        let mut samples = vec![0.0_f32; PCM_BLOCK_FRAMES * channels];
        let mut raw_max = 0.0_f32;
        let mut read_frames = 0_usize;

        while read_frames < region_frames {
            let count = (region_frames - read_frames).min(PCM_BLOCK_FRAMES);
            let slice = &mut samples[..count * channels];
            match region.read(slice) {
                Ok(()) => {}
                Err(_) if read_frames > 0 => break,
                Err(error) => return Err(error),
            }
            for (offset, frame) in slice.chunks_exact(channels).enumerate() {
                let frame_pos = (read_frames + offset) as u64;
                let bin = (((frame_pos + 1) * bins as u64 - 1) / region_frames as u64) as usize;
                if let (Some(mins), Some(maxs)) = (ch_min.as_mut(), ch_max.as_mut()) {
                    let mut mix = 0.0_f32;
                    for (ch, &raw) in frame.iter().enumerate() {
                        let sample = if raw.is_finite() {
                            raw.clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                        raw_max = raw_max.max(sample.abs());
                        mins[ch][bin] = mins[ch][bin].min(sample);
                        maxs[ch][bin] = maxs[ch][bin].max(sample);
                        mix += sample;
                    }
                    mix /= channels as f32;
                    min_env[bin] = min_env[bin].min(mix);
                    max_env[bin] = max_env[bin].max(mix);
                } else {
                    let sample = if frame[0].is_finite() {
                        frame[0].clamp(-1.0, 1.0)
                    } else {
                        0.0
                    };
                    raw_max = raw_max.max(sample.abs());
                    min_env[bin] = min_env[bin].min(sample);
                    max_env[bin] = max_env[bin].max(sample);
                }
            }
            read_frames += count;
        }

        let pack_envelope = |mins: &[f32], maxs: &[f32]| -> Vec<f64> {
            let mut out = Vec::with_capacity(mins.len() * 2);
            for (&lo, &hi) in mins.iter().zip(maxs.iter()) {
                let (lo, hi) = if lo.is_finite() && hi.is_finite() && raw_max > 0.0 {
                    (
                        (lo / raw_max).clamp(-1.0, 1.0),
                        (hi / raw_max).clamp(-1.0, 1.0),
                    )
                } else {
                    (0.0, 0.0)
                };
                out.push((f64::from(lo) * 10_000.0).round() / 10_000.0);
                out.push((f64::from(hi) * 10_000.0).round() / 10_000.0);
            }
            out
        };

        let actual_start = (start_frame as f64 / source.frames as f64) * source.duration;
        let actual_end = (end_frame as f64 / source.frames as f64) * source.duration;
        let mut out = json!({
            "file_id": asset,
            "source_fingerprint": identity,
            "start": actual_start,
            "end": actual_end,
            "duration": source.duration,
            "sample_rate": source.rate,
            "channels": source.channels,
            "bins": bins,
            "raw_max": (f64::from(raw_max) * 100_000.0).round() / 100_000.0,
            "envelope": pack_envelope(&min_env, &max_env),
        });
        if let (Some(mins), Some(maxs)) = (ch_min, ch_max) {
            let lanes: Vec<Vec<f64>> = mins
                .iter()
                .zip(maxs.iter())
                .map(|(lo, hi)| pack_envelope(lo, hi))
                .collect();
            out["channel_envelopes"] = json!(lanes);
        }
        Ok(out)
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
        catalog: &Catalog,
        project: &str,
        asset: &str,
        path: &Path,
        identity: &str,
        cached_only: bool,
    ) -> Result<Option<Waveform>> {
        let Ok(db) = catalog.connect() else {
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
        parse_persisted_waveform(
            project,
            asset,
            path,
            identity,
            &raw_peaks,
            duration,
            rate,
            channels,
            cached_only,
        )
    }

    fn persist_waveform(
        &self,
        project: &str,
        asset: &str,
        identity: &str,
        peaks: &[f32],
        channel_peaks: Option<&[Vec<f32>]>,
    ) -> Result<()> {
        let peaks_json = serialize_compact_peaks(peaks, channel_peaks)?;
        let db = self.library.connect()?;
        db.transaction(|| {
            write_waveform_row(&db, project, asset, identity, &peaks_json)
        })
    }

    fn persist_waveforms_batch(&self, waveforms: &[Waveform]) -> Result<()> {
        let serialized: Vec<(&Waveform, String)> = waveforms
            .iter()
            .map(|waveform| {
                Ok((
                    waveform,
                    serialize_compact_peaks(&waveform.peaks, waveform.channel_peaks.as_deref())?,
                ))
            })
            .collect::<Result<_>>()?;
        let db = self.library.connect()?;
        db.transaction(|| {
            for (waveform, peaks_json) in &serialized {
                write_waveform_row(
                    &db,
                    &waveform.project,
                    &waveform.asset,
                    &waveform.fingerprint,
                    peaks_json,
                )?;
            }
            Ok(())
        })
    }
}

fn compact_series(values: &[f32]) -> Vec<f64> {
    values
        .iter()
        .map(|&value| {
            let clamped = if value.is_finite() {
                f64::from(value.clamp(0.0, 1.0))
            } else {
                0.0
            };
            (clamped * 10_000.0).round() / 10_000.0
        })
        .collect()
}

fn serialize_compact_peaks(peaks: &[f32], channel_peaks: Option<&[Vec<f32>]>) -> Result<String> {
    let main = compact_series(peaks);
    if let Some(channels) = channel_peaks {
        let lanes: Vec<Vec<f64>> = channels.iter().map(|ch| compact_series(ch)).collect();
        Ok(serde_json::to_string(
            &json!({"v": 2, "peaks": main, "channels": lanes}),
        )?)
    } else {
        Ok(serde_json::to_string(&main)?)
    }
}

fn write_waveform_row(
    db: &crate::sqlite::Connection,
    project: &str,
    asset: &str,
    identity: &str,
    peaks_json: &str,
) -> Result<()> {
    db.query(
        "UPDATE files
         SET peaks_json = ?,
             source_fingerprint = ?,
             waveform_fingerprint = ?,
             waveform_version = 2,
             updated_at = CURRENT_TIMESTAMP
         WHERE project_id = ? AND file_uuid = ?",
        &[
            Text(peaks_json),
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
}

#[allow(clippy::too_many_arguments)]
fn parse_persisted_waveform(
    project: &str,
    asset: &str,
    path: &Path,
    identity: &str,
    raw_peaks: &str,
    duration: f64,
    rate: f64,
    channels: f64,
    cached_only: bool,
) -> Result<Option<Waveform>> {
    #[derive(Deserialize)]
    struct StoredStereo {
        peaks: Vec<f32>,
        channels: Vec<Vec<f32>>,
    }
    let valid_series = |values: &[f32]| {
        values.len() == WAVEFORM_POINTS
            && values
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
    };
    let (peaks, channel_peaks) = if let Ok(stored) =
        serde_json::from_str::<StoredStereo>(raw_peaks)
    {
        if !valid_series(&stored.peaks)
            || stored.channels.len() < 2
            || !stored.channels.iter().all(|ch| valid_series(ch))
        {
            return Ok(None);
        }
        (stored.peaks, Some(stored.channels))
    } else if let Ok(peaks) = serde_json::from_str::<Vec<f32>>(raw_peaks) {
        if !valid_series(&peaks) {
            return Ok(None);
        }
        (peaks, None)
    } else {
        return Ok(None);
    };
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
    if channels >= 2 && channel_peaks.is_none() && !cached_only {
        return Ok(None);
    }
    Ok(Some(Waveform {
        asset: asset.to_owned(),
        project: project.to_owned(),
        fingerprint: identity.to_owned(),
        peaks,
        channel_peaks,
        rate,
        channels,
        duration,
    }))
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

fn downsample_peaks(source: &[f32], points: usize) -> Vec<f32> {
    if points == source.len() {
        return source.to_vec();
    }
    (0..points)
        .map(|index| {
            let low = index * source.len() / points;
            let high = ((index + 1) * source.len() / points).max(low + 1).min(source.len());
            source[low..high]
                .iter()
                .copied()
                .fold(0.0_f32, f32::max)
        })
        .collect()
}

impl Waveform {
    fn payload(&self, points: usize, cached: bool) -> Value {
        let peaks = compact_series(&downsample_peaks(&self.peaks, points));
        let mut out = json!({"file_id":self.asset,"peaks":peaks,"source_fingerprint":self.fingerprint,
            "duration":self.duration,"sample_rate":self.rate,"channels":self.channels,
            "waveform_version":WAVEFORM_VERSION,"cached":cached});
        if let Some(channels) = &self.channel_peaks {
            let downsampled: Vec<Vec<f64>> = channels
                .iter()
                .map(|series| compact_series(&downsample_peaks(series, points)))
                .collect();
            out["channel_peaks"] = json!(downsampled);
        }
        out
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
        // Fast native PCM WAV header probe (skips metadata tags and FFmpeg completely).
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
            && let Ok(mut wave) = crate::wave::Wave::open(path)
            && let Ok((format, data)) = wave.pcm()
        {
            let frames = (data.size / format.frame_bytes() as u64) as usize;
            let channels = format.channels as u16;
            let duration = frames as f64 / f64::from(format.rate);
            if frames > 0
                && (8_000..=384_000).contains(&format.rate)
                && (1..=64).contains(&channels)
                && duration.is_finite()
                && duration > 0.0
                && duration <= 86_400.0
            {
                return Ok(Self {
                    rate: format.rate,
                    channels,
                    duration,
                    frames,
                });
            }
        }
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

fn waveform_samples(path: &Path) -> Result<(Vec<f32>, Option<ChannelPeaks>, Source)> {
    let source = Source::probe(path)?;
    if source.channels == 1
        && let Ok((peaks, _, _)) = audio::mono_waveform(path, WAVEFORM_POINTS as u32)
    {
        return Ok((peaks, None, source));
    }
    let channels = usize::from(source.channels.min(2));
    let mut region = SourceRegion::open(path, 0, source.rate, channels, true)?;
    let mut samples = vec![0.0; PCM_BLOCK_FRAMES * channels];
    let bins = WAVEFORM_POINTS.min(source.frames);
    let mut peaks = vec![0.0_f32; bins];
    let mut per_channel = (channels >= 2).then(|| vec![vec![0.0_f32; bins]; channels]);
    for position in (0..source.frames).step_by(PCM_BLOCK_FRAMES) {
        let count = (source.frames - position).min(PCM_BLOCK_FRAMES);
        let samples = &mut samples[..count * channels];
        region.read(samples)?;
        for (offset, channel_samples) in samples.chunks_exact(channels).enumerate() {
            let bin = ((position + offset + 1) * bins - 1) / source.frames;
            if let Some(lanes) = per_channel.as_mut() {
                let mut combined = 0.0_f32;
                for (ch, &sample) in channel_samples.iter().enumerate() {
                    let level = if sample.is_finite() { sample.abs() } else { 0.0 };
                    lanes[ch][bin] = lanes[ch][bin].max(level);
                    combined = combined.max(level);
                }
                peaks[bin] = peaks[bin].max(combined);
            } else {
                let level = if channel_samples[0].is_finite() {
                    channel_samples[0].abs()
                } else {
                    0.0
                };
                peaks[bin] = peaks[bin].max(level);
            }
        }
    }
    // Normalize mono mixdown and per-channel lanes against the shared peak so
    // stereo L/R balance stays visually faithful.
    let maximum = peaks.iter().copied().fold(0.0_f32, f32::max);
    let scale = |series: &[f32]| -> Vec<f32> {
        (0..WAVEFORM_POINTS)
            .map(|index| {
                if maximum > 0.0 {
                    (series[index * bins / WAVEFORM_POINTS] / maximum).min(1.0)
                } else {
                    0.0
                }
            })
            .collect()
    };
    let full = scale(&peaks);
    let full_channels = per_channel.map(|lanes| lanes.iter().map(|lane| scale(lane)).collect());
    Ok((full, full_channels, source))
}

pub(crate) fn waveform_file(path: &Path) -> Result<Value> {
    let (peaks, channel_peaks, source) = waveform_samples(path)?;
    let mut out = json!({"peaks":peaks,"sample_rate":source.rate,"channels":source.channels,"duration":source.duration});
    if let Some(channels) = channel_peaks {
        out["channel_peaks"] = json!(channels);
    }
    Ok(out)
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
