//! [Claude] 1.0.0: the VoiceID media player, ported from Itsurang Bakal 1.2.18
//! (src/video_player.rs): libmpv loaded at run time, drawn into the egui window
//! through mpv's OpenGL render API. Salin changes: where libmpv-2.dll is looked
//! for, no clip names in messages, the picture is fitted (not cropped), and
//! decode_audio (below) for reading a file's sound.
#![allow(dead_code)]

use eframe::egui::{self, Vec2};
use eframe::egui_glow::{self, glow, glow::HasContext};
use std::{
    env,
    collections::VecDeque,
    ffi::{c_char, c_int, c_void, CString},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HMODULE},
    System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryExW,
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    },
};

type MpvHandle = *mut c_void;
type MpvCreateFn = unsafe extern "C" fn() -> MpvHandle;
type MpvSetOptionStringFn = unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> c_int;
type MpvInitializeFn = unsafe extern "C" fn(MpvHandle) -> c_int;
type MpvCommandFn = unsafe extern "C" fn(MpvHandle, *const *const c_char) -> c_int;
type MpvGetPropertyFn = unsafe extern "C" fn(MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type MpvTerminateDestroyFn = unsafe extern "C" fn(MpvHandle);
type MpvRenderContextCreateFn =
    unsafe extern "C" fn(*mut *mut c_void, MpvHandle, *mut MpvRenderParam) -> c_int;
type MpvRenderContextRenderFn = unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int;
type MpvRenderContextGetInfoFn = unsafe extern "C" fn(*mut c_void, MpvRenderParam) -> c_int;
type MpvRenderContextReportSwapFn = unsafe extern "C" fn(*mut c_void);
type MpvRenderContextUpdateFn = unsafe extern "C" fn(*mut c_void) -> u64;
type MpvRenderContextFreeFn = unsafe extern "C" fn(*mut c_void);
type GlGetProcAddressFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
// Optional exports used only for Console diagnostics; a DLL without them still plays.
type MpvWaitEventFn = unsafe extern "C" fn(MpvHandle, f64) -> *mut MpvEvent;
type MpvRequestLogMessagesFn = unsafe extern "C" fn(MpvHandle, *const c_char) -> c_int;
type MpvErrorStringFn = unsafe extern "C" fn(c_int) -> *const c_char;
type MpvGetPropertyStringFn = unsafe extern "C" fn(MpvHandle, *const c_char) -> *mut c_char;
type MpvFreeFn = unsafe extern "C" fn(*mut c_void);

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}
#[repr(C)]
struct MpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}
#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
}

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_LOG_MESSAGE: c_int = 2;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;

/// One Console line from the video player: (text, 0 note / 1 warning / 2 error).
pub type PlayerNote = (String, u8);

fn c_text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}
#[repr(C)]
struct MpvRenderFrameInfo {
    flags: u64,
    target_time: i64,
}

const MPV_RENDER_PARAM_NEXT_FRAME_INFO: c_int = 11;
const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;
const MPV_RENDER_FRAME_INFO_PRESENT: u64 = 1 << 0;
const MPV_RENDER_FRAME_INFO_REDRAW: u64 = 1 << 1;
const MPV_RENDER_FRAME_INFO_REPEAT: u64 = 1 << 2;

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address: Option<GlGetProcAddressFn>,
    get_proc_address_ctx: *mut c_void,
}
#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FreeLibrary(module: HMODULE) -> i32;
}

struct MpvApi {
    module: HMODULE,
    create: MpvCreateFn,
    set_option_string: MpvSetOptionStringFn,
    initialize: MpvInitializeFn,
    command: MpvCommandFn,
    get_property: MpvGetPropertyFn,
    terminate_destroy: MpvTerminateDestroyFn,
    render_context_create: MpvRenderContextCreateFn,
    render_context_render: MpvRenderContextRenderFn,
    render_context_get_info: MpvRenderContextGetInfoFn,
    render_context_report_swap: MpvRenderContextReportSwapFn,
    render_context_update: Option<MpvRenderContextUpdateFn>,
    render_context_free: MpvRenderContextFreeFn,
    wait_event: Option<MpvWaitEventFn>,
    request_log_messages: Option<MpvRequestLogMessagesFn>,
    error_string: Option<MpvErrorStringFn>,
    get_property_string: Option<MpvGetPropertyStringFn>,
    free: Option<MpvFreeFn>,
    /// Where the DLL was loaded from, for the Console.
    loaded_from: PathBuf,
}

