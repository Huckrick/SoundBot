// SPDX-License-Identifier: GPL-3.0-or-later

//! FFmpeg 8 audio filters and decoding through the public library ABI.
//! The release links dynamically to FFmpeg (LGPL-2.1-or-later).
//! Build flags and corresponding source are recorded by scripts/prepare_native_media.sh.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail, ensure};
use libloading::Library;
use serde::Serialize;
use serde_json::{Map, Value, json};

mod artwork;
pub(crate) use artwork::{Cover, cover};

type Handle = *mut c_void;
const CHILD_OPTIONS: c_int = 1;
const EOF: c_int = -541_478_725; // AVERROR_EOF

// AVFrame's public prefix in libavutil 60. Do not allocate or move AVFrames in
// Rust. Only these fields are read, while libavutil owns the full structure.
#[repr(C)]
struct Frame {
    data: [*const u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *const u8,
    width: c_int,
    height: c_int,
    samples: c_int,
    format: c_int,
}

#[repr(C)]
struct Rational {
    numerator: c_int,
    denominator: c_int,
}

#[repr(C)]
struct CodecParameters {
    _media_type: c_int,
    codec: c_int,
    _codec_tag: c_uint,
    _extra_data: Handle,
    _extra_size: c_int,
    _side_data: Handle,
    _side_data_count: c_int,
    _format: c_int,
    bit_rate: i64,
    _coded_bits: c_int,
    raw_bits: c_int,
}

#[repr(C)]
struct InputFormat {
    name: *const c_char,
}

// Public libavformat 62 prefixes. These objects are owned by libavformat.
#[repr(C)]
struct Stream {
    _class: Handle,
    _index: c_int,
    _id: c_int,
    codec: *const CodecParameters,
    _private: Handle,
    time_base: Rational,
    _start: i64,
    duration: i64,
    _frames: i64,
    disposition: c_int,
    _discard: c_int,
    _sample_aspect: Rational,
    metadata: Handle,
    _frame_rate: Rational,
    attached_pic: Packet,
}

#[repr(C)]
struct Packet {
    _buffer: Handle,
    _pts: i64,
    _dts: i64,
    data: *const u8,
    size: c_int,
}

#[repr(C)]
struct FormatContext {
    _class: Handle,
    input_format: *const InputFormat,
    _output_format: Handle,
    _private: Handle,
    _io: Handle,
    _context_flags: c_int,
    stream_count: c_uint,
    streams: *const *const Stream,
    _group_count: c_uint,
    _groups: Handle,
    _chapter_count: c_uint,
    _chapters: Handle,
    _url: Handle,
    _start: i64,
    duration: i64,
    _bit_rate: i64,
    _packet_size: c_uint,
    _max_delay: c_int,
    _flags: c_int,
    _probe_size: i64,
    _analyze_duration: i64,
    _key: Handle,
    _key_length: c_int,
    _program_count: c_uint,
    _programs: Handle,
    _codec_ids: [c_int; 4],
    metadata: Handle,
}

#[repr(C)]
struct Tag {
    key: *const c_char,
    value: *const c_char,
}

macro_rules! symbols {
    ($name:ident { $($key:ident($($arg:ty),*) -> $result:ty;)* }) => {
        #[allow(non_snake_case)] // Names mirror public C symbols.
        struct $name {
            $($key: unsafe extern "C" fn($($arg),*) -> $result,)*
            _library: Library,
        }

        impl $name {
            fn load(directory: &Path, name: &str, expected: u32) -> Result<Self> {
                let path = find_library(directory, name)?;
                let library = open_library(&path).with_context(|| format!("Load FFmpeg library {name}"))?;
                let version = CString::new(format!("{name}_version"))?;
                // C signatures are from FFmpeg 8's public headers. Verify the
                // ABI major before resolving any symbols that take structures.
                let actual = unsafe { library.get::<unsafe extern "C" fn() -> c_uint>(version.as_bytes_with_nul())?() } >> 16;
                ensure!(actual == expected, "Expected {name} ABI {expected}, found {actual}");
                Ok(Self {
                    $($key: unsafe { *library.get(concat!(stringify!($key), "\0").as_bytes())? },)*
                    _library: library,
                })
            }
        }
    };
}

symbols! { Filter {
    avfilter_graph_alloc() -> Handle;
    avfilter_graph_free(*mut Handle) -> ();
    avfilter_get_by_name(*const c_char) -> *const c_void;
    avfilter_graph_alloc_filter(Handle, *const c_void, *const c_char) -> Handle;
    avfilter_init_str(Handle, *const c_char) -> c_int;
    avfilter_link(Handle, c_uint, Handle, c_uint) -> c_int;
    avfilter_graph_config(Handle, Handle) -> c_int;
    av_buffersink_get_frame(Handle, *mut Frame) -> c_int;
    av_buffersink_get_samples(Handle, *mut Frame, c_int) -> c_int;
    av_buffersrc_add_frame_flags(Handle, *mut Frame, c_int) -> c_int;
    av_buffersink_get_sample_rate(Handle) -> c_int;
    av_buffersink_get_channels(Handle) -> c_int;
} }

symbols! { Util {
    av_strerror(c_int, *mut c_char, usize) -> c_int;
    av_opt_set(Handle, *const c_char, *const c_char, c_int) -> c_int;
    av_opt_get_double(Handle, *const c_char, c_int, *mut f64) -> c_int;
    av_frame_alloc() -> *mut Frame;
    av_frame_free(*mut *mut Frame) -> ();
    av_frame_make_writable(*mut Frame) -> c_int;
    av_get_pix_fmt(*const c_char) -> c_int;
    av_dict_set(*mut Handle, *const c_char, *const c_char, c_int) -> c_int;
    av_dict_iterate(Handle, *const Tag) -> *const Tag;
    av_dict_free(*mut Handle) -> ();
} }

symbols! { Format {
    av_find_input_format(*const c_char) -> *const c_void;
    avformat_open_input(*mut *mut FormatContext, *const c_char, *const c_void, *mut Handle) -> c_int;
    avformat_find_stream_info(*mut FormatContext, *mut Handle) -> c_int;
    av_find_best_stream(*mut FormatContext, c_int, c_int, c_int, *mut Handle, c_int) -> c_int;
    avformat_close_input(*mut *mut FormatContext) -> ();
} }

symbols! { Codec {
    avcodec_get_name(c_int) -> *const c_char;
    avcodec_find_decoder(c_int) -> *const c_void;
    avcodec_alloc_context3(*const c_void) -> Handle;
    avcodec_free_context(*mut Handle) -> ();
    avcodec_parameters_to_context(Handle, *const CodecParameters) -> c_int;
    avcodec_open2(Handle, *const c_void, *mut Handle) -> c_int;
    avcodec_send_packet(Handle, *const Packet) -> c_int;
    avcodec_receive_frame(Handle, *mut Frame) -> c_int;
} }

symbols! { Scale {
    sws_getContext(c_int,c_int,c_int,c_int,c_int,c_int,c_int,Handle,Handle,*const f64) -> Handle;
    sws_scale(Handle,*const *const u8,*const c_int,c_int,c_int,*const *mut u8,*const c_int) -> c_int;
    sws_free_context(*mut Handle) -> ();
} }

struct Ffmpeg {
    filter: Filter,
    format: Format,
    codec: Codec,
    util: Util,
    scale: Scale,
}

impl Ffmpeg {
    fn check(&self, code: c_int, operation: &str) -> Result<()> {
        if code >= 0 {
            return Ok(());
        }
        let mut message = [0; 192];
        unsafe { (self.util.av_strerror)(code, message.as_mut_ptr(), message.len()) };
        let message = unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy();
        bail!("{operation}: {message}")
    }

