//! [Claude] 1.0.0: the Guide tab. Shows GUIDE.md (built into salin.exe) with a
//! clickable list of sections. Understands the Markdown GUIDE.md uses:
//! # / ## / ### headings, "- " bullets, "1. " steps, "> " notes, **bold** and
//! `code`.

use crate::theme;
use eframe::egui::{self, Color32, FontId, RichText, Stroke, text::LayoutJob, text::TextFormat};

pub const TEXT: &str = include_str!("../GUIDE.md");

#[derive(Default)]
pub struct GuideState {
    /// Section to scroll to on the next draw.
    pub scroll_to: Option<String>,
}

fn sections() -> Vec<String> {
    TEXT.lines().filter_map(|l| l.strip_prefix("## ")).map(|s| s.trim().to_owned()).collect()
}

fn inline(text: &str, size: f32, base: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = TextFormat { font_id: FontId::proportional(size), color: base, ..Default::default() };
    let bold = TextFormat { color: Color32::WHITE, ..normal.clone() };
    let code = TextFormat {
        font_id: FontId::monospace(size - 1.0),
        color: theme::accent(),
        background: theme::field_fill(),
        ..Default::default()
    };
    let mut rest = text;
    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');
        match (next_bold, next_code) {
            (Some(b), c) if c.is_none_or(|c| b < c) => {
                job.append(&rest[..b], 0.0, normal.clone());
                let after = &rest[b + 2..];
                let end = after.find("**").unwrap_or(after.len());
                job.append(&after[..end], 0.0, bold.clone());
                rest = after.get(end + 2..).unwrap_or("");
            }
            (_, Some(c)) => {
                job.append(&rest[..c], 0.0, normal.clone());
                let after = &rest[c + 1..];
                let end = after.find('`').unwrap_or(after.len());
                job.append(&after[..end], 0.0, code.clone());
                rest = after.get(end + 1..).unwrap_or("");
            }
            _ => {
                job.append(rest, 0.0, normal.clone());
                rest = "";
            }
        }
    }
    job
}

/// [Claude] 1.0.3: the Guide tab. In a wide panel the contents sit in a
/// column beside the text (the text keeps a readable line length); in a
/// narrow one they sit above it.
pub fn show_tab(ui: &mut egui::Ui, state: &mut GuideState) {
    const CONTENTS: f32 = 190.0;
    const TEXT_MAX: f32 = 820.0;
    let width = ui.available_width();
    if width < 620.0 {
        egui::ScrollArea::vertical().id_salt("salin_guide_scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(width - 6.0);
            contents_row(ui, state);
            show(ui, state);
        });
        return;
    }
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.allocate_ui_with_layout(egui::vec2(CONTENTS, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::ScrollArea::vertical().id_salt("salin_guide_contents").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(CONTENTS - 6.0);
                ui.label(RichText::new("Contents").size(11.0).strong().color(theme::muted()));
                ui.add_space(2.0);
                for name in sections() {
                    if ui.selectable_label(false, RichText::new(&name).size(12.0)).clicked() {
                        state.scroll_to = Some(name);
                    }
                }
            });
        });
        let text_width = (width - CONTENTS - 14.0).min(TEXT_MAX);
        ui.allocate_ui_with_layout(egui::vec2(text_width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::ScrollArea::vertical().id_salt("salin_guide_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(text_width - 8.0);
                show(ui, state);
            });
        });
    });
}

fn contents_row(ui: &mut egui::Ui, state: &mut GuideState) {
    ui.label(RichText::new("Contents").size(11.0).strong().color(theme::muted()));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for name in sections() {
            if ui.link(RichText::new(&name).size(11.0)).clicked() {
                state.scroll_to = Some(name);
            }
        }
    });
    ui.add_space(4.0);
}

/// The guide's text.
pub fn show(ui: &mut egui::Ui, state: &mut GuideState) {
    let text_color = ui.visuals().text_color();
    let width = ui.available_width();
    let mut in_list = false;
    for raw in TEXT.lines() {
        let line = raw.trim_end();
        if let Some(title) = line.strip_prefix("# ") {
            ui.label(RichText::new(title).size(18.0).strong());
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            ui.add_space(10.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
            ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, Color32::from_gray(70)));
            let response = ui.label(RichText::new(title).size(15.0).strong().color(theme::accent()));
            if state.scroll_to.as_deref() == Some(title.trim()) {
                response.scroll_to_me(Some(egui::Align::TOP));
                state.scroll_to = None;
            }
            continue;
        }
        if let Some(title) = line.strip_prefix("### ") {
            ui.add_space(6.0);
            ui.label(RichText::new(title).size(13.0).strong());
            continue;
        }
        if line.trim().is_empty() {
            if in_list {
                in_list = false;
            }
            ui.add_space(4.0);
            continue;
        }
        let indent = (line.len() - line.trim_start().len()) as f32 * 6.0;
        let body = line.trim_start();
        if let Some(item) = body.strip_prefix("- ") {
            in_list = true;
            ui.horizontal_top(|ui| {
                ui.add_space(4.0 + indent);
                ui.label(RichText::new("•").color(theme::accent()));
                ui.add(egui::Label::new(inline(item, 12.0, text_color)).wrap());
            });
            continue;
        }
        if let Some(dot) = body.find(". ").filter(|&d| d > 0 && d <= 3 && body[..d].chars().all(|c| c.is_ascii_digit())) {
            in_list = true;
            ui.horizontal_top(|ui| {
                ui.add_space(4.0 + indent);
                ui.label(RichText::new(format!("{}.", &body[..dot])).color(theme::accent()));
                ui.add(egui::Label::new(inline(&body[dot + 2..], 12.0, text_color)).wrap());
            });
            continue;
        }
        if let Some(note) = body.strip_prefix("> ") {
            egui::Frame::none()
                .fill(theme::grip_fill())
                .stroke(Stroke::new(1.0_f32, Color32::from_gray(60)))
                .inner_margin(egui::Margin::same(6.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(inline(note, 11.5, theme::muted())).wrap());
                });
            continue;
        }
        ui.add(egui::Label::new(inline(body, 12.0, text_color)).wrap());
    }
    ui.add_space(20.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_has_the_main_sections() {
        let list = sections();
        for wanted in ["Getting started", "Translate", "Overlay", "Songs and lyrics", "Speech model", "VoiceID", "Settings", "Troubleshooting"] {
            assert!(list.iter().any(|s| s == wanted), "missing section {wanted}");
        }
    }

    #[test]
    fn inline_marks_bold_and_code() {
        let job = inline("Press **Start**, then `I`.", 12.0, Color32::GRAY);
        let parts: Vec<&str> = job.sections.iter().map(|s| &job.text[s.byte_range.clone()]).collect();
        assert_eq!(parts, vec!["Press ", "Start", ", then ", "I", "."]);
    }
}
