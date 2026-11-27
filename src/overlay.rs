use eframe::egui::{self, Align, Color32, Layout, Pos2, ResizeDirection, RichText, Sense, Stroke, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_SIZE: Vec2 = Vec2::new(1100.0, 190.0);
const WINDOW_TITLE: &str = "Salin subtitles";
/// Pixels of exactly this colour are made invisible and click-through by
/// Windows (layered window colour key). OpenGL window transparency does not
/// work reliably on Windows, so the overlay is cleared with this colour.
/// It is nearly black, so anti-aliased edges next to it stay dark.
pub const TRANSPARENT_KEY: Color32 = Color32::from_rgb(1, 1, 1);
const PANEL_DARK: Color32 = Color32::from_rgb(16, 17, 21);
const EDGE: Color32 = Color32::from_rgb(120, 124, 135);

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    pub enabled: bool,
    pub text_size: f32,
    pub max_lines: usize,
    /// Locked: clicks go through to the video underneath. Unlocked: the
    /// overlay shows a frame and can be dragged.
    pub locked: bool,
    /// Dark box behind each line; off draws an outline around the text.
    pub background_box: bool,
    pub hold_seconds: f32,
    pub show_live_line: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            text_size: 30.0,
            max_lines: 2,
            locked: false,
            background_box: true,
            hold_seconds: 7.0,
            show_live_line: true,
        }
    }
}

#[derive(Default)]
pub struct OverlayState {
    pub settings: OverlaySettings,
    lines: VecDeque<(String, Instant)>,
    partial: String,
    closed_by_user: bool,
    /// Where the overlay window is now (screen points), read from the
    /// window itself so moves and resizes are remembered.
    pub position: Option<Pos2>,
    pub size: Option<Vec2>,
}

pub type SharedOverlay = Arc<Mutex<OverlayState>>;

impl OverlayState {
    pub fn with_settings(settings: OverlaySettings) -> Self {
        Self { settings, ..Self::default() }
    }

    pub fn push_line(&mut self, text: &str) {
        self.lines.push_back((text.to_owned(), Instant::now()));
        while self.lines.len() > 6 {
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

    fn visible_lines(&self) -> (Vec<String>, Option<String>) {
        let hold = Duration::from_secs_f32(self.settings.hold_seconds.max(1.0));
        let recent: Vec<String> = self
            .lines
            .iter()
            .filter(|(_, at)| at.elapsed() <= hold)
            .map(|(text, _)| text.clone())
            .collect();
        let keep = self.settings.max_lines.max(1);
        let finals = recent[recent.len().saturating_sub(keep)..].to_vec();
        let partial = (self.settings.show_live_line && !self.partial.trim().is_empty()).then(|| self.partial.clone());
        (finals, partial)
    }
}

pub fn show(ctx: &egui::Context, shared: &SharedOverlay, position: Pos2, size: Vec2) {
    let settings = match shared.lock() {
        Ok(state) => state.settings,
        Err(_) => return,
    };
    if !settings.enabled {
        return;
    }
    let builder = ViewportBuilder::default()
        .with_title(WINDOW_TITLE)
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(true)
        .with_inner_size(size)
        .with_min_inner_size([320.0, 60.0])
        .with_position(position)
        .with_mouse_passthrough(settings.locked);
    let shared = shared.clone();
    ctx.show_viewport_deferred(ViewportId::from_hash_of("salin_subtitle_overlay"), builder, move |ctx, _class| {
        draw(ctx, &shared);
    });
}

fn draw(ctx: &egui::Context, shared: &SharedOverlay) {
    let Ok(mut state) = shared.lock() else { return };
    if ctx.input(|input| input.viewport().close_requested()) {
        state.settings.enabled = false;
        state.closed_by_user = true;
        return;
    }
    let settings = state.settings;
    let (finals, partial) = state.visible_lines();
    let (outer, inner) = ctx.input(|input| (input.viewport().outer_rect, input.viewport().inner_rect));
    if let Some(outer) = outer {
        state.position = Some(outer.min);
    }
    if let Some(inner) = inner {
        state.size = Some(inner.size());
    }
    drop(state);

    #[cfg(windows)]
    windows_color_key::ensure(WINDOW_TITLE);

    egui::CentralPanel::default()
        .frame(egui::Frame::none().fill(TRANSPARENT_KEY))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            if !settings.locked {
                // Only painted pixels catch the mouse, so the move bar, the
                // border and the resize grip are solid.
                ui.painter().rect_stroke(full.shrink(1.0), 0.0, Stroke::new(2.0, EDGE));
                let bar = egui::Rect::from_min_size(full.min, Vec2::new(full.width(), 22.0));
                ui.painter().rect_filled(bar, 0.0, PANEL_DARK);
                ui.painter().text(
                    bar.left_center() + Vec2::new(8.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "Salin subtitles · drag this bar to move · drag the corner to resize · lock in Settings",
                    egui::FontId::proportional(11.0),
                    Color32::from_rgb(190, 195, 205),
                );
                let bar_response = ui.interact(bar, ui.id().with("salin_overlay_move"), Sense::click_and_drag());
                if bar_response.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                let grip = egui::Rect::from_min_max(full.max - Vec2::splat(18.0), full.max);
                ui.painter().rect_filled(grip, 0.0, EDGE);
                let grip_response = ui.interact(grip, ui.id().with("salin_overlay_resize"), Sense::click_and_drag());
                if grip_response.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(ResizeDirection::SouthEast));
                }
            }

            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                ui.add_space(8.0);
                if let Some(partial) = &partial {
                    subtitle_line(ui, partial, settings.text_size, Color32::from_rgb(200, 205, 214), settings.background_box);
                }
                for line in finals.iter().rev() {
                    subtitle_line(ui, line, settings.text_size, Color32::WHITE, settings.background_box);
                }
            });
        });
    ctx.request_repaint_after(Duration::from_millis(100));
}

