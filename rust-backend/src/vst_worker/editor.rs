// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct PlugFrame(usize);
impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}
impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, dimension: *mut ViewRect) -> tresult {
        let (Some(view), Some(size)) = (unsafe { vst3::ComRef::from_raw(view) }, unsafe {
            dimension.as_ref()
        }) else {
            return kInvalidArgument;
        };
        let Ok((width, height)) = dimensions(size) else {
            return kInvalidArgument;
        };
        if !platform::resize(self.0, width, height) {
            return kResultFalse;
        }
        unsafe { view.onSize(dimension) }
    }
}

fn dimensions(rect: &ViewRect) -> Result<(i32, i32)> {
    let width = rect
        .right
        .checked_sub(rect.left)
        .context("Invalid VST3 editor width")?;
    let height = rect
        .bottom
        .checked_sub(rect.top)
        .context("Invalid VST3 editor height")?;
    ensure!(
        (32..=8192).contains(&width) && (32..=8192).contains(&height),
        "Invalid VST3 editor dimensions"
    );
    Ok((width, height))
}

pub(super) fn serve(request: Request, output: &mut impl Write) -> Result<()> {
    let _gui = platform::initialize()?;
    let mut effect = Effect::open(&request.path, request.class.as_deref())?;
    if let Some(state) = request.state.as_ref() {
        effect.restore(state)?;
    }
    effect.start(48_000, 2, &request.values)?;
    let controller = effect
        .controller
        .as_ref()
        .context("The VST3 effect has no controller")?;
    let view = unsafe { ComPtr::from_raw(controller.createView(ViewType::kEditor)) }
        .context("The VST3 effect has no editor")?;
    let platform = platform::PLATFORM;
    result(
        unsafe { view.isPlatformTypeSupported(platform) },
        "check editor platform",
    )?;
    let mut size = ViewRect {
        left: 0,
        top: 0,
        right: 640,
        bottom: 480,
    };
    result(unsafe { view.getSize(&mut size) }, "read editor size")?;
    let (width, height) = dimensions(&size)?;
    let window = platform::Window::new(&effect.name, width, height, request.dark)?;
    let frame = ComWrapper::new(PlugFrame(window.handle()));
    let frame_handle = frame.as_com_ref::<IPlugFrame>().unwrap();
    result(
        unsafe { view.setFrame(frame_handle.as_ptr()) },
        "set editor frame",
    )?;
    result(
        unsafe { view.attached(window.parent(), platform) },
        "attach editor view",
    )?;
    let (send, receive) = mpsc::sync_channel::<Value>(8);
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        loop {
            let mut line = String::new();
            match (&mut input).take(MAX_CONTROL + 1).read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if line.len() as u64 > MAX_CONTROL => break,
                Ok(_) => {
                    let Ok(message) = serde_json::from_str(&line) else {
                        continue;
                    };
                    if send.send(message).is_err() {
                        break;
                    }
                }
            }
        }
    });
    window.focus();
    effect.process(&mut [0.0; 128], 2, false, true)?;
    let initial = effect.snapshot();
    let mut last = initial.clone();
    ensure!(
        initial.size() <= 1_398_104,
        "VST3 editor state exceeds the size limit"
    );
    send_json(
        output,
        &json!({"ready":true,"plugin":effect.metadata()?,"state":initial}),
    )?;
    let mut changed = Instant::now();
    let mut closed = false;
    let mut audio = AudioRoute {
        channels: 2,
        playing: false,
    };
    while !closed && window.tick(audio.playing) {
        loop {
            match receive.try_recv() {
                Ok(message) if message["command"] == "close" => {
                    closed = true;
                    break;
                }
                Ok(message) if message["command"] == "focus" => window.focus(),
                Ok(message)
                    if matches!(
                        message["command"].as_str(),
                        Some("audio_begin" | "audio" | "audio_end")
                    ) =>
                {
                    let result = audio.handle(&mut effect, &message);
                    let reply = match result {
                        Ok(data) => json!({"audioRoute":true,"data":data}),
                        Err(error) => json!({"audioRoute":true,"routingError":error.to_string()}),
                    };
                    send_json(output, &reply)?;
                    // Give the GUI a dispatch opportunity between render blocks.
                    break;
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        let dirty = effect._host.dirty.swap(false, Ordering::AcqRel);
        if dirty && !audio.playing && effect.processing {
            effect.process(
                &mut [0.0; 128][..64 * audio.channels],
                audio.channels,
                false,
                true,
            )?;
        }
        if dirty || changed.elapsed() >= Duration::from_millis(750) {
            let state = effect.snapshot();
            if state != last {
                ensure!(
                    state.size() <= 1_398_104,
                    "VST3 editor state exceeds the size limit"
                );
                send_json(output, &json!({"state":state}))?;
                last = state;
            }
            changed = Instant::now();
        }
    }
    let final_state = effect.snapshot();
    let _ = unsafe { view.removed() };
    let _ = unsafe { view.setFrame(ptr::null_mut()) };
    window.close();
    let changed = initial != final_state;
    ensure!(
        final_state.size() <= 1_398_104,
        "VST3 editor state exceeds the size limit"
    );
    send_json(
        output,
        &json!({"closed":true,"changed":changed,"state":final_state}),
    )
}

struct AudioRoute {
    channels: usize,
    playing: bool,
}

impl AudioRoute {
    fn handle(&mut self, effect: &mut Effect, message: &Value) -> Result<Option<String>> {
        match message["command"].as_str() {
            Some("audio_begin") => {
                let rate: u32 = message["rate"]
                    .as_u64()
                    .context("Missing VST3 editor rate")?
                    .try_into()?;
                let channels: usize = message["channels"]
                    .as_u64()
                    .context("Missing VST3 editor channels")?
                    .try_into()?;
                ensure!(
                    (8_000..=384_000).contains(&rate) && matches!(channels, 1 | 2),
                    "Invalid VST3 editor format"
                );
                self.playing = false;
                effect.stop_processing();
                effect.start(rate, channels, &BTreeMap::new())?;
                self.channels = channels;
                self.playing = true;
                Ok(None)
            }
            Some("audio_end") => {
                self.playing = false;
                if effect.processing {
                    effect.process(
                        &mut [0.0; BLOCK * 2][..BLOCK * self.channels],
                        self.channels,
                        false,
                        true,
                    )?;
                }
                Ok(None)
            }
            Some("audio") => {
                ensure!(self.playing, "VST3 editor audio is inactive");
                let data = message["data"]
                    .as_str()
                    .context("Missing VST3 editor PCM")?;
                ensure!(
                    data.len() <= (BLOCK * self.channels * 4).div_ceil(3) * 4,
                    "VST3 editor PCM exceeds one block"
                );
                let data = STANDARD.decode(data)?;
                ensure!(
                    !data.is_empty() && data.len().is_multiple_of(4 * self.channels),
                    "Invalid VST3 editor PCM frames"
                );
                let mut samples = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|chunk| f32::from_le_bytes(*chunk))
                    .collect::<Vec<_>>();
                effect.process(&mut samples, self.channels, true, true)?;
                let bytes = samples
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>();
                Ok(Some(STANDARD.encode(bytes)))
            }
            _ => anyhow::bail!("Invalid VST3 editor audio command"),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2::{
        MainThreadMarker, MainThreadOnly,
        rc::{Retained, autoreleasepool},
    };
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

    pub const PLATFORM: FIDString = kPlatformTypeNSView;
    pub fn initialize() -> Result<Retained<NSApplication>> {
        let main = MainThreadMarker::new().context("The VST3 editor requires the main thread")?;
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        Ok(app)
    }

    pub struct Window {
        app: Retained<NSApplication>,
        window: Retained<NSWindow>,
    }

    impl Window {
        pub fn new(title: &str, width: i32, height: i32, dark: bool) -> Result<Self> {
            let main =
                MainThreadMarker::new().context("The VST3 editor requires the main thread")?;
            let app = NSApplication::sharedApplication(main);
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    NSRect::new(
                        NSPoint::new(0.0, 0.0),
                        NSSize::new(f64::from(width), f64::from(height)),
                    ),
                    NSWindowStyleMask::Titled
                        | NSWindowStyleMask::Closable
                        | NSWindowStyleMask::Miniaturizable,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe { window.setReleasedWhenClosed(false) };
            window.setTitle(&NSString::from_str(title));
            let appearance = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            let style = NSAppearance::appearanceNamed(appearance);
            window.setAppearance(style.as_deref());
            window.center();
            Ok(Self { app, window })
        }
        pub fn handle(&self) -> usize {
            Retained::as_ptr(&self.window) as usize
        }
        pub fn parent(&self) -> *mut c_void {
            self.window.contentView().map_or(ptr::null_mut(), |view| {
                Retained::as_ptr(&view).cast_mut().cast()
            })
        }
        pub fn focus(&self) {
            self.window.makeKeyAndOrderFront(None);
            self.app.activate();
        }
        pub fn tick(&self, playing: bool) -> bool {
            autoreleasepool(|_| {
                let date = NSDate::dateWithTimeIntervalSinceNow(if playing { 0.002 } else { 0.02 });
                if let Some(event) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&date),
                    unsafe { NSDefaultRunLoopMode },
                    true,
                ) {
                    self.app.sendEvent(&event);
                }
                self.app.updateWindows();
                self.window.isVisible() || self.window.isMiniaturized()
            })
        }
        pub fn close(&self) {
            self.window.close();
        }
    }

    pub fn resize(handle: usize, width: i32, height: i32) -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        let Some(window) = (unsafe { (handle as *const NSWindow).as_ref() }) else {
            return false;
        };
        window.setContentSize(NSSize::new(f64::from(width), f64::from(height)));
        true
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    };
    pub const PLATFORM: FIDString = kPlatformTypeHWND;
    pub fn initialize() -> Result<()> {
        Ok(())
    }
    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(window, message, w, l) }
    }
    pub struct Window(HWND);
    impl Window {
        pub fn new(title: &str, width: i32, height: i32, _dark: bool) -> Result<Self> {
            let class: Vec<u16> = "SoundBotVstEditor\0".encode_utf16().collect();
            let name: Vec<u16> = title.encode_utf16().chain([0]).collect();
            let instance = unsafe { GetModuleHandleW(ptr::null()) };
            let mut definition: WNDCLASSW = unsafe { std::mem::zeroed() };
            definition.lpfnWndProc = Some(procedure);
            definition.hInstance = instance;
            definition.lpszClassName = class.as_ptr();
            unsafe { RegisterClassW(&definition) };
            let window = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    name.as_ptr(),
                    WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    width,
                    height,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    instance,
                    ptr::null(),
                )
            };
            ensure!(!window.is_null(), "Could not create VST3 editor window");
            resize(window as usize, width, height);
            Ok(Self(window))
        }
        pub fn handle(&self) -> usize {
            self.0 as usize
        }
        pub fn parent(&self) -> *mut c_void {
            self.0
        }
        pub fn focus(&self) {
            unsafe {
                ShowWindow(self.0, SW_RESTORE);
                SetForegroundWindow(self.0);
            }
        }
        pub fn tick(&self, playing: bool) -> bool {
            let mut message: MSG = unsafe { std::mem::zeroed() };
            for _ in 0..64 {
                if unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } == 0 {
                    break;
                }
                if message.message == WM_QUIT {
                    return false;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(if playing { 2 } else { 15 }));
            unsafe { IsWindow(self.0) != 0 }
        }
        pub fn close(&self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    impl Drop for Window {
        fn drop(&mut self) {
            self.close();
        }
    }
    pub fn resize(handle: usize, width: i32, height: i32) -> bool {
        let mut bounds = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        unsafe {
            AdjustWindowRect(
                &mut bounds,
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                0,
            );
            SetWindowPos(
                handle as HWND,
                ptr::null_mut(),
                0,
                0,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) != 0
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;
    pub const PLATFORM: FIDString = ptr::null();
    pub fn initialize() -> Result<()> {
        anyhow::bail!("This platform has no native VST3 editor surface")
    }
    pub struct Window;
    impl Window {
        pub fn new(_: &str, _: i32, _: i32, _: bool) -> Result<Self> {
            unreachable!()
        }
        pub fn handle(&self) -> usize {
            unreachable!()
        }
        pub fn parent(&self) -> *mut c_void {
            unreachable!()
        }
        pub fn focus(&self) {
            unreachable!()
        }
        pub fn tick(&self, _: bool) -> bool {
            unreachable!()
        }
        pub fn close(&self) {
            unreachable!()
        }
    }
    pub fn resize(_: usize, _: i32, _: i32) -> bool {
        false
    }
}