    fn set(&self, context: Handle, key: &CStr, value: &CStr, children: c_int) -> Result<()> {
        self.check(
            unsafe { (self.util.av_opt_set)(context, key.as_ptr(), value.as_ptr(), children) },
            &format!("Set FFmpeg option {}", key.to_string_lossy()),
        )
    }

    fn measure(&self, context: Handle, key: &CStr) -> Result<Option<f64>> {
        let mut result = 0.0;
        self.check(
            unsafe {
                (self.util.av_opt_get_double)(context, key.as_ptr(), CHILD_OPTIONS, &mut result)
            },
            &format!("Read {}", key.to_string_lossy()),
        )?;
        Ok(result
            .is_finite()
            .then(|| (result * 10.0).round_ties_even() / 10.0))
    }
}

static ENGINE: OnceLock<std::result::Result<Option<Ffmpeg>, String>> = OnceLock::new();

fn engine() -> Result<Option<&'static Ffmpeg>> {
    match ENGINE.get_or_init(|| init().map_err(|error| format!("{error:#}"))) {
        Ok(engine) => Ok(engine.as_ref()),
        Err(error) => Err(anyhow!("{error}")),
    }
}

fn init() -> Result<Option<Ffmpeg>> {
    let adjacent = std::env::current_exe()?.with_file_name("ffmpeg");
    let directory = if adjacent.is_dir() {
        adjacent
    } else if let Some(directory) = std::env::var_os("SOUNDBOT_NATIVE_FFMPEG_LIBS") {
        PathBuf::from(directory)
    } else {
        return Ok(None);
    };
    ensure!(
        directory.is_absolute() && directory.is_dir(),
        "Expected an absolute FFmpeg library directory"
    );
    let util = Util::load(&directory, "avutil", 60)?;
    let filter = Filter::load(&directory, "avfilter", 11)?;
    let format = Format::load(&directory, "avformat", 62)?;
    let codec = Codec::load(&directory, "avcodec", 62)?;
    let scale = Scale::load(&directory, "swscale", 9)?;
    Ok(Some(Ffmpeg {
        filter,
        format,
        codec,
        util,
        scale,
    }))
}

