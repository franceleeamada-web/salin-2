//! [Claude] 1.0.4 (Franz): one half and two quarters. The half (Media at first)
//! fills one side; the other side is split top and bottom into two quarters.
//! ⇄ (or a tab's right-click menu) puts the half on the other side. Both
//! dividers can be dragged.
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

/// Panels: 0 the half, 1 the top quarter, 2 the bottom quarter.
pub const PLACES: [&str; 3] = ["half", "top quarter", "bottom quarter"];
pub const PANELS: usize = 3;
/// The smallest width a panel gets, so the divider never hides one.
pub const PANEL_MIN: f32 = 280.0;
/// The smallest height a quarter gets.
pub const QUARTER_MIN: f32 = 120.0;
/// Room after the tabs for + (and ⇄ on the half).
const PLUS_ROOM: f32 = 30.0;
const SWAP_ROOM: f32 = 58.0;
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
    /// [Claude] 1.0.6: the song library.
    Songs,
}

pub const ALL_TABS: [PanelTab; 11] = [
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
    PanelTab::Songs,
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
            PanelTab::Songs => "Songs",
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
            PanelTab::Songs => "The songs Salin has heard: their lyrics, names and exports.",
        }
    }

    /// The panel a tab goes back to when it is shown again (its default place).
    pub fn home(self) -> usize {
        match self {
            PanelTab::Media => 0,
            PanelTab::People | PanelTab::Speakers | PanelTab::Map | PanelTab::Matching => 1,
            _ => 2,
        }
    }
}

/// [Claude] 1.0.4: a saved layout that cannot be read gives the default layout,
/// never a settings.json that fails to load.
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DockState, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let mut s: DockState = serde_json::from_value(v).unwrap_or_default();
    s.sanitize();
    Ok(s)
}

/// What settings.json holds, in any version: 1.0.3 saved two halves, 1.0.4
/// saves the half and two quarters.
#[derive(Default, Deserialize)]
#[serde(default)]
struct SavedDock {
    panels: Vec<Vec<PanelTab>>,
    active: Vec<usize>,
    split: Option<f32>,
    split_quarters: Option<f32>,
    half_right: bool,
    focus: usize,
    /// [Claude] 1.0.6: the layout already knows the Songs tab (saved from 1.0.6 on).
    songs_tab: bool,
}

impl From<SavedDock> for DockState {
    fn from(s: SavedDock) -> Self {
        let mut d = DockState::default();
        if s.panels.is_empty() {
            return d;
        }
        let active = |p: usize| s.active.get(p).copied().unwrap_or(0);
        if s.panels.len() == 2 {
            // 1.0.3's two halves: the left half becomes the half; the right
            // half's tabs go to the quarter each one belongs in.
            let right = &s.panels[1];
            let front = right.get(active(1)).copied();
            let top: Vec<PanelTab> = right.iter().copied().filter(|t| t.home() != 2).collect();
            let bottom: Vec<PanelTab> = right.iter().copied().filter(|t| t.home() == 2).collect();
            let front_in = |list: &[PanelTab]| front.and_then(|f| list.iter().position(|t| *t == f)).unwrap_or(0);
            d.active = [active(0), front_in(&top), front_in(&bottom)];
            d.panels = [s.panels[0].clone(), top, bottom];
            d.focus = s.focus.min(1);
        } else {
            for p in 0..PANELS {
                d.panels[p] = s.panels.get(p).cloned().unwrap_or_default();
                d.active[p] = active(p);
            }
            d.focus = s.focus;
            d.half_right = s.half_right;
            if let Some(q) = s.split_quarters {
                d.split_quarters = q;
            }
        }
        if let Some(x) = s.split {
            d.split = x;
        }
        // [Claude] 1.0.6: a layout from before the Songs tab gets it in its
        // own place (a later layout without it had it closed on purpose).
        if !s.songs_tab && d.find(PanelTab::Songs).is_none() {
            d.panels[PanelTab::Songs.home()].push(PanelTab::Songs);
        }
        d.sanitize();
        d
    }
}

