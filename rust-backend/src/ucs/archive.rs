// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;

const ZIP_END: &[u8] = b"PK\x05\x06";
const ENTRY: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";
const MAX_MEMBER: usize = 16 * 1024 * 1024;

pub(super) struct Archive<'a> {
    bytes: &'a [u8],
    entries: HashMap<&'a [u8], &'a [u8]>,
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]]) as usize
}

fn dword(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("ZIP header field"),
    ) as usize
}

impl<'a> Archive<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Result<Self> {
        // The APPNOTE end-of-directory record precedes an optional 64 KiB comment.
        let end = bytes
            .len()
            .checked_sub(22)
            .context("Invalid XLSX archive")?;
        let first = end.saturating_sub(65_535);
        let position = (first..=end)
            .rev()
            .find(|&index| {
                bytes[index..].starts_with(ZIP_END)
                    && index + 22 + word(bytes, index + 20) == bytes.len()
            })
            .context("Missing XLSX archive directory")?;
        let footer = &bytes[position..];
        let count = word(footer, 10);
        ensure!(
            word(footer, 4) == 0
                && word(footer, 6) == 0
                && word(footer, 8) == count
                && count <= 4096,
            "Unsupported XLSX archive layout"
        );
        let offset = dword(footer, 16);
        let size = dword(footer, 12);
        let mut directory = bytes
            .get(offset..position)
            .filter(|dir| dir.len() == size)
            .context("Invalid XLSX directory bounds")?;
        let mut entries = HashMap::with_capacity(count);
        for _ in 0..count {
            ensure!(
                directory.len() >= 46 && directory.starts_with(ENTRY),
                "Invalid XLSX member"
            );
            let name_end = 46 + word(directory, 28);
            let next = name_end + word(directory, 30) + word(directory, 32);
            let entry = directory.get(..next).context("Truncated XLSX directory")?;
            ensure!(
                entries.insert(&entry[46..name_end], entry).is_none(),
                "Duplicate XLSX member"
            );
            directory = &directory[next..];
        }
        ensure!(directory.is_empty(), "Unexpected XLSX directory data");
        Ok(Self {
            bytes: &bytes[..offset],
            entries,
        })
    }

    pub(super) fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(header) = self.entries.get(name.as_bytes()) else {
            return Ok(None);
        };
        let size = dword(header, 24);
        ensure!(
            size <= MAX_MEMBER && word(header, 8) & 1 == 0 && word(header, 34) == 0,
            "Unsupported XLSX member"
        );
        let local = self
            .bytes
            .get(dword(header, 42)..)
            .context("Invalid XLSX member offset")?;
        ensure!(
            local.len() >= 30 && local.starts_with(LOCAL),
            "Invalid XLSX local record"
        );
        let name_end = 30 + word(local, 26);
        ensure!(
            local.get(30..name_end) == Some(name.as_bytes()) && word(local, 8) == word(header, 10),
            "Mismatched XLSX member"
        );
        let offset = name_end + word(local, 28);
        let compressed = local
            .get(offset..)
            .and_then(|bytes| bytes.get(..dword(header, 20)))
            .context("Truncated XLSX member")?;
        let bytes = match word(header, 10) {
            0 if compressed.len() == size => compressed.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(compressed, size).map_err(
                |failure| anyhow::anyhow!("Invalid workbook DEFLATE compression: {failure:?}"),
            )?,
            _ => bail!("Unsupported XLSX compression"),
        };
        ensure!(
            bytes.len() == size && crc32fast::hash(&bytes) as usize == dword(header, 16),
            "Corrupt XLSX member"
        );
        Ok(Some(bytes))
    }
}
