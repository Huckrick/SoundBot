// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Result, ensure};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use serde_json::{Value, json};

use crate::wave::{Chunk, PcmFormat, Wave};

const MAX_PCM_BYTES: u64 = 6 * 1024 * 1024 - 44;
pub const PCM_BLOCK_FRAMES: usize = 8192;

pub fn wav_header(rate: u32, channels: u16, bits: u8, bytes: u32) -> Result<[u8; 44]> {
    ensure!(
        (8_000..=384_000).contains(&rate) && matches!(channels, 1 | 2) && matches!(bits, 16 | 24),
        "Unsupported PCM WAV layout"
    );
    let riff_size = bytes
        .checked_add(bytes % 2 + 36)
        .ok_or_else(|| anyhow::anyhow!("WAV size exceeds RIFF"))?;
    let frame_bytes = channels * u16::from(bits / 8);
    let mut header = [0; 44];
    header[..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16_u32.to_le_bytes());
    header[20..22].copy_from_slice(&1_u16.to_le_bytes());
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&(rate * u32::from(frame_bytes)).to_le_bytes());
    header[32..34].copy_from_slice(&frame_bytes.to_le_bytes());
    header[34..36].copy_from_slice(&u16::from(bits).to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&bytes.to_le_bytes());
    Ok(header)
}

pub fn native_probe(path: &Path) -> Result<Value> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        let original = probe_pcm(path);
        if original.is_ok() || !crate::ffmpeg::available()? {
            return original;
        }
    }
    crate::ffmpeg::probe(path)
}

pub enum SourceRegion {
    Pcm(PcmRegion),
    Ffmpeg(crate::ffmpeg::Reader),
}

impl SourceRegion {
    pub fn open(
        path: &Path,
        start: u64,
        rate: u32,
        channels: usize,
        general: bool,
    ) -> Result<Self> {
        match PcmRegion::open(path, start, rate, channels) {
            Ok(pcm) => Ok(Self::Pcm(pcm)),
            Err(_) if general && crate::ffmpeg::available()? => Ok(Self::Ffmpeg(
                crate::ffmpeg::decode(path, start, rate, channels)?,
            )),
            Err(error) => Err(error),
        }
    }

    pub fn read(&mut self, target: &mut [f32]) -> Result<()> {
        match self {
            Self::Pcm(region) => region.read(target),
            Self::Ffmpeg(region) => region.read(target),
        }
    }
}

pub struct PcmRegion {
    reader: BufReader<File>,
    available_frames: u64,
    format: PcmFormat,
    target_channels: usize,
    bytes: Vec<u8>,
}

impl PcmRegion {
    pub fn open(path: &Path, start: u64, rate: u32, channels: usize) -> Result<Self> {
        let mut wave = Wave::open(path)?;
        let (format, data) = wave.pcm()?;
        ensure!(
            matches!(channels, 1 | 2) && format.rate == rate,
            "PCM requires the source sample rate and a mono or stereo layout"
        );
        Self::from_wave(wave, format, data, start, channels)
    }

    fn from_wave(
        wave: Wave,
        format: PcmFormat,
        data: Chunk,
        start: u64,
        target_channels: usize,
    ) -> Result<Self> {
        let frame_bytes = format.frame_bytes() as u64;
        let source_frames = data.size / frame_bytes;
        let mut reader = wave.reader;
        reader.seek(SeekFrom::Start(
            data.offset + start.min(source_frames) * frame_bytes,
        ))?;
        Ok(Self {
            reader,
            available_frames: source_frames.saturating_sub(start),
            format,
            target_channels,
            bytes: Vec::new(),
        })
    }

    pub fn read(&mut self, target: &mut [f32]) -> Result<()> {
        let capacity = target.len() / self.target_channels;
        let frames = self.available_frames.min(capacity as u64) as usize;
        let count = frames * self.target_channels;
        self.bytes.resize(frames * self.format.frame_bytes(), 0);
        self.reader.read_exact(&mut self.bytes)?;
        let layout = self.format.channels;
        let mut samples = self
            .bytes
            .chunks_exact(self.format.sample.width())
            .map(|bytes| self.format.sample.decode(bytes));
        // Match the equal-power rematrix for default PCM speaker layouts.
        let rematrix = std::f32::consts::FRAC_1_SQRT_2;
        match (layout, self.target_channels) {
            (1, 2) => {
                for (frame, sample) in target[..count]
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(samples)
                {
                    frame.fill(sample * rematrix);
                }
            }
            (2, 1) => {
                for (mono, (left, right)) in
                    target[..count].iter_mut().zip(std::iter::from_fn(|| {
                        Some((samples.next()?, samples.next()?))
                    }))
                {
                    *mono = left * rematrix + right * rematrix;
                }
            }
            _ => {
                for (destination, sample) in target[..count].iter_mut().zip(samples) {
                    *destination = sample;
                }
            }
        }
        target[count..].fill(0.0);
        self.available_frames -= frames as u64;
        Ok(())
    }
}