pub fn available() -> Result<bool> {
    Ok(engine()?.is_some())
}

pub fn require_runtime() -> Result<()> {
    ensure!(
        available()?,
        "Native FFmpeg 8 library bundle is unavailable"
    );
    Ok(())
}

fn find_library(directory: &Path, name: &str) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let filename = entry.file_name();
        let filename = filename.to_string_lossy().to_ascii_lowercase();
        let base = filename.strip_prefix("lib").unwrap_or(&filename);
        if base
            .strip_prefix(name)
            .is_some_and(|tail| tail.starts_with(['.', '-']))
            && (base.ends_with(".dylib") || base.ends_with(".dll") || base.contains(".so."))
        {
            candidates.push(entry.path().canonicalize()?);
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    ensure!(
        candidates.len() == 1,
        "Expected exactly one {name} library in the FFmpeg bundle"
    );
    Ok(candidates.remove(0))
}

fn open_library(path: &Path) -> Result<Library> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            Library as WindowsLibrary,
        };
        // LoadLibraryExW with LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR rejects \\?\ verbatim paths.
        let load_path = crate::library::display_path(path)?;
        Ok(unsafe {
            WindowsLibrary::load_with_flags(
                load_path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )?
        }
        .into())
    }
    #[cfg(not(windows))]
    Ok(unsafe { Library::new(path)? })
}

fn source_arguments(path: &Path) -> Result<(CString, &'static CStr)> {
    ensure!(
        path.is_absolute() && path.is_file(),
        "Expected a local audio file"
    );
    let name = crate::library::display_path(path)?;
    let format = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "wav" => c"wav",
        "flac" => c"flac",
        "mp3" => c"mp3",
        "ogg" => c"ogg",
        "m4a" => c"mov",
        "aac" => c"aac",
        "wma" => c"asf",
        "aiff" | "aif" => c"aiff",
        _ => bail!("Unsupported audio format"),
    };
    Ok((CString::new(name)?, format))
}

struct NativeInput<'a> {
    ff: &'a Ffmpeg,
    format: *mut FormatContext,
    options: Handle,
}

impl Drop for NativeInput<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.ff.format.avformat_close_input)(&mut self.format);
            (self.ff.util.av_dict_free)(&mut self.options);
        }
    }
}

fn open_input<'a>(ff: &'a Ffmpeg, path: &Path) -> Result<NativeInput<'a>> {
    let (filename, demuxer) = source_arguments(path)?;
    let mut input = NativeInput {
        ff,
        format: ptr::null_mut(),
        options: ptr::null_mut(),
    };
    let mut options = vec![(c"protocol_whitelist", c"file"), (c"max_streams", c"32")];
    if demuxer == c"mov" {
        options.push((c"enable_drefs", c"0"));
    }
    for (key, value) in options {
        ff.check(
            unsafe { (ff.util.av_dict_set)(&mut input.options, key.as_ptr(), value.as_ptr(), 0) },
            "Configure audio demuxer",
        )?;
    }
    let format = unsafe { (ff.format.av_find_input_format)(demuxer.as_ptr()) };
    ensure!(!format.is_null(), "FFmpeg audio demuxer unavailable");
    ff.check(
        unsafe {
            (ff.format.avformat_open_input)(
                &mut input.format,
                filename.as_ptr(),
                format,
                &mut input.options,
            )
        },
        "Open audio container",
    )?;
    Ok(input)
}