impl MpvApi {
    fn load() -> Result<Self, String> {
        let mut candidates = Vec::<PathBuf>::new();
        if let Some(path) = env::var_os("SALIN_MPV_DLL") {
            candidates.push(PathBuf::from(path));
        }
        // Salin: beside salin.exe, or in an mpv folder in Salin's own folder.
        if let Ok(exe) = env::current_exe() {
            if let Some(parent) = exe.parent() {
                candidates.push(parent.join("libmpv-2.dll"));
                if let Ok(root) = crate::app_root_from_executable(&exe) {
                    candidates.push(root.join("mpv").join("libmpv-2.dll"));
                    candidates.push(root.join("libmpv-2.dll"));
                }
            }
        }
        candidates.push(PathBuf::from(r"E:\dev\toolchains\Media\mpv\libmpv-2.dll"));
        candidates.push(PathBuf::from(r"E:\dev\toolchains\Media\mvp\libmpv-2.dll"));
        candidates.push(PathBuf::from(r"E:\dev\toolchains\Media\ffmpeg\libmpv-2.dll"));
        if let Ok(exe) = env::current_exe() {
            if let Some(parent) = exe.parent() {
                candidates.push(parent.join("libmpv-2.dll"));
            }
        }

        let mut module: HMODULE = null_mut();
        let mut loaded_from = PathBuf::new();
        let mut last_error = "The DLL was not found in the configured locations.".to_owned();
        for candidate in candidates {
            if !candidate.is_file() {
                continue;
            }
            let candidate = candidate.canonicalize().unwrap_or(candidate);
            let wide_path: Vec<u16> = candidate
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let loaded = unsafe {
                LoadLibraryExW(
                    wide_path.as_ptr(),
                    null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            };
            if loaded.is_null() {
                last_error = format!(
                    "Windows could not load {} (error {}).",
                    candidate.display(),
                    unsafe { GetLastError() }
                );
            } else {
                module = loaded;
                loaded_from = candidate.clone();
                break;
            }
        }
        if module.is_null() {
            return Err(format!(
                "Could not load libmpv-2.dll (the video player). Put it in an mpv folder inside \
                 Salin's folder, or set SALIN_MPV_DLL to its full path. {last_error}"
            ));
        }

        let symbols = unsafe {
            (|| {
                Ok::<_, String>((
                    Self::load_symbol(module, b"mpv_create\0")?,
                    Self::load_symbol(module, b"mpv_set_option_string\0")?,
                    Self::load_symbol(module, b"mpv_initialize\0")?,
                    Self::load_symbol(module, b"mpv_command\0")?,
                    Self::load_symbol(module, b"mpv_get_property\0")?,
                    Self::load_symbol(module, b"mpv_terminate_destroy\0")?,
                    Self::load_symbol(module, b"mpv_render_context_create\0")?,
                    Self::load_symbol(module, b"mpv_render_context_render\0")?,
                    Self::load_symbol(module, b"mpv_render_context_get_info\0")?,
                    Self::load_symbol(module, b"mpv_render_context_report_swap\0")?,
                    Self::load_symbol(module, b"mpv_render_context_free\0")?,
                ))
            })()
        };
        let (
            create, set_option_string, initialize, command, get_property, terminate_destroy,
            render_context_create, render_context_render, render_context_get_info,
            render_context_report_swap, render_context_free,
        ) = match symbols {
            Ok(functions) => functions,
            Err(error) => {
                unsafe { FreeLibrary(module) };
                return Err(error);
            }
        };
        let (wait_event, request_log_messages, error_string, get_property_string, free, render_context_update) = unsafe {
            (
                Self::load_symbol::<MpvWaitEventFn>(module, b"mpv_wait_event\0").ok(),
                Self::load_symbol::<MpvRequestLogMessagesFn>(module, b"mpv_request_log_messages\0").ok(),
                Self::load_symbol::<MpvErrorStringFn>(module, b"mpv_error_string\0").ok(),
                Self::load_symbol::<MpvGetPropertyStringFn>(module, b"mpv_get_property_string\0").ok(),
                Self::load_symbol::<MpvFreeFn>(module, b"mpv_free\0").ok(),
                Self::load_symbol::<MpvRenderContextUpdateFn>(module, b"mpv_render_context_update\0").ok(),
            )
        };
        Ok(Self {
            module, create, set_option_string, initialize, command, get_property, terminate_destroy,
            render_context_create, render_context_render, render_context_get_info,
            render_context_report_swap, render_context_update, render_context_free,
            wait_event, request_log_messages, error_string, get_property_string, free, loaded_from,
        })
    }

    unsafe fn load_symbol<T: Copy>(module: HMODULE, name: &'static [u8]) -> Result<T, String> {
        let symbol = unsafe { GetProcAddress(module, name.as_ptr()) }.ok_or_else(|| {
            format!(
                "The loaded MPV DLL is missing the export {}.",
                String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
            )
        })?;
        Ok(unsafe { std::mem::transmute_copy(&symbol) })
    }
}

impl Drop for MpvApi {
    fn drop(&mut self) {
        if !self.module.is_null() {
            unsafe { FreeLibrary(self.module) };
            self.module = null_mut();
        }
    }
}

#[derive(Default)]
struct GlResources {
    texture: Option<glow::Texture>,
    framebuffer: Option<glow::Framebuffer>,
    program: Option<glow::Program>,
    vertex_array: Option<glow::VertexArray>,
    vertex_buffer: Option<glow::Buffer>,
    width: i32,
    height: i32,
}
#[derive(Default)]
struct RenderState {
    mpv_handle: usize,
    render_context: usize,
    render_context_create: Option<MpvRenderContextCreateFn>,
    render_context_render: Option<MpvRenderContextRenderFn>,
    render_context_get_info: Option<MpvRenderContextGetInfoFn>,
    render_context_report_swap: Option<MpvRenderContextReportSwapFn>,
    render_context_update: Option<MpvRenderContextUpdateFn>,
    render_context_free: Option<MpvRenderContextFreeFn>,
    presented_frame_times: VecDeque<Instant>,
    presented_fps_ready: bool,
    active: bool,
    renderer_initialization_failed: bool,
    error: Option<String>,
    gl: GlResources,
}

// Native GL handles live in a mutex and are accessed only from egui's render
// callback. These unsafe impls are limited to the wrapper captured by that
// callback; all GL operations remain on the UI/render thread.
struct SharedRenderState(Mutex<RenderState>);
unsafe impl Send for SharedRenderState {}
unsafe impl Sync for SharedRenderState {}

pub struct VideoPlayer {
    api: Option<MpvApi>,
    handle: MpvHandle,
    video_path: String,
    paused: bool,
    initialization_error: Option<String>,
    render_state: Arc<SharedRenderState>,
    /// Console lines waiting to be collected with `take_console_notes`.
    notes: Vec<PlayerNote>,
    /// The last renderer error already reported, so it is reported once.
    reported_render_error: Option<String>,
    /// A clip opened before mpv's render context existed. mpv cannot open a
    /// clip without it ("No render context set"), so the clip waits here and
    /// is opened by `open_pending_clip` once the first draw has created it.
    pending_load: Option<String>,
    // [Claude] 1.0.8: where the clip waiting in pending_load opens (seconds).
    pending_start: Option<f64>,
    /// [Claude] 1.0.5: the zoom/pan last sent to mpv (video-zoom, pan x, pan y).
    applied_view: Option<(f64, f64, f64)>,
}

impl Default for VideoPlayer {
    fn default() -> Self {
        Self {
            api: None,
            handle: null_mut(),
            video_path: String::new(),
            paused: true,
            initialization_error: None,
            render_state: Arc::new(SharedRenderState(Mutex::new(RenderState::default()))),
            notes: Vec::new(),
            reported_render_error: None,
            pending_load: None,
            pending_start: None,
            applied_view: None,
        }
    }
}

impl VideoPlayer {
    /// Initialize libmpv's core. Its OpenGL render context is created later
    /// inside egui's paint callback with egui's active GL context.
    pub fn ensure_engine(&mut self) -> Result<(), String> {
        if !self.handle.is_null() {
            return Ok(());
        }
        if let Some(error) = &self.initialization_error {
            return Err(error.clone());
        }
        if let Err(error) = self.initialize_engine() {
            self.notes.push((format!("Video player (mpv) could not start: {error}"), 2));
            self.initialization_error = Some(error.clone());
            if let Ok(mut state) = self.render_state.0.lock() {
                state.error = Some(error.clone());
            }
            return Err(error);
        }
        Ok(())
    }

    fn initialize_engine(&mut self) -> Result<(), String> {
        let api = MpvApi::load()?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create returned a null handle.".to_owned());
        }

        // Use libmpv's render output explicitly; the default output may create
        // its own native video window instead of rendering into egui's canvas.
        let options = [
            ("config", "no"),
            ("pause", "yes"),
            ("vo", "libmpv"),
            ("force-window", "no"),
            ("osc", "no"),
            ("input-default-bindings", "no"),
            ("cursor-autohide", "no"),
            ("hwdec", "auto-safe"),
            ("video-timing-offset", "0"),
        ];
        for (name, value) in options {
            let name_c = CString::new(name).expect("static option name");
            let value_c = CString::new(value)
                .map_err(|_| "Invalid character in an MPV option.".to_owned())?;
            let result = unsafe {
                (api.set_option_string)(handle, name_c.as_ptr(), value_c.as_ptr())
            };
            if result < 0 {
                unsafe { (api.terminate_destroy)(handle) };
                return Err(format!("MPV rejected option '{name}' (error {result})."));
            }
        }
        let result = unsafe { (api.initialize)(handle) };
        if result < 0 {
            unsafe { (api.terminate_destroy)(handle) };
            return Err(format!("mpv_initialize failed (error {result})."));
        }

