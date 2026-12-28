// SPDX-License-Identifier: GPL-3.0-or-later

//! VST3 processors run in a child process. COM pointers and third-party
//! module lifetimes never cross the worker's stdio boundary.
//! ABI: Steinberg VST 3.8.0 (MIT) via coupler-rs/vst3-rs (MIT OR Apache-2.0).
//! See ../vendor/vst3/SOURCE.md for pinned sources and license texts.

use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::ffi::CStr;
use std::ffi::c_void;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use vst3::Steinberg::{Vst::*, *};
use vst3::{Class, ComPtr, ComWrapper, Interface};

mod editor;
mod state;
pub(crate) use state::State;

const BLOCK: usize = 4096;
const MAX_CONTROL: u64 = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct Request {
    path: PathBuf,
    class: Option<String>,
    rate: Option<u32>,
    channels: Option<usize>,
    #[serde(default)]
    values: BTreeMap<String, f64>,
    state: Option<State>,
    #[serde(default)]
    editor: bool,
    #[serde(default)]
    dark: bool,
}

pub fn run() -> Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = stdout()?;
    let mut control = String::new();
    (&mut input).take(MAX_CONTROL + 1).read_line(&mut control)?;
    ensure!(
        control.len() as u64 <= MAX_CONTROL,
        "VST3 request is too large"
    );
    let request: Request = serde_json::from_str(&control)?;
    let mut binary = false;
    if request.editor {
        drop(input);
        return match editor::serve(request, &mut output) {
            Ok(()) => Ok(()),
            Err(error) => send_json(&mut output, &json!({"error":error.to_string()})),
        };
    }
    match serve(request, &mut input, &mut output, &mut binary) {
        Ok(()) => Ok(()),
        Err(error) if binary => Err(error),
        Err(error) => {
            serde_json::to_writer(&mut output, &json!({"error":error.to_string()}))?;
            output.write_all(b"\n")?;
            output.flush()?;
            Ok(())
        }
    }
}

fn serve(
    request: Request,
    input: &mut impl Read,
    output: &mut impl Write,
    binary: &mut bool,
) -> Result<()> {
    let mut loaded = Effect::open(&request.path, request.class.as_deref())?;
    if let Some(state) = request.state.as_ref() {
        loaded.restore(state)?;
    }
    let info = loaded.metadata()?;
    if let Some(rate) = request.rate {
        let channels = request.channels.context("Missing plug-in input channels")?;
        loaded.start(rate, channels, &request.values)?;
        serde_json::to_writer(&mut *output, &info)?;
        output.write_all(b"\n")?;
        output.flush()?;
        *binary = true;
        let mut raw = vec![0; BLOCK * channels * 4];
        let mut pcm = vec![0.; BLOCK * channels];
        loop {
            let mut size = [0; 4];
            if let Err(error) = input.read_exact(&mut size) {
                if error.kind() == io::ErrorKind::UnexpectedEof {
                    break;
                }
                return Err(error.into());
            }
            let frames = u32::from_le_bytes(size) as usize;
            if frames == 0 {
                break;
            }
            ensure!(frames <= BLOCK, "Invalid VST3 block size");
            let samples = frames * channels;
            input.read_exact(&mut raw[..samples * 4])?;
            for (sample, chunk) in pcm[..samples]
                .iter_mut()
                .zip(raw[..samples * 4].as_chunks::<4>().0)
            {
                *sample = f32::from_le_bytes(*chunk);
            }
            loaded.process(&mut pcm[..samples], channels, true, false)?;
            for (sample, out) in pcm[..samples]
                .iter()
                .zip(raw[..samples * 4].as_chunks_mut::<4>().0)
            {
                *out = sample.to_le_bytes();
            }
            output.write_all(&raw[..samples * 4])?;
            output.flush()?;
        }
    } else {
        serde_json::to_writer(&mut *output, &info)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

fn send_json(output: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(unix)]
fn stdout() -> Result<Box<dyn Write>> {
    use std::os::fd::FromRawFd;
    let file = unsafe { libc::dup(libc::STDOUT_FILENO) };
    if file < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let output = unsafe { std::fs::File::from_raw_fd(file) };
    if unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(Box::new(output))
}

#[cfg(not(unix))]
fn stdout() -> Result<Box<dyn Write>> {
    Ok(Box::new(io::stdout()))
}

fn result(code: tresult, operation: &str) -> Result<()> {
    ensure!(code == kResultOk, "VST3 {operation} failed ({code})");
    Ok(())
}

fn c_string(data: &[i8]) -> String {
    let bytes: Vec<_> = data
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

fn wide(data: &[u16]) -> String {
    let end = data
        .iter()
        .position(|word| *word == 0)
        .unwrap_or(data.len());
    String::from_utf16_lossy(&data[..end]).trim().to_owned()
}

#[derive(Default)]
struct Host {
    dirty: AtomicBool,
    edits: Mutex<BTreeMap<ParamID, ParamValue>>,
}
impl Class for Host {
    type Interfaces = (IHostApplication, IComponentHandler);
}
impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let Some(name) = (unsafe { name.as_mut() }) else {
            return kInvalidArgument;
        };
        *name = [0; 128];
        for (out, word) in name.iter_mut().zip("SoundBot".encode_utf16()) {
            *out = word;
        }
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        _cid: *mut TUID,
        _iid: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        if let Some(object) = unsafe { object.as_mut() } {
            *object = ptr::null_mut();
        }
        kNoInterface
    }
}
impl IComponentHandlerTrait for Host {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if !(0.0..=1.0).contains(&value) {
            return kInvalidArgument;
        }
        let Ok(mut edits) = self.edits.lock() else {
            return kInternalError;
        };
        if edits.len() >= 4096 && !edits.contains_key(&id) {
            return kInvalidArgument;
        }
        edits.insert(id, value);
        self.dirty.store(true, Ordering::Release);
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, _: i32) -> tresult {
        kResultOk
    }
}