/// Where the tabs are and how big the panels are (saved in settings.json).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedDock")]
pub struct DockState {
    /// 0 the half, 1 the top quarter, 2 the bottom quarter.
    pub panels: [Vec<PanelTab>; PANELS],
    pub active: [usize; PANELS],
    /// The half's width, as a part of the window's width (0..1).
    pub split: f32,
    /// The top quarter's height, as a part of the height (0..1).
    pub split_quarters: f32,
    /// [Claude] 1.0.4 (Franz): the half is on the right (quarters on the left).
    pub half_right: bool,
    /// The half last clicked: its tab gets the keys.
    pub focus: usize,
    /// A half filling the window (double-click a tab); not saved.
    #[serde(skip)]
    pub maximized: Option<usize>,
    /// [Claude] 1.0.6: always saved as true, so a layout with Songs closed
    /// stays that way.
    songs_tab: bool,
}

impl Default for DockState {
    fn default() -> Self {
        DockState {
            panels: [
                vec![PanelTab::Media],
                vec![PanelTab::People, PanelTab::Speakers, PanelTab::Map, PanelTab::Matching],
                vec![PanelTab::Translate, PanelTab::Overlay, PanelTab::Transcript, PanelTab::Songs, PanelTab::Settings, PanelTab::Guide],
            ],
            active: [0; PANELS],
            split: 0.5,
            split_quarters: 0.5,
            half_right: false,
            focus: 0,
            maximized: None,
            songs_tab: true,
        }
    }
}