        {
            let mut state = self
                .render_state
                .0
                .lock()
                .map_err(|_| "The video renderer state was poisoned.".to_owned())?;
            state.mpv_handle = handle as usize;
            state.render_context_create = Some(api.render_context_create);
            state.render_context_render = Some(api.render_context_render);
            state.render_context_get_info = Some(api.render_context_get_info);
            state.render_context_report_swap = Some(api.render_context_report_swap);
            state.render_context_update = api.render_context_update;
            state.render_context_free = Some(api.render_context_free);
            state.error = None;
            state.renderer_initialization_failed = false;
        }
        // mpv's own warnings and errors go to the Console (collected each frame).
        if let Some(request) = api.request_log_messages {
            let level = CString::new("warn").expect("static level");
            unsafe { request(handle, level.as_ptr()) };
        }
        self.notes.push((
            "Video player (mpv) started.".to_owned(),
            0,
        ));
        self.handle = handle;
        self.applied_view = None;
        self.api = Some(api);
        Ok(())
    }

    fn get_text(&self, name: &str) -> String {
        let (Some(api), false) = (self.api.as_ref(), self.handle.is_null()) else { return "?".to_owned() };
        let (Some(get), Some(free)) = (api.get_property_string, api.free) else { return "?".to_owned() };
        let Ok(name) = CString::new(name) else { return "?".to_owned() };
        let pointer = unsafe { get(self.handle, name.as_ptr()) };
        if pointer.is_null() {
            return "-".to_owned();
        }
        let text = c_text(pointer);
        unsafe { free(pointer.cast()) };
        text
    }

    fn mpv_error_text(&self, code: c_int) -> String {
        self.api
            .as_ref()
            .and_then(|api| api.error_string)
            .map(|describe| c_text(unsafe { describe(code) }))
            .unwrap_or_else(|| format!("error {code}"))
    }

    /// The player's actual state, for a Console report when it does not do
    /// what it was asked (for example asked to play but not moving).
    pub fn state_report(&self) -> String {
        if self.handle.is_null() {
            return format!(
                "player not started ({})",
                self.initialization_error.clone().unwrap_or_else(|| "no error recorded".to_owned())
            );
        }
        let renderer = match self.render_state.0.lock() {
            Ok(state) => format!(
                "renderer: {}{}, {} frame(s) drawn in the last 3 s{}",
                if state.render_context != 0 { "running" } else { "not created yet" },
                if state.renderer_initialization_failed { " (its setup failed)" } else { "" },
                state.presented_frame_times.len(),
                state.error.as_ref().map(|error| format!(", error: {error}")).unwrap_or_default()
            ),
            Err(_) => "renderer: state unreadable".to_owned(),
        };
        format!(
            "Salin thinks it is {} | mpv: pause={} core-idle={} idle-active={} eof-reached={} seeking={} paused-for-cache={} time-pos={} duration={} speed={} | video: {} {}x{} hwdec={} vo-configured={} frame-drops={} | {renderer}",
            if self.paused { "paused" } else { "playing" },
            self.get_text("pause"),
            self.get_text("core-idle"),
            self.get_text("idle-active"),
            self.get_text("eof-reached"),
            self.get_text("seeking"),
            self.get_text("paused-for-cache"),
            self.get_text("time-pos"),
            self.get_text("duration"),
            self.get_text("speed"),
            self.get_text("video-codec"),
            self.get_text("width"),
            self.get_text("height"),
            self.get_text("hwdec-current"),
            self.get_text("vo-configured"),
            self.get_text("frame-drop-count"),
        )
    }

    /// Console lines from the player since the last call: mpv's warnings and
    /// errors, file loaded / ended (with the reason), and renderer errors.
    /// Call once per frame from the window thread.
    pub fn take_console_notes(&mut self) -> Vec<PlayerNote> {
        if let (Some(api), false) = (self.api.as_ref(), self.handle.is_null()) {
            if let Some(wait_event) = api.wait_event {
                for _ in 0..200 {
                    let event = unsafe { wait_event(self.handle, 0.0) };
                    if event.is_null() {
                        break;
                    }
                    let event = unsafe { &*event };
                    match event.event_id {
                        MPV_EVENT_NONE => break,
                        MPV_EVENT_LOG_MESSAGE if !event.data.is_null() => {
                            let message = unsafe { &*(event.data as *const MpvEventLogMessage) };
                            let level = c_text(message.level);
                            let text = c_text(message.text);
                            let prefix = c_text(message.prefix);
                            let kind = if level == "error" || level == "fatal" { 2 } else { 1 };
                            self.notes.push((format!("Video player (mpv) {level} [{prefix}]: {}", text.trim()), kind));
                        }
                        MPV_EVENT_START_FILE => {}
                        MPV_EVENT_FILE_LOADED => {
                            let line = format!(
                                "Video player loaded the clip: {} {}x{} | {} fps | duration {} s | hardware decoding: {}",
                                self.get_text("video-codec"),
                                self.get_text("width"),
                                self.get_text("height"),
                                self.get_text("container-fps"),
                                self.get_text("duration"),
                                self.get_text("hwdec-current"),
                            );
                            self.notes.push((line, 0));
                        }
                        MPV_EVENT_VIDEO_RECONFIG => {
                            let line = format!(
                                "Video player output set up: {}x{} | hardware decoding: {} | output ready: {}",
                                self.get_text("dwidth"),
                                self.get_text("dheight"),
                                self.get_text("hwdec-current"),
                                self.get_text("vo-configured"),
                            );
                            self.notes.push((line, 0));
                        }
                        MPV_EVENT_END_FILE if !event.data.is_null() => {
                            let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                            let (reason, kind) = match end.reason {
                                0 => ("reached the end of the clip".to_owned(), 0),
                                2 => ("stopped (clip unloaded or replaced)".to_owned(), 0),
                                3 => ("quit".to_owned(), 0),
                                4 => (format!("FAILED: {}", self.mpv_error_text(end.error)), 2),
                                other => (format!("ended (reason {other})"), 0),
                            };
                            self.notes.push((format!("Video player: the clip {reason}."), kind));
                        }
                        _ => {}
                    }
                }
            }
        }
        let render_error = self.render_error();
        if render_error != self.reported_render_error {
            if let Some(error) = &render_error {
                self.notes.push((format!("Video player could not draw the clip: {error}"), 2));
            }
            self.reported_render_error = render_error;
        }
        std::mem::take(&mut self.notes)
    }

    fn run_command(&self, args: &[&str]) -> Result<(), String> {
        if self.handle.is_null() {
            return Err(self.initialization_error.clone()
                .unwrap_or_else(|| "The MPV engine is not initialized.".to_owned()));
        }
        let api = self.api.as_ref()
            .ok_or_else(|| "The MPV API is not available.".to_owned())?;
        let strings: Vec<CString> = args.iter()
            .map(|arg| CString::new(*arg))
            .collect::<Result<_, _>>()
            .map_err(|_| "Invalid character in an MPV command.".to_owned())?;
        let mut pointers: Vec<*const c_char> =
            strings.iter().map(|arg| arg.as_ptr()).collect();
        pointers.push(null());
        let result = unsafe { (api.command)(self.handle, pointers.as_ptr()) };
        if result < 0 {
            return Err(format!("MPV command failed (error {result})."));
        }
        Ok(())
    }

