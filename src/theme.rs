use eframe::egui::{self, Color32, FontId, Stroke, Vec2};

// Visual constants taken from Bakal 1.2.16's panel design language.
const PANEL_FILL: Color32 = Color32::from_rgb(25, 28, 35);
const PANEL_EDGE: Color32 = Color32::from_rgb(72, 78, 90);
const GRIP_FILL: Color32 = Color32::from_rgb(18, 20, 26);
const BUTTON_FILL: Color32 = Color32::from_rgb(64, 67, 76);
const BUTTON_HOVER: Color32 = Color32::from_rgb(82, 86, 97);
const BUTTON_DOWN: Color32 = Color32::from_rgb(50, 52, 59);
const BUTTON_EDGE: Color32 = Color32::from_rgb(100, 104, 116);
const FIELD_FILL: Color32 = Color32::from_rgb(12, 13, 16);
const TEXT: Color32 = Color32::from_rgb(224, 228, 236);
const MUTED: Color32 = Color32::from_rgb(142, 150, 164);
const ACCENT: Color32 = Color32::from_rgb(214, 181, 105);

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    style.visuals.panel_fill = PANEL_FILL;
    style.visuals.window_fill = PANEL_FILL;
    style.visuals.extreme_bg_color = FIELD_FILL;
    style.visuals.faint_bg_color = GRIP_FILL;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.selection.bg_fill = Color32::from_rgb(82, 88, 102);
    style.visuals.selection.stroke = Stroke::new(1.0, TEXT);
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);

    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.rounding = egui::Rounding::same(0.0);
    }
    style.visuals.widgets.inactive.weak_bg_fill = BUTTON_FILL;
    style.visuals.widgets.inactive.bg_fill = BUTTON_FILL;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BUTTON_EDGE);
    style.visuals.widgets.hovered.weak_bg_fill = BUTTON_HOVER;
    style.visuals.widgets.hovered.bg_fill = BUTTON_HOVER;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, PANEL_EDGE);
    style.visuals.widgets.active.weak_bg_fill = BUTTON_DOWN;
    style.visuals.widgets.active.bg_fill = BUTTON_DOWN;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, BUTTON_EDGE);
    style.visuals.widgets.open.weak_bg_fill = BUTTON_DOWN;
    style.visuals.widgets.open.bg_fill = BUTTON_DOWN;

    style.spacing.item_spacing = Vec2::new(4.0, 4.0);
    style.spacing.button_padding = Vec2::new(6.0, 3.0);
    style.spacing.interact_size = Vec2::new(20.0, 24.0);
    style.spacing.slider_rail_height = 2.0;
    style.spacing.window_margin = egui::Margin::same(12.0);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.handle_min_length = 28.0;
    style.spacing.scroll.bar_inner_margin = 0.0;
    style.spacing.scroll.bar_outer_margin = 2.0;
    style.spacing.scroll.floating_width = 2.0;
    style.spacing.scroll.floating_allocated_width = 4.0;
    style.spacing.scroll.foreground_color = false;
    style.spacing.scroll.dormant_background_opacity = 0.0;
    style.spacing.scroll.active_background_opacity = 0.0;
    style.spacing.scroll.interact_background_opacity = 0.0;
    style.spacing.scroll.dormant_handle_opacity = 0.55;
    style.spacing.scroll.active_handle_opacity = 0.72;
    style.spacing.scroll.interact_handle_opacity = 0.92;
    style.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(16.0));

    ctx.set_style(style);
}

pub fn panel_fill() -> Color32 { PANEL_FILL }
pub fn panel_edge() -> Color32 { PANEL_EDGE }
pub fn grip_fill() -> Color32 { GRIP_FILL }
pub fn accent() -> Color32 { ACCENT }
pub fn muted() -> Color32 { MUTED }
pub fn field_fill() -> Color32 { FIELD_FILL }
