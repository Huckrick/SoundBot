// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, ensure};

const EXTENSIBLE_GUID_SUFFIX: [u8; 14] =
    [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];

#[derive(Clone, Copy)]
pub struct Chunk {
    pub id: [u8; 4],
    pub offset: u64,
    pub size: u64,
}

pub struct Wave {
    pub reader: BufReader<File>,
    pub chunks: Vec<Chunk>,
    pub complete: bool,
}

#[derive(Clone, Copy)]
pub enum Sample {
    Unsigned8,
    Integer16,
    Integer24,
    Integer32,
    Float32,
    Float64,
}

impl Sample {
    pub fn width(self) -> usize {
        match self {
            Self::Unsigned8 => 1,
            Self::Integer16 => 2,
            Self::Integer24 => 3,
            Self::Integer32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }

    pub fn codec(self) -> &'static str {
        match self {
            Self::Unsigned8 => "pcm_u8",
            Self::Integer16 => "pcm_s16le",
            Self::Integer24 => "pcm_s24le",
            Self::Integer32 => "pcm_s32le",
            Self::Float32 => "pcm_f32le",
            Self::Float64 => "pcm_f64le",
        }
    }

    pub fn decode(self, bytes: &[u8]) -> f32 {
        match self {
            Self::Unsigned8 => (f32::from(bytes[0]) - 128.0) / 128.0,
            Self::Integer16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
            Self::Integer24 => {
                (i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8) as f32 / 8_388_608.0
            }
            Self::Integer32 => {
                i32::from_le_bytes(bytes.try_into().expect("32-bit sample")) as f32
                    / 2_147_483_648.0
            }
            Self::Float32 => f32::from_le_bytes(bytes.try_into().expect("32-bit sample")),
            Self::Float64 => f64::from_le_bytes(bytes.try_into().expect("64-bit sample")) as f32,
        }
    }
}

#[derive(Clone, Copy)]
pub struct PcmFormat {
    pub rate: u32,
    pub channels: usize,
    pub sample: Sample,
}

impl PcmFormat {
    pub fn frame_bytes(self) -> usize {
        self.channels * self.sample.width()
    }
}