    fn get_number(&self, name: &str, format: c_int) -> Option<f64> {
        if self.handle.is_null() {
            return None;
        }
        let api = self.api.as_ref()?;
        let name = CString::new(name).ok()?;
        let mut value = 0.0f64;
        let result = unsafe {
            (api.get_property)(self.handle, name.as_ptr(), format, (&mut value as *mut f64).cast())
        };
        (result >= 0 && value.is_finite()).then_some(value)
    }

    fn get_integer(&self, name: &str) -> Option<i64> {
        if self.handle.is_null() {
            return None;
        }
        let api = self.api.as_ref()?;
        let name = CString::new(name).ok()?;
        let mut value = 0i64;
        let result = unsafe {
            (api.get_property)(self.handle, name.as_ptr(), 4, (&mut value as *mut i64).cast())
        };
        (result >= 0).then_some(value)
    }

    pub fn open_video(&mut self, path: &Path) -> Result<(), String> {
        self.open_video_at(path, None)
    }

    /// [Claude] 1.0.8: open a clip already positioned at `start` seconds. mpv
    /// takes the position with the open command itself, so there is no
    /// separate seek that mpv can refuse while it is still opening the file.
    pub fn open_video_at(&mut self, path: &Path, start: Option<f64>) -> Result<(), String> {
        if !path.is_file() {
            return Err("The selected file does not exist.".to_owned());
        }
        self.ensure_engine()?;
        let path_string = path.to_string_lossy().into_owned();
        // Set pause before loadfile: MPV loads asynchronously, so pausing after
        // the command can race with file loading and allow playback to start.
        self.run_command(&["set", "pause", "yes"])?;
        if self.render_context_ready() {
            self.load_file(&path_string, start)?;
            self.pending_load = None;
            self.pending_start = None;
        } else {
            // The render context is created on the first draw after the engine
            // exists. Opening the clip now would fail, so open it right after.
            self.pending_load = Some(path_string.clone());
            self.pending_start = start;
            self.notes.push((
                "Video player: waiting for the video area to be ready before opening the clip.".to_owned(),
                0,
            ));
        }
        self.video_path = path_string;
        self.paused = true;
        if let Ok(mut state) = self.render_state.0.lock() {
            state.active = true;
            state.presented_frame_times.clear();
            state.presented_fps_ready = false;
            state.error = None;
        }
        Ok(())
    }

    /// loadfile, with a start position when one is given. If this mpv won't take
    /// the position with the open command, the clip opens at the beginning and
    /// the Console says so (never silently).
    fn load_file(&mut self, path: &str, start: Option<f64>) -> Result<(), String> {
        if let Some(seconds) = start.filter(|seconds| seconds.is_finite() && *seconds > 0.0) {
            let option = format!("start={seconds:.3}");
            match self.run_command(&["loadfile", path, "replace", "-1", &option]) {
                Ok(()) => return Ok(()),
                Err(error) => self.notes.push((
                    format!("Video player could not open the clip at the saved position ({error}); opening it at the beginning."),
                    1,
                )),
            }
        }
        self.run_command(&["loadfile", path, "replace"])
    }

    fn render_context_ready(&self) -> bool {
        self.render_state.0.lock()
            .map(|state| state.render_context != 0)
            .unwrap_or(false)
    }

    /// Open a clip that was waiting for the render context (see `pending_load`).
    /// Called every UI update from `render_video_canvas_at`. Keeps the
    /// play/pause state the user chose while it waited. A failure is shown on
    /// the video area and in the Console, never silently dropped.
    pub fn open_pending_clip(&mut self) {
        if self.pending_load.is_none() || self.handle.is_null() || !self.render_context_ready() {
            return;
        }
        let Some(path) = self.pending_load.take() else { return; };
        let start = self.pending_start.take();
        let pause = if self.paused { "yes" } else { "no" };
        let result = self.run_command(&["set", "pause", pause])
            .and_then(|_| self.load_file(&path, start));
        match result {
            Ok(()) => self.notes.push(("Video player: video area ready, clip opened.".to_owned(), 0)),
            Err(error) => {
                let message = format!("Video player could not open the clip: {error}");
                self.notes.push((message.clone(), 2));
                if let Ok(mut state) = self.render_state.0.lock() {
                    state.error = Some(message);
                }
            }
        }
    }

    /// [Claude] 1.0.8: Even More Info's clip stats, read from mpv ("-" when
    /// unknown). No file names.
    pub fn clip_stats(&self) -> Vec<String> {
        let text = |name: &str| {
            let value = self.get_text(name);
            if value.is_empty() || value == "?" { "-".to_owned() } else { value }
        };
        let resolution = match (self.get_integer("width"), self.get_integer("height")) {
            (Some(w), Some(h)) => format!("{w} x {h}"),
            _ => "-".to_owned(),
        };
        let fps = self.get_number("container-fps", 5)
            .map(|fps| format!("{fps:.3}").trim_end_matches('0').trim_end_matches('.').to_owned())
            .unwrap_or_else(|| "-".to_owned());
        let frames = self.get_integer("estimated-frame-count").filter(|n| *n > 0)
            .map(|n| n.to_string()).unwrap_or_else(|| "-".to_owned());
        let bitrate = self.get_number("video-bitrate", 5).filter(|b| *b > 0.0)
            .map(|b| if b >= 1e6 { format!("{:.1} Mbps", b / 1e6) } else { format!("{:.0} kbps", b / 1e3) })
            .unwrap_or_else(|| "-".to_owned());
        let size = self.get_number("file-size", 5).filter(|b| *b > 0.0)
            .map(|b| if b >= 1e9 { format!("{:.2} GB", b / 1e9) } else if b >= 1e6 { format!("{:.1} MB", b / 1e6) } else { format!("{:.0} KB", b / 1e3) })
            .unwrap_or_else(|| "-".to_owned());
        let video_codec = text("video-codec");
        let codec_lower = video_codec.to_ascii_lowercase();
        let video_codec = if codec_lower.contains("hevc") || codec_lower.contains("high efficiency video coding") {
            "H.265 / HEVC".to_owned()
        } else {
            video_codec
        };
        vec![
            format!("Container: {}", text("file-format")),
            format!("Video codec: {video_codec}"),
            format!("Resolution: {resolution}"),
            format!("Source fps: {fps}"),
            format!("Total frames: {frames}"),
            format!("Bitrate: {bitrate}"),
            format!("File size: {size}"),
            format!("Audio codec: {}", text("audio-codec-name")),
        ]
    }