struct Queue {
    id: ParamID,
    points: Mutex<Vec<(i32, f64)>>,
}
impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id
    }
    unsafe fn getPointCount(&self) -> i32 {
        self.points.lock().map_or(0, |points| points.len() as i32)
    }
    unsafe fn getPoint(&self, index: i32, offset: *mut i32, value: *mut f64) -> tresult {
        let (Some(offset), Some(value)) = (unsafe { offset.as_mut() }, unsafe { value.as_mut() })
        else {
            return kInvalidArgument;
        };
        let Ok(points) = self.points.lock() else {
            return kInternalError;
        };
        let Some(point) = points.get(index as usize) else {
            return kInvalidArgument;
        };
        (*offset, *value) = *point;
        kResultOk
    }
    unsafe fn addPoint(&self, offset: i32, value: f64, index: *mut i32) -> tresult {
        let Ok(mut points) = self.points.lock() else {
            return kInternalError;
        };
        if points.len() >= BLOCK {
            return kInvalidArgument;
        }
        if let Some(index) = unsafe { index.as_mut() } {
            *index = points.len() as i32;
        }
        points.push((offset, value));
        kResultOk
    }
}

struct Changes(Mutex<Vec<(ParamID, ComPtr<IParamValueQueue>)>>);
impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl Changes {
    fn from_parameters(values: &[(ParamID, f64)]) -> ComWrapper<Self> {
        let queues = values
            .iter()
            .map(|(id, value)| {
                let queue = ComWrapper::new(Queue {
                    id: *id,
                    points: Mutex::new(vec![(0, *value)]),
                });
                (
                    *id,
                    queue.to_com_ptr().expect("VST3 parameter queue interface"),
                )
            })
            .collect();
        ComWrapper::new(Self(Mutex::new(queues)))
    }

    fn report_to(&self, controller: &ComPtr<IEditController>) {
        let Ok(queues) = self.0.lock() else {
            return;
        };
        for (id, queue) in queues.iter() {
            let count = unsafe { queue.getPointCount() };
            if count > 0 {
                let mut offset = 0;
                let mut value = 0.0;
                let status = unsafe { queue.getPoint(count - 1, &mut offset, &mut value) };
                if status == kResultOk && (0.0..=1.0).contains(&value) {
                    let _ = unsafe { controller.setParamNormalized(*id, value) };
                }
            }
        }
    }
}
impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> i32 {
        self.0.lock().map_or(0, |queues| queues.len() as i32)
    }
    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        self.0
            .lock()
            .ok()
            .and_then(|queues| queues.get(index as usize).map(|(_, item)| item.as_ptr()))
            .unwrap_or(ptr::null_mut())
    }
    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut i32,
    ) -> *mut IParamValueQueue {
        let Some(id) = (unsafe { id.as_ref() }) else {
            return ptr::null_mut();
        };
        let Ok(mut queues) = self.0.lock() else {
            return ptr::null_mut();
        };
        let position = if let Some(position) = queues.iter().position(|(queued, _)| *queued == *id)
        {
            position
        } else {
            if queues.len() >= 4096 {
                return ptr::null_mut();
            }
            let queue = ComWrapper::new(Queue {
                id: *id,
                points: Mutex::default(),
            });
            queues.push((
                *id,
                queue.to_com_ptr().expect("VST3 parameter queue interface"),
            ));
            queues.len() - 1
        };
        if let Some(index) = unsafe { index.as_mut() } {
            *index = position as i32;
        }
        queues[position].1.as_ptr()
    }
}