pub fn probe(path: &Path) -> Result<Value> {
    let ff = engine()?.context("The native FFmpeg libraries are unavailable")?;
    let input = open_input(ff, path)?;
    ff.check(
        unsafe { (ff.format.avformat_find_stream_info)(input.format, ptr::null_mut()) },
        "Read audio stream",
    )?;
    const AUDIO: c_int = 1;
    let index =
        unsafe { (ff.format.av_find_best_stream)(input.format, AUDIO, -1, -1, ptr::null_mut(), 0) };
    ff.check(index, "Find audio stream")?;
    let header = unsafe { input.format.as_ref() }.context("Missing FFmpeg container header")?;
    ensure!(
        (index as u32) < header.stream_count && !header.streams.is_null(),
        "Invalid audio stream index"
    );
    let stream = unsafe { (*header.streams.add(index as usize)).as_ref() }
        .context("Missing audio stream")?;
    let mut duration = if stream.duration > 0
        && stream.time_base.numerator > 0
        && stream.time_base.denominator > 0
    {
        stream.duration as f64 * f64::from(stream.time_base.numerator)
            / f64::from(stream.time_base.denominator)
    } else {
        header.duration as f64 / 1_000_000.0
    };
    ensure!(
        duration.is_finite() && duration > 0.0,
        "The audio container did not report a duration"
    );
    let codec = unsafe { stream.codec.as_ref() }.context("Missing audio codec parameters")?;
    let codec_name = unsafe { (ff.codec.avcodec_get_name)(codec.codec) };
    let codec_name = unsafe { CStr::from_ptr(codec_name) }.to_string_lossy();
    let read_tags = |dictionary| {
        let mut tags = Map::new();
        let mut entry = ptr::null();
        for _ in 0..128 {
            entry = unsafe { (ff.util.av_dict_iterate)(dictionary, entry) };
            let Some(entry) = (unsafe { entry.as_ref() }) else {
                break;
            };
            let key = unsafe { CStr::from_ptr(entry.key) }.to_string_lossy();
            let value = unsafe { CStr::from_ptr(entry.value) }.to_string_lossy();
            tags.insert(
                key.chars().take(192).collect::<String>(),
                Value::String(value.trim().chars().take(8_192).collect()),
            );
        }
        tags
    };
    let container_tags = read_tags(header.metadata);
    let stream_tags = read_tags(stream.metadata);
    let tags: Map<String, Value> = container_tags
        .iter()
        .chain(&stream_tags)
        .map(|(key, value)| (key.to_lowercase(), value.clone()))
        .collect();
    let graph = Graph::new(ff)?;
    let source = graph.source(path)?;
    let mut reader = graph.finish(source)?;
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if extension == "aac" {
        // The ADTS demuxer extrapolates from the initial bit rate, which can
        // overstate the duration of short clips. Use the decoded frame count.
        let mut frames = 0_u64;
        while reader.next()? {
            frames += (reader.pending / reader.channels) as u64;
            ensure!(
                frames <= u64::from(reader.rate) * 86_400,
                "Audio duration exceeds 24 hours"
            );
        }
        duration = frames as f64 / f64::from(reader.rate);
        ensure!(frames > 0, "No AAC audio frames");
    }
    let format = unsafe { header.input_format.as_ref() }
        .filter(|format| !format.name.is_null())
        .map(|format| unsafe { CStr::from_ptr(format.name) }.to_string_lossy());
    ensure!(header.stream_count <= 1024, "Too many container streams");
    let audio_streams = (0..header.stream_count as usize)
        .filter(|index| {
            unsafe {
                (*header.streams.add(*index))
                    .as_ref()
                    .and_then(|stream| stream.codec.as_ref())
            }
            .is_some_and(|codec| codec._media_type == AUDIO)
        })
        .count();
    Ok(
        json!({"duration":duration,"sample_rate":reader.rate,"channels":reader.channels,
        "format":extension,"codec":codec_name,"tags":tags,
        "container":format,"container_tags":container_tags,"stream_tags":stream_tags,
        "audio_streams":audio_streams,"bit_rate":(codec.bit_rate > 0).then_some(codec.bit_rate),
        "bit_depth":(codec.raw_bits > 0).then_some(codec.raw_bits)}),
    )
}

