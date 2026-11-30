//! [Claude] 1.0.9: Salin's icon in the system tray.
//!
//! - Minimizing Salin (with **Minimize to the tray** on) takes its button off
//!   the taskbar; only the tray icon is left.
//! - Left-clicking the icon opens a small panel with the **Live translate**
//!   on/off switch and **Show full app**.
//! - Right-clicking it shows one item, **Close**, which quits Salin
//!   completely (translation, overlay, panel, icon).
//!
//! The icon and panel run on their own thread ("salin-tray"); it never waits
//! for the main window. The main window is moved to and from the tray by a
//! second small thread ("salin-window"), because Salin keeps working only while
//! its window is minimized, not hidden: a hidden eframe window stops calling
//! update(), and subtitles would stop. So "in the tray" means minimized with
//! WS_EX_TOOLWINDOW (no taskbar button, not in Alt+Tab).

use eframe::egui;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Live {
    #[default]
    Off,
    Starting,
    On,
    Stopping,
}

/// What the tray shows and what was asked from it. The app writes the first
/// part every frame and takes the requests.
#[derive(Debug, Default)]
pub struct TrayState {
    pub minimize_to_tray: bool,
    pub live: Live,
    /// Start can be pressed (a speech model is installed and not downloading).
    pub can_start: bool,
    /// The status line from the main window, shown under the switch.
    pub status: String,
    /// The icon is in the tray; until it is, Salin keeps its taskbar button.
    pub icon_shown: bool,
    pub toggle_requested: bool,
    pub close_requested: bool,
    /// The icon or panel could not be made; the app shows it once.
    pub problem: Option<String>,
}

pub type SharedTray = Arc<Mutex<TrayState>>;

/// The tray thread and the window mover, started on the first frame.
#[derive(Default)]
pub struct Tray {
    pub shared: SharedTray,
    #[cfg(windows)]
    running: Option<native::Running>,
}

impl Tray {
    pub fn started(&self) -> bool {
        #[cfg(windows)]
        return self.running.is_some();
        #[cfg(not(windows))]
        return true;
    }

    /// main_window is the HWND of Salin's window (0 when unknown: then the
    /// icon and panel work but minimizing keeps the taskbar button).
    pub fn start(&mut self, ctx: egui::Context, main_window: isize) {
        #[cfg(windows)]
        {
            if self.running.is_none() {
                self.running = Some(native::start(self.shared.clone(), ctx, main_window));
            }
        }
        #[cfg(not(windows))]
        let _ = (ctx, main_window);
    }