struct ClassInfo {
    cid: TUID,
    name: String,
    vendor: String,
    category: String,
}

struct Effect {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    connection: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    separate_controller: bool,
    name: String,
    vendor: String,
    parameters: BTreeMap<String, (ParamID, Value)>,
    configured: bool,
    processing: bool,
    input_bus: i32,
    output_bus: i32,
    input_count: usize,
    output_count: usize,
    channels: usize,
    rate: u32,
    played_frames: i64,
    pending: Vec<(ParamID, f64)>,
    _host: ComWrapper<Host>,
    _factory: ComPtr<IPluginFactory>,
    _module: platform::Module,
}

impl Effect {
    fn open(path: &Path, name: Option<&str>) -> Result<Self> {
        let module = platform::Module::new(path)?;
        let factory = module.factory()?;
        let chosen = classes(&factory)?
            .into_iter()
            .find(|class| {
                name.is_none_or(|name| name == class.name)
                    && !class.category.split('|').any(|type_| {
                        matches!(type_, "Instrument" | "Synth" | "Sampler" | "Generator")
                    })
            })
            .context("No matching VST3 audio effect class")?;
        let component: ComPtr<IComponent> = make(&factory, &chosen.cid)?;
        let processor = component
            .cast::<IAudioProcessor>()
            .context("This plug-in has no audio processor")?;
        let host = ComWrapper::new(Host::default());
        let app = host
            .to_com_ptr::<IHostApplication>()
            .context("VST3 host context unavailable")?;
        let handler = host
            .to_com_ptr::<IComponentHandler>()
            .context("VST3 host handler unavailable")?;
        result(
            unsafe { component.initialize(app.as_ptr().cast::<FUnknown>()) },
            "initialize component",
        )?;
        let mut instance = Self {
            name: chosen.name,
            vendor: chosen.vendor,
            component,
            processor,
            controller: None,
            connection: None,
            separate_controller: false,
            parameters: BTreeMap::new(),
            configured: false,
            processing: false,
            input_bus: 0,
            output_bus: 0,
            input_count: 0,
            output_count: 0,
            channels: 0,
            rate: 0,
            played_frames: 0,
            pending: Vec::new(),
            _host: host,
            _factory: factory,
            _module: module,
        };
        let mut controller_id = [0; 16];
        if let Some(controller) = instance.component.cast::<IEditController>() {
            instance.controller = Some(controller);
        } else if unsafe { instance.component.getControllerClassId(&mut controller_id) }
            == kResultOk
        {
            let controller: ComPtr<IEditController> = make(&instance._factory, &controller_id)?;
            result(
                unsafe { controller.initialize(app.as_ptr().cast::<FUnknown>()) },
                "initialize controller",
            )?;
            instance.separate_controller = true;
            instance.controller = Some(controller);
        }
        if let Some(controller) = instance.controller.as_ref() {
            let _ = unsafe { controller.setComponentHandler(handler.as_ptr()) };
            if instance.separate_controller
                && let Some(from) = instance.component.cast::<IConnectionPoint>()
                && let Some(to) = controller.cast::<IConnectionPoint>()
            {
                let primary = unsafe { from.connect(to.as_ptr()) };
                if primary == kResultOk {
                    if unsafe { to.connect(from.as_ptr()) } == kResultOk {
                        instance.connection = Some((from, to));
                    } else {
                        let _ = unsafe { from.disconnect(to.as_ptr()) };
                    }
                }
            }
            let count = unsafe { controller.getParameterCount() };
            for index in 0..count.clamp(0, 4096) {
                let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
                if unsafe { controller.getParameterInfo(index, &mut info) } != kResultOk
                    || info.flags & 2 != 0
                {
                    continue;
                }
                let title = wide(&info.title);
                if title.is_empty() || title.to_ascii_lowercase().starts_with("midi cc") {
                    continue;
                }
                let key = parameter_key(&title);
                let key = if key.is_empty() || instance.parameters.contains_key(&key) {
                    format!("param_{}", info.id)
                } else {
                    key
                };
                let value = unsafe { controller.getParamNormalized(info.id) };
                instance.parameters.insert(key,(info.id,json!({"name":title,"label":wide(&info.units),
                    "value":value,"default":info.defaultNormalizedValue,"min":0.0,"max":1.0,"steps":info.stepCount})));
            }
        }
        Ok(instance)
    }