    pub fn is_active(&self) -> bool {
        !self.handle.is_null() && !self.video_path.is_empty()
    }
    pub fn current_path(&self) -> Option<&str> {
        (!self.video_path.is_empty()).then_some(self.video_path.as_str())
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub fn playback_info(&self) -> (f64, f64, f64, f64, i64, i64) {
        (
            self.get_number("time-pos", 5).unwrap_or(0.0),
            self.get_number("duration", 5).unwrap_or(0.0),
            self.get_number("container-fps", 5).unwrap_or(0.0),
            self.get_number("estimated-vf-fps", 5).unwrap_or(0.0),
            self.get_integer("estimated-frame-number").unwrap_or(0),
            self.get_integer("estimated-frame-count").unwrap_or(0),
        )
    }

    /// Average unique video frames successfully rendered over a trailing 3-second window.
    /// Redraws and repeated frames are excluded in the render callback.
    pub fn presented_fps(&self) -> Option<f64> {
        let mut state = self.render_state.0.lock().ok()?;
        if !state.active || !state.presented_fps_ready {
            return None;
        }

        let now = Instant::now();
        let window = Duration::from_secs(3);
        while state.presented_frame_times.front().is_some_and(|timestamp| {
            now.saturating_duration_since(*timestamp) > window
        }) {
            state.presented_frame_times.pop_front();
        }

        if state.presented_frame_times.len() < 2 {
            return Some(0.0);
        }

        let first_frame = *state.presented_frame_times.front()?;
        let elapsed = now.saturating_duration_since(first_frame).as_secs_f64();
        (elapsed > 0.0).then_some((state.presented_frame_times.len() - 1) as f64 / elapsed)
    }

    pub fn play(&mut self) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        self.run_command(&["set", "pause", "no"])?;
        if let Ok(mut state) = self.render_state.0.lock() {
            state.presented_frame_times.clear();
            state.presented_fps_ready = false;
        }
        self.paused = false;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        self.run_command(&["set", "pause", "yes"])?;
        self.paused = true;
        Ok(())
    }

    pub fn toggle_pause(&mut self) -> Result<(), String> {
        if self.paused {
            self.play()
        } else {
            self.pause()
        }
    }
    pub fn seek_seconds(&self, seconds: i32) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        self.run_command(&["seek", &seconds.to_string(), "relative"])
    }

    pub fn seek_absolute(&mut self, seconds: f64) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("Seek position must be a valid non-negative time.".to_owned());
        }
        self.run_command(&["seek", &seconds.to_string(), "absolute+exact"])
    }

    pub fn step_frame(&mut self, direction: i32) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        self.pause()?;
        let command = if direction < 0 { "frame-back-step" } else { "frame-step" };
        self.run_command(&[command])
    }

    pub fn seek_frame_number(&mut self, frame_number: u64) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        let (_, duration, fps, _, _, _) = self.playback_info();
        if fps <= 0.0 {
            return Err("This video does not report a usable frame rate.".to_owned());
        }
        if frame_number == 0 {
            return Err("Frame numbers start at 1.".to_owned());
        }
        let seconds = (frame_number - 1) as f64 / fps;
        let seconds = if duration > 0.0 { seconds.min(duration) } else { seconds };
        self.pause()?;
        self.seek_absolute(seconds)
    }

    /// [Claude] 1.0.5: the clip's display size (rotation and pixel aspect applied).
    pub fn display_size(&self) -> Option<(f32, f32)> {
        let w = self.get_integer("dwidth")?;
        let h = self.get_integer("dheight")?;
        (w > 0 && h > 0).then_some((w as f32, h as f32))
    }

    /// [Claude] 1.0.5 zoom: `zoom` 1.0 = whole frame; pan in mpv's video-pan unit.
    /// Sent only when it changes.
    pub fn set_view(&mut self, zoom: f32, pan_x: f32, pan_y: f32) {
        if self.handle.is_null() { return; }
        let wanted = ((zoom.max(1.0) as f64).log2(), pan_x as f64, pan_y as f64);
        if self.applied_view == Some(wanted) { return; }
        let ok = self.run_command(&["set", "panscan", "1.0"]).is_ok()
            & self.run_command(&["set", "video-zoom", &format!("{:.6}", wanted.0)]).is_ok()
            & self.run_command(&["set", "video-pan-x", &format!("{:.6}", wanted.1)]).is_ok()
            & self.run_command(&["set", "video-pan-y", &format!("{:.6}", wanted.2)]).is_ok();
        // Only remember what mpv took, so a failed set is tried again next frame.
        self.applied_view = ok.then_some(wanted);
    }

    /// [Claude] 1.0.0: player volume, 0–100.
    /// [Claude] 1.0.1 (Salin): VoiceID's "Hear: Voices only". Adds a sound
    /// file as an extra sound track and plays it in place of the clip's own
    /// sound. Returns the clip's own track and the added one.
    pub fn add_sound_track(&mut self, path: &Path) -> Result<(i64, i64), String> {
        let original = self.get_integer("aid").unwrap_or(1);
        self.run_command(&["audio-add", &path.to_string_lossy(), "select"])?;
        let added = self.get_integer("aid").filter(|id| *id != original).unwrap_or(original + 1);
        Ok((original, added))
    }

    pub fn select_sound_track(&self, id: i64) -> Result<(), String> {
        self.run_command(&["set", "aid", &id.to_string()])
    }

    pub fn remove_sound_track(&self, id: i64) -> Result<(), String> {
        self.run_command(&["audio-remove", &id.to_string()])
    }

    pub fn set_volume(&self, volume: f64) -> Result<(), String> {
        if self.handle.is_null() {
            return Err("The player is not running.".to_owned());
        }
        self.run_command(&["set", "volume", &format!("{:.0}", volume.clamp(0.0, 100.0))])
    }

    pub fn speed(&self) -> f64 {
        self.get_number("speed", 5).unwrap_or(1.0)
    }

    pub fn set_speed(&self, speed: f64) -> Result<(), String> {
        if !self.is_active() {
            return Err("No video is loaded.".to_owned());
        }
        if !speed.is_finite() || !(0.1..=4.0).contains(&speed) {
            return Err("Playback speed must be between 0.1x and 4x.".to_owned());
        }
        self.run_command(&["set", "speed", &speed.to_string()])
    }
    /// Stop the clip, retaining the MPV/GL renderer so the next clip can open
    /// without rebuilding the underlying render context.
    pub fn stop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        if let Err(error) = self.run_command(&["stop"]) {
            if let Ok(mut state) = self.render_state.0.lock() {
                state.error = Some(error);
            }
        }
        self.video_path.clear();
        self.pending_load = None;
        self.pending_start = None;
        self.paused = true;
        if let Ok(mut state) = self.render_state.0.lock() {
            state.active = false;
            state.presented_frame_times.clear();
            state.presented_fps_ready = false;
        }
    }

    pub fn render_error(&self) -> Option<String> {
        self.render_state.0.lock().ok().and_then(|state| state.error.clone())
    }

    /// Free the render API while the GL context is active, then destroy MPV.
    pub fn shutdown_with_gl(&mut self, gl: &glow::Context) {
        if let Ok(mut state) = self.render_state.0.lock() {
            if state.render_context != 0 {
                if let Some(free_context) = state.render_context_free {
                    unsafe { free_context(state.render_context as *mut c_void) };
                }
                state.render_context = 0;
            }
            unsafe { delete_gl_resources(gl, &mut state.gl) };
            state.mpv_handle = 0;
            state.render_context_create = None;
            state.render_context_render = None;
            state.render_context_get_info = None;
            state.render_context_report_swap = None;
            state.render_context_update = None;
            state.render_context_free = None;
            state.presented_frame_times.clear();
            state.presented_fps_ready = false;
            state.active = false;
        }
        if !self.handle.is_null() {
            if let Some(api) = &self.api {
                unsafe { (api.terminate_destroy)(self.handle) };
            }
            self.handle = null_mut();
        }
        self.api.take();
        self.video_path.clear();
        self.pending_load = None;
        self.pending_start = None;
        self.paused = true;
    }

    fn shutdown_without_gl(&mut self) {
        let context_exists = self.render_state.0.lock()
            .map(|state| state.render_context != 0)
            .unwrap_or(true);
        if context_exists {
            // A GL render context must be freed with the same context current.
            // If eframe offers no exit GL context, don't unload a live libmpv.
            if let Some(api) = self.api.take() {
                std::mem::forget(api);
            }
            self.handle = null_mut();
            return;
        }
        if !self.handle.is_null() {
            if let Some(api) = &self.api {
                unsafe { (api.terminate_destroy)(self.handle) };
            }
            self.handle = null_mut();
        }
        self.api.take();
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.shutdown_without_gl();
    }
}

