// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use anyhow::ensure;

const ATTACHED: c_int = 1 << 10;
const TIMED_THUMBNAIL: c_int = 1 << 11;
const MAX_ARTWORK: c_int = 8 * 1024 * 1024;

pub struct Cover {
    pub bytes: Vec<u8>,
    pub info: Value,
}

pub fn cover(path: &Path) -> Result<Option<Cover>> {
    let Some(ff) = engine()? else {
        // Standalone WAV probing without FFmpeg does not inspect attachments.
        bail!("The native FFmpeg libraries are unavailable");
    };
    let input = open_input(ff, path)?;
    let header = unsafe { input.format.as_ref() }.context("Missing FFmpeg container header")?;
    ensure!(
        header.stream_count <= 32 && !header.streams.is_null(),
        "Invalid audio container streams"
    );
    let mut candidates = Vec::new();
    for index in 0..header.stream_count as usize {
        let Some(stream) = (unsafe { (*header.streams.add(index)).as_ref() }) else {
            continue;
        };
        if stream.disposition & (ATTACHED | TIMED_THUMBNAIL) != ATTACHED {
            continue;
        }
        let tags = metadata(ff, stream.metadata);
        let front = tags
            .get("comment")
            .is_some_and(|value| value.eq_ignore_ascii_case("cover (front)"));
        candidates.push((
            stream,
            front,
            tags.get("title").cloned().unwrap_or_default(),
        ));
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    candidates.sort_by_key(|(_, front, _)| !*front);
    for (stream, front, description) in candidates {
        if let Ok(cover) = decode(ff, stream, front, &description) {
            return Ok(Some(cover));
        }
    }
    bail!("Embedded artwork is damaged or unsupported")
}

fn metadata(ff: &Ffmpeg, dictionary: Handle) -> std::collections::BTreeMap<String, String> {
    let mut tags = std::collections::BTreeMap::new();
    let mut entry = ptr::null();
    for _ in 0..128 {
        entry = unsafe { (ff.util.av_dict_iterate)(dictionary, entry) };
        let Some(entry) = (unsafe { entry.as_ref() }) else {
            break;
        };
        let key = unsafe { CStr::from_ptr(entry.key) }
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(key.as_str(), "comment" | "title") {
            let value = unsafe { CStr::from_ptr(entry.value) }.to_string_lossy();
            tags.insert(key, value.chars().take(200).collect());
        }
    }
    tags
}

struct Decode<'a> {
    ff: &'a Ffmpeg,
    codec: Handle,
    frame: *mut Frame,
    scale: Handle,
}

impl Drop for Decode<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.ff.scale.sws_free_context)(&mut self.scale);
            (self.ff.util.av_frame_free)(&mut self.frame);
            (self.ff.codec.avcodec_free_context)(&mut self.codec);
        }
    }
}

fn decode(ff: &Ffmpeg, stream: &Stream, front: bool, description: &str) -> Result<Cover> {
    let packet = &stream.attached_pic;
    ensure!(
        (1..=MAX_ARTWORK).contains(&packet.size) && !packet.data.is_null(),
        "Invalid artwork packet"
    );
    let params = unsafe { stream.codec.as_ref() }.context("Missing artwork codec")?;
    let format = unsafe { CStr::from_ptr((ff.codec.avcodec_get_name)(params.codec)) };
    let format_name = match format.to_bytes() {
        b"mjpeg" => "JPEG",
        b"png" => "PNG",
        b"webp" => "WEBP",
        b"gif" => "GIF",
        b"bmp" => "BMP",
        b"tiff" => "TIFF",
        _ => bail!("Unsupported artwork format"),
    };
    let decoder = unsafe { (ff.codec.avcodec_find_decoder)(params.codec) };
    ensure!(!decoder.is_null(), "Image codec unavailable");
    let mut image = Decode {
        ff,
        codec: unsafe { (ff.codec.avcodec_alloc_context3)(decoder) },
        frame: unsafe { (ff.util.av_frame_alloc)() },
        scale: ptr::null_mut(),
    };
    ensure!(
        !image.codec.is_null() && !image.frame.is_null(),
        "Unable to allocate an image decoder"
    );
    ff.check(
        unsafe { (ff.codec.avcodec_parameters_to_context)(image.codec, stream.codec) },
        "Read artwork format",
    )?;
    ff.set(image.codec, c"max_pixels", c"40000000", 0)?;
    ff.set(image.codec, c"threads", c"1", 0)?;
    ff.check(
        unsafe { (ff.codec.avcodec_open2)(image.codec, decoder, ptr::null_mut()) },
        "Open artwork decoder",
    )?;
    ff.check(
        unsafe { (ff.codec.avcodec_send_packet)(image.codec, packet) },
        "Send artwork packet",
    )?;
    ff.check(
        unsafe { (ff.codec.avcodec_receive_frame)(image.codec, image.frame) },
        "Decode artwork",
    )?;
    let frame = unsafe { &*image.frame };
    let (width, height) = (frame.width, frame.height);
    ensure!(
        width > 0 && height > 0 && i64::from(width) * i64::from(height) <= 40_000_000,
        "Image is too large"
    );
    let ratio = 480.0 / f64::from(width.max(height).max(480));
    let target_width = (f64::from(width) * ratio).round().max(1.0) as c_int;
    let target_height = (f64::from(height) * ratio).round().max(1.0) as c_int;
    let rgba = unsafe { (ff.util.av_get_pix_fmt)(c"rgba".as_ptr()) };
    image.scale = unsafe {
        (ff.scale.sws_getContext)(
            width,
            height,
            frame.format,
            target_width,
            target_height,
            rgba,
            4,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    ensure!(
        !image.scale.is_null(),
        "Artwork color conversion unavailable"
    );
    let stride = (target_width * 4 + 31) & !31;
    let mut pixels = vec![0_u8; (stride * target_height) as usize + 32];
    let destination = [
        pixels.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
    ];
    let strides = [stride, 0, 0, 0];
    let rows = unsafe {
        (ff.scale.sws_scale)(
            image.scale,
            frame.data.as_ptr(),
            frame.linesize.as_ptr(),
            0,
            height,
            destination.as_ptr(),
            strides.as_ptr(),
        )
    };
    ensure!(rows == target_height, "Incomplete artwork color conversion");
    let packed: Vec<_> = pixels
        .chunks_exact(stride as usize)
        .take(target_height as usize)
        .flat_map(|row| row[..(target_width * 4) as usize].iter().copied())
        .collect();
    let mut bytes = Vec::new();
    {
        let mut png = png::Encoder::new(&mut bytes, target_width as u32, target_height as u32);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()?.write_image_data(&packed)?;
    }
    Ok(Cover {
        bytes,
        info: json!({"format":format_name,"width":width,"height":height,
        "size":packet.size,"role":front.then_some(3),"description":description}),
    })
}