struct Graph {
    ff: &'static Ffmpeg,
    graph: NonNull<c_void>,
}

impl Graph {
    fn new(ff: &'static Ffmpeg) -> Result<Self> {
        let graph = NonNull::new(unsafe { (ff.filter.avfilter_graph_alloc)() })
            .context("Allocate FFmpeg audio graph")?;
        let graph = Self { ff, graph };
        ff.set(graph.graph.as_ptr(), c"threads", c"1", 0)?;
        Ok(graph)
    }

    fn allocate(&self, name: &CStr) -> Result<NonNull<c_void>> {
        let definition = unsafe { (self.ff.filter.avfilter_get_by_name)(name.as_ptr()) };
        ensure!(
            !definition.is_null(),
            "FFmpeg filter {} is unavailable",
            name.to_string_lossy()
        );
        NonNull::new(unsafe {
            (self.ff.filter.avfilter_graph_alloc_filter)(
                self.graph.as_ptr(),
                definition,
                ptr::null(),
            )
        })
        .context("Allocate FFmpeg filter")
    }

    fn initialize(&self, node: NonNull<c_void>, arguments: Option<&CStr>) -> Result<()> {
        self.ff.check(
            unsafe {
                (self.ff.filter.avfilter_init_str)(
                    node.as_ptr(),
                    arguments.map_or(ptr::null(), CStr::as_ptr),
                )
            },
            "Initialize FFmpeg filter",
        )
    }

    fn source(&self, path: &Path) -> Result<NonNull<c_void>> {
        let (filename, format) = source_arguments(path)?;
        let source = self.allocate(c"amovie")?;
        let node = source.as_ptr();
        self.ff.set(node, c"filename", &filename, CHILD_OPTIONS)?;
        self.ff.set(node, c"format_name", format, CHILD_OPTIONS)?;
        let options = if format == c"mov" {
            c"protocol_whitelist=file:enable_drefs=0"
        } else {
            c"protocol_whitelist=file"
        };
        self.ff.set(node, c"format_opts", options, CHILD_OPTIONS)?;
        self.ff.set(node, c"dec_threads", c"1", CHILD_OPTIONS)?;
        self.initialize(source, None)?;
        Ok(source)
    }

    fn append(
        &self,
        previous: NonNull<c_void>,
        name: &CStr,
        arguments: Option<&CStr>,
    ) -> Result<NonNull<c_void>> {
        let filter = self.allocate(name)?;
        self.initialize(filter, arguments)?;
        self.ff.check(
            unsafe { (self.ff.filter.avfilter_link)(previous.as_ptr(), 0, filter.as_ptr(), 0) },
            "Link FFmpeg filters",
        )?;
        Ok(filter)
    }

    fn finish(self, previous: NonNull<c_void>) -> Result<Reader> {
        let sink = self.append(previous, c"abuffersink", None)?;
        self.ff.check(
            unsafe { (self.ff.filter.avfilter_graph_config)(self.graph.as_ptr(), ptr::null_mut()) },
            "Configure FFmpeg audio graph",
        )?;
        let channels =
            usize::try_from(unsafe { (self.ff.filter.av_buffersink_get_channels)(sink.as_ptr()) })?;
        let rate = u32::try_from(unsafe {
            (self.ff.filter.av_buffersink_get_sample_rate)(sink.as_ptr())
        })?;
        ensure!(
            (1..=64).contains(&channels) && rate > 0,
            "Invalid FFmpeg audio layout"
        );
        let frame = NonNull::new(unsafe { (self.ff.util.av_frame_alloc)() })
            .context("Allocate audio frame")?;
        Ok(Reader {
            graph: self,
            sink,
            frame,
            channels,
            rate,
            offset: 0,
            pending: 0,
            ended: false,
        })
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        let mut pointer = self.graph.as_ptr();
        unsafe { (self.ff.filter.avfilter_graph_free)(&mut pointer) };
    }
}