pub fn write_pcm_block(
    output: &mut impl Write,
    samples: &[f32],
    buffer: &mut Vec<u8>,
) -> Result<()> {
    buffer.clear();
    for sample in samples {
        buffer.extend_from_slice(&sample.to_le_bytes());
    }
    output.write_all(buffer)?;
    output.flush()?;
    Ok(())
}

/// Decode native-rate mono/stereo PCM into bounded, little-endian f32 blocks.
/// An empty response before the ready byte lets the caller use its general decoder.
pub fn stream_pcm(
    path: &Path,
    start: u64,
    frames: u64,
    rate: u32,
    channels: u16,
    output: &mut impl Write,
) -> Result<()> {
    ensure!(
        frames <= u64::from(rate) * 86_400,
        "PCM region exceeds 24 hours"
    );
    let channels = usize::from(channels);
    let mut region = PcmRegion::open(path, start, rate, channels)?;
    let frames = usize::try_from(frames)?;
    let mut samples = vec![0.0; PCM_BLOCK_FRAMES * channels];
    let mut buffer = Vec::with_capacity(samples.len() * 4);
    for position in (0..frames).step_by(PCM_BLOCK_FRAMES) {
        let count = (frames - position).min(PCM_BLOCK_FRAMES) * channels;
        region.read(&mut samples[..count])?;
        if position == 0 {
            output.write_all(b"\x01")?;
        }
        write_pcm_block(output, &samples[..count], &mut buffer)?;
    }
    Ok(())
}

pub fn mono_waveform(path: &Path, count: u32) -> Result<(Vec<f32>, u32, u64)> {
    ensure!(
        (1..=4096).contains(&count),
        "Unsupported waveform bin count"
    );
    let mut wave = Wave::open(path)?;
    let (format, data) = wave.pcm()?;
    ensure!(format.channels == 1, "Waveform requires a mono PCM source");
    let frames = data.size / format.frame_bytes() as u64;
    let mut region = PcmRegion::from_wave(wave, format, data, 0, 1)?;
    let mut buffer = vec![0.0_f32; PCM_BLOCK_FRAMES];
    let mut peaks = Vec::with_capacity(count as usize);
    let mut position = 0;
    let mut lookahead = None;
    let step = frames as f64 / f64::from(count);
    for index in 1..=count {
        let end = if index == count {
            frames
        } else {
            (f64::from(index) * step) as u64
        };
        if end == position && position < frames {
            if lookahead.is_none() {
                region.read(&mut buffer[..1])?;
                lookahead = Some(peak_sample(buffer[0]));
            }
            peaks.push(lookahead.unwrap_or(0.0));
            continue;
        }

        let mut remaining = end - position;
        let mut maximum = 0.0_f32;
        if let Some(sample) = lookahead.take() {
            maximum = sample;
            remaining -= 1;
        }
        while remaining > 0 {
            let size = remaining.min(PCM_BLOCK_FRAMES as u64) as usize;
            region.read(&mut buffer[..size])?;
            for &sample in &buffer[..size] {
                maximum = maximum.max(peak_sample(sample));
            }
            remaining -= size as u64;
        }
        peaks.push(maximum);
        position = end;
    }
    let max = peaks.iter().copied().fold(0.0_f32, f32::max);
    if max > 0.0 {
        for peak in &mut peaks {
            *peak /= max;
        }
    }
    Ok((peaks, format.rate, frames))
}

fn peak_sample(sample: f32) -> f32 {
    if sample.is_nan() {
        0.0
    } else if sample.is_infinite() {
        1.0
    } else {
        sample.abs()
    }
}

