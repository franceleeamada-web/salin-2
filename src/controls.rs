//! Panel controls ported from Itsurang Bakal 1.2.16 (src/panel_layout.rs) so Salin's
//! rows look and behave the same: label, ‹ track ›, sunken number box (mouse wheel
//! once clicked), ↺ reset. Bakal's Guide/Search hooks are left out; tooltips use
//! plain hover text.

use eframe::egui::{self, Rect, Vec2};
use std::ops::RangeInclusive;

/// The width of every panel number box.
pub const ROW_BOX_WIDTH: f32 = 70.0;
const ROW_ARROW_WIDTH: f32 = 12.0;
const ROW_RESET_WIDTH: f32 = 12.0;
const ROW_GAP: f32 = 2.0;
const ROW_RIGHT_PART: f32 = ROW_GAP + ROW_ARROW_WIDTH + ROW_GAP + ROW_BOX_WIDTH + ROW_GAP + ROW_RESET_WIDTH;
const ROW_MIN_TRACK: f32 = 24.0;
const DROPDOWN_MIN_WIDTH: f32 = 48.0;
/// How far a touchpad must scroll (in points) to count as one wheel notch.
const WHEEL_POINTS_PER_NOTCH: f32 = 50.0;
/// Labels get a fixed column so every track starts at the same place.
const LABEL_WIDTH: f32 = 92.0;

fn decimal_places_for_step(step: f32) -> usize {
    let mut scaled = step.abs() as f64;
    for decimals in 0..=6 {
        if (scaled - scaled.round()).abs() <= 1.0e-6 {
            return decimals;
        }
        scaled *= 10.0;
    }
    6
}

fn slider_step_arrow(ui: &mut egui::Ui, increase: bool) -> bool {
    let glyph = if increase { "›" } else { "‹" };
    let tooltip = if increase { "Increase by one step" } else { "Decrease by one step" };
    ui.add_sized([ROW_ARROW_WIDTH, 18.0], egui::Button::new(egui::RichText::new(glyph).size(12.0)).frame(false))
        .on_hover_text(tooltip)
        .clicked()
}

/// Compact unframed reset button shared by every slider row.
pub fn slider_reset_button(ui: &mut egui::Ui, is_default: bool, tooltip: &str) -> bool {
    let glyph = if is_default {
        egui::RichText::new("↺").size(10.0).color(ui.visuals().weak_text_color().gamma_multiply(0.35))
    } else {
        egui::RichText::new("↺").size(10.0)
    };
    let response = ui.add_sized([ROW_RESET_WIDTH, 18.0], egui::Button::new(glyph).frame(false));
    if !is_default {
        response.on_hover_text(tooltip).clicked()
    } else {
        response.on_hover_text("Already at default");
        false
    }
}

/// The sunken look of a box you type in.
fn field_look(visuals: &mut egui::Visuals) {
    let fill = visuals.extreme_bg_color;
    for state in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
        state.weak_bg_fill = fill;
    }
}

fn box_wheel_notches(ui: &egui::Ui, response: &egui::Response) -> i32 {
    if !response.has_focus() || !response.hovered() {
        return 0;
    }
    let rest_id = response.id.with("box_wheel_rest");
    let turned: f32 = ui.input(|input| {
        input
            .events
            .iter()
            .map(|event| match event {
                egui::Event::MouseWheel { unit, delta, modifiers } if !(modifiers.ctrl || modifiers.command) => match unit {
                    egui::MouseWheelUnit::Point => delta.y / WHEEL_POINTS_PER_NOTCH,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                },
                _ => 0.0,
            })
            .sum()
    });
    ui.ctx().input_mut(|input| input.smooth_scroll_delta = Vec2::ZERO);
    let total = ui.data(|data| data.get_temp::<f32>(rest_id)).unwrap_or(0.0) + turned;
    let notches = total.trunc();
    ui.data_mut(|data| data.insert_temp(rest_id, total - notches));
    notches as i32
}

fn wheel_step_value(value: f64, notches: i32, step: f64, low: f64, high: f64) -> f64 {
    let step = if step > 0.0 { step } else { 1.0 };
    let (low, high) = if low <= high { (low, high) } else { (high, low) };
    let decimals = decimal_places_for_step(step as f32) as i32;
    let scale = 10.0_f64.powi(decimals);
    let next = ((value + notches as f64 * step) * scale).round() / scale;
    next.clamp(low, high)
}

