//! [Claude] 1.0.3 (Franz): two halves side by side, split by a vertical divider
//! you can drag. Based on Lalim 1.0.15's four-panel dock (src/dock.rs), with two
//! panels instead of four. Every part of Salin is a tab: drag a tab to the other
//! half's tab row, use its right-click Move to, or pick it from a half's + menu;
//! tabs stack in each half and can be closed (they wait in the + menu). Double-click
//! a tab to let its half fill the window, again to put it back. Only the divider
//! changes the halves' sizes; the window itself never changes shape.

use crate::theme;
use eframe::egui::{self, Color32, Rect, RichText};
use serde::{Deserialize, Serialize};

/// Panels: 0 left, 1 right.
pub const PLACES: [&str; 2] = ["left", "right"];
/// The smallest a half gets, so the divider never hides one.
pub const PANEL_MIN: f32 = 280.0;
/// The gap between the halves, where the divider is grabbed.
pub const DIVIDER: f32 = 6.0;
pub const TAB_ROW: f32 = 28.0;

const TAB_FILL: Color32 = Color32::from_rgb(30, 33, 41);
const TAB_ON: Color32 = Color32::from_rgb(38, 42, 52);
const EDGE: Color32 = Color32::from_rgb(72, 78, 90);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
pub enum PanelTab {
    Media,
    People,
    Speakers,
    Map,
    Matching,
    Translate,
    Overlay,
    Transcript,
    Settings,
    Guide,
}

pub const ALL_TABS: [PanelTab; 10] = [
    PanelTab::Media,
    PanelTab::People,
    PanelTab::Speakers,
    PanelTab::Map,
    PanelTab::Matching,
    PanelTab::Translate,
    PanelTab::Overlay,
    PanelTab::Transcript,
    PanelTab::Settings,
    PanelTab::Guide,
];

impl PanelTab {
    pub fn name(self) -> &'static str {
        match self {
            PanelTab::Media => "Media",
            PanelTab::People => "People",
            PanelTab::Speakers => "Speakers",
            PanelTab::Map => "Map",
            PanelTab::Matching => "Matching",
            PanelTab::Translate => "Translate",
            PanelTab::Overlay => "Overlay",
            PanelTab::Transcript => "Transcript",
            PanelTab::Settings => "Settings",
            PanelTab::Guide => "Guide",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            PanelTab::Media => "The video or audio file, its play controls, the timeline and the speaker lanes.",
            PanelTab::People => "Your VoiceID cards (one per person) and collections.",
            PanelTab::Speakers => "Voice isolation, Find speakers and the speakers found in the file.",
            PanelTab::Map => "Every piece as a dot; pieces that sound alike sit close together.",
            PanelTab::Matching => "When a live line gets a name, and how the name looks.",
            PanelTab::Translate => "Translation mode, the detected language and live speaker names.",
            PanelTab::Overlay => "The floating subtitles: text, background, outline and lines.",
            PanelTab::Transcript => "Every translated line (hidden while the overlay shows the subtitles).",
            PanelTab::Settings => "Audio, engine and model status.",
            PanelTab::Guide => "What every button and setting does.",
        }
    }

    /// The half a tab goes back to when it is shown again (its default place).
    pub fn home(self) -> usize {
        match self {
            PanelTab::Media => 0,
            _ => 1,
        }
    }
}

/// Where the tabs are and how wide the halves are (saved in settings.json).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockState {
    pub panels: [Vec<PanelTab>; 2],
    pub active: [usize; 2],
    /// The divider, as a part of the width (0..1).
    pub split: f32,
    /// The half last clicked: its tab gets the keys.
    pub focus: usize,
    /// A half filling the window (double-click a tab); not saved.
    #[serde(skip)]
    pub maximized: Option<usize>,
}

impl Default for DockState {
    fn default() -> Self {
        DockState {
            panels: [
                vec![PanelTab::Media],
                vec![
                    PanelTab::People,
                    PanelTab::Speakers,
                    PanelTab::Map,
                    PanelTab::Matching,
                    PanelTab::Translate,
                    PanelTab::Overlay,
                    PanelTab::Transcript,
                    PanelTab::Settings,
                    PanelTab::Guide,
                ],
            ],
            active: [0; 2],
            split: 0.58,
            focus: 0,
            maximized: None,
        }
    }
}

impl DockState {
    /// A saved layout that was edited by hand or came from an older Salin:
    /// each tab once, sizes in range.
    pub fn sanitize(&mut self) {
        let mut seen = Vec::new();
        for p in 0..2 {
            self.panels[p].retain(|t| {
                if seen.contains(t) {
                    false
                } else {
                    seen.push(*t);
                    true
                }
            });
            self.active[p] = self.active[p].min(self.panels[p].len().saturating_sub(1));
        }
        if !self.split.is_finite() {
            self.split = 0.58;
        }
        self.split = self.split.clamp(0.05, 0.95);
        self.focus = self.focus.min(1);
    }