pub fn probe_pcm(path: &Path) -> Result<Value> {
    let mut wave = Wave::open(path)?;
    ensure!(wave.complete, "Expected a complete WAV file");
    let (format, data) = wave.pcm()?;
    let tags = crate::wave_metadata::probe_tags(&mut wave)?;
    let frames = data.size / format.frame_bytes() as u64;
    ensure!(frames > 0, "Empty WAV file");
    Ok(json!({
        "duration": frames as f64 / f64::from(format.rate),
        "sample_rate":format.rate,"channels":format.channels,"format":"wav",
        "codec":format.sample.codec(),"tags":tags
    }))
}

pub fn preview(path: &Path, offset: f64, duration: f64) -> Result<Vec<u8>> {
    ensure!(offset.is_finite() && offset >= 0.0, "Invalid starting time");
    ensure!(
        duration.is_finite() && duration > 0.0 && duration <= 30.0,
        "Invalid preview duration"
    );

    let mut reader = open(path)?;
    let spec = reader.spec();
    let rate = f64::from(spec.sample_rate);
    let start = (offset * rate).round();
    ensure!(
        start < f64::from(reader.duration()),
        "Starting time is outside the source"
    );
    let start = start as u32;
    let remaining = reader.duration() - start;
    let frames = ((duration * rate).round() as u32).min(remaining);
    ensure!(frames > 0, "The preview must include at least one frame");
    let sample_count = u64::from(frames) * u64::from(spec.channels);
    ensure!(
        sample_count * 2 <= MAX_PCM_BYTES,
        "Preview exceeds the audio limit"
    );

    reader.seek(start)?;
    let mut buffer = Cursor::new(Vec::with_capacity(44 + sample_count as usize * 2));
    let mut writer = WavWriter::new(
        &mut buffer,
        WavSpec {
            channels: spec.channels,
            sample_rate: spec.sample_rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        },
    )?;
    match spec.sample_format {
        SampleFormat::Int => {
            for sample in reader.samples::<i32>().take(sample_count as usize) {
                let sample = sample?;
                let converted = if spec.bits_per_sample >= 16 {
                    sample >> (spec.bits_per_sample - 16)
                } else {
                    sample << (16 - spec.bits_per_sample)
                };
                writer.write_sample(
                    converted.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
                )?;
            }
        }
        SampleFormat::Float => {
            for sample in reader.samples::<f32>().take(sample_count as usize) {
                let sample = sample?;
                let normalized = if sample.is_finite() { sample } else { 0.0 };
                let converted = (normalized * 32_768.0).round() as i16;
                writer.write_sample(converted)?;
            }
        }
    }
    ensure!(
        writer.len() == sample_count as u32,
        "WAV source ended before the requested frame"
    );
    writer.finalize()?;
    Ok(buffer.into_inner())
}

pub fn waveform(path: &Path) -> Result<(Vec<f32>, WavSpec, u32)> {
    let mut reader = open(path)?;
    let spec = reader.spec();
    let frames = reader.duration();
    let samples = u64::from(frames) * u64::from(spec.channels);
    ensure!(
        frames > 0 && samples <= 8_000_000,
        "WAV is outside the waveform probe limit"
    );
    let peak_count = frames.min(2000) as usize;
    let mut peaks = vec![0.0_f32; peak_count];
    let mut observe = |index: usize, sample: f32| {
        if sample.is_finite() {
            let frame = index / usize::from(spec.channels);
            let bucket = ((frame as u64 + 1) * peak_count as u64 - 1) / u64::from(frames);
            peaks[bucket as usize] = peaks[bucket as usize].max(sample.abs());
        }
    };
    match spec.sample_format {
        SampleFormat::Int => {
            for (index, value) in reader.samples::<i32>().enumerate() {
                observe(index, value? as f32);
            }
        }
        SampleFormat::Float => {
            for (index, value) in reader.samples::<f32>().enumerate() {
                observe(index, value?);
            }
        }
    }
    let max = peaks.iter().copied().fold(0.0_f32, f32::max);
    if max > 0.0 {
        for peak in &mut peaks {
            *peak /= max;
        }
    }
    Ok((peaks, spec, frames))
}

fn open(path: &Path) -> Result<WavReader<BufReader<File>>> {
    let reader = WavReader::open(path)?;
    let spec = reader.spec();
    ensure!(
        (1..=32).contains(&spec.channels) && (8_000..=384_000).contains(&spec.sample_rate),
        "Unsupported WAV channel count or sample rate"
    );
    Ok(reader)
}