    fn metadata(&self) -> Result<Value> {
        let inputs = unsafe {
            self.component
                .getBusCount(MediaTypes_::kAudio as i32, BusDirections_::kInput as i32)
        };
        let outputs = unsafe {
            self.component
                .getBusCount(MediaTypes_::kAudio as i32, BusDirections_::kOutput as i32)
        };
        ensure!(
            inputs > 0 && outputs > 0,
            "The selected VST3 is not an audio effect"
        );
        let parameters = self
            .parameters
            .iter()
            .map(|(key, (_, info))| {
                let mut shape = info.clone();
                shape["key"] = json!(key);
                shape
            })
            .collect::<Vec<_>>();
        Ok(json!({"name":self.name,"vendor":self.vendor,"parameters":parameters}))
    }

    fn start(&mut self, rate: u32, channels: usize, values: &BTreeMap<String, f64>) -> Result<()> {
        ensure!(
            (8_000..=384_000).contains(&rate) && matches!(channels, 1 | 2),
            "Invalid plug-in format"
        );
        let (input, input_count) = main_bus(&self.component, BusDirections_::kInput as i32)?;
        let (output, output_count) = main_bus(&self.component, BusDirections_::kOutput as i32)?;
        self.input_bus = input;
        self.output_bus = output;
        self.input_count = input_count;
        self.output_count = output_count;
        let choose = |channels| {
            if channels == 1 {
                SpeakerArr::kMono
            } else {
                SpeakerArr::kStereo
            }
        };
        let mut arranged = choose(channels);
        let mut ins = vec![0; input_count];
        let mut outs = vec![0; output_count];
        ins[input as usize] = arranged;
        outs[output as usize] = arranged;
        if unsafe {
            self.processor.setBusArrangements(
                ins.as_mut_ptr(),
                input_count as i32,
                outs.as_mut_ptr(),
                output_count as i32,
            )
        } != kResultOk
        {
            arranged = SpeakerArr::kStereo;
            ins[input as usize] = arranged;
            outs[output as usize] = arranged;
            let _ = unsafe {
                self.processor.setBusArrangements(
                    ins.as_mut_ptr(),
                    input_count as i32,
                    outs.as_mut_ptr(),
                    output_count as i32,
                )
            };
        }
        let mut a = 0;
        let mut b = 0;
        result(
            unsafe {
                self.processor
                    .getBusArrangement(BusDirections_::kInput as i32, input, &mut a)
            },
            "read input layout",
        )?;
        result(
            unsafe {
                self.processor
                    .getBusArrangement(BusDirections_::kOutput as i32, output, &mut b)
            },
            "read output layout",
        )?;
        ensure!(
            a == b && matches!(a, SpeakerArr::kMono | SpeakerArr::kStereo),
            "The VST3 requires an unsupported bus layout"
        );
        self.channels = if a == SpeakerArr::kMono { 1 } else { 2 };
        result(
            unsafe {
                self.processor
                    .canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32)
            },
            "enable 32-bit samples",
        )?;
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: BLOCK as i32,
            sampleRate: f64::from(rate),
        };
        result(
            unsafe { self.processor.setupProcessing(&mut setup) },
            "configure audio processing",
        )?;
        for (direction, count, index) in [
            (BusDirections_::kInput, input_count, input),
            (BusDirections_::kOutput, output_count, output),
        ] {
            for bus in 0..count as i32 {
                let code = unsafe {
                    self.component.activateBus(
                        MediaTypes_::kAudio as i32,
                        direction as i32,
                        bus,
                        u8::from(bus == index),
                    )
                };
                if bus == index {
                    result(code, "activate main audio bus")?;
                }
            }
        }
        for (name, value) in values {
            let (id, _) = self
                .parameters
                .get(name)
                .context("A VST3 parameter is no longer present")?;
            ensure!(
                (0.0..=1.0).contains(value),
                "A VST3 parameter is outside its normalized range"
            );
            if let Some(controller) = self.controller.as_ref() {
                let _ = unsafe { controller.setParamNormalized(*id, *value) };
            }
            self.pending.push((*id, *value));
        }
        result(
            unsafe { self.component.setActive(1) },
            "activate audio processing",
        )?;
        self.configured = true;
        let status = unsafe { self.processor.setProcessing(1) };
        ensure!(
            status == kResultOk || status == kNotImplemented,
            "VST3 start processing failed ({status})"
        );
        self.processing = true;
        self.rate = rate;
        self.played_frames = 0;
        Ok(())
    }

    fn stop_processing(&mut self) {
        if self.processing {
            unsafe { self.processor.setProcessing(0) };
            self.processing = false;
        }
        if self.configured {
            unsafe { self.component.setActive(0) };
            self.configured = false;
        }
    }

    fn process(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        playing: bool,
        editor: bool,
    ) -> Result<()> {
        let frames = samples.len() / channels;
        ensure!(
            self.processing && frames <= BLOCK,
            "VST3 audio route is inactive"
        );
        if let Ok(mut edits) = self._host.edits.lock() {
            for (id, value) in std::mem::take(&mut *edits) {
                if let Some(pending) = self.pending.iter_mut().find(|(key, _)| *key == id) {
                    pending.1 = value;
                } else {
                    self.pending.push((id, value));
                }
            }
        }
        let mut input = [[0.0; BLOCK]; 2];
        let mut output = [[0.0; BLOCK]; 2];
        for (index, frame) in samples.chunks_exact(channels).enumerate() {
            let left = frame[0];
            let right = *frame.get(1).unwrap_or(&left);
            input[0][index] = if self.channels == 1 {
                (left + right) * 0.5
            } else {
                left
            };
            input[1][index] = right;
        }
        let mut input_ptr = input.each_mut().map(|data| data.as_mut_ptr());
        let mut output_ptr = output.each_mut().map(|data| data.as_mut_ptr());
        let empty = AudioBusBuffers {
            numChannels: 0,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: ptr::null_mut(),
            },
        };
        let mut ins = vec![empty; self.input_count];
        let mut outs = vec![empty; self.output_count];
        ins[self.input_bus as usize] = AudioBusBuffers {
            numChannels: self.channels as i32,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: input_ptr.as_mut_ptr(),
            },
        };
        outs[self.output_bus as usize] = AudioBusBuffers {
            numChannels: self.channels as i32,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: output_ptr.as_mut_ptr(),
            },
        };
        let change = Changes::from_parameters(&self.pending)
            .to_com_ptr::<IParameterChanges>()
            .unwrap();
        let reported = Changes::from_parameters(&[]);
        let output_changes = reported.to_com_ptr::<IParameterChanges>().unwrap();
        // The bindings contain only numeric fields and POD structs. Populate
        // only the timing fields whose validity the host can guarantee.
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.state = if playing {
            u32::from_ne_bytes(ProcessContext_::StatesAndFlags_::kPlaying.to_ne_bytes())
        } else {
            0
        };
        context.sampleRate = f64::from(self.rate);
        context.projectTimeSamples = self.played_frames;
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: frames as i32,
            numInputs: ins.len() as i32,
            numOutputs: outs.len() as i32,
            inputs: ins.as_mut_ptr(),
            outputs: outs.as_mut_ptr(),
            inputParameterChanges: change.as_ptr(),
            outputParameterChanges: output_changes.as_ptr(),
            inputEvents: ptr::null_mut(),
            outputEvents: ptr::null_mut(),
            processContext: &mut context,
        };
        result(
            unsafe { self.processor.process(&mut data) },
            "process audio",
        )?;
        self.pending.clear();
        if playing {
            self.played_frames += frames as i64;
        }
        if editor && let Some(controller) = self.controller.as_ref() {
            reported.report_to(controller);
        }
        for (index, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let left = output[0][index];
            let right = if self.channels == 1 {
                left
            } else {
                output[1][index]
            };
            frame[0] = if channels == 1 {
                (left + right) * 0.5
            } else {
                left
            };
            if channels == 2 {
                frame[1] = right;
            }
        }
        Ok(())
    }
}

