//! The subtitle overlay: a borderless, always-on-top window outside Salin's main
//! window. On Windows it is a layered window drawn with GDI+ into a 32-bit
//! bitmap, so text and background each have their own transparency and any
//! installed font can be used. Unlocked, it is moved by the bar along its top and
//! resized by the grip in its bottom-right corner; everywhere else clicks pass
//! through. Locked, every click passes through to what is under it.
//!
//! [Claude] 1.0.8: the text always has the chosen size. When the lines need more
//! room than the size the user gave the overlay, the window grows (downwards
//! near the top of the screen, upwards near the bottom, both ways in the
//! middle) and shrinks back once the room is no longer needed.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundStyle {
    /// One box behind each line.
    PerLine,
    /// One box behind all lines together.
    Block,
    /// No box; rely on the outline and shadow.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    pub enabled: bool,
    /// Locked: clicks pass through. Unlocked: the top bar moves it, the corner grip resizes it.
    pub locked: bool,
    pub show_live_line: bool,
    pub max_lines: u32,
    pub hold_seconds: f32,
    /// Fades the whole overlay (0..1).
    pub opacity: f32,
    pub font_family: String,
    pub text_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub text_color: [u8; 3],
    pub text_alpha: f32,
    pub live_color: [u8; 3],
    pub background: BackgroundStyle,
    pub background_color: [u8; 3],
    pub background_alpha: f32,
    pub outline_width: f32,
    pub outline_color: [u8; 3],
    pub outline_alpha: f32,
    pub shadow_color: [u8; 3],
    /// 0 turns the shadow off.
    pub shadow_alpha: f32,
    pub align: TextAlign,
    pub line_spacing: f32,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            locked: false,
            show_live_line: true,
            max_lines: 2,
            hold_seconds: 7.0,
            opacity: 1.0,
            font_family: "Segoe UI".to_owned(),
            text_size: 30.0,
            bold: true,
            italic: false,
            text_color: [255, 255, 255],
            text_alpha: 1.0,
            live_color: [200, 205, 214],
            background: BackgroundStyle::PerLine,
            background_color: [16, 17, 21],
            background_alpha: 0.6,
            outline_width: 2.0,
            outline_color: [0, 0, 0],
            outline_alpha: 1.0,
            shadow_color: [0, 0, 0],
            shadow_alpha: 0.5,
            align: TextAlign::Center,
            line_spacing: 4.0,
        }
    }
}

#[derive(Default)]
pub struct OverlayState {
    pub settings: OverlaySettings,
    /// Finished lines, with the speaker colour VoiceID gave them.
    lines: VecDeque<(String, Option<[u8; 3]>, Instant)>,
    partial: String,
    closed_by_user: bool,
    /// Where the overlay window is (screen pixels), kept up to date by the
    /// overlay thread so it can be saved.
    pub position: Option<[f32; 2]>,
    pub size: Option<[f32; 2]>,
    /// Installed font families, filled in by the overlay thread.
    pub font_families: Vec<String>,
}

pub type SharedOverlay = Arc<Mutex<OverlayState>>;

/// A finished line and its VoiceID colour (None: the text colour).
pub type ShownLine = (String, Option<[u8; 3]>);

impl OverlayState {
    pub fn with_settings(settings: OverlaySettings) -> Self {
        Self { settings, ..Self::default() }
    }

    /// Adds a finished line; color (VoiceID) replaces the text colour.
    pub fn push_line(&mut self, text: &str, color: Option<[u8; 3]>) {
        self.lines.push_back((text.to_owned(), color, Instant::now()));
        while self.lines.len() > 8 {
            self.lines.pop_front();
        }
        self.partial.clear();
    }

    pub fn set_partial(&mut self, text: &str) {
        self.partial = text.to_owned();
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.partial.clear();
    }

    /// True once after the user closed the overlay window (Alt+F4).
    pub fn take_closed_by_user(&mut self) -> bool {
        std::mem::take(&mut self.closed_by_user)
    }

    fn visible_lines(&self) -> (Vec<ShownLine>, Option<String>) {
        let hold = Duration::from_secs_f32(self.settings.hold_seconds.max(1.0));
        let recent: Vec<ShownLine> = self
            .lines
            .iter()
            .filter(|(_, _, at)| at.elapsed() <= hold)
            .map(|(text, color, _)| (text.clone(), *color))
            .collect();
        let keep = self.settings.max_lines.max(1) as usize;
        let finals = recent[recent.len().saturating_sub(keep)..].to_vec();
        let partial = (self.settings.show_live_line && !self.partial.trim().is_empty()).then(|| self.partial.clone());
        (finals, partial)
    }
}