    /// Removes the icon and ends the tray thread (waits up to a second).
    pub fn shutdown(&mut self) {
        #[cfg(windows)]
        if let Some(running) = self.running.take() {
            running.stop();
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The panel's parts, in points at 100 % scale (multiplied by the display
/// scale when drawn). Drawing and clicking use the same rectangles.
pub mod layout {
    pub const WIDTH: i32 = 280;
    pub const HEIGHT: i32 = 168;
    pub const PAD: i32 = 14;
    /// (left, top, right, bottom)
    pub type Box4 = (i32, i32, i32, i32);
    pub const TITLE: Box4 = (PAD, PAD, WIDTH - PAD, PAD + 22);
    pub const SWITCH: Box4 = (PAD, PAD + 30, WIDTH - PAD, PAD + 30 + 46);
    pub const STATUS: Box4 = (PAD, SWITCH.3 + 6, WIDTH - PAD, SWITCH.3 + 6 + 18);
    pub const SHOW: Box4 = (PAD, HEIGHT - PAD - 30, WIDTH - PAD, HEIGHT - PAD);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Part {
        Switch,
        Show,
    }

    pub fn scaled(b: Box4, scale: f32) -> Box4 {
        let s = |v: i32| (v as f32 * scale).round() as i32;
        (s(b.0), s(b.1), s(b.2), s(b.3))
    }

    pub fn part_at(x: i32, y: i32, scale: f32) -> Option<Part> {
        let inside = |b: Box4| x >= b.0 && x < b.2 && y >= b.1 && y < b.3;
        if inside(scaled(SWITCH, scale)) {
            Some(Part::Switch)
        } else if inside(scaled(SHOW, scale)) {
            Some(Part::Show)
        } else {
            None
        }
    }
}

/// The tray icon's picture: a round badge with two subtitle lines, gold when
/// live translation is on, grey when off. RGBA, size × size, straight alpha.
pub fn icon_pixels(size: u32, lit: bool) -> Vec<u8> {
    let fill: [f32; 3] = if lit { [214.0, 181.0, 105.0] } else { [142.0, 150.0, 164.0] };
    let ink: [f32; 3] = [20.0, 21.0, 24.0];
    let n = size as f32;
    let centre = n / 2.0;
    let radius = n / 2.0 - 0.5;
    // Two bars (subtitle lines): the lower one wider.
    let bar_h = (n * 0.12).max(1.5);
    let bars = [
        (n * 0.30, n * 0.70, n * 0.40),
        (n * 0.22, n * 0.78, n * 0.60),
    ];
    let mut out = vec![0u8; (size * size * 4) as usize];
    let samples = 4;
    for py in 0..size {
        for px in 0..size {
            let (mut cover, mut ink_cover) = (0.0f32, 0.0f32);
            for sy in 0..samples {
                for sx in 0..samples {
                    let x = px as f32 + (sx as f32 + 0.5) / samples as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / samples as f32;
                    let inside = (x - centre).powi(2) + (y - centre).powi(2) <= radius * radius;
                    if inside {
                        cover += 1.0;
                        if bars.iter().any(|&(left, right, top)| x >= left && x <= right && y >= top && y <= top + bar_h) {
                            ink_cover += 1.0;
                        }
                    }
                }
            }
            let total = (samples * samples) as f32;
            let alpha = cover / total;
            let mix = if cover > 0.0 { ink_cover / cover } else { 0.0 };
            let i = ((py * size + px) * 4) as usize;
            for c in 0..3 {
                out[i + c] = (fill[c] * (1.0 - mix) + ink[c] * mix).round() as u8;
            }
            out[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    out
}

/// The text beside the switch.
pub fn switch_label(live: Live) -> &'static str {
    match live {
        Live::Off => "Live translate is off",
        Live::Starting => "Starting…",
        Live::On => "Live translate is on",
        Live::Stopping => "Stopping…",
    }
}

/// What a click on the switch asks for: true when it asks for anything.
/// Off starts (when a model is installed), Starting and On stop, Stopping waits.
pub fn switch_does_something(live: Live, can_start: bool) -> bool {
    match live {
        Live::Off => can_start,
        Live::Starting | Live::On => true,
        Live::Stopping => false,
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN, VK_SPACE};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
        NOTIFYICON_VERSION_4, Shell_NotifyIconGetRect, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const ICON_ID: u32 = 1;
    /// Not in windows-sys: NIN_SELECT | NINF_KEY, and the mouse-left message.
    const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const CALLBACK: u32 = WM_APP + 1;
    const QUIT: u32 = WM_APP + 2;
    const TIMER_ID: usize = 1;
    const MENU_CLOSE: usize = 1;
    /// A click on the icon right after the panel closed (that click is what
    /// closed it) leaves it closed, like Windows' own tray panels.
    const REOPEN_GUARD: Duration = Duration::from_millis(300);

    pub struct Running {
        thread: Option<JoinHandle<()>>,
        tray_window: Arc<AtomicIsize>,
        // Dropping it ends the window mover.
        _mover: Sender<MoverCommand>,
    }

    impl Running {
        pub fn stop(mut self) {
            let hwnd = self.tray_window.load(Ordering::Acquire);
            if hwnd != 0 {
                unsafe { PostMessageW(hwnd as HWND, QUIT, 0, 0) };
            }
            if let Some(thread) = self.thread.take() {
                // The tray thread never waits for the main window, so this ends
                // quickly; the limit is only a safety net.
                let until = Instant::now() + Duration::from_secs(1);
                while !thread.is_finished() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if thread.is_finished() {
                    let _ = thread.join();
                }
            }
        }
    }

    pub enum MoverCommand {
        Show,
    }

    pub fn start(shared: SharedTray, ctx: egui::Context, main_window: isize) -> Running {
        let tray_window = Arc::new(AtomicIsize::new(0));
        let (mover_tx, mover_rx) = mpsc::channel();
        if main_window != 0 {
            let mover_shared = shared.clone();
            let spawned = std::thread::Builder::new().name("salin-window".to_owned()).spawn(move || mover(main_window, mover_shared, mover_rx));
            if let Err(error) = spawned {
                report(&shared, format!("Minimize to the tray is not available: its thread could not start ({error})."));
            }
        }
        let thread_shared = shared.clone();
        let thread_window = tray_window.clone();
        let thread_mover = mover_tx.clone();
        let thread = match std::thread::Builder::new()
            .name("salin-tray".to_owned())
            .spawn(move || unsafe { run(thread_shared, ctx, thread_window, thread_mover) })
        {
            Ok(handle) => Some(handle),
            Err(error) => {
                report(&shared, format!("The tray icon could not start: {error}"));
                None
            }
        };
        Running { thread, tray_window, _mover: mover_tx }
    }

    fn report(shared: &SharedTray, problem: String) {
        if let Ok(mut state) = shared.lock() {
            state.problem = Some(problem);
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    // ---- moving the main window to and from the tray -------------------

    /// Runs beside the UI thread: every 150 ms it looks whether Salin was
    /// minimized and takes its taskbar button away, and it brings the window
    /// back when asked. Its calls into the main window wait for the UI thread
    /// to read its messages; nothing ever waits for this thread.
    fn mover(main_window: isize, shared: SharedTray, commands: Receiver<MoverCommand>) {
        let hwnd = main_window as HWND;
        let mut in_tray = false;
        loop {
            match commands.recv_timeout(Duration::from_millis(150)) {
                Ok(MoverCommand::Show) => {
                    unsafe { bring_back(hwnd, in_tray) };
                    in_tray = false;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if unsafe { IsWindow(hwnd) } == 0 {
                return;
            }
            let (wanted, icon_shown) = shared.lock().map(|s| (s.minimize_to_tray, s.icon_shown)).unwrap_or((false, false));
            let minimized = unsafe { IsIconic(hwnd) } != 0;
            if minimized && wanted && icon_shown && !in_tray {
                unsafe { to_tray(hwnd) };
                in_tray = true;
            } else if in_tray && (!minimized || !wanted || !icon_shown) {
                // Restored some other way, the setting was turned off, or the
                // icon went away: give the taskbar button back.
                unsafe { taskbar_button(hwnd, true, minimized) };
                in_tray = false;
            }
        }
    }

    unsafe fn set_toolwindow(hwnd: HWND, on: bool) {
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let next = if on { (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize) } else { ex & !(WS_EX_TOOLWINDOW as isize) };
        if next != ex {
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next) };
        }
    }

    /// Minimized, without a taskbar button. The taskbar only notices the
    /// style when the window is shown again, hence hide, change, show.
    unsafe fn to_tray(hwnd: HWND) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
            set_toolwindow(hwnd, true);
            ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        }
    }

    unsafe fn taskbar_button(hwnd: HWND, on: bool, minimized: bool) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
            set_toolwindow(hwnd, !on);
            ShowWindow(hwnd, if minimized { SW_SHOWMINNOACTIVE } else { SW_SHOWNA });
        }
    }

    /// "Show full app": back on the taskbar, restored (maximized again if it
    /// was) and in front. Salin's own panel is in front at this moment, so
    /// Windows lets it hand the focus over.
    unsafe fn bring_back(hwnd: HWND, in_tray: bool) {
        unsafe {
            if in_tray {
                ShowWindow(hwnd, SW_HIDE);
                set_toolwindow(hwnd, false);
                ShowWindow(hwnd, SW_RESTORE);
            } else if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else {
                ShowWindow(hwnd, SW_SHOW);
            }
            SetForegroundWindow(hwnd);
        }
    }

    // ---- the tray thread: icon, panel and menu --------------------------

    thread_local! {
        static SHARED: RefCell<Option<SharedTray>> = const { RefCell::new(None) };
        static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
        static MOVER: RefCell<Option<Sender<MoverCommand>>> = const { RefCell::new(None) };
        static TRAY: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
        static PANEL: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
        static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
        static ICON: Cell<HICON> = const { Cell::new(std::ptr::null_mut()) };
        static SHOWN_LIT: Cell<Option<bool>> = const { Cell::new(None) };
        static SHOWN_TIP: RefCell<String> = const { RefCell::new(String::new()) };
        static PANEL_SIGNATURE: RefCell<String> = const { RefCell::new(String::new()) };
        static PANEL_CLOSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
        static HOVER: Cell<Option<layout::Part>> = const { Cell::new(None) };
        static PRESSED: Cell<Option<layout::Part>> = const { Cell::new(None) };
        static SCALE: Cell<f32> = const { Cell::new(1.0) };
    }

    fn shared() -> Option<SharedTray> {
        SHARED.with(|cell| cell.borrow().clone())
    }

    fn wake_app() {
        CTX.with(|cell| {
            if let Some(ctx) = cell.borrow().as_ref() {
                ctx.request_repaint();
            }
        });
    }

    /// (live, can_start, status)
    fn snapshot() -> (Live, bool, String) {
        shared()
            .and_then(|s| s.lock().ok().map(|state| (state.live, state.can_start, state.status.clone())))
            .unwrap_or((Live::Off, false, String::new()))
    }

    unsafe fn run(shared_state: SharedTray, ctx: egui::Context, tray_window: Arc<AtomicIsize>, mover: Sender<MoverCommand>) {
        SHARED.with(|cell| *cell.borrow_mut() = Some(shared_state.clone()));
        CTX.with(|cell| *cell.borrow_mut() = Some(ctx));
        MOVER.with(|cell| *cell.borrow_mut() = Some(mover));
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };

        let tray_class = wide("SalinTray");
        let panel_class = wide("SalinTrayPanel");
        let mut class: WNDCLASSEXW = unsafe { std::mem::zeroed() };
        class.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        class.hInstance = instance;
        class.lpfnWndProc = Some(tray_proc);
        class.lpszClassName = tray_class.as_ptr();
        unsafe { RegisterClassExW(&class) };
        class.lpfnWndProc = Some(panel_proc);
        class.lpszClassName = panel_class.as_ptr();
        class.hCursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
        unsafe { RegisterClassExW(&class) };

        // A hidden top-level window (not message-only: only top-level windows
        // hear "TaskbarCreated" when Explorer restarts).
        let title = wide("Salin tray");
        let tray = unsafe { CreateWindowExW(0, tray_class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null()) };
        if tray.is_null() {
            report(&shared_state, "The tray icon could not be made (its window was refused).".to_owned());
            return;
        }
        TRAY.with(|cell| cell.set(tray));
        tray_window.store(tray as isize, Ordering::Release);
        let panel_title = wide("Salin");
        let panel = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                panel_class.as_ptr(),
                panel_title.as_ptr(),
                WS_POPUP,
                0,
                0,
                layout::WIDTH,
                layout::HEIGHT,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if panel.is_null() {
            report(&shared_state, "The tray panel could not be made, so left-clicking the tray icon shows Salin instead.".to_owned());
        }
        PANEL.with(|cell| cell.set(panel));
        let message_name = wide("TaskbarCreated");
        TASKBAR_CREATED.with(|cell| cell.set(unsafe { RegisterWindowMessageW(message_name.as_ptr()) }));

        unsafe { add_icon() };
        unsafe { SetTimer(tray, TIMER_ID, 150, None) };

        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let icon = ICON.with(|cell| cell.replace(std::ptr::null_mut()));
        if !icon.is_null() {
            unsafe { DestroyIcon(icon) };
        }
    }

    fn icon_data() -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = TRAY.with(|cell| cell.get());
        data.uID = ICON_ID;
        data
    }

    fn tip_text(live: Live) -> String {
        match live {
            Live::Off => "Salin · Live translate off".to_owned(),
            Live::Starting => "Salin · Starting…".to_owned(),
            Live::On => "Salin · Live translate on".to_owned(),
            Live::Stopping => "Salin · Stopping…".to_owned(),
        }
    }

    unsafe fn make_icon(lit: bool) -> HICON {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
        let pixels = icon_pixels(size as u32, lit);
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB as _;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = unsafe { CreateDIBSection(std::ptr::null_mut(), &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
        if color.is_null() || bits.is_null() {
            return std::ptr::null_mut();
        }
        let dest = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, pixels.len()) };
        for (d, s) in dest.chunks_exact_mut(4).zip(pixels.chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let mask_bits = vec![0u8; ((size as usize + 15) / 16 * 2) * size as usize];
        let mask = unsafe { CreateBitmap(size, size, 1, 1, mask_bits.as_ptr() as _) };
        let icon_info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = unsafe { CreateIconIndirect(&icon_info) };
        unsafe {
            DeleteObject(color as _);
            DeleteObject(mask as _);
        }
        icon
    }

    fn fill_tip(data: &mut NOTIFYICONDATAW, tip: &str) {
        for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127).chain(std::iter::once(0))) {
            *slot = unit;
        }
    }