impl Drop for Effect {
    fn drop(&mut self) {
        self.stop_processing();
        unsafe {
            if let Some((left, right)) = self.connection.as_ref() {
                left.disconnect(right.as_ptr());
                right.disconnect(left.as_ptr());
            }
            if let Some(controller) = self.controller.as_ref() {
                controller.setComponentHandler(ptr::null_mut());
                if self.separate_controller {
                    controller.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

fn parameter_key(title: &str) -> String {
    let name = title.to_lowercase();
    let mut result = String::new();
    let mut separator = false;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if separator && !result.is_empty() {
                result.push('_');
            }
            result.push(c);
            separator = false;
        } else {
            separator = true;
        }
    }
    result
}

fn classes(factory: &ComPtr<IPluginFactory>) -> Result<Vec<ClassInfo>> {
    let mut factory_info: PFactoryInfo = unsafe { std::mem::zeroed() };
    let _ = unsafe { factory.getFactoryInfo(&mut factory_info) };
    let vendor = c_string(&factory_info.vendor);
    let factory2 = factory.cast::<IPluginFactory2>();
    let count = unsafe { factory.countClasses() };
    let mut classes = Vec::new();
    for index in 0..count.clamp(0, 4096) {
        let mut shape: PClassInfo = unsafe { std::mem::zeroed() };
        if unsafe { factory.getClassInfo(index, &mut shape) } != kResultOk
            || c_string(&shape.category) != "Audio Module Class"
        {
            continue;
        }
        let mut info = ClassInfo {
            cid: shape.cid,
            name: c_string(&shape.name),
            vendor: vendor.clone(),
            category: String::new(),
        };
        if let Some(factory) = factory2.as_ref() {
            let mut metadata: PClassInfo2 = unsafe { std::mem::zeroed() };
            if unsafe { factory.getClassInfo2(index, &mut metadata) } == kResultOk {
                info.category = c_string(&metadata.subCategories);
                let value = c_string(&metadata.vendor);
                if !value.is_empty() {
                    info.vendor = value;
                }
            }
        }
        classes.push(info);
    }
    Ok(classes)
}

fn make<T: Interface>(factory: &ComPtr<IPluginFactory>, class_id: &TUID) -> Result<ComPtr<T>> {
    let mut object = ptr::null_mut();
    result(
        unsafe { factory.createInstance(class_id.as_ptr(), T::IID.as_ptr().cast(), &mut object) },
        "create instance",
    )?;
    unsafe { ComPtr::from_raw(object.cast()) }.context("VST3 factory returned a null interface")
}

fn main_bus(component: &ComPtr<IComponent>, direction: i32) -> Result<(i32, usize)> {
    let count = unsafe { component.getBusCount(MediaTypes_::kAudio as i32, direction) };
    ensure!(
        (1..=32).contains(&count),
        "Unsupported VST3 audio bus count"
    );
    for index in 0..count {
        let mut info: BusInfo = unsafe { std::mem::zeroed() };
        if unsafe { component.getBusInfo(MediaTypes_::kAudio as i32, direction, index, &mut info) }
            == kResultOk
            && info.busType == BusTypes_::kMain as i32
        {
            return Ok((index, count as usize));
        }
    }
    anyhow::bail!("The VST3 has no main audio bus")
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            path: *const u8,
            length: isize,
            directory: u8,
        ) -> *const c_void;
        fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *mut c_void;
        fn CFBundleLoadExecutable(bundle: *mut c_void) -> u8;
        fn CFBundleGetFunctionPointerForName(
            bundle: *mut c_void,
            name: *const c_void,
        ) -> *const c_void;
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            string: *const std::ffi::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(value: *const c_void);
    }
    pub struct Module {
        bundle: *mut c_void,
        entered: bool,
    }
    impl Module {
        pub fn new(path: &Path) -> Result<Self> {
            ensure!(
                path.is_absolute()
                    && path.is_dir()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("vst3")),
                "Choose an installed VST3 bundle"
            );
            let path = path.as_os_str().as_bytes();
            let url = unsafe {
                CFURLCreateFromFileSystemRepresentation(
                    ptr::null(),
                    path.as_ptr(),
                    path.len() as isize,
                    1,
                )
            };
            ensure!(!url.is_null(), "Unable to read VST3 bundle URL");
            let bundle = unsafe { CFBundleCreate(ptr::null(), url) };
            unsafe { CFRelease(url) };
            ensure!(!bundle.is_null(), "Unable to read VST3 bundle");
            let mut module = Self {
                bundle,
                entered: false,
            };
            ensure!(
                unsafe { CFBundleLoadExecutable(bundle) } != 0,
                "Could not load VST3 binary"
            );
            let function = module.symbol(c"bundleEntry");
            if !function.is_null() {
                let entry: unsafe extern "C" fn(*mut c_void) -> bool =
                    unsafe { std::mem::transmute(function) };
                ensure!(unsafe { entry(bundle) }, "VST3 module rejected entry");
                module.entered = true;
            }
            Ok(module)
        }
        fn symbol(&self, name: &CStr) -> *const c_void {
            let name =
                unsafe { CFStringCreateWithCString(ptr::null(), name.as_ptr(), 0x0800_0100) };
            if name.is_null() {
                return ptr::null();
            }
            let symbol = unsafe { CFBundleGetFunctionPointerForName(self.bundle, name) };
            unsafe { CFRelease(name) };
            symbol
        }
        pub fn factory(&self) -> Result<ComPtr<IPluginFactory>> {
            let raw = self.symbol(c"GetPluginFactory");
            ensure!(!raw.is_null(), "VST3 factory is missing");
            let factory: unsafe extern "system" fn() -> *mut IPluginFactory =
                unsafe { std::mem::transmute(raw) };
            unsafe { ComPtr::from_raw(factory()) }.context("VST3 factory is unavailable")
        }
    }
    impl Drop for Module {
        fn drop(&mut self) {
            if self.entered {
                let exit = self.symbol(c"bundleExit");
                if !exit.is_null() {
                    let exit: unsafe extern "C" fn() -> bool = unsafe { std::mem::transmute(exit) };
                    unsafe { exit() };
                }
            }
            unsafe { CFRelease(self.bundle) };
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;
    pub struct Module(libloading::Library);
    impl Module {
        pub fn new(path: &Path) -> Result<Self> {
            ensure!(
                path.is_absolute()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("vst3")),
                "Choose an installed VST3 bundle"
            );
            let binary = if path.is_dir() {
                let inner = if cfg!(windows) {
                    "x86_64-win"
                } else {
                    "x86_64-linux"
                };
                let mut file = path
                    .join("Contents")
                    .join(inner)
                    .join(path.file_name().context("Missing plug-in binary")?);
                if !cfg!(windows) {
                    file.set_extension("so");
                }
                file
            } else {
                path.to_owned()
            };
            ensure!(binary.is_file(), "VST3 module binary is missing");
            #[cfg(windows)]
            let library: libloading::Library = {
                use libloading::os::windows::{
                    LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library,
                };
                let load_path = crate::library::display_path(&binary)?;
                unsafe {
                    Library::load_with_flags(
                        load_path,
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    )
                }?
                .into()
            };
            #[cfg(not(windows))]
            let library = unsafe { libloading::Library::new(binary) }?;
            #[cfg(windows)]
            if let Ok(init) = unsafe { library.get::<unsafe extern "C" fn() -> bool>(b"InitDll\0") }
            {
                ensure!(unsafe { init() }, "VST3 module rejected entry");
            }
            Ok(Self(library))
        }
        pub fn factory(&self) -> Result<ComPtr<IPluginFactory>> {
            let factory = unsafe {
                self.0
                    .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(
                        b"GetPluginFactory\0",
                    )
            }?;
            unsafe { ComPtr::from_raw(factory()) }.context("VST3 factory is unavailable")
        }
    }
    impl Drop for Module {
        fn drop(&mut self) {
            if cfg!(windows)
                && let Ok(exit) =
                    unsafe { self.0.get::<unsafe extern "C" fn() -> bool>(b"ExitDll\0") }
            {
                unsafe { exit() };
            }
        }
    }
}