/// Starts the overlay window on its own thread (once).
pub fn start(shared: SharedOverlay) {
    #[cfg(windows)]
    native::start(shared);
    #[cfg(not(windows))]
    let _ = shared;
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Graphics::GdiPlus::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    // The GDI+ glob import brings a constant named Ok; keep Result's Ok usable.
    use std::result::Result::Ok;
    const GP_OK: Status = 0;
    const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
    const HT_TRANSPARENT: isize = -1;
    const TIMER_ID: usize = 1;
    const MIN_WIDTH: i32 = 240;
    const MIN_HEIGHT: i32 = 60;
    /// [Claude] 1.0.7: the move bar's height and the resize grip's size at 96 DPI.
    const BAR_HEIGHT: f32 = 22.0;
    const GRIP_SIZE: f32 = 18.0;

    #[derive(Clone, Copy)]
    struct Drag {
        cursor: POINT,
        rect: RECT,
        left: bool,
        top: bool,
        right: bool,
        bottom: bool,
    }

    thread_local! {
        static HWND_CELL: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
        static SHARED: RefCell<Option<SharedOverlay>> = const { RefCell::new(None) };
        static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
        /// True while Windows moves the window by its bar (between
        /// WM_ENTERSIZEMOVE and WM_EXITSIZEMOVE).
        static MOVING: Cell<bool> = const { Cell::new(false) };
        static LAST_SIGNATURE: Cell<u64> = const { Cell::new(0) };
        static LAST_TOPMOST: Cell<Option<Instant>> = const { Cell::new(None) };
        /// [Claude] 1.0.8: the size and place the user gave the overlay; the
        /// window can be taller than this while the lines need the room.
        static BASE: Cell<Option<RECT>> = const { Cell::new(None) };
        /// The rectangle the overlay last gave its window, to tell the
        /// user's moves and resizes apart from its own growing.
        static LAST_SET: Cell<Option<RECT>> = const { Cell::new(None) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn shared() -> Option<SharedOverlay> {
        SHARED.with(|cell| cell.borrow().clone())
    }

    pub fn start(shared_state: SharedOverlay) {
        let result = std::thread::Builder::new().name("salin-overlay".to_owned()).spawn(move || unsafe { run(shared_state) });
        if let Err(error) = result {
            eprintln!("Salin could not start the subtitle overlay thread: {error}");
        }
    }

    unsafe fn run(shared_state: SharedOverlay) {
        let mut token = 0usize;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        if unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) } != GP_OK {
            return;
        }
        let families = unsafe { installed_font_families() };
        let (position, size) = {
            let Ok(mut state) = shared_state.lock() else { return };
            state.font_families = families;
            (state.position, state.size)
        };
        SHARED.with(|cell| *cell.borrow_mut() = Some(shared_state));

        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class_name = wide("SalinSubtitleOverlay");
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        unsafe { RegisterClassExW(&class) };

        let (x, y, w, h) = initial_rect(position, size);
        let title = wide("Salin subtitles");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return;
        }
        HWND_CELL.with(|cell| cell.set(hwnd));
        unsafe { SetTimer(hwnd, TIMER_ID, 50, None) };
        unsafe { tick(true) };

        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    /// The saved rectangle when it is still on a connected monitor, otherwise
    /// the bottom centre of the primary monitor's work area.
    fn initial_rect(position: Option<[f32; 2]>, size: Option<[f32; 2]>) -> (i32, i32, i32, i32) {
        let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        unsafe { GetMonitorInfoW(primary, &mut info) };
        let work = info.rcWork;
        let work_w = (work.right - work.left).max(MIN_WIDTH);
        let default_w = ((1100.0 * scale) as i32).min(work_w - 40).max(MIN_WIDTH);
        let default_h = ((170.0 * scale) as i32).max(MIN_HEIGHT);
        let (w, h) = match size {
            Some([w, h]) => ((w as i32).max(MIN_WIDTH), (h as i32).max(MIN_HEIGHT)),
            None => (default_w, default_h),
        };
        if let Some([x, y]) = position {
            let rect = RECT { left: x as i32, top: y as i32, right: x as i32 + w, bottom: y as i32 + h };
            if !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_null() {
                return (x as i32, y as i32, w, h);
            }
        }
        let x = work.left + (work_w - w) / 2;
        let y = work.bottom - h - (80.0 * scale) as i32;
        (x, y, w, h)
    }

    unsafe fn installed_font_families() -> Vec<String> {
        let mut collection = std::ptr::null_mut();
        if unsafe { GdipNewInstalledFontCollection(&mut collection) } != GP_OK {
            return Vec::new();
        }
        let mut count = 0;
        unsafe { GdipGetFontCollectionFamilyCount(collection, &mut count) };
        let mut families = vec![std::ptr::null_mut(); count.max(0) as usize];
        let mut found = 0;
        unsafe { GdipGetFontCollectionFamilyList(collection, count, families.as_mut_ptr(), &mut found) };
        let mut names = Vec::new();
        for family in families.into_iter().take(found.max(0) as usize) {
            let mut buffer = [0u16; 32];
            if unsafe { GdipGetFamilyName(family, buffer.as_mut_ptr(), 0) } == GP_OK {
                let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
                let name = String::from_utf16_lossy(&buffer[..end]);
                if !name.is_empty() && !name.starts_with('@') {
                    names.push(name);
                }
            }
        }
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    fn window_rect(hwnd: HWND) -> RECT {
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(hwnd, &mut rect) };
        rect
    }

    fn cursor() -> POINT {
        let mut point = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut point) };
        point
    }

    fn window_scale(hwnd: HWND) -> f32 {
        (unsafe { GetDpiForWindow(hwnd) }) as f32 / 96.0
    }

    /// The move bar's height and the resize grip's size in pixels at this scale.
    /// draw() and handle_at() both use it, so what is drawn is what is hit.
    fn handle_sizes(scale: f32) -> (f32, f32) {
        (BAR_HEIGHT * scale, GRIP_SIZE * scale)
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Handle {
        Move,
        Resize,
    }

    /// Which handle a screen point is on, if any.
    fn handle_at(hwnd: HWND, point: POINT) -> Option<Handle> {
        let rect = window_rect(hwnd);
        let (bar, grip) = handle_sizes(window_scale(hwnd));
        let (x, y) = ((point.x - rect.left) as f32, (point.y - rect.top) as f32);
        let (w, h) = ((rect.right - rect.left) as f32, (rect.bottom - rect.top) as f32);
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
            None
        } else if x >= w - grip && y >= h - grip {
            Some(Handle::Resize)
        } else if y < bar {
            Some(Handle::Move)
        } else {
            None
        }
    }

    fn dragging() -> bool {
        DRAG.with(|d| d.get()).is_some() || MOVING.with(|m| m.get())
    }

    fn is_locked() -> bool {
        shared().and_then(|s| s.lock().ok().map(|state| state.settings.locked)).unwrap_or(false)
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match message {
            WM_TIMER => {
                unsafe { tick(false) };
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => {
                if is_locked() {
                    return HT_TRANSPARENT;
                }
                let point = POINT { x: (lparam & 0xFFFF) as i16 as i32, y: ((lparam >> 16) & 0xFFFF) as i16 as i32 };
                match handle_at(hwnd, point) {
                    Some(Handle::Move) => HTCAPTION as LRESULT,
                    Some(Handle::Resize) => HTCLIENT as LRESULT,
                    None => HT_TRANSPARENT,
                }
            }
            WM_SETCURSOR => {
                let shape = if handle_at(hwnd, cursor()) == Some(Handle::Resize) { IDC_SIZENWSE } else { IDC_SIZEALL };
                unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), shape)) };
                1
            }
            WM_LBUTTONDOWN => {
                let point = cursor();
                if handle_at(hwnd, point) == Some(Handle::Resize) {
                    DRAG.with(|d| d.set(Some(Drag { cursor: point, rect: window_rect(hwnd), left: false, top: false, right: true, bottom: true })));
                    unsafe { SetCapture(hwnd) };
                }
                0
            }
            WM_CAPTURECHANGED => {
                // Alt-Tab or another window took the mouse: end the grip drag.
                DRAG.with(|d| d.set(None));
                0
            }
            WM_ENTERSIZEMOVE => {
                MOVING.with(|m| m.set(true));
                0
            }
            WM_EXITSIZEMOVE => {
                MOVING.with(|m| m.set(false));
                0
            }
            WM_MOUSEMOVE => {
                if let Some(drag) = DRAG.with(|d| d.get()) {
                    let now = cursor();
                    let (dx, dy) = (now.x - drag.cursor.x, now.y - drag.cursor.y);
                    let mut rect = drag.rect;
                    if drag.left {
                        rect.left = (rect.left + dx).min(rect.right - MIN_WIDTH);
                    }
                    if drag.right {
                        rect.right = (rect.right + dx).max(rect.left + MIN_WIDTH);
                    }
                    if drag.top {
                        rect.top = (rect.top + dy).min(rect.bottom - MIN_HEIGHT);
                    }
                    if drag.bottom {
                        rect.bottom = (rect.bottom + dy).max(rect.top + MIN_HEIGHT);
                    }
                    unsafe {
                        SetWindowPos(hwnd, std::ptr::null_mut(), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE);
                        tick(true);
                    }
                }
                0
            }
            WM_LBUTTONUP => {
                if DRAG.with(|d| d.take()).is_some() {
                    unsafe { ReleaseCapture() };
                }
                0
            }
            WM_CLOSE => {
                if let Some(shared) = shared() {
                    if let Ok(mut state) = shared.lock() {
                        state.settings.enabled = false;
                        state.closed_by_user = true;
                    }
                }
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                0
            }
            WM_DPICHANGED => {
                let suggested = unsafe { &*(lparam as *const RECT) };
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    tick(true);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Reads the shared state, keeps the window's style and place up to date and
    /// redraws when anything visible changed.
    unsafe fn tick(force: bool) {
        let hwnd = HWND_CELL.with(|cell| cell.get());
        let Some(shared) = shared() else { return };
        if hwnd.is_null() {
            return;
        }
        let rect = window_rect(hwnd);
        let base = follow_user(rect);
        let (settings, finals, partial) = {
            let Ok(mut state) = shared.lock() else { return };
            // The user's size and place are saved, not the grown window.
            state.position = Some([base.left as f32, base.top as f32]);
            state.size = Some([(base.right - base.left) as f32, (base.bottom - base.top) as f32]);
            let (finals, partial) = state.visible_lines();
            (state.settings.clone(), finals, partial)
        };

        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        if !settings.enabled {
            if visible {
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
            return;
        }

        if settings.locked && DRAG.with(|d| d.take()).is_some() {
            unsafe { ReleaseCapture() };
        }
        // [Claude] 1.0.7: unlocked, only the move bar and the resize grip catch
        // the mouse. HTTRANSPARENT passes clicks only to windows of this thread,
        // so the window is made click-through (WS_EX_TRANSPARENT) except while
        // the cursor is on a handle or a move or resize is under way.
        let point = cursor();
        let hovered = !settings.locked && (dragging() || handle_at(hwnd, point).is_some());
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let wanted = if hovered { style & !(WS_EX_TRANSPARENT as isize) } else { style | WS_EX_TRANSPARENT as isize };
        if wanted != style {
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted) };
        }

        // Other always-on-top windows (a fullscreen player) can cover it.
        let due = LAST_TOPMOST.with(|cell| cell.get().is_none_or(|at| at.elapsed() >= Duration::from_secs(1)));
        if due {
            unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            LAST_TOPMOST.with(|cell| cell.set(Some(Instant::now())));
        }

        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let mut hasher = DefaultHasher::new();
        format!("{settings:?}").hash(&mut hasher);
        finals.hash(&mut hasher);
        partial.hash(&mut hasher);
        (base.left, base.top, base.right, base.bottom, hovered, dpi).hash(&mut hasher);
        let signature = hasher.finish();
        if !force && visible && LAST_SIGNATURE.with(|cell| cell.get()) == signature {
            return;
        }
        LAST_SIGNATURE.with(|cell| cell.set(signature));
        let scale = dpi as f32 / 96.0;
        // While the user moves or resizes it, the window keeps its size.
        let target = if dragging() {
            rect
        } else {
            let needed = unsafe { needed_height((base.right - base.left) as f32, scale, &settings, &finals, partial.as_deref()) };
            grown_rect(base, needed)
        };
        LAST_SET.with(|cell| cell.set(Some(target)));
        let origin = POINT { x: target.left, y: target.top };
        unsafe { render(hwnd, origin, target.right - target.left, target.bottom - target.top, scale, &settings, &finals, partial.as_deref(), hovered) };
        if !visible {
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
    }

    fn same_rect(a: RECT, b: RECT) -> bool {
        (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
    }

    /// [Claude] 1.0.8: keeps the user's rectangle up to date. A window moved by
    /// its bar moves the user's rectangle with it; a window resized by the user
    /// (or by a DPI change) becomes the user's new rectangle.
    fn follow_user(actual: RECT) -> RECT {
        let base = match (BASE.with(|c| c.get()), LAST_SET.with(|c| c.get())) {
            (Some(base), Some(set)) if !same_rect(actual, set) => {
                let same_size = actual.right - actual.left == set.right - set.left && actual.bottom - actual.top == set.bottom - set.top;
                if same_size {
                    let (dx, dy) = (actual.left - set.left, actual.top - set.top);
                    RECT { left: base.left + dx, top: base.top + dy, right: base.right + dx, bottom: base.bottom + dy }
                } else {
                    actual
                }
            }
            (Some(base), Some(_)) => base,
            _ => actual,
        };
        BASE.with(|c| c.set(Some(base)));
        LAST_SET.with(|c| c.set(Some(actual)));
        base
    }

    /// [Claude] 1.0.8: the window for lines that need `needed` pixels of
    /// height. Up to the user's height it is the user's rectangle. Taller, it
    /// grows downwards when the overlay is in the top third of its monitor,
    /// upwards in the bottom third and both ways in the middle, and it stays
    /// on the monitor's work area (at most as tall as it).
    fn grown_rect(base: RECT, needed: i32) -> RECT {
        let base_h = base.bottom - base.top;
        if needed <= base_h {
            return base;
        }
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let monitor = unsafe { MonitorFromRect(&base, MONITOR_DEFAULTTONEAREST) };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return base;
        }
        let work = info.rcWork;
        let work_h = work.bottom - work.top;
        let h = needed.min(work_h.max(base_h));
        let center = (base.top + base.bottom) / 2;
        let third = work_h / 3;
        let mut top = if center < work.top + third {
            base.top
        } else if center > work.bottom - third {
            base.bottom - h
        } else {
            base.top - (h - base_h) / 2
        };
        if top + h > work.bottom {
            top = work.bottom - h;
        }
        if top < work.top {
            top = work.top;
        }
        RECT { left: base.left, top, right: base.right, bottom: top + h }
    }

    /// [Claude] 1.0.8: the window height the lines need at the chosen text
    /// size, with the margins and (unlocked) the move bar.
    unsafe fn needed_height(w: f32, scale: f32, s: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>) -> i32 {
        // Laid out against a bottom edge at 0, the lines go up into negative y.
        let lines = unsafe { layout_all(w, 0.0, scale, s, finals, partial) };
        let top = lines.iter().map(|l| l.rect.Y).reduce(f32::min);
        for line in lines {
            unsafe { GdipDeletePath(line.path) };
        }
        let Some(top) = top else { return 0 };
        let bar = if s.locked { 0.0 } else { handle_sizes(scale).0 };
        (-top + 10.0 * scale + bar).ceil() as i32
    }

    /// Renders into memory (premultiplied BGRA) without a window; for the preview test.
    #[cfg(test)]
    pub fn preview(w: i32, h: i32, settings: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>) -> Vec<u8> {
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let mut token = 0usize;
            let input = GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 0 };
            GdiplusStartup(&mut token, &input, std::ptr::null_mut());
            let mut bitmap = std::ptr::null_mut();
            GdipCreateBitmapFromScan0(w, h, w * 4, PIXEL_FORMAT_32BPP_PARGB, pixels.as_mut_ptr(), &mut bitmap);
            let mut graphics = std::ptr::null_mut();
            GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics);
            GdipGraphicsClear(graphics, 0);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            draw(graphics, w as f32, h as f32, 1.0, settings, finals, partial, false);
            GdipDeleteGraphics(graphics);
            GdipDisposeImage(bitmap as *mut GpImage);
        }
        pixels
    }

    fn argb(rgb: [u8; 3], alpha: f32) -> u32 {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        (a << 24) | ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | rgb[2] as u32
    }

    struct Line {
        path: *mut GpPath,
        rect: RectF,
        color: [u8; 3],
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render(hwnd: HWND, origin: POINT, w: i32, h: i32, scale: f32, settings: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>, hovered: bool) {
        if w <= 0 || h <= 0 {
            return;
        }
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let screen = unsafe { GetDC(std::ptr::null_mut()) };
        let memory = unsafe { CreateCompatibleDC(screen) };
        let mut bits = std::ptr::null_mut();
        let dib = unsafe { CreateDIBSection(memory, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
        if dib.is_null() || bits.is_null() {
            unsafe {
                DeleteDC(memory);
                ReleaseDC(std::ptr::null_mut(), screen);
            }
            return;
        }
        let previous = unsafe { SelectObject(memory, dib) };

        let mut bitmap = std::ptr::null_mut();
        unsafe { GdipCreateBitmapFromScan0(w, h, w * 4, PIXEL_FORMAT_32BPP_PARGB, bits as *const u8, &mut bitmap) };
        let mut graphics = std::ptr::null_mut();
        if !bitmap.is_null() {
            unsafe { GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics) };
        }
        if !graphics.is_null() {
            unsafe {
                GdipGraphicsClear(graphics, 0);
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                draw(graphics, w as f32, h as f32, scale, settings, finals, partial, hovered);
                GdipDeleteGraphics(graphics);
            }
        }
        if !bitmap.is_null() {
            unsafe { GdipDisposeImage(bitmap as *mut GpImage) };
        }

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (settings.opacity.clamp(0.05, 1.0) * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE { cx: w, cy: h };
        let source = POINT { x: 0, y: 0 };
        unsafe {
            // [Claude] 1.0.8: place, size and picture change together, so a
            // growing overlay never shows a stretched or misplaced frame.
            UpdateLayeredWindow(hwnd, screen, &origin, &size, memory, &source, 0, &blend, ULW_ALPHA);
            SelectObject(memory, previous);
            DeleteObject(dib);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    }

    unsafe fn font_family(name: &str) -> *mut GpFontFamily {
        let mut family = std::ptr::null_mut();
        let wanted = wide(name);
        if unsafe { GdipCreateFontFamilyFromName(wanted.as_ptr(), std::ptr::null_mut(), &mut family) } == GP_OK && !family.is_null() {
            return family;
        }
        let fallback = wide("Segoe UI");
        unsafe { GdipCreateFontFamilyFromName(fallback.as_ptr(), std::ptr::null_mut(), &mut family) };
        family
    }

    unsafe fn fill_rect(graphics: *mut GpGraphics, rect: RectF, color: u32) {
        let mut brush = std::ptr::null_mut();
        unsafe {
            GdipCreateSolidFill(color, &mut brush);
            GdipFillRectangle(graphics, brush as *mut GpBrush, rect.X, rect.Y, rect.Width, rect.Height);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    unsafe fn translate(path: *mut GpPath, dx: f32, dy: f32) {
        let mut matrix = std::ptr::null_mut();
        unsafe {
            GdipCreateMatrix(&mut matrix);
            GdipTranslateMatrix(matrix, dx, dy, MatrixOrderAppend);
            GdipTransformPath(path, matrix);
            GdipDeleteMatrix(matrix);
        }
    }

    /// Builds one text path per line, bottom line first, stacked upwards from the
    /// window's bottom edge. Each line's box hugs its own text.
    #[allow(clippy::too_many_arguments)]
    unsafe fn layout_lines(
        texts: &[(String, [u8; 3])],
        family: *mut GpFontFamily,
        style: i32,
        format: *mut GpStringFormat,
        em: f32,
        spacing_ratio: f32,
        w: f32,
        h: f32,
        scale: f32,
        line_gap: f32,
    ) -> Vec<Line> {
        let line_height = em * spacing_ratio;
        let margin = 10.0 * scale;
        let pad = (em * 0.25).clamp(3.0 * scale, 10.0 * scale);
        let layout_width = (w - 2.0 * margin - 2.0 * pad).max(20.0);
        let gap = line_gap * scale;
        let mut bottom = h - margin;
        let mut lines: Vec<Line> = Vec::new();
        for (text, color) in texts.iter().rev() {
            let mut path = std::ptr::null_mut();
            unsafe { GdipCreatePath(FillModeWinding, &mut path) };
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let layout = RectF { X: margin + pad, Y: 0.0, Width: layout_width, Height: 100_000.0 };
            unsafe { GdipAddPathString(path, utf16.as_ptr(), utf16.len() as i32, family, style, em, &layout, format) };
            let mut bounds = RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 };
            unsafe { GdipGetPathWorldBounds(path, &mut bounds, std::ptr::null(), std::ptr::null()) };
            if bounds.Width <= 0.0 {
                unsafe { GdipDeletePath(path) };
                continue;
            }
            // Rows from the font's line height, so boxes have the same height
            // whatever letters a line holds.
            let rows = ((bounds.Y + bounds.Height) / line_height).ceil().max(1.0);
            let text_height = rows * line_height;
            let top = bottom - pad - text_height;
            unsafe { translate(path, 0.0, top) };
            let rect = RectF { X: bounds.X - pad, Y: top - pad, Width: bounds.Width + 2.0 * pad, Height: text_height + 2.0 * pad };
            lines.push(Line { path, rect, color: *color });
            bottom = rect.Y - gap;
        }
        lines
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw(graphics: *mut GpGraphics, w: f32, h: f32, scale: f32, s: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>, hovered: bool) {
        unsafe { draw_lines(graphics, w, h, scale, s, finals, partial) };
        if !s.locked {
            unsafe { draw_handles(graphics, w, h, scale, hovered) };
        }
    }

    /// [Claude] 1.0.7: the move bar along the top and the resize grip in the
    /// bottom-right corner, drawn over the subtitles so they stay visible.
    unsafe fn draw_handles(graphics: *mut GpGraphics, w: f32, h: f32, scale: f32, hovered: bool) {
        let (bar, grip) = handle_sizes(scale);
        let alpha = if hovered { 0.85 } else { 0.6 };
        let dark = argb([24, 26, 32], alpha);
        let light = argb([200, 204, 214], alpha);
        unsafe {
            fill_rect(graphics, RectF { X: 0.0, Y: 0.0, Width: w, Height: bar }, dark);
            // Three dots in the middle of the bar mark it as a handle.
            let dot = (3.0 * scale).max(2.0);
            for i in -1..=1 {
                let x = w / 2.0 + i as f32 * 3.0 * dot - dot / 2.0;
                fill_rect(graphics, RectF { X: x, Y: (bar - dot) / 2.0, Width: dot, Height: dot }, light);
            }
            fill_rect(graphics, RectF { X: w - grip, Y: h - grip, Width: grip, Height: grip }, dark);
            let inner = grip * 0.35;
            fill_rect(graphics, RectF { X: w - inner - 2.0 * scale, Y: h - inner - 2.0 * scale, Width: inner, Height: inner }, light);
        }
    }

    /// [Claude] 1.0.8: every line laid out at the chosen text size, newest
    /// (bottom) line first. The caller deletes the paths.
    unsafe fn layout_all(w: f32, h: f32, scale: f32, s: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>) -> Vec<Line> {
        let mut texts: Vec<(String, [u8; 3])> = finals.iter().map(|(t, color)| (t.clone(), color.unwrap_or(s.text_color))).collect();
        if let Some(partial) = partial {
            texts.push((partial.to_owned(), s.live_color));
        }

        if texts.is_empty() {
            return Vec::new();
        }

        let family = unsafe { font_family(&s.font_family) };
        if family.is_null() {
            return Vec::new();
        }
        let style = (if s.bold { FontStyleBold } else { 0 }) | (if s.italic { FontStyleItalic } else { 0 });
        let mut format = std::ptr::null_mut();
        unsafe {
            GdipCreateStringFormat(0, 0, &mut format);
            GdipSetStringFormatAlign(
                format,
                match s.align {
                    TextAlign::Left => StringAlignmentNear,
                    TextAlign::Center => StringAlignmentCenter,
                    TextAlign::Right => StringAlignmentFar,
                },
            );
        }
        let mut em_height = 0u16;
        let mut line_spacing = 0u16;
        unsafe {
            GdipGetEmHeight(family, style, &mut em_height);
            GdipGetLineSpacing(family, style, &mut line_spacing);
        }
        let spacing_ratio = if em_height > 0 { line_spacing as f32 / em_height as f32 } else { 1.2 };

        let em = (s.text_size * scale).max(6.0);
        let lines = unsafe { layout_lines(&texts, family, style, format, em, spacing_ratio, w, h, scale, s.line_spacing) };
        unsafe {
            GdipDeleteStringFormat(format);
            GdipDeleteFontFamily(family);
        }
        lines
    }

    unsafe fn draw_lines(graphics: *mut GpGraphics, w: f32, h: f32, scale: f32, s: &OverlaySettings, finals: &[super::ShownLine], partial: Option<&str>) {
        // [Claude] 1.0.8: the text is never shrunk. The window grows to fit the
        // lines; when even the whole screen height is not enough, the oldest
        // lines that reach past the top are left out (the newest always stays).
        let mut lines = unsafe { layout_all(w, h, scale, s, finals, partial) };
        // Unlocked, the lines stay clear of the move bar.
        let bar = if s.locked { 0.0 } else { handle_sizes(scale).0 };
        let top_limit = 10.0 * scale + bar;
        if let Some(cut) = lines.iter().skip(1).position(|l| l.rect.Y < top_limit - 0.5) {
            for line in lines.drain(cut + 1..) {
                unsafe { GdipDeletePath(line.path) };
            }
        }

        let background = argb(s.background_color, s.background_alpha);
        if s.background_alpha > 0.0 {
            match s.background {
                BackgroundStyle::PerLine => {
                    for line in &lines {
                        unsafe { fill_rect(graphics, line.rect, background) };
                    }
                }
                BackgroundStyle::Block => {
                    if !lines.is_empty() {
                        let left = lines.iter().map(|l| l.rect.X).fold(f32::MAX, f32::min);
                        let top = lines.iter().map(|l| l.rect.Y).fold(f32::MAX, f32::min);
                        let right = lines.iter().map(|l| l.rect.X + l.rect.Width).fold(f32::MIN, f32::max);
                        let bottom = lines.iter().map(|l| l.rect.Y + l.rect.Height).fold(f32::MIN, f32::max);
                        unsafe { fill_rect(graphics, RectF { X: left, Y: top, Width: right - left, Height: bottom - top }, background) };
                    }
                }
                BackgroundStyle::None => {}
            }
        }

        let shadow_offset = 2.0 * scale;
        for line in &lines {
            unsafe {
                if s.shadow_alpha > 0.0 {
                    let mut brush = std::ptr::null_mut();
                    GdipCreateSolidFill(argb(s.shadow_color, s.shadow_alpha * s.text_alpha.max(0.2)), &mut brush);
                    translate(line.path, shadow_offset, shadow_offset);
                    GdipFillPath(graphics, brush as *mut GpBrush, line.path);
                    translate(line.path, -shadow_offset, -shadow_offset);
                    GdipDeleteBrush(brush as *mut GpBrush);
                }
                if s.outline_width > 0.0 && s.outline_alpha > 0.0 {
                    let mut pen = std::ptr::null_mut();
                    GdipCreatePen1(argb(s.outline_color, s.outline_alpha), s.outline_width * 2.0 * scale, UnitPixel, &mut pen);
                    GdipSetPenLineJoin(pen, LineJoinRound);
                    GdipDrawPath(graphics, pen, line.path);
                    GdipDeletePen(pen);
                }
                let mut brush = std::ptr::null_mut();
                GdipCreateSolidFill(argb(line.color, s.text_alpha), &mut brush);
                GdipFillPath(graphics, brush as *mut GpBrush, line.path);
                GdipDeleteBrush(brush as *mut GpBrush);
                GdipDeletePath(line.path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the overlay into an off-screen bitmap and writes it as a BMP, so
    /// the look can be checked without opening a window. Run with:
    /// SALIN_OVERLAY_PREVIEW=out.bmp cargo test --release overlay_preview -- --ignored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn overlay_preview() {
        let path = std::env::var("SALIN_OVERLAY_PREVIEW").expect("SALIN_OVERLAY_PREVIEW");
        let mut settings = OverlaySettings::default();
        settings.locked = std::env::var("SALIN_PREVIEW_LOCKED").is_ok();
        if let Ok(style) = std::env::var("SALIN_PREVIEW_STYLE") {
            match style.as_str() {
                "none" => {
                    settings.background = BackgroundStyle::None;
                    settings.text_color = [255, 230, 90];
                    settings.outline_width = 3.0;
                }
                "block" => {
                    settings.background = BackgroundStyle::Block;
                    settings.background_color = [20, 40, 90];
                    settings.background_alpha = 0.45;
                    settings.font_family = "Georgia".to_owned();
                    settings.italic = true;
                    settings.align = TextAlign::Left;
                }
                _ => {}
            }
        }
        let width: i32 = std::env::var("SALIN_PREVIEW_W").ok().and_then(|v| v.parse().ok()).unwrap_or(900);
        let height: i32 = std::env::var("SALIN_PREVIEW_H").ok().and_then(|v| v.parse().ok()).unwrap_or(170);
        let pixels = native::preview(width, height, &settings, &[("Ana: Good evening, and welcome to the news.".to_owned(), Some([255, 138, 128])), ("Heavy rain is expected in the north tonight.".to_owned(), None)], Some("The south stays dry and"));
        // Composite over a checkerboard so transparency is visible.
        let mut bmp = Vec::new();
        let row = (width * 3 + 3) & !3;
        let size = 54 + row * height;
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(size as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&width.to_le_bytes());
        bmp.extend_from_slice(&height.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for y in (0..height).rev() {
            let mut written = 0;
            for x in 0..width {
                let i = ((y * width + x) * 4) as usize;
                let (b, g, r, a) = (pixels[i] as f32, pixels[i + 1] as f32, pixels[i + 2] as f32, pixels[i + 3] as f32 / 255.0);
                let checker = if ((x / 16) + (y / 16)) % 2 == 0 { 235.0 } else { 120.0 };
                for c in [b, g, r] {
                    bmp.push((c + checker * (1.0 - a)).min(255.0) as u8);
                }
                written += 3;
            }
            while written % 4 != 0 {
                bmp.push(0);
                written += 1;
            }
        }
        std::fs::write(path, bmp).unwrap();
    }

    #[test]
    fn shows_only_the_newest_lines() {
        let mut state = OverlayState::default();
        state.settings.max_lines = 2;
        state.push_line("one", None);
        state.push_line("two", None);
        state.push_line("three", Some([1, 2, 3]));
        state.set_partial("four");
        let (finals, partial) = state.visible_lines();
        assert_eq!(finals, vec![("two".to_owned(), None), ("three".to_owned(), Some([1, 2, 3]))]);
        assert_eq!(partial.as_deref(), Some("four"));
    }

    #[test]
    fn final_line_replaces_live_line() {
        let mut state = OverlayState::default();
        state.set_partial("hello wor");
        state.push_line("Hello world.", None);
        let (_, partial) = state.visible_lines();
        assert!(partial.is_none());
    }

    #[test]
    fn old_settings_files_still_load() {
        // 0.1.5 wrote background_box and a usize max_lines.
        let old = r#"{ "enabled": true, "text_size": 36.0, "max_lines": 3, "background_box": false, "locked": true }"#;
        let loaded: OverlaySettings = serde_json::from_str(old).unwrap();
        assert_eq!(loaded.text_size, 36.0);
        assert_eq!(loaded.max_lines, 3);
        assert!(loaded.locked);
        assert_eq!(loaded.font_family, "Segoe UI");
    }
}