fn number_box<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: RangeInclusive<N>,
    step: f64,
    build: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    let number = build(egui::DragValue::new(value).range(range.clone()));
    let mut response = ui
        .scope(|ui| {
            field_look(ui.visuals_mut());
            ui.add_sized(egui::vec2(ROW_BOX_WIDTH, 18.0), number)
        })
        .inner;
    let notches = box_wheel_notches(ui, &response);
    if notches != 0 {
        let next = wheel_step_value(value.to_f64(), notches, step, range.start().to_f64(), range.end().to_f64());
        let next = N::from_f64(next);
        if next != *value {
            *value = next;
            response.mark_changed();
        }
        ui.data_mut(|data| data.remove::<String>(response.id));
    }
    response
}

fn row_label(ui: &mut egui::Ui, label: &str, help: &str) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(LABEL_WIDTH, 18.0), egui::Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    if !help.is_empty() {
        response.on_hover_text(help);
    }
}

fn add_row_slider(ui: &mut egui::Ui, width: f32, slider: egui::Slider<'_>) -> egui::Response {
    ui.spacing_mut().slider_width = width;
    ui.add_sized([width, 18.0], slider)
}

fn track_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - ROW_RIGHT_PART).max(ROW_MIN_TRACK)
}

/// Bakal's float slider row: label, ‹ track ›, number box, ↺.
pub fn slider_f32(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    label: &str,
    suffix: &str,
    help: &str,
    default_value: f32,
) -> bool {
    let minimum = *range.start();
    let maximum = *range.end();
    let step = if step > 0.0 { step } else { ((maximum - minimum) / 100.0).max(f32::EPSILON) };
    let decimals = decimal_places_for_step(step);
    let scale = 10.0_f32.powi(decimals as i32);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ROW_GAP;
        row_label(ui, label, help);
        if slider_step_arrow(ui, false) {
            let next = (((*value - step).max(minimum) * scale).round() / scale).min(maximum);
            if next != *value {
                *value = next;
                changed = true;
            }
        }
        let width = track_width(ui);
        let response = add_row_slider(ui, width, egui::Slider::new(value, range.clone()).step_by(step as f64).show_value(false));
        changed |= response.changed();
        if !help.is_empty() {
            response.on_hover_text(help);
        }
        if slider_step_arrow(ui, true) {
            let next = (((*value + step).min(maximum) * scale).round() / scale).max(minimum);
            if next != *value {
                *value = next;
                changed = true;
            }
        }
        let boxed = number_box(ui, value, range.clone(), step as f64, |number| {
            number.speed(step as f64).fixed_decimals(decimals).suffix(suffix)
        });
        changed |= boxed.changed();
        let is_default = (*value - default_value).abs() < 1.0e-5;
        if slider_reset_button(ui, is_default, &format!("Reset to default ({default_value}{suffix})")) {
            *value = default_value;
            changed = true;
        }
    });
    changed
}

/// Bakal's whole-number slider row with ↺.
pub fn slider_u32(
    ui: &mut egui::Ui,
    value: &mut u32,
    range: RangeInclusive<u32>,
    step: u32,
    label: &str,
    suffix: &str,
    help: &str,
    default_value: u32,
) -> bool {
    let minimum = *range.start();
    let maximum = *range.end();
    let step = step.max(1);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ROW_GAP;
        row_label(ui, label, help);
        if slider_step_arrow(ui, false) {
            let next = value.saturating_sub(step).max(minimum);
            if next != *value {
                *value = next;
                changed = true;
            }
        }
        let width = track_width(ui);
        let response = add_row_slider(ui, width, egui::Slider::new(value, range.clone()).step_by(step as f64).show_value(false));
        changed |= response.changed();
        if !help.is_empty() {
            response.on_hover_text(help);
        }
        if slider_step_arrow(ui, true) {
            let next = value.saturating_add(step).min(maximum);
            if next != *value {
                *value = next;
                changed = true;
            }
        }
        let boxed = number_box(ui, value, range.clone(), step as f64, |number| number.speed(step as f64).suffix(suffix));
        changed |= boxed.changed();
        if slider_reset_button(ui, *value == default_value, &format!("Reset to default ({default_value}{suffix})")) {
            *value = default_value;
            changed = true;
        }
    });
    changed
}

/// A percentage row over a 0..=255 alpha or a 0..=1 factor, shown as 0–100 %.
pub fn slider_percent(ui: &mut egui::Ui, value: &mut f32, label: &str, help: &str, default_value: f32) -> bool {
    let mut percent = (*value * 100.0).round();
    let changed = slider_f32(ui, &mut percent, 0.0..=100.0, 1.0, label, " %", help, (default_value * 100.0).round());
    if changed {
        *value = (percent / 100.0).clamp(0.0, 1.0);
    }
    changed
}