    /// Adds the icon (again after Explorer restarted).
    unsafe fn add_icon() {
        let (live, _, _) = snapshot();
        let lit = matches!(live, Live::On | Live::Starting);
        let icon = unsafe { make_icon(lit) };
        let old = ICON.with(|cell| cell.replace(icon));
        let mut data = icon_data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = if icon.is_null() { unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } } else { icon };
        let tip = tip_text(live);
        fill_tip(&mut data, &tip);
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
        if added {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
        }
        if !old.is_null() {
            unsafe { DestroyIcon(old) };
        }
        SHOWN_LIT.with(|cell| cell.set(Some(lit)));
        SHOWN_TIP.with(|cell| *cell.borrow_mut() = tip);
        if let Some(s) = shared() {
            if let Ok(mut state) = s.lock() {
                state.icon_shown = added;
                if !added {
                    state.problem = Some("The tray icon could not be added, so minimizing keeps Salin on the taskbar.".to_owned());
                }
            }
        }
    }

    /// Follows the live state: picture and tooltip.
    unsafe fn refresh_icon() {
        let (live, _, _) = snapshot();
        let lit = matches!(live, Live::On | Live::Starting);
        let tip = tip_text(live);
        let same_tip = SHOWN_TIP.with(|cell| *cell.borrow() == tip);
        if SHOWN_LIT.with(|cell| cell.get()) == Some(lit) && same_tip {
            return;
        }
        let mut data = icon_data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        if SHOWN_LIT.with(|cell| cell.get()) != Some(lit) {
            let icon = unsafe { make_icon(lit) };
            if !icon.is_null() {
                data.uFlags |= NIF_ICON;
                data.hIcon = icon;
                let old = ICON.with(|cell| cell.replace(icon));
                if !old.is_null() {
                    unsafe { DestroyIcon(old) };
                }
            }
        }
        fill_tip(&mut data, &tip);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        SHOWN_LIT.with(|cell| cell.set(Some(lit)));
        SHOWN_TIP.with(|cell| *cell.borrow_mut() = tip);
    }

    fn show_full_app() {
        MOVER.with(|cell| {
            if let Some(mover) = cell.borrow().as_ref() {
                let _ = mover.send(MoverCommand::Show);
            }
        });
    }

    unsafe extern "system" fn tray_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if message != 0 && message == TASKBAR_CREATED.with(|cell| cell.get()) {
            unsafe { add_icon() };
            return 0;
        }
        match message {
            CALLBACK => {
                let event = (lparam & 0xFFFF) as u32;
                if event == NIN_SELECT || event == NIN_KEYSELECT {
                    unsafe { toggle_panel() };
                } else if event == WM_CONTEXTMENU {
                    let x = (wparam & 0xFFFF) as i16 as i32;
                    let y = ((wparam >> 16) & 0xFFFF) as i16 as i32;
                    unsafe { close_menu(hwnd, x, y) };
                }
                0
            }
            WM_TIMER => {
                unsafe { refresh_icon() };
                let panel = PANEL.with(|cell| cell.get());
                if !panel.is_null() && unsafe { IsWindowVisible(panel) } != 0 {
                    let (live, can_start, status) = snapshot();
                    let signature = format!("{live:?}{can_start}{status}");
                    let changed = PANEL_SIGNATURE.with(|cell| {
                        let mut last = cell.borrow_mut();
                        let changed = *last != signature;
                        *last = signature;
                        changed
                    });
                    if changed {
                        unsafe { InvalidateRect(panel, std::ptr::null(), 0) };
                    }
                }
                0
            }
            QUIT => {
                let data = icon_data();
                unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
                if let Some(s) = shared() {
                    if let Ok(mut state) = s.lock() {
                        state.icon_shown = false;
                    }
                }
                let panel = PANEL.with(|cell| cell.replace(std::ptr::null_mut()));
                if !panel.is_null() {
                    unsafe { DestroyWindow(panel) };
                }
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Right-click: one item, Close, which quits Salin.
    unsafe fn close_menu(hwnd: HWND, x: i32, y: i32) {
        unsafe {
            let panel = PANEL.with(|cell| cell.get());
            if !panel.is_null() {
                ShowWindow(panel, SW_HIDE);
            }
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let text = wide("Close");
            AppendMenuW(menu, MF_STRING, MENU_CLOSE, text.as_ptr());
            // Without this the menu would not close when clicking elsewhere.
            SetForegroundWindow(hwnd);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | menu_alignment();
            let chosen = TrackPopupMenuEx(menu, flags, x, y, hwnd, std::ptr::null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            if chosen as usize == MENU_CLOSE {
                if let Some(s) = shared() {
                    if let Ok(mut state) = s.lock() {
                        state.close_requested = true;
                    }
                }
                wake_app();
            }
        }
    }

    fn menu_alignment() -> u32 {
        let right = unsafe { GetSystemMetrics(SM_MENUDROPALIGNMENT) } != 0;
        if right { TPM_RIGHTALIGN } else { TPM_LEFTALIGN }
    }

    unsafe fn toggle_panel() {
        let panel = PANEL.with(|cell| cell.get());
        if panel.is_null() {
            show_full_app();
            return;
        }
        if unsafe { IsWindowVisible(panel) } != 0 {
            unsafe { ShowWindow(panel, SW_HIDE) };
            return;
        }
        if PANEL_CLOSED_AT.with(|cell| cell.get()).is_some_and(|at| at.elapsed() < REOPEN_GUARD) {
            return;
        }
        unsafe { open_panel(panel) };
    }

    /// Opens the panel beside the tray icon, on the taskbar's side, inside
    /// the work area of the icon's monitor, at that monitor's scale.
    unsafe fn open_panel(panel: HWND) {
        unsafe {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: TRAY.with(|cell| cell.get()),
                uID: ICON_ID,
                guidItem: std::mem::zeroed(),
            };
            let mut icon = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if Shell_NotifyIconGetRect(&id, &mut icon) != 0 {
                let mut point = POINT { x: 0, y: 0 };
                GetCursorPos(&mut point);
                icon = RECT { left: point.x, top: point.y, right: point.x + 1, bottom: point.y + 1 };
            }
            let centre = POINT { x: (icon.left + icon.right) / 2, y: (icon.top + icon.bottom) / 2 };
            let monitor = MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(monitor, &mut info);
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 {
                dpi_x = 96;
            }
            let scale = dpi_x.max(96) as f32 / 96.0;
            SCALE.with(|cell| cell.set(scale));
            let w = (layout::WIDTH as f32 * scale).round() as i32;
            let h = (layout::HEIGHT as f32 * scale).round() as i32;
            let gap = (12.0 * scale) as i32;
            let (x, y) = panel_place(info.rcMonitor, info.rcWork, icon, w, h, gap);
            HOVER.with(|cell| cell.set(None));
            PRESSED.with(|cell| cell.set(None));
            PANEL_SIGNATURE.with(|cell| cell.borrow_mut().clear());
            SetWindowPos(panel, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            SetForegroundWindow(panel);
            InvalidateRect(panel, std::ptr::null(), 0);
        }
    }

    pub(super) fn panel_place(monitor: RECT, work: RECT, icon: RECT, w: i32, h: i32, gap: i32) -> (i32, i32) {
        let clamp_x = |x: i32| x.clamp(work.left + gap, (work.right - w - gap).max(work.left + gap));
        let clamp_y = |y: i32| y.clamp(work.top + gap, (work.bottom - h - gap).max(work.top + gap));
        let centre_x = (icon.left + icon.right) / 2 - w / 2;
        let centre_y = (icon.top + icon.bottom) / 2 - h / 2;
        if work.bottom < monitor.bottom {
            (clamp_x(centre_x), work.bottom - h - gap)
        } else if work.top > monitor.top {
            (clamp_x(centre_x), work.top + gap)
        } else if work.left > monitor.left {
            (work.left + gap, clamp_y(centre_y))
        } else if work.right < monitor.right {
            (work.right - w - gap, clamp_y(centre_y))
        } else {
            // A taskbar that hides itself: just above the icon.
            (clamp_x(centre_x), clamp_y(icon.top - h - gap))
        }
    }

    fn rgb(r: u8, g: u8, b: u8) -> u32 {
        r as u32 | (g as u32) << 8 | (b as u32) << 16
    }

    unsafe fn click(part: layout::Part) {
        let panel = PANEL.with(|cell| cell.get());
        match part {
            layout::Part::Switch => {
                let mut asked = false;
                if let Some(s) = shared() {
                    if let Ok(mut state) = s.lock() {
                        if switch_does_something(state.live, state.can_start) {
                            state.toggle_requested = true;
                            asked = true;
                        }
                    }
                }
                if asked {
                    wake_app();
                }
                unsafe { InvalidateRect(panel, std::ptr::null(), 0) };
            }
            layout::Part::Show => {
                // The panel stays in front until Salin's window takes the
                // focus (Windows only lets the front app hand it over); it
                // then closes by itself.
                show_full_app();
            }
        }
    }

    unsafe extern "system" fn panel_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let scale = SCALE.with(|cell| cell.get());
        let local = |lparam: LPARAM| ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        match message {
            WM_ACTIVATE => {
                if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                    PANEL_CLOSED_AT.with(|cell| cell.set(Some(Instant::now())));
                }
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = local(lparam);
                let part = layout::part_at(x, y, scale);
                if HOVER.with(|cell| cell.replace(part)) != part {
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
                let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                unsafe { TrackMouseEvent(&mut track) };
                0
            }
            WM_MOUSELEAVE => {
                if HOVER.with(|cell| cell.replace(None)).is_some() {
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
                0
            }
            WM_LBUTTONDOWN => {
                let (x, y) = local(lparam);
                PRESSED.with(|cell| cell.set(layout::part_at(x, y, scale)));
                unsafe { SetCapture(hwnd) };
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                0
            }
            WM_LBUTTONUP => {
                let (x, y) = local(lparam);
                let pressed = PRESSED.with(|cell| cell.replace(None));
                unsafe { ReleaseCapture() };
                let part = layout::part_at(x, y, scale);
                if pressed.is_some() && pressed == part {
                    unsafe { click(part.unwrap()) };
                }
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                0
            }
            WM_KEYDOWN => {
                let key = wparam as u16;
                if key == VK_ESCAPE {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                } else if key == VK_SPACE || key == VK_RETURN {
                    unsafe { click(layout::Part::Switch) };
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = unsafe { std::mem::zeroed() };
                let dc = unsafe { BeginPaint(hwnd, &mut paint) };
                unsafe { draw_panel(hwnd, dc, scale) };
                unsafe { EndPaint(hwnd, &paint) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    fn to_rect(b: layout::Box4) -> RECT {
        RECT { left: b.0, top: b.1, right: b.2, bottom: b.3 }
    }

    unsafe fn draw_panel(hwnd: HWND, target: HDC, scale: f32) {
        unsafe {
            let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(hwnd, &mut client);
            let (w, h) = (client.right, client.bottom);
            let dc = CreateCompatibleDC(target);
            let bitmap = CreateCompatibleBitmap(target, w, h);
            let old_bitmap = SelectObject(dc, bitmap as _);
            let (live, can_start, status) = snapshot();
            let hover = HOVER.with(|cell| cell.get());
            let pressed = PRESSED.with(|cell| cell.get());

            // Salin's colours (theme.rs).
            let panel_fill = rgb(25, 28, 35);
            let edge = rgb(72, 78, 90);
            let text = rgb(224, 228, 236);
            let muted = rgb(142, 150, 164);
            let accent = rgb(214, 181, 105);
            let button = rgb(64, 67, 76);
            let button_hover = rgb(82, 86, 97);
            let button_down = rgb(50, 52, 59);
            let field = rgb(12, 13, 16);

            let fill = |rect: &RECT, color: u32| {
                let brush = CreateSolidBrush(color);
                FillRect(dc, rect, brush);
                DeleteObject(brush as _);
            };
            fill(&client, panel_fill);
            let frame_brush = CreateSolidBrush(edge);
            FrameRect(dc, &client, frame_brush);
            DeleteObject(frame_brush as _);

            let face = wide("Segoe UI");
            let font = |size: f32, bold: bool| CreateFontW(-((size * scale).round() as i32), 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, CLEARTYPE_QUALITY as _, 0, face.as_ptr());
            let title_font = font(15.0, true);
            let body_font = font(12.0, false);
            let switch_font = font(13.0, true);
            let small_font = font(11.0, false);
            SetBkMode(dc, TRANSPARENT as _);
            let write = |s: &str, rect: RECT, font_handle: HFONT, color: u32, flags: u32| {
                let old = SelectObject(dc, font_handle as _);
                SetTextColor(dc, color);
                let units: Vec<u16> = s.encode_utf16().collect();
                let mut r = rect;
                DrawTextW(dc, units.as_ptr(), units.len() as i32, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
                SelectObject(dc, old);
            };

            // Title row: "Salin" and LIVE / OFF on the right.
            let title = to_rect(layout::scaled(layout::TITLE, scale));
            write("Salin", title, title_font, text, DT_LEFT);
            let (tag, tag_color) = match live {
                Live::On => ("LIVE", accent),
                Live::Starting | Live::Stopping => ("…", muted),
                Live::Off => ("OFF", muted),
            };
            write(tag, title, small_font, tag_color, DT_RIGHT);

            // The switch row: the whole row is the button.
            let enabled = switch_does_something(live, can_start);
            let row = to_rect(layout::scaled(layout::SWITCH, scale));
            let row_fill = if !enabled { field } else if pressed == Some(layout::Part::Switch) { button_down } else if hover == Some(layout::Part::Switch) { button_hover } else { button };
            fill(&row, row_fill);
            let pad = (12.0 * scale) as i32;
            let pill_w = (40.0 * scale) as i32;
            let pill_h = (22.0 * scale) as i32;
            let pill = RECT { left: row.right - pad - pill_w, top: (row.top + row.bottom - pill_h) / 2, right: row.right - pad, bottom: (row.top + row.bottom + pill_h) / 2 };
            let on_side = matches!(live, Live::On | Live::Starting);
            let pill_color = if on_side { accent } else { rgb(100, 104, 116) };
            let null_pen = GetStockObject(NULL_PEN);
            let old_pen = SelectObject(dc, null_pen);
            let pill_brush = CreateSolidBrush(pill_color);
            let old_brush = SelectObject(dc, pill_brush as _);
            RoundRect(dc, pill.left, pill.top, pill.right + 1, pill.bottom + 1, pill_h, pill_h);
            let knob_brush = CreateSolidBrush(if on_side { rgb(20, 21, 24) } else { text });
            SelectObject(dc, knob_brush as _);
            let inset = (3.0 * scale) as i32;
            let knob = pill_h - 2 * inset;
            let knob_left = if on_side { pill.right - inset - knob } else { pill.left + inset };
            Ellipse(dc, knob_left, pill.top + inset, knob_left + knob + 1, pill.top + inset + knob + 1);
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            DeleteObject(pill_brush as _);
            DeleteObject(knob_brush as _);
            let label_rect = RECT { left: row.left + pad, top: row.top, right: pill.left - pad, bottom: row.bottom };
            write(switch_label(live), label_rect, switch_font, if enabled || live == Live::Stopping { text } else { muted }, DT_LEFT);

            // Status under the switch.
            let status_line = if !can_start && live == Live::Off { if status.is_empty() { "Install a speech model in Salin first".to_owned() } else { status } } else { status };
            write(&status_line, to_rect(layout::scaled(layout::STATUS, scale)), body_font, muted, DT_LEFT);

            // Show full app.
            let show = to_rect(layout::scaled(layout::SHOW, scale));
            let show_fill = if pressed == Some(layout::Part::Show) { button_down } else if hover == Some(layout::Part::Show) { button_hover } else { button };
            fill(&show, show_fill);
            write("Show full app", show, body_font, text, DT_CENTER);

            BitBlt(target, 0, 0, w, h, dc, 0, 0, SRCCOPY);
            SelectObject(dc, old_bitmap);
            DeleteObject(bitmap as _);
            for f in [title_font, body_font, switch_font, small_font] {
                DeleteObject(f as _);
            }
            DeleteDC(dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_parts_do_not_overlap_and_fit() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let w = (layout::WIDTH as f32 * scale).round() as i32;
            let h = (layout::HEIGHT as f32 * scale).round() as i32;
            let parts = [layout::TITLE, layout::SWITCH, layout::STATUS, layout::SHOW].map(|b| layout::scaled(b, scale));
            for b in parts {
                assert!(b.0 >= 0 && b.1 >= 0 && b.2 <= w && b.3 <= h, "{b:?} outside {w}x{h} at {scale}");
            }
            for pair in parts.windows(2) {
                assert!(pair[0].3 <= pair[1].1, "{:?} overlaps {:?}", pair[0], pair[1]);
            }
            let s = layout::scaled(layout::SWITCH, scale);
            assert_eq!(layout::part_at((s.0 + s.2) / 2, (s.1 + s.3) / 2, scale), Some(layout::Part::Switch));
            let b = layout::scaled(layout::SHOW, scale);
            assert_eq!(layout::part_at((b.0 + b.2) / 2, (b.1 + b.3) / 2, scale), Some(layout::Part::Show));
            let t = layout::scaled(layout::TITLE, scale);
            assert_eq!(layout::part_at((t.0 + t.2) / 2, (t.1 + t.3) / 2, scale), None);
        }
    }

    #[test]
    fn icon_is_round_and_changes_with_live() {
        for size in [16, 20, 24, 32] {
            let off = icon_pixels(size, false);
            let on = icon_pixels(size, true);
            assert_eq!(off.len(), (size * size * 4) as usize);
            // Corners see-through, centre solid.
            assert_eq!(off[3], 0);
            let centre = (((size / 2) * size + size / 2) * 4) as usize;
            assert_eq!(off[centre + 3], 255);
            assert_ne!(off, on);
        }
    }

    #[test]
    fn switch_asks_only_when_it_can() {
        assert!(switch_does_something(Live::Off, true));
        assert!(!switch_does_something(Live::Off, false));
        assert!(switch_does_something(Live::Starting, false));
        assert!(switch_does_something(Live::On, true));
        assert!(!switch_does_something(Live::Stopping, true));
    }

    #[cfg(windows)]
    #[test]
    fn panel_sits_on_the_taskbar_side_inside_the_work_area() {
        use windows_sys::Win32::Foundation::RECT;
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let monitor = r(0, 0, 1920, 1080);
        let (w, h, gap) = (280, 168, 12);
        // Taskbar at the bottom, icon near the right.
        let (x, y) = native::panel_place(monitor, r(0, 0, 1920, 1032), r(1800, 1040, 1824, 1064), w, h, gap);
        assert_eq!(y, 1032 - h - gap);
        assert!(x + w <= 1920 - gap && x >= gap);
        // Taskbar on the left.
        let (x, y) = native::panel_place(monitor, r(62, 0, 1920, 1080), r(10, 1000, 34, 1024), w, h, gap);
        assert_eq!(x, 62 + gap);
        assert!(y + h <= 1080 - gap);
        // Taskbar at the top.
        let (_, y) = native::panel_place(monitor, r(0, 48, 1920, 1080), r(1800, 10, 1824, 34), w, h, gap);
        assert_eq!(y, 48 + gap);
        // Hidden taskbar: above the icon, on screen.
        let (x, y) = native::panel_place(monitor, monitor, r(1890, 1060, 1914, 1080), w, h, gap);
        assert!(y + h <= 1060 && x + w <= 1920 - gap);
    }
}