pub struct Reader {
    graph: Graph,
    sink: NonNull<c_void>,
    frame: NonNull<Frame>,
    channels: usize,
    rate: u32,
    offset: usize,
    pending: usize,
    ended: bool,
}

impl Reader {
    fn next(&mut self) -> Result<bool> {
        if self.ended {
            return Ok(false);
        }
        let code = unsafe {
            (self.graph.ff.filter.av_buffersink_get_frame)(self.sink.as_ptr(), self.frame.as_ptr())
        };
        if code == EOF {
            self.ended = true;
            return Ok(false);
        }
        self.graph.ff.check(code, "Read decoded audio")?;
        self.offset = 0;
        self.pending = usize::try_from(unsafe { self.frame.as_ref().samples })?
            .checked_mul(self.channels)
            .context("Decoded audio length exceeds the platform")?;
        Ok(true)
    }

    pub fn read(&mut self, target: &mut [f32]) -> Result<()> {
        let samples = self.read_partial(target)?;
        target[samples..].fill(0.0);
        Ok(())
    }

    pub fn read_partial(&mut self, mut target: &mut [f32]) -> Result<usize> {
        ensure!(
            target.len().is_multiple_of(self.channels),
            "Expected whole audio frames"
        );
        let requested = target.len();
        while !target.is_empty() {
            if self.pending == 0 {
                if !self.next()? {
                    break;
                }
                ensure!(self.pending > 0, "Empty decoded frame");
            }
            let data = self.pcm_buffer(self.offset + self.pending)?;
            let size = self.pending.min(target.len());
            let samples = unsafe { std::slice::from_raw_parts(data.add(self.offset), size) };
            target[..size].copy_from_slice(samples);
            target = &mut target[size..];
            self.offset += size;
            self.pending -= size;
        }
        Ok(requested - target.len())
    }

    fn pcm_buffer(&self, len: usize) -> Result<*const f32> {
        let frame = unsafe { self.frame.as_ref() };
        const PACKED_F32: c_int = 3; // AV_SAMPLE_FMT_FLT
        let data = frame.data[0].cast::<f32>();
        ensure!(
            frame.format == PACKED_F32
                && !data.is_null()
                && data.is_aligned()
                && usize::try_from(frame.linesize[0])? / size_of::<f32>() >= len,
            "Unexpected FFmpeg audio buffer"
        );
        Ok(data)
    }

    fn request_frames(&mut self, frames: c_int) -> Result<()> {
        self.graph.ff.check(
            unsafe {
                (self.graph.ff.filter.av_buffersink_get_samples)(
                    self.sink.as_ptr(),
                    self.frame.as_ptr(),
                    frames,
                )
            },
            "Read filtered PCM",
        )?;
        ensure!(
            unsafe { self.frame.as_ref().samples } == frames,
            "Unexpected filtered frame count"
        );
        Ok(())
    }

    pub fn skip(&mut self, mut frames: u64) -> Result<()> {
        while frames > 0 {
            if self.pending == 0 && !self.next()? {
                break;
            }
            let step = frames.min((self.pending / self.channels) as u64);
            let samples = step as usize * self.channels;
            self.offset += samples;
            self.pending -= samples;
            frames -= step;
        }
        Ok(())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let mut pointer = self.frame.as_ptr();
        unsafe { (self.graph.ff.util.av_frame_free)(&mut pointer) };
    }
}

pub fn decode(path: &Path, start: u64, rate: u32, channels: usize) -> Result<Reader> {
    ensure!(
        (8_000..=384_000).contains(&rate) && matches!(channels, 1 | 2),
        "Unsupported output format"
    );
    let ff = engine()?.context("The native FFmpeg libraries are unavailable")?;
    let graph = Graph::new(ff)?;
    let mut current = graph.source(path)?;
    let layout = if channels == 1 { "mono" } else { "stereo" };
    let format = CString::new(format!(
        "sample_fmts=flt:sample_rates={rate}:channel_layouts={layout}"
    ))?;
    current = graph.append(current, c"aformat", Some(&format))?;
    let mut result = graph.finish(current)?;
    ensure!(
        result.channels == channels && result.rate == rate,
        "Unexpected FFmpeg output format"
    );
    result.skip(start)?;
    Ok(result)
}