impl DockState {
    /// A saved layout that was edited by hand or came from an older Salin:
    /// each tab once, sizes in range.
    pub fn sanitize(&mut self) {
        let mut seen = Vec::new();
        for p in 0..PANELS {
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
        for f in [&mut self.split, &mut self.split_quarters] {
            if !f.is_finite() {
                *f = 0.5;
            }
            *f = f.clamp(0.05, 0.95);
        }
        self.focus = self.focus.min(PANELS - 1);
        if self.maximized.is_some_and(|m| m >= PANELS) {
            self.maximized = None;
        }
    }

    pub fn find(&self, t: PanelTab) -> Option<(usize, usize)> {
        (0..PANELS).find_map(|p| self.panels[p].iter().position(|x| *x == t).map(|i| (p, i)))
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

    /// [Claude] 1.0.4: the half, the top quarter and the bottom quarter in
    /// `area` (a panel filling the window gets all of it).
    pub fn rects(&self, area: Rect) -> [Rect; PANELS] {
        if let Some(m) = self.maximized {
            let mut out = [Rect::NOTHING; PANELS];
            out[m] = area;
            return out;
        }
        let gap = DIVIDER / 2.0;
        let lo = PANEL_MIN.min(area.width() / 2.0);
        let half_w = (area.width() * self.split).clamp(lo, (area.width() - lo).max(lo));
        let (half, column) = if self.half_right {
            let x = area.right() - half_w;
            (
                Rect::from_min_max(egui::pos2(x + gap, area.top()), area.max),
                Rect::from_min_max(area.min, egui::pos2(x - gap, area.bottom())),
            )
        } else {
            let x = area.left() + half_w;
            (
                Rect::from_min_max(area.min, egui::pos2(x - gap, area.bottom())),
                Rect::from_min_max(egui::pos2(x + gap, area.top()), area.max),
            )
        };
        let lo_y = QUARTER_MIN.min(area.height() / 2.0);
        let y = area.top() + (area.height() * self.split_quarters).clamp(lo_y, (area.height() - lo_y).max(lo_y));
        [
            half,
            Rect::from_min_max(column.min, egui::pos2(column.right(), y - gap)),
            Rect::from_min_max(egui::pos2(column.left(), y + gap), column.max),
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
fn tab_layout(ui: &egui::Ui, tabs: &[(usize, PanelTab)], row: Rect, plus_room: f32) -> (Vec<TabSpot>, f32) {
    let font = egui::FontId::proportional(13.0);
    let mut spots = Vec::new();
    let mut x = row.left();
    let mut y = row.top();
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

/// Draws the half, the two quarters and the dividers in `area`. `hidden` tabs (for example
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
    for p in 0..PANELS {
        if rects[p].width() > 1.0 && rects[p].height() > 1.0 {
            changed |= panel(ui, state, p, rects[p], hidden, contents);
        }
    }
    changed
}

/// [Claude] 1.0.4: two dividers: the one beside the half (drag sideways) and
/// the one between the quarters (drag up and down).
fn divider(ui: &mut egui::Ui, state: &mut DockState, area: Rect, rects: &[Rect; PANELS]) -> bool {
    let (half, top, bottom) = (rects[0], rects[1], rects[2]);
    let side = if state.half_right {
        Rect::from_min_max(egui::pos2(top.right(), area.top()), egui::pos2(half.left(), area.bottom()))
    } else {
        Rect::from_min_max(egui::pos2(half.right(), area.top()), egui::pos2(top.left(), area.bottom()))
    };
    let between = Rect::from_min_max(egui::pos2(top.left(), top.bottom()), egui::pos2(top.right(), bottom.top()));
    let mut changed = false;
    // Dragging right makes a half on the left wider and a half on the right narrower.
    let sign = if state.half_right { -1.0 } else { 1.0 };
    changed |= one_divider(ui, side, "salin_dock_divider", true, "Drag to resize the half and the quarters.", area.width(), PANEL_MIN, sign, &mut state.split);
    changed |= one_divider(ui, between, "salin_dock_divider_quarters", false, "Drag to resize the two quarters.", area.height(), QUARTER_MIN, 1.0, &mut state.split_quarters);
    changed
}

#[allow(clippy::too_many_arguments)]
fn one_divider(ui: &mut egui::Ui, grip: Rect, id: &str, sideways: bool, tip: &str, len: f32, min: f32, sign: f32, part: &mut f32) -> bool {
    let cursor = if sideways { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical };
    let r = ui.interact(grip, egui::Id::new(id), egui::Sense::drag());
    let r = r.on_hover_cursor(cursor).on_hover_text(tip);
    let hot = r.hovered() || r.dragged();
    ui.painter().rect_filled(grip, 0.0, if hot { Color32::from_rgb(60, 66, 78) } else { theme::grip_fill() });
    let raw_id = egui::Id::new((id, "raw"));
    let mut changed = false;
    if r.dragged() {
        ui.ctx().set_cursor_icon(cursor);
        let len = len.max(1.0);
        let lo = (min / len).min(0.5);
        let delta = if sideways { r.drag_delta().x } else { r.drag_delta().y };
        // The raw place follows the mouse; the divider stops at the smallest size.
        let raw = ui.ctx().data(|d| d.get_temp::<f32>(raw_id)).unwrap_or(*part) + sign * delta / len;
        ui.ctx().data_mut(|d| d.insert_temp(raw_id, raw));
        *part = raw.clamp(lo, 1.0 - lo);
        changed = true;
    }
    if r.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove_temp::<f32>(raw_id));
    }
    changed
}

/// The ⇄ button's tooltip and the right-click menu item: where the half goes.
fn swap_label(half_right: bool) -> &'static str {
    if half_right { "Put the half on the left" } else { "Put the half on the right" }
}

/// ⇄: two arrows, drawn so they look the same in every font.
fn paint_swap(painter: &egui::Painter, r: Rect, c: Color32) {
    let k = r.shrink2(egui::vec2(5.0, 6.0));
    let s = egui::Stroke::new(1.4_f32, c);
    let (y1, y2) = (k.top() + k.height() * 0.3, k.top() + k.height() * 0.7);
    painter.line_segment([egui::pos2(k.left(), y1), egui::pos2(k.right(), y1)], s);
    painter.line_segment([egui::pos2(k.right() - 4.0, y1 - 3.0), egui::pos2(k.right(), y1)], s);
    painter.line_segment([egui::pos2(k.right() - 4.0, y1 + 3.0), egui::pos2(k.right(), y1)], s);
    painter.line_segment([egui::pos2(k.left(), y2), egui::pos2(k.right(), y2)], s);
    painter.line_segment([egui::pos2(k.left() + 4.0, y2 - 3.0), egui::pos2(k.left(), y2)], s);
    painter.line_segment([egui::pos2(k.left() + 4.0, y2 + 3.0), egui::pos2(k.left(), y2)], s);
}

/// One panel: its tab rows (tabs, +, and ⇄ on the half), then the front tab's contents.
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
    let (spots, tabs_height) = tab_layout(ui, &visible, row_area, if p == 0 { SWAP_ROOM } else { PLUS_ROOM });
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
        let resp = resp.on_hover_text(format!("{}\n{}\nDrag it to another panel, double-click to fill the window, right-click to move it.", t.name(), t.tip()));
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
        let half_right = state.half_right;
        resp.context_menu(|ui| {
            for other in (0..PANELS).filter(|q| *q != p) {
                if ui.button(format!("Move to the {}", PLACES[other])).clicked() {
                    ops.push(Box::new(move |d| d.move_to(t, other, None)));
                    ui.close_menu();
                }
            }
            if ui.button(swap_label(half_right)).on_hover_text("Swap sides: the half and the two quarters change places (⇄ beside the half's + does the same).").clicked() {
                ops.push(Box::new(|d| d.half_right = !d.half_right));
                ui.close_menu();
            }
            let fill = if maximized == Some(p) { "Put back" } else { "Fill window" };
            if ui.button(fill).on_hover_text("Let this panel fill the window, or put it back (double-clicking a tab does the same).").clicked() {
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
                    Some(q) if q != p => format!("{}   ({})", t.name(), PLACES[q]),
                    _ => t.name().to_owned(),
                };
                if ui.add(egui::Button::new(label).selected(here)).on_hover_text(format!("{}\n{}", t.name(), t.tip())).clicked() {
                    ops.push(Box::new(move |d| d.move_to(t, p, None)));
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text(format!("Add a tab\nPick any tab to show it in this panel (the {}). A tab in another panel moves here.", PLACES[p]));
    });
    // [Claude] 1.0.4 (Franz): ⇄ beside the half's + puts the half on the other side.
    if p == 0 {
        let swap = Rect::from_min_size(egui::pos2(plus.right() + 4.0, plus.top()), egui::vec2(24.0, plus.height()));
        let r = ui.interact(swap, egui::Id::new("salin_dock_swap"), egui::Sense::click());
        if r.hovered() {
            ui.painter().rect_filled(swap, 0.0, TAB_ON);
        }
        paint_swap(ui.painter(), swap, if r.hovered() { Color32::WHITE } else { muted });
        let tip = format!("{}\nThe half and the two quarters change places; the tabs stay where they are.", swap_label(state.half_right));
        if r.on_hover_text(tip).clicked() {
            ops.push(Box::new(|d| d.half_right = !d.half_right));
        }
    }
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
        assert_eq!(d.find(PanelTab::Guide).map(|f| f.0), Some(2), "a closed tab comes back in its own panel");
        d.maximized = Some(1);
        assert!(!d.is_shown(PanelTab::Media));
        d.reveal(PanelTab::Media);
        assert_eq!(d.maximized, None);
    }

    #[test]
    fn saved_layout_is_tidied() {
        let mut d = DockState::default();
        d.panels = [vec![PanelTab::Media, PanelTab::Guide], vec![PanelTab::Guide], vec![]];
        d.active = [5, 3, 2];
        d.split = f32::NAN;
        d.focus = 7;
        d.sanitize();
        assert_eq!(d.panels[1], Vec::<PanelTab>::new());
        assert_eq!(d.active, [1, 0, 0]);
        assert_eq!(d.split, 0.5);
        assert_eq!(d.focus, 2);
        let mut swapped = DockState::default();
        swapped.half_right = true;
        swapped.split_quarters = 0.3;
        let json = serde_json::to_string(&swapped).unwrap();
        let back: DockState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, swapped);
    }