    pub fn find(&self, t: PanelTab) -> Option<(usize, usize)> {
        (0..2).find_map(|p| self.panels[p].iter().position(|x| *x == t).map(|i| (p, i)))
    }

    pub fn active_tab(&self, p: usize) -> Option<PanelTab> {
        self.panels[p].get(self.active[p]).copied()
    }

    /// Showing now: the front tab of its half, and that half not hidden by
    /// the other one filling the window.
    pub fn is_shown(&self, t: PanelTab) -> bool {
        match self.find(t) {
            Some((p, i)) => self.active[p] == i && self.maximized.map_or(true, |m| m == p),
            None => false,
        }
    }

    /// Bring a tab to the front of its half; a closed tab opens in its default half.
    pub fn reveal(&mut self, t: PanelTab) {
        match self.find(t) {
            Some((p, i)) => {
                self.active[p] = i;
                if self.maximized.is_some_and(|m| m != p) {
                    self.maximized = None;
                }
            }
            None => self.move_to(t, t.home(), None),
        }
    }

    /// Put a tab in a half (at `index`, or at the end) and bring it to the front there.
    pub fn move_to(&mut self, t: PanelTab, panel: usize, index: Option<usize>) {
        if let Some((p, i)) = self.find(t) {
            self.panels[p].remove(i);
            if self.active[p] > i || self.active[p] >= self.panels[p].len() {
                self.active[p] = self.active[p].saturating_sub(1);
            }
        }
        let list = &mut self.panels[panel];
        let at = index.unwrap_or(list.len()).min(list.len());
        list.insert(at, t);
        self.active[panel] = at;
        self.focus = panel;
        if self.maximized.is_some_and(|m| m != panel) {
            self.maximized = None;
        }
    }

    /// Close a tab: it leaves its half and waits in the + menu.
    pub fn close(&mut self, t: PanelTab) {
        if let Some((p, i)) = self.find(t) {
            self.panels[p].remove(i);
            if self.active[p] > i || self.active[p] >= self.panels[p].len() {
                self.active[p] = self.active[p].saturating_sub(1);
            }
        }
    }

    /// The two halves' rectangles in `area` (a half filling the window gets all of it).
    pub fn rects(&self, area: Rect) -> [Rect; 2] {
        if let Some(m) = self.maximized {
            let mut out = [Rect::NOTHING; 2];
            out[m] = area;
            return out;
        }
        let half = DIVIDER / 2.0;
        let lo = PANEL_MIN.min(area.width() / 2.0);
        let x = area.left() + (area.width() * self.split).clamp(lo, (area.width() - lo).max(lo));
        [
            Rect::from_min_max(area.min, egui::pos2(x - half, area.bottom())),
            Rect::from_min_max(egui::pos2(x + half, area.top()), area.max),
        ]
    }
}

/// A tab being dragged to the other half.
#[derive(Clone, Copy)]
struct TabDrag(PanelTab);

/// One tab's place in a tab row.
struct TabSpot {
    index: usize,
    tab: PanelTab,
    rect: Rect,
}

/// Lays out a half's tabs in rows that wrap, so no tab is ever hidden.
/// Returns the tabs' places and the height of the whole tab area.
fn tab_layout(ui: &egui::Ui, tabs: &[(usize, PanelTab)], row: Rect) -> (Vec<TabSpot>, f32) {
    let font = egui::FontId::proportional(13.0);
    let mut spots = Vec::new();
    let mut x = row.left();
    let mut y = row.top();
    let plus_room = 30.0;
    for (index, tab) in tabs {
        let w = ui.fonts(|f| f.layout_no_wrap(tab.name().to_owned(), font.clone(), Color32::WHITE).size().x) + 18.0 + 16.0;
        if x > row.left() && x + w > row.right() - plus_room {
            x = row.left();
            y += TAB_ROW;
        }
        spots.push(TabSpot { index: *index, tab: *tab, rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, TAB_ROW - 1.0)) });
        x += w + 1.0;
    }
    (spots, y + TAB_ROW - row.top())
}

/// What a half asks for when its tabs are used.
type DockOp = Box<dyn FnOnce(&mut DockState)>;