impl Wave {
    pub fn open(path: &Path) -> Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
        let length = reader.get_ref().metadata()?.len();
        let mut header = [0_u8; 12];
        reader.read_exact(&mut header)?;
        ensure!(&header[8..] == b"WAVE", "Expected a WAVE container");
        let large = match &header[..4] {
            b"RIFF" => false,
            b"RF64" | b"BW64" => true,
            _ => anyhow::bail!("Unsupported WAV container"),
        };
        let mut declared_end = if large {
            length
        } else {
            u64::from(le_u32(&header, 4)) + 8
        };
        let mut large_data = None;
        let mut chunks = Vec::new();
        let mut position = 12_u64;
        for _ in 0..4096 {
            let scan_end = length.min(declared_end);
            if position == scan_end {
                break;
            }
            ensure!(position + 8 <= scan_end, "Incomplete WAV chunk header");
            reader.seek(SeekFrom::Start(position))?;
            let mut bytes = [0_u8; 8];
            reader.read_exact(&mut bytes)?;
            let id = bytes[..4].try_into()?;
            let offset = position + 8;
            let mut size = u64::from(le_u32(&bytes, 4));
            if large && id == *b"ds64" {
                ensure!(
                    position == 12 && size >= 28 && size <= scan_end - offset,
                    "Invalid ds64 chunk"
                );
                let mut sizes = [0_u8; 28];
                reader.read_exact(&mut sizes)?;
                declared_end = le_u64(&sizes, 0)
                    .checked_add(8)
                    .context("Invalid RF64 size")?;
                large_data = Some(le_u64(&sizes, 8));
            } else if large && size == u64::from(u32::MAX) {
                ensure!(id == *b"data", "Extended WAV chunk requires a ds64 table");
                size = large_data.take().context("RF64 data size missing")?;
            }
            let end = offset.checked_add(size).context("Invalid WAV chunk size")?;
            ensure!(
                end <= declared_end,
                "WAV chunk exceeds the declared container"
            );
            chunks.push(Chunk { id, offset, size });
            position = end.checked_add(size % 2).context("Invalid WAV padding")?;
            if end > length {
                // Keep the declared data extent so a partial source raises
                // when its missing samples are actually requested.
                ensure!(id == *b"data", "Truncated WAV metadata");
                break;
            }
            if end == length.min(declared_end) {
                // Some WAV writers omit padding after a final odd data chunk.
                position = end;
                break;
            }
        }
        ensure!(
            !large || chunks.first().is_some_and(|chunk| chunk.id == *b"ds64"),
            "RF64/BW64 requires a ds64 header"
        );
        let complete = declared_end == length && position == length;
        Ok(Self {
            reader,
            chunks,
            complete,
        })
    }

    pub fn payload(&mut self, chunk: Chunk, limit: usize) -> Result<Vec<u8>> {
        ensure!(chunk.size <= limit as u64, "WAV metadata chunk too large");
        self.reader.seek(SeekFrom::Start(chunk.offset))?;
        let mut data = vec![0_u8; usize::try_from(chunk.size)?];
        self.reader.read_exact(&mut data)?;
        Ok(data)
    }

    pub fn pcm(&mut self) -> Result<(PcmFormat, Chunk)> {
        let mut formats = self
            .chunks
            .iter()
            .copied()
            .filter(|chunk| chunk.id == *b"fmt ");
        let fmt = formats.next().context("WAV format chunk missing")?;
        ensure!(formats.next().is_none(), "Multiple WAV format chunks");
        let mut audio = self
            .chunks
            .iter()
            .copied()
            .filter(|chunk| chunk.id == *b"data");
        let data = audio.next().context("WAV data chunk missing")?;
        ensure!(
            audio.next().is_none() && fmt.offset < data.offset,
            "Ambiguous WAV layout"
        );
        let bytes = self.payload(fmt, 256)?;
        ensure!(bytes.len() >= 16, "Truncated WAV format");
        let channels = usize::from(le_u16(&bytes, 2));
        let rate = le_u32(&bytes, 4);
        let bits = le_u16(&bytes, 14);
        let mut tag = le_u16(&bytes, 0);
        if tag == 0xfffe {
            ensure!(
                bytes.len() >= 40
                    && le_u16(&bytes, 16) >= 22
                    && bytes[26..40] == EXTENSIBLE_GUID_SUFFIX,
                "Invalid WAVEFORMATEXTENSIBLE"
            );
            let valid_bits = le_u16(&bytes, 18);
            ensure!(
                valid_bits == bits,
                "PCM valid bits differ from container width"
            );
            ensure!(
                matches!((channels, le_u32(&bytes, 20)), (1, 0 | 4) | (2, 0 | 3)),
                "WAV speaker mapping requires the compatibility decoder"
            );
            tag = le_u16(&bytes, 24);
        }
        let sample = match (tag, bits) {
            (1, 8) => Sample::Unsigned8,
            (1, 16) => Sample::Integer16,
            (1, 24) => Sample::Integer24,
            (1, 32) => Sample::Integer32,
            (3, 32) => Sample::Float32,
            (3, 64) => Sample::Float64,
            _ => anyhow::bail!("Unsupported WAV encoding"),
        };
        let format = PcmFormat {
            rate,
            channels,
            sample,
        };
        ensure!(
            (8_000..=384_000).contains(&rate)
                && matches!(channels, 1 | 2)
                && usize::from(le_u16(&bytes, 12)) == format.frame_bytes()
                && data.size.is_multiple_of(format.frame_bytes() as u64),
            "Unsupported WAV sample rate or frame layout"
        );
        Ok((format, data))
    }
}

pub fn le_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("16-bit field"))
}

pub fn le_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("32-bit field"))
}

pub fn le_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("64-bit field"))
}