/// Bakal's dropdown ▾ part, split from the shown choice by a faint line.
pub fn dropdown_icon(ui: &egui::Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _is_open: bool, above_or_below: egui::AboveOrBelow) {
    let painter = ui.painter();
    let color = visuals.fg_stroke.color;
    let line_x = rect.left() - 2.0;
    painter.line_segment(
        [egui::pos2(line_x, rect.center().y - 7.0), egui::pos2(line_x, rect.center().y + 7.0)],
        egui::Stroke::new(1.0_f32, color.gamma_multiply(0.45)),
    );
    let center = rect.center() + egui::vec2(1.5, 0.0);
    let (half_width, half_height) = (4.0, 2.25);
    let tip = match above_or_below {
        egui::AboveOrBelow::Below => half_height,
        egui::AboveOrBelow::Above => -half_height,
    };
    painter.add(egui::Shape::line(
        vec![center + egui::vec2(-half_width, -tip), center + egui::vec2(0.0, tip), center + egui::vec2(half_width, -tip)],
        egui::Stroke::new(1.6_f32, color),
    ));
}

/// Label on the left, a dropdown as wide as its longest choice on the right edge
/// (Bakal's dropdown_at_right_edge). Returns true when the choice changed.
pub fn dropdown_row<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    help: &str,
    value: &mut T,
    choices: &[(T, String)],
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ROW_GAP;
        row_label(ui, label, help);
        let font = egui::TextStyle::Button.resolve(ui.style());
        let widest = ui.fonts(|fonts| {
            choices
                .iter()
                .map(|(_, text)| fonts.layout_no_wrap(text.clone(), font.clone(), egui::Color32::WHITE).size().x)
                .fold(0.0_f32, f32::max)
        });
        let spacing = ui.spacing();
        let chrome = 2.0 * spacing.button_padding.x + spacing.icon_spacing + spacing.icon_width;
        let room = ui.available_size_before_wrap().x;
        let width = (widest + chrome).ceil().max(ROW_BOX_WIDTH).min(room).max(DROPDOWN_MIN_WIDTH);
        if room - width > 0.0 {
            ui.add_space(room - width);
        }
        let shown = choices.iter().find(|(choice, _)| choice == value).map(|(_, text)| text.clone()).unwrap_or_default();
        egui::ComboBox::from_id_salt(id)
            .selected_text(shown)
            .width(width)
            .truncate()
            .icon(dropdown_icon)
            .show_ui(ui, |ui| {
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (choice, text) in choices {
                        if ui.selectable_label(choice == value, text).clicked() && choice != value {
                            *value = choice.clone();
                            changed = true;
                        }
                    }
                });
            });
    });
    changed
}

/// Label on the left, a colour swatch on the right edge (opens a colour picker).
pub fn color_row(ui: &mut egui::Ui, label: &str, help: &str, rgb: &mut [u8; 3], default_value: [u8; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ROW_GAP;
        row_label(ui, label, help);
        let room = ui.available_size_before_wrap().x;
        let gap = room - ROW_BOX_WIDTH - ROW_GAP - ROW_RESET_WIDTH;
        if gap > 0.0 {
            ui.add_space(gap);
        }
        ui.scope(|ui| {
            ui.spacing_mut().interact_size = egui::vec2(ROW_BOX_WIDTH, 18.0);
            changed |= egui::color_picker::color_edit_button_srgb(ui, rgb).on_hover_text(help).changed();
        });
        if slider_reset_button(ui, *rgb == default_value, "Reset to default colour") {
            *rgb = default_value;
            changed = true;
        }
    });
    changed
}

/// Bakal's section divider.
pub fn section_divider(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    let width = ui.available_size_before_wrap().x.max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 2.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let color = ui.visuals().widgets.noninteractive.fg_stroke.color.gamma_multiply(0.6);
        ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.5_f32, color));
    }
    ui.add_space(3.0);
}

/// Small muted section title.
pub fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).size(11.0).strong().color(crate::theme::muted()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_steps_round_and_clamp() {
        assert_eq!(wheel_step_value(0.5, 1, 0.1, 0.0, 1.0), 0.6);
        assert_eq!(wheel_step_value(0.95, 3, 0.1, 0.0, 1.0), 1.0);
        assert_eq!(wheel_step_value(10.0, -20, 1.0, 0.0, 100.0), 0.0);
    }
}
