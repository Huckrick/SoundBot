// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::{self, DirEntry};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;

use crate::audio;

pub const ENTRY_BATCH: usize = 256;
const PROBE_REQUEST_LIMIT: u64 = 512 * 1024;
const SUPPORTED_FORMATS: &str = include_str!("../../config/audio_capabilities.json");
static MANIFEST: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(SUPPORTED_FORMATS).expect("Shared audio capability manifest")
});

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    Directory {
        path: PathBuf,
    },
    File {
        path: PathBuf,
        size: u64,
        modified_ns: i128,
    },
    Failure {
        path: PathBuf,
        message: String,
    },
}

pub fn scan(directory: &Path, recursive: bool, output: &mut impl Write) -> Result<()> {
    ensure!(
        directory.is_absolute(),
        "Expected an absolute import directory"
    );
    let entries = fs::read_dir(directory)?;
    output.write_all(b"READY\n")?;
    output.flush()?;
    scan_batches(entries, recursive, |batch| {
        write_batch(output, &batch)?;
        Ok(true)
    })?;
    Ok(())
}

pub fn supported_extension(path: &Path) -> bool {
    capability(path).is_some()
}

pub fn native_extensions() -> Vec<&'static str> {
    if crate::ffmpeg::available().unwrap_or(false) {
        MANIFEST["formats"]
            .as_object()
            .expect("Audio formats")
            .keys()
            .map(String::as_str)
            .collect()
    } else {
        vec![".wav"]
    }
}

pub fn mime_type(path: &Path) -> Option<&'static str> {
    capability(path)?["mime_type"].as_str()
}

pub fn requires_playback_transcode(path: &Path) -> bool {
    capability(path).is_some_and(|value| value["requires_playback_transcode"] == true)
}

fn capability(path: &Path) -> Option<&'static Value> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    MANIFEST["formats"].get(format!(".{extension}"))
}

pub fn scan_batches(
    entries: fs::ReadDir,
    recursive: bool,
    mut consume: impl FnMut(Vec<Entry>) -> Result<bool>,
) -> Result<bool> {
    let mut batch = Vec::with_capacity(ENTRY_BATCH);
    for (index, entry) in entries.enumerate() {
        if index > 0 && index % ENTRY_BATCH == 0 {
            if !consume(batch)? {
                return Ok(false);
            }
            batch = Vec::with_capacity(ENTRY_BATCH);
        }
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name
            .to_str()
            .context("The directory contains a non-Unicode path")?;
        if name.starts_with("._") {
            continue;
        }
        match classify(&entry, &path, recursive, supported_extension(&path)) {
            Ok(Some(item)) => batch.push(item),
            Ok(None) => {}
            Err(error) => batch.push(Entry::Failure {
                path,
                message: error.to_string(),
            }),
        }
    }
    consume(batch)
}

fn classify(
    entry: &DirEntry,
    path: &Path,
    recursive: bool,
    eligible: bool,
) -> std::io::Result<Option<Entry>> {
    let kind = entry.file_type()?;
    if kind.is_dir() {
        return Ok(recursive.then(|| Entry::Directory {
            path: path.to_owned(),
        }));
    }
    if !eligible || !(kind.is_file() || kind.is_symlink()) {
        return Ok(None);
    }
    let metadata = if kind.is_symlink() {
        match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    } else {
        entry.metadata()?
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    Ok(Some(Entry::File {
        path: path.to_owned(),
        size: metadata.len(),
        modified_ns: unix_nanoseconds(metadata.modified()?),
    }))
}

pub fn unix_nanoseconds(time: SystemTime) -> i128 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    }
}

fn write_batch(output: &mut impl Write, entries: &[Entry]) -> Result<()> {
    serde_json::to_writer(&mut *output, entries)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

pub fn probe_batch(input: impl Read, output: &mut impl Write) -> Result<()> {
    let mut data = Vec::new();
    input.take(PROBE_REQUEST_LIMIT + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= PROBE_REQUEST_LIMIT,
        "Import probe request is too large"
    );
    let paths: Vec<PathBuf> = serde_json::from_slice(&data)?;
    ensure!(paths.len() <= ENTRY_BATCH, "Too many import probe paths");
    let results: Vec<_> = paths
        .into_iter()
        .map(|path| {
            if !path.is_absolute() {
                return None;
            }
            let physical = path.canonicalize().ok()?;
            if !physical.is_file()
                || !physical
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
            {
                return None;
            }
            audio::probe_pcm(&physical).ok()
        })
        .collect();
    serde_json::to_writer(&mut *output, &results)?;
    output.flush()?;
    Ok(())
}