#[link(name = "opengl32")]
unsafe extern "system" {
    fn wglGetProcAddress(name: *const u8) -> *const c_void;
}

unsafe extern "C" fn mpv_get_proc_address(
    _ctx: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    if name.is_null() {
        return null_mut();
    }
    let address = unsafe { wglGetProcAddress(name.cast::<u8>()) };
    let value = address as usize;
    if value > 3 && value != usize::MAX {
        return address as *mut c_void;
    }
    let module_name: Vec<u16> = "opengl32.dll\0".encode_utf16().collect();
    let module = unsafe { GetModuleHandleW(module_name.as_ptr()) };
    if module.is_null() {
        return null_mut();
    }
    unsafe { GetProcAddress(module, name.cast::<u8>()) }
        .map(|function| function as *const () as *mut c_void)
        .unwrap_or_else(null_mut)
}

fn ensure_render_context(state: &mut RenderState) -> Result<(), String> {
    if state.render_context != 0 {
        return Ok(());
    }
    if state.renderer_initialization_failed {
        return Err(state.error.clone().unwrap_or_else(|| {
            "The MPV OpenGL renderer could not be initialized.".to_owned()
        }));
    }
    if state.mpv_handle == 0 {
        return Ok(());
    }
    let create = state.render_context_create
        .ok_or_else(|| "The MPV render API is unavailable.".to_owned())?;
    let api_type = CString::new("opengl").expect("static render API");
    let mut init = MpvOpenGlInitParams {
        get_proc_address: Some(mpv_get_proc_address),
        get_proc_address_ctx: null_mut(),
    };
    let mut params = [
        MpvRenderParam { type_: 1, data: api_type.as_ptr() as *mut c_void },
        MpvRenderParam {
            type_: 2,
            data: (&mut init as *mut MpvOpenGlInitParams).cast::<c_void>(),
        },
        MpvRenderParam { type_: 0, data: null_mut() },
    ];
    let mut context: *mut c_void = null_mut();
    let result = unsafe {
        create(&mut context, state.mpv_handle as MpvHandle, params.as_mut_ptr())
    };
    if result < 0 || context.is_null() {
        state.renderer_initialization_failed = true;
        return Err(format!("mpv_render_context_create failed (error {result})."));
    }
    state.render_context = context as usize;
    state.error = None;
    Ok(())
}

fn ensure_gl_resources(
    gl: &glow::Context,
    resources: &mut GlResources,
    width: i32,
    height: i32,
) -> Result<(), String> {
    unsafe {
        if resources.texture.is_none() {
            resources.texture = Some(gl.create_texture().map_err(|e| e.to_string())?);
        }
        if resources.framebuffer.is_none() {
            resources.framebuffer = Some(gl.create_framebuffer().map_err(|e| e.to_string())?);
        }
        let texture = resources.texture.unwrap();
        let framebuffer = resources.framebuffer.unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);

        if resources.width != width || resources.height != height {
            gl.tex_image_2d(
                glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width, height, 0,
                glow::RGBA, glow::UNSIGNED_BYTE, None,
            );
            resources.width = width;
            resources.height = height;
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0,
        );
        let framebuffer_status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if framebuffer_status != glow::FRAMEBUFFER_COMPLETE {
            return Err(format!("The video render target is incomplete (status {framebuffer_status:#x})."));
        }

        if resources.program.is_none() {
            let vertex_shader = gl.create_shader(glow::VERTEX_SHADER).map_err(|e| e.to_string())?;
            gl.shader_source(
                vertex_shader,
                "#version 150\nin vec2 a_pos;\nin vec2 a_uv;\nout vec2 v_uv;\nvoid main() { v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }\n",
            );
            gl.compile_shader(vertex_shader);
            if !gl.get_shader_compile_status(vertex_shader) {
                let message = gl.get_shader_info_log(vertex_shader);
                gl.delete_shader(vertex_shader);
                return Err(format!("Could not compile video vertex shader: {message}"));
            }

            let fragment_shader = gl.create_shader(glow::FRAGMENT_SHADER).map_err(|e| e.to_string())?;
            gl.shader_source(
                fragment_shader,
                "#version 150\nin vec2 v_uv;\nout vec4 out_color;\nuniform sampler2D u_texture;\nvoid main() { out_color = texture(u_texture, v_uv); }\n",
            );
            gl.compile_shader(fragment_shader);
            if !gl.get_shader_compile_status(fragment_shader) {
                let message = gl.get_shader_info_log(fragment_shader);
                gl.delete_shader(vertex_shader);
                gl.delete_shader(fragment_shader);
                return Err(format!("Could not compile video fragment shader: {message}"));
            }

            let program = gl.create_program().map_err(|e| e.to_string())?;
            gl.attach_shader(program, vertex_shader);
            gl.attach_shader(program, fragment_shader);
            gl.link_program(program);
            gl.delete_shader(vertex_shader);
            gl.delete_shader(fragment_shader);
            if !gl.get_program_link_status(program) {
                let message = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("Could not link video shader program: {message}"));
            }
            let vertex_array = gl.create_vertex_array().map_err(|e| e.to_string())?;
            let vertex_buffer = gl.create_buffer().map_err(|e| e.to_string())?;
            // mpv renders into an OpenGL framebuffer with a bottom-left origin;
            // flip V when sampling it for the console's video canvas.
            let vertices: [f32; 16] = [
                -1.0, -1.0, 0.0, 1.0,
                 1.0, -1.0, 1.0, 1.0,
                -1.0,  1.0, 0.0, 0.0,
                 1.0,  1.0, 1.0, 0.0,
            ];
            gl.bind_vertex_array(Some(vertex_array));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertex_buffer));
            let bytes = std::slice::from_raw_parts(
                vertices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(&vertices),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            let pos_location = gl.get_attrib_location(program, "a_pos").unwrap_or(0);
            let uv_location = gl.get_attrib_location(program, "a_uv").unwrap_or(1);
            gl.enable_vertex_attrib_array(pos_location);
            gl.vertex_attrib_pointer_f32(pos_location, 2, glow::FLOAT, false, 16, 0);
            gl.enable_vertex_attrib_array(uv_location);
            gl.vertex_attrib_pointer_f32(uv_location, 2, glow::FLOAT, false, 16, 8);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            resources.program = Some(program);
            resources.vertex_array = Some(vertex_array);
            resources.vertex_buffer = Some(vertex_buffer);
        }
        Ok(())
    }
}