#[derive(Serialize)]
pub struct Loudness {
    pub integrated: Option<f64>,
    pub range: Option<f64>,
    pub true_peak: Option<f64>,
}

pub fn loudness(path: &Path) -> Result<Loudness> {
    let ff = engine()?.context("The native FFmpeg libraries are unavailable")?;
    let graph = Graph::new(ff)?;
    let source = graph.source(path)?;
    let padded = graph.append(source, c"apad", Some(c"whole_dur=0.4"))?;
    let meter = graph.append(padded, c"ebur128", Some(c"peak=true:framelog=quiet"))?;
    let mut reader = graph.finish(meter)?;
    let mut frames = 0_u64;
    while reader.next()? {
        frames += (reader.pending / reader.channels) as u64;
        ensure!(
            frames <= u64::from(reader.rate) * 86_400,
            "Audio duration exceeds 24 hours"
        );
    }
    ensure!(frames != 0, "No audio frames");
    Ok(Loudness {
        integrated: ff.measure(meter.as_ptr(), c"integrated")?,
        range: ff.measure(meter.as_ptr(), c"range")?,
        true_peak: ff.measure(meter.as_ptr(), c"true_peak")?,
    })
}

pub fn loudness_detailed(path: &Path) -> Result<Value> {
    let ff = engine()?.context("The native FFmpeg libraries are unavailable")?;
    let graph = Graph::new(ff)?;
    let source = graph.source(path)?;
    let padded = graph.append(source, c"apad", Some(c"whole_dur=0.4"))?;
    let meter = graph.append(padded, c"ebur128", Some(c"peak=true:framelog=quiet"))?;
    let formatted = graph.append(meter, c"aformat", Some(c"sample_fmts=flt"))?;
    let mut reader = graph.finish(formatted)?;
    let channels = reader.channels.max(1);
    let mut channel_max = vec![0.0_f32; channels.min(2)];
    let mut frames = 0_u64;
    while reader.next()? {
        let data = reader.pcm_buffer(reader.pending)?;
        let samples = unsafe { std::slice::from_raw_parts(data, reader.pending) };
        for frame in samples.chunks_exact(channels) {
            for (ch, slot) in channel_max.iter_mut().enumerate() {
                let level = frame[ch];
                if level.is_finite() {
                    *slot = slot.max(level.abs());
                }
            }
        }
        frames += (reader.pending / channels) as u64;
        ensure!(
            frames <= u64::from(reader.rate) * 86_400,
            "Audio duration exceeds 24 hours"
        );
    }
    ensure!(frames != 0, "No audio frames");
    let channel_peaks: Vec<Option<f64>> = channel_max
        .into_iter()
        .map(|peak| (peak > 0.0).then(|| 20.0 * f64::from(peak).log10()))
        .collect();
    Ok(json!({
        "integrated": ff.measure(meter.as_ptr(), c"integrated")?,
        "range": ff.measure(meter.as_ptr(), c"range")?,
        "true_peak": ff.measure(meter.as_ptr(), c"true_peak")?,
        "channels": channels,
        "channel_peaks": channel_peaks,
    }))
}

pub struct PcmFilter {
    input: Reader,
    source: NonNull<c_void>,
    output: Reader,
    meter: Option<NonNull<c_void>>,
}