/// Draws both halves and the divider in `area`. `hidden` tabs (for example
/// Transcript while the overlay shows the subtitles) are left out of the tab
/// rows. `contents` draws a tab's body. Returns true when the layout changed
/// (save it).
pub fn dock_ui(
    ui: &mut egui::Ui,
    state: &mut DockState,
    area: Rect,
    hidden: &dyn Fn(PanelTab) -> bool,
    contents: &mut dyn FnMut(&mut egui::Ui, PanelTab, Rect),
) -> bool {
    let mut changed = false;
    let rects = state.rects(area);
    if state.maximized.is_none() {
        changed |= divider(ui, state, area, &rects);
    }
    // A click anywhere in a half gives it the keys.
    if let Some(p) = ui.ctx().input(|i| if i.pointer.any_pressed() { i.pointer.press_origin() } else { None }) {
        if let Some(i) = rects.iter().position(|r| r.contains(p)) {
            if state.focus != i {
                state.focus = i;
            }
        }
    }
    for p in 0..2 {
        if rects[p].width() > 1.0 && rects[p].height() > 1.0 {
            changed |= panel(ui, state, p, rects[p], hidden, contents);
        }
    }
    changed
}

fn divider(ui: &mut egui::Ui, state: &mut DockState, area: Rect, rects: &[Rect; 2]) -> bool {
    let grip = Rect::from_min_max(egui::pos2(rects[0].right(), area.top()), egui::pos2(rects[1].left(), area.bottom()));
    let r = ui.interact(grip, egui::Id::new("salin_dock_divider"), egui::Sense::drag());
    let r = r.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text("Drag to resize the halves.");
    let hot = r.hovered() || r.dragged();
    ui.painter().rect_filled(grip, 0.0, if hot { Color32::from_rgb(60, 66, 78) } else { theme::grip_fill() });
    let raw_id = egui::Id::new("salin_dock_divider_raw");
    let mut changed = false;
    if r.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        let len = area.width().max(1.0);
        let lo = (PANEL_MIN / len).min(0.5);
        // The raw place follows the mouse; the divider stops at the smallest size.
        let raw = ui.ctx().data(|d| d.get_temp::<f32>(raw_id)).unwrap_or(state.split) + r.drag_delta().x / len;
        ui.ctx().data_mut(|d| d.insert_temp(raw_id, raw));
        state.split = raw.clamp(lo, 1.0 - lo);
        changed = true;
    }
    if r.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove_temp::<f32>(raw_id));
    }
    changed
}