unsafe fn delete_gl_resources(gl: &glow::Context, resources: &mut GlResources) {
    if let Some(framebuffer) = resources.framebuffer.take() {
        unsafe { gl.delete_framebuffer(framebuffer) };
    }
    if let Some(texture) = resources.texture.take() {
        unsafe { gl.delete_texture(texture) };
    }
    if let Some(program) = resources.program.take() {
        unsafe { gl.delete_program(program) };
    }
    if let Some(vertex_array) = resources.vertex_array.take() {
        unsafe { gl.delete_vertex_array(vertex_array) };
    }
    if let Some(vertex_buffer) = resources.vertex_buffer.take() {
        unsafe { gl.delete_buffer(vertex_buffer) };
    }
    resources.width = 0;
    resources.height = 0;
}

fn paint_mpv_frame(
    shared: &Arc<SharedRenderState>,
    info: egui::PaintCallbackInfo,
    painter: &egui_glow::Painter,
) {
    let gl = painter.gl();
    let mut state = match shared.0.lock() {
        Ok(state) => state,
        Err(_) => return,
    };
    if let Err(error) = ensure_render_context(&mut state) {
        if state.mpv_handle != 0 {
            state.error = Some(error);
        }
        return;
    }
    if !state.active || state.render_context == 0 {
        return;
    }

    let viewport = info.viewport_in_pixels();
    let width = viewport.width_px.max(1);
    let height = viewport.height_px.max(1);
    if let Err(error) = ensure_gl_resources(gl, &mut state.gl, width, height) {
        state.error = Some(error);
        return;
    }
    let Some(framebuffer) = state.gl.framebuffer else { return };
    let Some(texture) = state.gl.texture else { return };
    let Some(render) = state.render_context_render else { return };
    let update_flags = state
        .render_context_update
        .map(|update| unsafe { update(state.render_context as *mut c_void) })
        .unwrap_or(0);
    let is_new_video_frame = if let Some(get_info) = state.render_context_get_info {
        let mut frame_info = MpvRenderFrameInfo { flags: 0, target_time: 0 };
        let parameter = MpvRenderParam {
            type_: MPV_RENDER_PARAM_NEXT_FRAME_INFO,
            data: (&mut frame_info as *mut MpvRenderFrameInfo).cast::<c_void>(),
        };
        let info_result = unsafe { get_info(state.render_context as *mut c_void, parameter) };
        if info_result >= 0 {
            frame_info.flags & MPV_RENDER_FRAME_INFO_PRESENT != 0
                && frame_info.flags & (MPV_RENDER_FRAME_INFO_REDRAW | MPV_RENDER_FRAME_INFO_REPEAT) == 0
        } else {
            update_flags & MPV_RENDER_UPDATE_FRAME != 0
        }
    } else {
        update_flags & MPV_RENDER_UPDATE_FRAME != 0
    };
    let previous_framebuffer = painter.intermediate_fbo();

    unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer)) };
    let target_id = unsafe { gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
    let mut target = MpvOpenGlFbo {
        fbo: target_id,
        w: width,
        h: height,
        internal_format: glow::RGBA8 as i32,
    };
    let mut do_not_block_for_target_time: c_int = 0;
    let mut params = [
        MpvRenderParam {
            type_: 3,
            data: (&mut target as *mut MpvOpenGlFbo).cast::<c_void>(),
        },
        MpvRenderParam {
            type_: 12,
            data: (&mut do_not_block_for_target_time as *mut c_int).cast::<c_void>(),
        },
        MpvRenderParam { type_: 0, data: null_mut() },
    ];
    let result = unsafe { render(state.render_context as *mut c_void, params.as_mut_ptr()) };

    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, previous_framebuffer);
        gl.viewport(viewport.left_px, viewport.from_bottom_px, viewport.width_px, viewport.height_px);
        let clip = info.clip_rect;
        let ppp = info.pixels_per_point;
        let left = (clip.left() * ppp).floor().max(0.0) as i32;
        let right = (clip.right() * ppp).ceil().min(info.screen_size_px[0] as f32) as i32;
        let top = (clip.top() * ppp).floor().max(0.0) as i32;
        let bottom = (clip.bottom() * ppp).ceil().min(info.screen_size_px[1] as f32) as i32;
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(
            left,
            info.screen_size_px[1] as i32 - bottom,
            (right - left).max(0),
            (bottom - top).max(0),
        );
        gl.disable(glow::BLEND);
        gl.use_program(state.gl.program);
        gl.bind_vertex_array(state.gl.vertex_array);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        if let Some(program) = state.gl.program {
            if let Some(location) = gl.get_uniform_location(program, "u_texture") {
                gl.uniform_1_i32(Some(&location), 0);
            }
        }
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.use_program(None);
    }
    // Report presentation only after libmpv's framebuffer texture has been drawn
    // into egui's active canvas framebuffer.
    if let Some(report_swap) = state.render_context_report_swap {
        unsafe { report_swap(state.render_context as *mut c_void) };
    }
    if result >= 0 && is_new_video_frame {
        state.presented_frame_times.push_back(Instant::now());
        if state.presented_frame_times.len() >= 2 {
            state.presented_fps_ready = true;
        }
    }

    state.error = if result < 0 {
        Some(format!("mpv_render_context_render failed (error {result})."))
    } else {
        None
    };
}

pub fn render_video_canvas_at(ui: &mut egui::Ui, player: &mut VideoPlayer, available_rect: egui::Rect) -> egui::Rect {
    use egui::{Align2, Color32, FontId, Rect};

    // A clip opened before the first draw is opened now that the draw below
    // (on the previous update) has created mpv's render context.
    player.open_pending_clip();

    // [Claude] 1.2.7: the clip fills its whole area and the curves cut it (Franz).
    // mpv's panscan crops the picture to fill; only the display is cropped.
    let rect = available_rect;

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(10, 10, 12));
    let shared = player.render_state.clone();
    let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
        paint_mpv_frame(&shared, info, painter);
    });
    painter.add(egui::Shape::Callback(egui::PaintCallback {
        rect,
        callback: Arc::new(callback),
    }));

    // [Claude] 1.0.8: a drawing error goes to the Console only (take_console_notes
    // reports it once); it is no longer printed over the clip.
    if player.render_error().is_some() {
    } else if !player.is_active() {
        let card_size = Vec2::new(rect.width().min(340.0), rect.height().min(72.0));
        let card_rect = Rect::from_center_size(rect.center(), card_size);
        painter.rect_filled(
            card_rect,
            0.0,
            Color32::from_rgba_unmultiplied(28, 31, 38, 238),
        );
        painter.text(
            card_rect.center() - egui::vec2(0.0, 11.0),
            Align2::CENTER_CENTER,
            "No media loaded",
            FontId::proportional(16.0),
            Color32::from_rgb(232, 234, 238),
        );
        painter.text(
            card_rect.center() + egui::vec2(0.0, 13.0),
            Align2::CENTER_CENTER,
            "Open a video or audio file below",
            FontId::proportional(12.0),
            Color32::from_rgb(166, 171, 181),
        );
    }
    ui.ctx().request_repaint_after(Duration::from_millis(if player.is_active() { 16 } else { 300 }));
    rect
}