impl PcmFilter {
    pub fn new(rate: u32, channels: usize, filters: &[(&'static CStr, CString)]) -> Result<Self> {
        ensure!(
            (8_000..=384_000).contains(&rate) && matches!(channels, 1 | 2),
            "Unsupported effects layout"
        );
        let ff = engine()?.context("The native FFmpeg libraries are unavailable")?;
        let layout = if channels == 1 { "mono" } else { "stereo" };
        let packed = c"sample_fmts=flt";
        let input_graph = Graph::new(ff)?;
        let silence = input_graph.allocate(c"anullsrc")?;
        let properties = CString::new(format!("r={rate}:cl={layout}:n=8192"))?;
        input_graph.initialize(silence, Some(&properties))?;
        let packed_input = input_graph.append(silence, c"aformat", Some(packed))?;
        let input = input_graph.finish(packed_input)?;
        let output_graph = Graph::new(ff)?;
        let source = output_graph.allocate(c"abuffer")?;
        let properties = CString::new(format!(
            "time_base=1/{rate}:sample_rate={rate}:sample_fmt=flt:channel_layout={layout}"
        ))?;
        output_graph.initialize(source, Some(&properties))?;
        let mut output = source;
        let mut meter = None;
        for (name, args) in filters {
            output = output_graph.append(output, name, Some(args))?;
            if *name == c"ebur128" {
                meter = Some(output);
            }
        }
        output = output_graph.append(output, c"aformat", Some(packed))?;
        let output = output_graph.finish(output)?;
        ensure!(
            input.rate == rate
                && output.rate == rate
                && input.channels == channels
                && output.channels == channels,
            "Unexpected effects layout"
        );
        Ok(Self {
            input,
            source,
            output,
            meter,
        })
    }

    fn send(&mut self, samples: &[f32]) -> Result<c_int> {
        let channels = self.input.channels;
        ensure!(
            !samples.is_empty() && samples.len().is_multiple_of(channels),
            "Expected whole PCM frames"
        );
        let frames: c_int = (samples.len() / channels).try_into()?;
        self.input.request_frames(frames)?;
        let ff = self.input.graph.ff;
        ff.check(
            unsafe { (ff.util.av_frame_make_writable)(self.input.frame.as_ptr()) },
            "Prepare effects input",
        )?;
        let data = self.input.pcm_buffer(samples.len())?.cast_mut();
        // FFmpeg has guaranteed a writable buffer with exclusive ownership.
        unsafe { ptr::copy_nonoverlapping(samples.as_ptr(), data, samples.len()) };
        ff.check(
            unsafe {
                (ff.filter.av_buffersrc_add_frame_flags)(
                    self.source.as_ptr(),
                    self.input.frame.as_ptr(),
                    0,
                )
            },
            "Send PCM to effects",
        )?;
        Ok(frames)
    }

    pub fn process(&mut self, samples: &mut [f32]) -> Result<()> {
        let frames = self.send(samples)?;
        self.output.request_frames(frames)?;
        let data = self.output.pcm_buffer(samples.len())?;
        unsafe { ptr::copy_nonoverlapping(data, samples.as_mut_ptr(), samples.len()) };
        Ok(())
    }
}

pub struct PcmMeter {
    graph: PcmFilter,
    frames: u64,
}

impl PcmMeter {
    pub fn new(rate: u32, channels: usize) -> Result<Self> {
        let graph = PcmFilter::new(
            rate,
            channels,
            &[(c"ebur128", CString::new("peak=true:framelog=quiet")?)],
        )?;
        Ok(Self { graph, frames: 0 })
    }

    pub fn add(&mut self, samples: &[f32]) -> Result<()> {
        self.frames += self.graph.send(samples)? as u64;
        let output = &mut self.graph.output;
        loop {
            let code = unsafe {
                (output.graph.ff.filter.av_buffersink_get_frame)(
                    output.sink.as_ptr(),
                    output.frame.as_ptr(),
                )
            };
            // AVERROR(EAGAIN) until the filter has a full 100 ms window.
            if matches!(code, -11 | -35) {
                return Ok(());
            }
            output.graph.ff.check(code, "Read loudness meter")?;
        }
    }

    pub fn finish(mut self) -> Result<Loudness> {
        let minimum = (u64::from(self.graph.input.rate) * 2).div_ceil(5);
        let missing = minimum.saturating_sub(self.frames);
        if missing > 0 {
            self.add(&vec![0.0; missing as usize * self.graph.input.channels])?;
        }
        let ff = self.graph.output.graph.ff;
        ff.check(
            unsafe {
                (ff.filter.av_buffersrc_add_frame_flags)(
                    self.graph.source.as_ptr(),
                    ptr::null_mut(),
                    0,
                )
            },
            "Flush loudness meter",
        )?;
        while self.graph.output.next()? {}
        let meter = self
            .graph
            .meter
            .context("Loudness filter unavailable")?
            .as_ptr();
        Ok(Loudness {
            integrated: ff.measure(meter, c"integrated")?,
            range: ff.measure(meter, c"range")?,
            true_peak: ff.measure(meter, c"true_peak")?,
        })
    }
}