fn subtitle_line(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, background_box: bool) {
    let rich = RichText::new(text).size(size).color(color).strong();
    if background_box {
        egui::Frame::none()
            .fill(PANEL_DARK)
            .inner_margin(egui::Margin::symmetric(12.0, 3.0))
            .show(ui, |ui| {
                ui.add(egui::Label::new(rich).wrap());
            });
    } else {
        // Outline: draw the wrapped text in black around the real text.
        let width = (ui.available_width() - 24.0).max(50.0);
        let galley = ui.painter().layout(text.to_owned(), egui::FontId::proportional(size), color, width);
        let (rect, _) = ui.allocate_exact_size(galley.size() + Vec2::new(8.0, 6.0), Sense::hover());
        let origin = rect.min + Vec2::new(4.0, 3.0);
        let outline = ui.painter().layout(text.to_owned(), egui::FontId::proportional(size), Color32::BLACK, width);
        for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, -1.5), (-1.5, 1.5), (1.5, 1.5)] {
            ui.painter().galley(origin + Vec2::new(dx, dy), outline.clone(), Color32::BLACK);
        }
        ui.painter().galley(origin, galley, color);
    }
    ui.add_space(3.0);
}

#[cfg(windows)]
mod windows_color_key {
    use super::TRANSPARENT_KEY;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GWL_EXSTYLE, GetWindowLongPtrW, LWA_COLORKEY, SetLayeredWindowAttributes, SetWindowLongPtrW,
        WS_EX_LAYERED,
    };

    /// Makes TRANSPARENT_KEY pixels of the overlay invisible. Re-applied when
    /// the window style changes (winit rewrites it when click-through is
    /// toggled).
    pub fn ensure(title: &str) {
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
            if hwnd.is_null() {
                return;
            }
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if style & WS_EX_LAYERED as isize == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
            }
            let key = TRANSPARENT_KEY.r() as u32 | (TRANSPARENT_KEY.g() as u32) << 8 | (TRANSPARENT_KEY.b() as u32) << 16;
            SetLayeredWindowAttributes(hwnd, key, 255, LWA_COLORKEY);
        }
    }
}

/// True when a window at this position and size would be at least partly on
/// a connected monitor (it may be off-screen after a monitor was unplugged).
pub fn is_on_screen(position: Pos2, size: Vec2, monitor: Option<Vec2>) -> bool {
    #[cfg(windows)]
    {
        let _ = monitor;
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
        // The move bar along the top must be reachable.
        let rect = RECT {
            left: position.x as i32,
            top: position.y as i32,
            right: (position.x + size.x) as i32,
            bottom: (position.y + 22.0) as i32,
        };
        !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_null()
    }
    #[cfg(not(windows))]
    {
        let monitor = monitor.unwrap_or(Vec2::new(1920.0, 1080.0));
        position.x + size.x > 0.0 && position.y >= 0.0 && position.x < monitor.x && position.y < monitor.y
    }
}

/// Bottom-centre of the monitor, above the taskbar and a typical video
/// player's control bar.
pub fn default_position(monitor: Option<Vec2>) -> Pos2 {
    let monitor = monitor.unwrap_or(Vec2::new(1920.0, 1080.0));
    Pos2::new(
        ((monitor.x - DEFAULT_SIZE.x) / 2.0).max(0.0),
        (monitor.y - DEFAULT_SIZE.y - 140.0).max(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_the_newest_lines() {
        let mut state = OverlayState::default();
        state.settings.max_lines = 2;
        state.push_line("one");
        state.push_line("two");
        state.push_line("three");
        state.set_partial("four");
        let (finals, partial) = state.visible_lines();
        assert_eq!(finals, vec!["two".to_owned(), "three".to_owned()]);
        assert_eq!(partial.as_deref(), Some("four"));
    }

    #[test]
    fn final_line_replaces_live_line() {
        let mut state = OverlayState::default();
        state.set_partial("hello wor");
        state.push_line("Hello world.");
        let (_, partial) = state.visible_lines();
        assert!(partial.is_none());
    }
}