/// [Claude] 1.0.0: reads a media file's sound as 16 kHz mono (-1..1), the form
/// VoiceID and the waveform use. A second, silent mpv (no picture, no sound
/// out) writes it to a temporary WAV in Salin's own folder, which is read and
/// deleted. progress gets 0..1. Stops early (Err) when cancel is set.
pub fn decode_audio(
    path: &Path,
    temp_wav: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Vec<f32>, String> {
    use std::sync::atomic::Ordering;
    if !path.is_file() {
        return Err("The selected file does not exist.".to_owned());
    }
    let api = MpvApi::load()?;
    let wait_event = api.wait_event.ok_or_else(|| "This libmpv-2.dll cannot report events (mpv_wait_event missing).".to_owned())?;
    let handle = unsafe { (api.create)() };
    if handle.is_null() {
        return Err("mpv_create returned a null handle.".to_owned());
    }
    struct Destroy<'a>(&'a MpvApi, MpvHandle);
    impl Drop for Destroy<'_> {
        fn drop(&mut self) {
            unsafe { (self.0.terminate_destroy)(self.1) };
        }
    }
    let guard = Destroy(&api, handle);
    let _ = std::fs::remove_file(temp_wav);
    if let Some(parent) = temp_wav.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Could not create a folder for the temporary sound file: {error}"))?;
    }
    let temp_text = temp_wav.to_string_lossy().into_owned();
    let options = [
        ("config", "no"),
        ("terminal", "no"),
        ("video", "no"),
        ("sub", "no"),
        ("ao", "pcm"),
        ("ao-pcm-file", temp_text.as_str()),
        ("ao-pcm-waveheader", "yes"),
        ("audio-format", "s16"),
        ("audio-samplerate", "16000"),
        ("audio-channels", "mono"),
        ("idle", "yes"),
        ("input-default-bindings", "no"),
    ];
    for (name, value) in options {
        let name_c = CString::new(name).expect("static option name");
        let value_c = CString::new(value).map_err(|_| "Invalid character in an mpv option.".to_owned())?;
        let result = unsafe { (api.set_option_string)(handle, name_c.as_ptr(), value_c.as_ptr()) };
        if result < 0 {
            return Err(format!("mpv rejected option '{name}' (error {result})."));
        }
    }
    if unsafe { (api.initialize)(handle) } < 0 {
        return Err("mpv_initialize failed for sound reading.".to_owned());
    }
    let run = |args: &[&str]| -> Result<(), String> {
        let strings: Vec<CString> = args.iter().map(|a| CString::new(*a)).collect::<Result<_, _>>().map_err(|_| "Invalid character in an mpv command.".to_owned())?;
        let mut pointers: Vec<*const c_char> = strings.iter().map(|s| s.as_ptr()).collect();
        pointers.push(null());
        let result = unsafe { (api.command)(handle, pointers.as_ptr()) };
        if result < 0 { Err(format!("mpv command failed (error {result}).")) } else { Ok(()) }
    };
    run(&["loadfile", &path.to_string_lossy(), "replace"])?;
    let percent = CString::new("percent-pos").expect("static name");
    let mut ended: Option<Result<(), String>> = None;
    while ended.is_none() {
        if cancel.load(Ordering::Relaxed) {
            let _ = run(&["stop"]);
            drop(guard);
            let _ = std::fs::remove_file(temp_wav);
            return Err("cancelled".to_owned());
        }
        let event = unsafe { wait_event(handle, 0.1) };
        if !event.is_null() {
            let event = unsafe { &*event };
            if event.event_id == MPV_EVENT_END_FILE && !event.data.is_null() {
                let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                ended = Some(match end.reason {
                    0 => Ok(()),
                    4 => Err(format!(
                        "mpv could not read the file's sound: {}",
                        api.error_string.map(|describe| c_text(unsafe { describe(end.error) })).unwrap_or_else(|| format!("error {}", end.error))
                    )),
                    other => Err(format!("mpv stopped reading the sound early (reason {other}).")),
                });
            }
        }
        let mut value = 0.0_f64;
        if unsafe { (api.get_property)(handle, percent.as_ptr(), 5, (&mut value as *mut f64).cast()) } >= 0 && value.is_finite() {
            progress((value / 100.0).clamp(0.0, 1.0) as f32);
        }
    }
    // Closing mpv closes the WAV file and writes its final header.
    drop(guard);
    let result = ended.unwrap_or(Ok(())).and_then(|()| {
        let bytes = std::fs::read(temp_wav).map_err(|error| format!("Could not read the temporary sound file: {error}"))?;
        parse_wav_s16(&bytes).ok_or_else(|| "The file has no sound Salin can read.".to_owned())
    });
    if let Err(error) = std::fs::remove_file(temp_wav) {
        if temp_wav.exists() {
            return Err(format!("Could not delete the temporary sound file: {error}"));
        }
    }
    let samples = result?;
    if samples.is_empty() {
        return Err("The file has no sound.".to_owned());
    }
    progress(1.0);
    Ok(samples)
}

/// The 16-bit samples of a WAV file as -1..1. mpv writes the header when it
/// closes; a data size of 0 or past the end means "to the end of the file".
fn parse_wav_s16(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
        let start = at + 8;
        if id == b"data" {
            let end = if size == 0 || start + size > bytes.len() { bytes.len() } else { start + size };
            return Some(bytes[start..end].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect());
        }
        at = start + size + (size & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_data_is_read_even_without_a_final_size() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        wav.extend_from_slice(&[1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0]);
        wav.extend_from_slice(b"data\0\0\0\0");
        wav.extend_from_slice(&16384i16.to_le_bytes());
        wav.extend_from_slice(&(-32768i16).to_le_bytes());
        assert_eq!(parse_wav_s16(&wav).unwrap(), vec![0.5, -1.0]);
    }

    /// Reads a real file's sound through libmpv. Run with
    /// SALIN_TEST_MEDIA=file cargo test --release decode_real -- --ignored --nocapture
    #[test]
    #[ignore]
    fn decode_real_file() {
        let path = std::path::PathBuf::from(std::env::var("SALIN_TEST_MEDIA").expect("SALIN_TEST_MEDIA"));
        let temp = std::env::temp_dir().join(format!("salin-decode-test-{}.wav", std::process::id()));
        let started = Instant::now();
        let samples = decode_audio(&path, &temp, &std::sync::atomic::AtomicBool::new(false), &mut |_| {}).unwrap();
        println!("{} samples ({:.2} s of sound) in {:?}", samples.len(), samples.len() as f32 / 16000.0, started.elapsed());
        assert!(!temp.exists());
        assert!(!samples.is_empty());
    }
}