/// One half: its tab rows (tabs, +), then the front tab's contents.
fn panel(
    ui: &mut egui::Ui,
    state: &mut DockState,
    p: usize,
    rect: Rect,
    hidden: &dyn Fn(PanelTab) -> bool,
    contents: &mut dyn FnMut(&mut egui::Ui, PanelTab, Rect),
) -> bool {
    ui.painter().rect_filled(rect, 0.0, theme::panel_fill());
    let visible: Vec<(usize, PanelTab)> = state.panels[p].iter().copied().enumerate().filter(|(_, t)| !hidden(*t)).collect();
    // The front tab, or the first one that can be shown.
    if !visible.iter().any(|(i, _)| *i == state.active[p]) {
        if let Some((i, _)) = visible.first() {
            state.active[p] = *i;
        }
    }
    let row_area = Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + TAB_ROW));
    let (spots, tabs_height) = tab_layout(ui, &visible, row_area);
    let row = Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + tabs_height.max(TAB_ROW)));
    ui.painter().rect_filled(row, 0.0, theme::grip_fill());
    let focused = state.focus == p;
    ui.painter().hline(row.x_range(), row.bottom() - 0.5, egui::Stroke::new(1.0_f32, if focused { Color32::from_rgb(90, 98, 114) } else { EDGE }));
    let mut ops: Vec<DockOp> = Vec::new();
    let dragging = egui::DragAndDrop::payload::<TabDrag>(ui.ctx()).map(|t| t.0);
    let font = egui::FontId::proportional(13.0);
    let pointer = ui.ctx().pointer_hover_pos();
    let mut drop_index = state.panels[p].len();
    let mut drop_found = false;
    let muted = theme::muted();
    for spot in &spots {
        let (i, t, tab) = (spot.index, spot.tab, spot.rect);
        let on = state.active[p] == i;
        if !drop_found && pointer.is_some_and(|pt| pt.y >= tab.top() && pt.y < tab.bottom() && pt.x < tab.center().x) {
            drop_index = i;
            drop_found = true;
        }
        let id = egui::Id::new(("salin_dock_tab", t));
        let resp = ui.interact(tab, id, egui::Sense::click_and_drag());
        let close_rect = Rect::from_center_size(egui::pos2(tab.right() - 11.0, tab.center().y), egui::vec2(14.0, 14.0));
        let close = ui.interact(close_rect, id.with("close"), egui::Sense::click());
        let painter = ui.painter().with_clip_rect(row);
        painter.rect_filled(tab, 0.0, if on || resp.hovered() { TAB_ON } else { TAB_FILL });
        if on {
            painter.hline(tab.x_range(), tab.bottom() - 1.0, egui::Stroke::new(2.0_f32, if focused { theme::accent() } else { Color32::from_rgb(112, 137, 174) }));
        }
        let text = if on { Color32::from_rgb(238, 240, 245) } else if resp.hovered() { Color32::from_rgb(220, 224, 232) } else { muted };
        let galley = ui.painter().layout_no_wrap(t.name().to_owned(), font.clone(), Color32::WHITE);
        painter.galley_with_override_text_color(egui::pos2(tab.left() + 9.0, tab.center().y - galley.size().y / 2.0), galley, text);
        if on || resp.hovered() || close.hovered() {
            let c = if close.hovered() { Color32::WHITE } else { muted };
            let k = close_rect.shrink(3.5);
            painter.line_segment([k.left_top(), k.right_bottom()], egui::Stroke::new(1.3_f32, c));
            painter.line_segment([k.right_top(), k.left_bottom()], egui::Stroke::new(1.3_f32, c));
        }
        if close.on_hover_text(format!("Close {}\nIt waits in the + menu; nothing in it is lost.", t.name())).clicked() {
            ops.push(Box::new(move |d| d.close(t)));
            continue;
        }
        let resp = resp.on_hover_text(format!("{}\n{}\nDrag it to the other half, double-click to fill the window, right-click to move it.", t.name(), t.tip()));
        if resp.double_clicked() {
            ops.push(Box::new(move |d| d.maximized = if d.maximized == Some(p) { None } else { Some(p) }));
        } else if resp.clicked() {
            ops.push(Box::new(move |d| {
                d.active[p] = i;
                d.focus = p;
            }));
        }
        if resp.drag_started() {
            egui::DragAndDrop::set_payload(ui.ctx(), TabDrag(t));
        }
        if resp.dragged() {
            if let Some(pt) = ui.ctx().pointer_interact_pos() {
                egui::Area::new(egui::Id::new("salin_dock_tab_drag")).order(egui::Order::Tooltip).fixed_pos(pt + egui::vec2(12.0, 6.0)).show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(format!("{}: drop it on a half's tabs", t.name())).color(theme::accent()));
                    });
                });
            }
        }
        let maximized = state.maximized;
        resp.context_menu(|ui| {
            let other = 1 - p;
            if ui.button(format!("Move to the {} half", PLACES[other])).clicked() {
                ops.push(Box::new(move |d| d.move_to(t, other, None)));
                ui.close_menu();
            }
            let fill = if maximized == Some(p) { "Put back" } else { "Fill window" };
            if ui.button(fill).on_hover_text("Let this half fill the window, or put it back (double-clicking a tab does the same).").clicked() {
                ops.push(Box::new(move |d| d.maximized = if d.maximized == Some(p) { None } else { Some(p) }));
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Close").on_hover_text("Close this tab. It waits in the + menu.").clicked() {
                ops.push(Box::new(move |d| d.close(t)));
                ui.close_menu();
            }
        });
    }
    // + : every tab; picking one puts it here.
    let last = spots.last().map(|s| s.rect).unwrap_or(Rect::from_min_size(row.min, egui::vec2(0.0, TAB_ROW - 1.0)));
    let plus = Rect::from_min_size(egui::pos2(last.right() + 3.0, last.top() + 3.0), egui::vec2(24.0, TAB_ROW - 7.0));
    let place = state.panels.clone();
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(plus), |ui| {
        ui.menu_button("+", |ui| {
            ui.set_min_width(230.0);
            for t in ALL_TABS {
                let at = place.iter().position(|list| list.contains(&t));
                let here = at == Some(p);
                let label = match at {
                    Some(q) if q != p => format!("{}   ({} half)", t.name(), PLACES[q]),
                    _ => t.name().to_owned(),
                };
                if ui.add(egui::Button::new(label).selected(here)).on_hover_text(format!("{}\n{}", t.name(), t.tip())).clicked() {
                    ops.push(Box::new(move |d| d.move_to(t, p, None)));
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text(format!("Add a tab\nPick any tab to show it in this ({}) half. A tab in the other half moves here.", PLACES[p]));
    });
    // A tab dropped on this tab row comes here.
    if let Some(t) = dragging {
        if pointer.is_some_and(|pt| row.contains(pt)) {
            ui.painter().rect_stroke(row.shrink(1.0), 0.0, egui::Stroke::new(1.0_f32, theme::accent()));
            if ui.ctx().input(|i| i.pointer.any_released()) {
                let index = drop_index;
                ops.push(Box::new(move |d| {
                    let index = match d.find(t) {
                        Some((q, i)) if q == p && i < index => index - 1,
                        _ => index,
                    };
                    d.move_to(t, p, Some(index));
                }));
                egui::DragAndDrop::clear_payload(ui.ctx());
            }
        }
    }
    let changed = !ops.is_empty();
    for op in ops {
        op(state);
    }
    // The front tab's contents.
    let body = Rect::from_min_max(egui::pos2(rect.left(), row.bottom()), rect.max);
    let front = state.active_tab(p).filter(|t| !hidden(*t));
    let Some(t) = front else {
        ui.painter().text(body.center(), egui::Align2::CENTER_CENTER, "Add a tab with +", egui::FontId::proportional(13.0), muted);
        return changed;
    };
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body).id_salt(("salin_dock_body", t)), |ui| {
        ui.set_clip_rect(body.intersect(ui.clip_rect()));
        contents(ui, t, body);
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_move_close_and_come_back() {
        let mut d = DockState::default();
        assert_eq!(d.active_tab(0), Some(PanelTab::Media));
        d.move_to(PanelTab::Guide, 0, None);
        assert_eq!(d.find(PanelTab::Guide), Some((0, 1)));
        assert!(d.is_shown(PanelTab::Guide));
        assert!(!d.is_shown(PanelTab::Media));
        d.close(PanelTab::Guide);
        assert_eq!(d.find(PanelTab::Guide), None);
        assert_eq!(d.active_tab(0), Some(PanelTab::Media));
        d.reveal(PanelTab::Guide);
        assert_eq!(d.find(PanelTab::Guide).map(|f| f.0), Some(1), "a closed tab comes back in its own half");
        d.maximized = Some(1);
        assert!(!d.is_shown(PanelTab::Media));
        d.reveal(PanelTab::Media);
        assert_eq!(d.maximized, None);
    }

    #[test]
    fn saved_layout_is_tidied() {
        let mut d = DockState { panels: [vec![PanelTab::Media, PanelTab::Guide], vec![PanelTab::Guide]], active: [5, 3], split: f32::NAN, focus: 7, maximized: None };
        d.sanitize();
        assert_eq!(d.panels[1], Vec::<PanelTab>::new());
        assert_eq!(d.active, [1, 0]);
        assert_eq!(d.split, 0.58);
        assert_eq!(d.focus, 1);
        let json = serde_json::to_string(&DockState::default()).unwrap();
        let back: DockState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, DockState::default());
    }

    #[test]
    fn halves_split_and_fill() {
        let mut d = DockState::default();
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let [l, r] = d.rects(area);
        assert!((l.right() - 577.0).abs() < 1.0 && (r.left() - 583.0).abs() < 1.0, "{l:?} {r:?}");
        d.split = 0.01;
        assert!(d.rects(area)[0].width() >= PANEL_MIN - DIVIDER, "a half never gets smaller than the minimum");
        d.maximized = Some(1);
        assert_eq!(d.rects(area)[1], area);
    }

    /// Both halves drawn off screen at several sizes; tab rows wrap.
    #[test]
    fn dock_draws_and_wraps_headless() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut d = DockState::default();
        for size in [egui::vec2(1600.0, 900.0), egui::vec2(760.0, 500.0)] {
            let mut drawn = Vec::new();
            let mut body_top = 0.0;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                    let area = ui.max_rect();
                    dock_ui(ui, &mut d, area, &|t| t == PanelTab::Transcript, &mut |_ui, t, body| {
                        drawn.push(t);
                        if t != PanelTab::Media {
                            body_top = body.top();
                        }
                    });
                });
            });
            assert_eq!(drawn, vec![PanelTab::Media, PanelTab::People]);
            if size.x < 1000.0 {
                assert!(body_top > TAB_ROW * 1.5, "nine tabs in a narrow half wrap to more rows ({body_top})");
            }
        }
        // A hidden front tab gives way to the first one that can be shown.
        d.active[1] = d.panels[1].iter().position(|t| *t == PanelTab::Transcript).unwrap();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0))), ..Default::default() };
        let mut shown = None;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let area = ui.max_rect();
                dock_ui(ui, &mut d, area, &|t| t == PanelTab::Transcript, &mut |_ui, t, _| {
                    if t != PanelTab::Media {
                        shown = Some(t);
                    }
                });
            });
        });
        assert_eq!(shown, Some(PanelTab::People));
    }
}