    /// [Claude] 1.0.4: 1.0.3's two halves load as the half and two quarters,
    /// keeping the divider and the front tabs; nothing in settings.json is lost.
    #[test]
    fn two_halves_from_1_0_3_load() {
        let json = r#"{"panels":[["Media","Guide"],["People","Speakers","Map","Matching","Translate","Overlay","Transcript","Settings"]],"active":[0,4],"split":0.62,"focus":1}"#;
        let d: DockState = serde_json::from_str(json).unwrap();
        assert_eq!(d.panels[0], vec![PanelTab::Media, PanelTab::Guide]);
        assert_eq!(d.panels[1], vec![PanelTab::People, PanelTab::Speakers, PanelTab::Map, PanelTab::Matching]);
        assert_eq!(d.panels[2], vec![PanelTab::Translate, PanelTab::Overlay, PanelTab::Transcript, PanelTab::Settings, PanelTab::Songs], "a layout from before 1.0.6 gets the Songs tab");
        assert_eq!(d.active_tab(2), Some(PanelTab::Translate), "the front tab stays in front");
        assert_eq!(d.split, 0.62);
        assert!(!d.half_right);
        // [Claude] 1.0.6: a layout saved with Songs closed keeps it closed.
        let mut closed = DockState::default();
        closed.close(PanelTab::Songs);
        let back: DockState = serde_json::from_str(&serde_json::to_string(&closed).unwrap()).unwrap();
        assert_eq!(back.find(PanelTab::Songs), None);
        // Something that cannot be read at all gives the default layout, not an error.
        let mut de = serde_json::Deserializer::from_str(r#"{"panels":"nonsense"}"#);
        assert_eq!(lenient(&mut de).unwrap(), DockState::default());
    }

    #[test]
    fn half_and_quarters_split_swap_and_fill() {
        let mut d = DockState::default();
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let [h, top, bottom] = d.rects(area);
        assert!((h.right() - 497.0).abs() < 1.0 && (top.left() - 503.0).abs() < 1.0, "{h:?} {top:?}");
        assert_eq!(h.height(), 600.0, "the half is the full height");
        assert!((top.bottom() - 297.0).abs() < 1.0 && (bottom.top() - 303.0).abs() < 1.0, "{top:?} {bottom:?}");
        assert_eq!(top.x_range(), bottom.x_range());
        d.half_right = true;
        let [h2, top2, bottom2] = d.rects(area);
        assert!(h2.left() > top2.right(), "the half is on the right: {h2:?} {top2:?}");
        assert_eq!(h2.width(), h.width());
        assert_eq!(top2.left(), 0.0);
        assert_eq!(bottom2.x_range(), top2.x_range());
        d.split = 0.01;
        d.split_quarters = 0.99;
        let r = d.rects(area);
        assert!(r[0].width() >= PANEL_MIN - DIVIDER, "the half never gets smaller than the minimum");
        assert!(r[2].height() >= QUARTER_MIN - DIVIDER, "a quarter never gets smaller than the minimum");
        d.maximized = Some(2);
        assert_eq!(d.rects(area)[2], area);
    }

    /// All three panels drawn off screen at several sizes; tab rows wrap.
    #[test]
    fn dock_draws_and_wraps_headless() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut d = DockState::default();
        for half_right in [false, true] {
            d.half_right = half_right;
            for size in [egui::vec2(1600.0, 900.0), egui::vec2(760.0, 500.0)] {
                let mut drawn = Vec::new();
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                        let area = ui.max_rect();
                        dock_ui(ui, &mut d, area, &|t| t == PanelTab::Transcript, &mut |_ui, t, _| drawn.push(t));
                    });
                });
                assert_eq!(drawn, vec![PanelTab::Media, PanelTab::People, PanelTab::Translate]);
            }
        }
        // Every tab in a narrow quarter wraps to more rows.
        let mut d = DockState::default();
        for t in ALL_TABS.into_iter().filter(|t| *t != PanelTab::Media) {
            d.move_to(t, 1, None);
        }
        d.active[1] = 0;
        let mut body_top = 0.0;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 500.0))), ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                let area = ui.max_rect();
                dock_ui(ui, &mut d, area, &|_| false, &mut |_ui, t, body| {
                    if t == PanelTab::People {
                        body_top = body.top();
                    }
                });
            });
        });
        assert!(body_top > TAB_ROW * 1.5, "nine tabs in a narrow quarter wrap to more rows ({body_top})");
        // A hidden front tab gives way to the first one that can be shown.
        let mut d = DockState::default();
        d.active[2] = d.panels[2].iter().position(|t| *t == PanelTab::Transcript).unwrap();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0))), ..Default::default() };
        let mut shown = None;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let area = ui.max_rect();
                dock_ui(ui, &mut d, area, &|t| t == PanelTab::Transcript, &mut |_ui, t, body| {
                    if body.top() > 0.0 && t != PanelTab::Media && t != PanelTab::People {
                        shown = Some(t);
                    }
                });
            });
        });
        assert_eq!(shown, Some(PanelTab::Translate));
    }
}
