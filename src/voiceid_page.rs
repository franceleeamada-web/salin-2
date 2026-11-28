//! [Claude] 1.0.0: the VoiceID page. A media player (Itsurang Bakal's libmpv
//! player) with a waveform timeline: mark the part where one person talks,
//! then add it as a clip to that person's VoiceID card. Test runs the whole
//! file through VoiceID and shows who each line would be given to, so the
//! matching settings can be tuned while watching.

use crate::controls;
use crate::engine::PhraseSplitter;
use crate::theme;
use crate::video_player::{self, VideoPlayer};
use crate::voiceid::{self, Card, LabelStyle, MatchSettings, Matcher, Quality, Store, WhenUnsure};
use crate::voiceprint::{self, VoiceprintModel, SAMPLE_RATE};
use eframe::egui::{self, Align, Align2, Color32, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Waveform resolution: one min/max pair per 10 ms.
const PEAK_SAMPLES: usize = SAMPLE_RATE / 100;
const SELECTED: Color32 = Color32::from_rgb(0, 210, 245);
const WARN: Color32 = Color32::from_rgb(225, 170, 102);
const BAD: Color32 = Color32::from_rgb(225, 112, 102);
const GOOD: Color32 = Color32::from_rgb(145, 190, 150);

struct Media {
    name: String,
    samples: Arc<Vec<f32>>,
    /// Per 10 ms: lowest, highest and average loudness (RMS).
    peaks: Vec<(f32, f32, f32)>,
    duration: f64,
}

/// A clip added from the file that is open now (shown on the timeline).
struct AddedClip {
    start: f64,
    end: f64,
    card: u64,
}

/// One line of a test run: where it is, and its voiceprint.
struct TestLine {
    start: f64,
    end: f64,
    speech: f32,
    print: Option<Vec<f32>>,
}

enum Job {
    Decoded { path: PathBuf, result: Result<Media, String> },
    DecodeProgress(f32),
    ClipDone { card: u64, start: f64, end: f64, result: Result<(Vec<Vec<f32>>, f32), String> },
    TestProgress(f32),
    TestDone(Result<Vec<TestLine>, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    People,
    Matching,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Select(f64),
    InMark,
    OutMark,
    Pan(f64, f64),
}

pub struct VoiceIdPage {
    pub player: VideoPlayer,
    app_dir: PathBuf,
    model_path: PathBuf,
    model: Arc<Mutex<Option<VoiceprintModel>>>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    cancel_decode: Arc<AtomicBool>,
    media: Option<Media>,
    decoding: Option<f32>,
    clip_busy: bool,
    testing: Option<f32>,
    test_lines: Vec<TestLine>,
    added: Vec<AddedClip>,
    in_mark: Option<f64>,
    out_mark: Option<f64>,
    /// Timeline view: first second shown and seconds shown.
    view_start: f64,
    view_len: f64,
    drag: Drag,
    play_until: Option<f64>,
    selected_card: Option<u64>,
    assign_to: Option<u64>,
    /// Cards shown: None all, Some(None) without a collection, Some(Some(id)).
    filter: Option<Option<u64>>,
    side: Side,
    focus_name: bool,
    /// A card just made from a part; its first clip is still being made.
    new_card: Option<u64>,
    confirm_delete: Option<u64>,
    confirm_delete_collection: Option<u64>,
    volume: f32,
    muted: bool,
    pub message: Option<(String, Color32)>,
}

impl VoiceIdPage {
    pub fn new(app_dir: PathBuf, model_path: PathBuf) -> Self {
        let (jobs_tx, jobs_rx) = mpsc::channel();
        Self {
            player: VideoPlayer::default(),
            app_dir,
            model_path,
            model: Arc::new(Mutex::new(None)),
            jobs_tx,
            jobs_rx,
            cancel_decode: Arc::new(AtomicBool::new(false)),
            media: None,
            decoding: None,
            clip_busy: false,
            testing: None,
            test_lines: Vec::new(),
            added: Vec::new(),
            in_mark: None,
            out_mark: None,
            view_start: 0.0,
            view_len: 0.0,
            drag: Drag::None,
            play_until: None,
            selected_card: None,
            assign_to: None,
            filter: None,
            side: Side::People,
            focus_name: false,
            new_card: None,
            confirm_delete: None,
            confirm_delete_collection: None,
            volume: 100.0,
            muted: false,
            message: None,
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), theme::muted()));
    }

    fn problem(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), BAD));
    }

    fn player_result(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.problem(format!("Player: {error}"));
        }
    }

    /// Takes finished background work. Returns true when the cards changed.
    fn poll_jobs(&mut self, store: &mut Store) -> bool {
        let mut changed = false;
        while let Ok(job) = self.jobs_rx.try_recv() {
            match job {
                Job::DecodeProgress(p) => self.decoding = Some(p),
                Job::Decoded { path, result } => {
                    self.decoding = None;
                    match result {
                        Ok(media) => {
                            self.view_start = 0.0;
                            self.view_len = media.duration.max(1.0);
                            self.note(format!("Opened {} ({}).", media.name, clock(media.duration)));
                            self.media = Some(media);
                            let open = self.player.open_video(&path);
                            self.player_result(open);
                            self.apply_volume();
                        }
                        Err(error) if error == "cancelled" => {}
                        Err(error) => self.problem(format!("Could not open the file: {error}")),
                    }
                }
                Job::ClipDone { card, start, end, result } => {
                    self.clip_busy = false;
                    match result {
                        Ok((prints, speech)) => {
                            let pieces = prints.len();
                            if store.add_clip(card, prints, speech).is_some() {
                                store.model = voiceprint::MODEL_ID.to_owned();
                                self.added.push(AddedClip { start, end, card });
                                let prints = format!("{pieces} voiceprint{}", if pieces == 1 { "" } else { "s" });
                                if self.new_card.take() == Some(card) {
                                    self.note(format!("Made a new VoiceID from {speech:.1} s of speech ({prints}). Type the person's name in the side panel."));
                                } else {
                                    let name = store.card(card).map(|c| c.name.clone()).unwrap_or_default();
                                    self.note(format!("Added {speech:.1} s of speech to {name} ({prints})."));
                                }
                                changed = true;
                            } else {
                                self.problem("That VoiceID was deleted before the clip was ready; the clip was not added.");
                            }
                        }
                        Err(error) => {
                            if self.new_card.take() == Some(card) {
                                // The new card has no voice; take it away again.
                                if store.card(card).is_some_and(|c| c.clips.is_empty()) {
                                    store.cards.retain(|c| c.id != card);
                                    self.selected_card = None;
                                    self.assign_to = None;
                                    changed = true;
                                }
                            }
                            self.problem(format!("The clip was not added: {error}"));
                        }
                    }
                }
                Job::TestProgress(p) => self.testing = Some(p),
                Job::TestDone(result) => {
                    self.testing = None;
                    match result {
                        Ok(lines) => {
                            self.note(format!("Test finished: {} lines.", lines.len()));
                            self.test_lines = lines;
                        }
                        Err(error) => self.problem(format!("Test stopped: {error}")),
                    }
                }
            }
        }
        changed
    }

    fn apply_volume(&mut self) {
        if self.player.is_active() {
            let volume = if self.muted { 0.0 } else { self.volume };
            let _ = self.player.set_volume(volume as f64);
        }
    }

    fn open_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Video and audio", &["mp4", "mkv", "webm", "mov", "avi", "m4v", "ts", "flv", "wmv", "mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "wma"])
            .add_filter("All files", &["*"])
            .pick_file()
        else {
            return;
        };
        self.cancel_decode.store(true, Ordering::Relaxed);
        self.cancel_decode = Arc::new(AtomicBool::new(false));
        self.player.stop();
        self.media = None;
        self.test_lines.clear();
        self.added.clear();
        self.in_mark = None;
        self.out_mark = None;
        self.play_until = None;
        self.decoding = Some(0.0);
        self.note("Reading the file's sound…");
        let jobs = self.jobs_tx.clone();
        let cancel = self.cancel_decode.clone();
        let temp = voiceid::folder(&self.app_dir).join(format!("reading-{}.wav", std::process::id()));
        let spawned = thread::Builder::new().name("salin-voiceid-decode".to_owned()).spawn(move || {
            let progress_jobs = jobs.clone();
            let result = video_player::decode_audio(&path, &temp, &cancel, &mut |p| {
                let _ = progress_jobs.send(Job::DecodeProgress(p));
            })
            .map(|samples| {
                let peaks = samples
                    .chunks(PEAK_SAMPLES)
                    .map(|chunk| {
                        let (lo, hi, sq) = chunk.iter().fold((0.0_f32, 0.0_f32, 0.0_f32), |(lo, hi, sq), s| (lo.min(*s), hi.max(*s), sq + s * s));
                        (lo, hi, (sq / chunk.len().max(1) as f32).sqrt())
                    })
                    .collect();
                let duration = samples.len() as f64 / SAMPLE_RATE as f64;
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Media { name, samples: Arc::new(samples), peaks, duration }
            });
            let _ = jobs.send(Job::Decoded { path, result });
        });
        if let Err(error) = spawned {
            self.decoding = None;
            self.problem(format!("Could not start reading the file: {error}"));
        }
    }

    fn selection(&self) -> Option<(f64, f64)> {
        let (a, b) = (self.in_mark?, self.out_mark?);
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        (end - start >= 0.05).then_some((start, end))
    }

    fn selection_samples(&self) -> Option<(f64, f64, Vec<f32>)> {
        let media = self.media.as_ref()?;
        let (start, end) = self.selection()?;
        let from = ((start * SAMPLE_RATE as f64) as usize).min(media.samples.len());
        let to = ((end * SAMPLE_RATE as f64) as usize).min(media.samples.len());
        Some((start, end, media.samples[from..to].to_vec()))
    }

    fn add_selection_to(&mut self, card: u64) {
        let Some((start, end, samples)) = self.selection_samples() else {
            self.problem("Mark the part where only this person talks first (drag on the timeline, or use I and O).");
            return;
        };
        self.clip_busy = true;
        self.note("Making voiceprints…");
        let jobs = self.jobs_tx.clone();
        let model = self.model.clone();
        let model_path = self.model_path.clone();
        let spawned = thread::Builder::new().name("salin-voiceid-clip".to_owned()).spawn(move || {
            let result = with_model(&model, &model_path, |model| model.embed_clip(&samples));
            let _ = jobs.send(Job::ClipDone { card, start, end, result });
        });
        if let Err(error) = spawned {
            self.clip_busy = false;
            self.problem(format!("Could not start making voiceprints: {error}"));
        }
    }

    fn start_test(&mut self) {
        let Some(media) = self.media.as_ref() else { return };
        let samples = media.samples.clone();
        self.testing = Some(0.0);
        self.test_lines.clear();
        let jobs = self.jobs_tx.clone();
        let model = self.model.clone();
        let model_path = self.model_path.clone();
        let spawned = thread::Builder::new().name("salin-voiceid-test".to_owned()).spawn(move || {
            let result = with_model(&model, &model_path, |model| {
                let mut splitter = PhraseSplitter::new();
                let mut phrases = VecDeque::new();
                for block in samples.chunks(SAMPLE_RATE / 10) {
                    splitter.push(block, &mut phrases);
                }
                splitter.flush(&mut phrases);
                let total = phrases.len().max(1);
                let mut lines = Vec::with_capacity(phrases.len());
                for (index, phrase) in phrases.into_iter().enumerate() {
                    let speech = voiceprint::speech_only(&phrase.samples);
                    let speech_seconds = voiceprint::seconds(speech.len());
                    let print = if speech_seconds >= voiceprint::MIN_SPEECH_SECONDS { model.embed(&speech).ok() } else { None };
                    let start = phrase.start_sample as f64 / SAMPLE_RATE as f64;
                    lines.push(TestLine { start, end: start + phrase.samples.len() as f64 / SAMPLE_RATE as f64, speech: speech_seconds, print });
                    let _ = jobs.send(Job::TestProgress((index + 1) as f32 / total as f32));
                }
                Ok(lines)
            });
            let _ = jobs.send(Job::TestDone(result));
        });
        if let Err(error) = spawned {
            self.testing = None;
            self.problem(format!("Could not start the test: {error}"));
        }
    }

    /// Space, arrows, I/O and Escape while no text box has the keyboard.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if !self.player.is_active() || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (space, left, right, shift, key_i, key_o, escape, key_p) = ctx.input(|i| {
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.modifiers.shift,
                i.key_pressed(Key::I),
                i.key_pressed(Key::O),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::P),
            )
        });
        let now = self.player.playback_info().0;
        if space {
            self.play_until = None;
            let result = self.player.toggle_pause();
            self.player_result(result);
        }
        if left || right {
            let direction = if right { 1 } else { -1 };
            let result = if shift { self.player.seek_seconds(5 * direction) } else { self.player.step_frame(direction) };
            self.player_result(result);
        }
        if key_i {
            self.in_mark = Some(now);
        }
        if key_o {
            self.out_mark = Some(now);
        }
        if escape {
            self.in_mark = None;
            self.out_mark = None;
        }
        if key_p {
            self.play_selection();
        }
    }

    fn play_selection(&mut self) {
        if let Some((start, end)) = self.selection() {
            let result = self.player.seek_absolute(start).and_then(|_| self.player.play());
            self.player_result(result);
            self.play_until = Some(end);
        }
    }

    fn play_range(&mut self, start: f64, end: f64) {
        let result = self.player.seek_absolute(start).and_then(|_| self.player.play());
        self.player_result(result);
        self.play_until = Some(end);
    }

    /// Draws the page. Returns true when the cards changed (save them).
    pub fn show(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &mut MatchSettings, model_ready: bool, download: &mut dyn FnMut(&mut egui::Ui)) -> bool {
        let mut changed = self.poll_jobs(store);
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        for (text, kind) in self.player.take_console_notes() {
            if kind >= 2 {
                self.problem(text);
            }
        }
        if let Some(until) = self.play_until {
            if self.player.is_paused() {
                self.play_until = None;
            } else if self.player.playback_info().0 >= until {
                let _ = self.player.pause();
                self.play_until = None;
            }
        }
        if self.decoding.is_some() || self.testing.is_some() || self.clip_busy {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        egui::SidePanel::right("salin_voiceid_side")
            .resizable(true)
            .default_width(330.0)
            .width_range(280.0..=480.0)
            .frame(egui::Frame::none().fill(theme::panel_fill()).inner_margin(egui::Margin { left: 8.0, right: 2.0, top: 0.0, bottom: 0.0 }))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (side, name) in [(Side::People, "People"), (Side::Matching, "Matching")] {
                        if ui.selectable_label(self.side == side, name).clicked() {
                            self.side = side;
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("salin_voiceid_side_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - 6.0);
                    if !model_ready {
                        download(ui);
                    }
                    if store.model_mismatch() {
                        ui.label(RichText::new("These voiceprints were made with a different voiceprint model and can't be used. Add new clips to each card.").size(11.0).color(WARN));
                        controls::section_divider(ui);
                    }
                    match self.side {
                        Side::People => changed |= self.people(ui, store, model_ready),
                        Side::Matching => matching_settings(ui, store, settings),
                    }
                });
            });

        egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::panel_fill())).show_inside(ui, |ui| {
            self.player_area(ui, store, settings, model_ready);
        });
        changed
    }

    fn player_area(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings, model_ready: bool) {
        let width = ui.available_width();
        let test_height = if self.test_lines.is_empty() && self.testing.is_none() { 0.0 } else { 150.0 };
        let video_height = (ui.available_height() - 250.0 - test_height).min(width * 9.0 / 16.0).max(120.0);
        let (video_rect, _) = ui.allocate_exact_size(Vec2::new(width, video_height), Sense::hover());
        video_player::render_video_canvas_at(ui, &mut self.player, video_rect);
        if self.player.is_active() && self.player.display_size().is_none() {
            ui.painter().text(video_rect.center(), Align2::CENTER_CENTER, "Sound only", FontId::proportional(14.0), theme::muted());
        }
        if let Some(progress) = self.decoding {
            let card = Rect::from_center_size(video_rect.center(), Vec2::new(260.0, 54.0));
            ui.painter().rect_filled(card, 0.0, Color32::from_rgba_unmultiplied(28, 31, 38, 240));
            ui.painter().text(card.center() - Vec2::new(0.0, 10.0), Align2::CENTER_CENTER, "Reading the sound…", FontId::proportional(13.0), Color32::from_rgb(232, 234, 238));
            let bar = Rect::from_min_size(card.left_bottom() + Vec2::new(16.0, -18.0), Vec2::new(card.width() - 32.0, 4.0));
            ui.painter().rect_filled(bar, 0.0, theme::field_fill());
            ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * progress, bar.height())), 0.0, theme::accent());
        }
        ui.add_space(4.0);
        self.transport(ui);
        ui.add_space(2.0);
        self.timeline(ui, store, settings);
        ui.add_space(4.0);
        self.selection_row(ui, store, model_ready);
        if let Some((text, color)) = &self.message {
            ui.label(RichText::new(text).size(11.0).color(*color));
        }
        if test_height > 0.0 {
            controls::section_divider(ui);
            self.test_panel(ui, store, settings);
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if ui.button("Open…").on_hover_text("Open a video or audio file. Only its sound is used for VoiceID.").clicked() {
                self.open_dialog();
            }
            if let Some(media) = &self.media {
                ui.label(RichText::new(&media.name).size(11.0).color(theme::muted())).on_hover_text(&media.name);
            }
            let room = 300.0_f32.min(ui.available_width());
            ui.add_space((ui.available_width() - room).max(0.0));
            let active = self.player.is_active();
            ui.allocate_ui_with_layout(Vec2::new(room, 20.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_enabled_ui(active, |ui| {
                    let mute_text = if self.muted { "🔇" } else { "🔊" };
                    if ui.button(mute_text).on_hover_text(if self.muted { "Sound off; click to turn it on" } else { "Turn the sound off" }).clicked() {
                        self.muted = !self.muted;
                        self.apply_volume();
                    }
                    if controls::slider_f32(ui, &mut self.volume, 0.0..=100.0, 5.0, "Volume", " %", "Player volume. Playing here also reaches Translate when it is running.", 100.0) {
                        self.muted = false;
                        self.apply_volume();
                    }
                });
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let active = self.player.is_active();
            let (now, duration, ..) = self.player.playback_info();
            ui.add_enabled_ui(active, |ui| {
                if ui.button("⏮").on_hover_text("Back 5 s (Shift+←)").clicked() {
                    let r = self.player.seek_seconds(-5);
                    self.player_result(r);
                }
                if ui.button("◀|").on_hover_text("One frame back (←)").clicked() {
                    let r = self.player.step_frame(-1);
                    self.player_result(r);
                }
                let play = if self.player.is_paused() { "▶ Play" } else { "⏸ Pause" };
                if ui.add(egui::Button::new(RichText::new(play).strong()).min_size(Vec2::new(70.0, 0.0))).on_hover_text("Play or pause (Space)").clicked() {
                    self.play_until = None;
                    let r = self.player.toggle_pause();
                    self.player_result(r);
                }
                if ui.button("|▶").on_hover_text("One frame forward (→)").clicked() {
                    let r = self.player.step_frame(1);
                    self.player_result(r);
                }
                if ui.button("⏭").on_hover_text("Forward 5 s (Shift+→)").clicked() {
                    let r = self.player.seek_seconds(5);
                    self.player_result(r);
                }
            });
            ui.label(RichText::new(format!("{} / {}", clock_fine(now), clock(duration))).monospace().size(11.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(active, |ui| {
                    let speed = self.player.speed();
                    for choice in [2.0, 1.5, 1.0, 0.75, 0.5, 0.25] {
                        let label = format!("{choice}×");
                        if ui.selectable_label((speed - choice).abs() < 0.01, label).on_hover_text("Playback speed").clicked() {
                            let r = self.player.set_speed(choice);
                            self.player_result(r);
                        }
                    }
                });
            });
        });
    }

    fn timeline(&mut self, ui: &mut egui::Ui, store: &Store, settings: &MatchSettings) {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 96.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::field_fill());
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, Color32::from_gray(60)));
        let Some(media) = &self.media else {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Open a file to see its sound here", FontId::proportional(12.0), theme::muted());
            return;
        };
        if rect.width() < 2.0 {
            return;
        }
        let duration = media.duration.max(0.1);
        if self.view_len <= 0.0 || !self.view_len.is_finite() || !self.view_start.is_finite() {
            self.view_start = 0.0;
            self.view_len = duration;
        }
        self.view_len = self.view_len.clamp(1.0_f64.min(duration), duration);
        self.view_start = self.view_start.clamp(0.0, (duration - self.view_len).max(0.0));
        let (view_start, view_len) = (self.view_start, self.view_len);
        let x_of = |t: f64| rect.left() + ((t - view_start) / view_len) as f32 * rect.width();
        let t_of = |x: f32| (view_start + ((x - rect.left()) / rect.width()) as f64 * view_len).clamp(0.0, duration);

        // Bands: test results along the top, clips added from this file along the bottom.
        let band = 7.0;
        let wave_rect = Rect::from_min_max(rect.min + Vec2::new(0.0, band + 2.0), rect.max - Vec2::new(0.0, band + 14.0));
        let mid = wave_rect.center().y;
        let half = wave_rect.height() / 2.0;
        let columns = rect.width().max(1.0) as usize;
        let peaks_per_second = 100.0;
        for column in 0..columns {
            let t0 = view_start + view_len * column as f64 / columns as f64;
            let t1 = view_start + view_len * (column + 1) as f64 / columns as f64;
            let p0 = (t0 * peaks_per_second) as usize;
            let p1 = ((t1 * peaks_per_second).ceil() as usize).max(p0 + 1).min(media.peaks.len());
            if p0 >= p1 {
                continue;
            }
            let (lo, hi, rms) = media.peaks[p0..p1].iter().fold((0.0_f32, 0.0_f32, 0.0_f32), |(l, h, r), (a, b, c)| (l.min(*a), h.max(*b), r.max(*c)));
            let x = rect.left() + column as f32 + 0.5;
            // Peaks faint, average loudness bright: speech and music read apart.
            painter.line_segment(
                [Pos2::new(x, mid - hi.clamp(0.0, 1.0) * half), Pos2::new(x, mid - lo.clamp(-1.0, 0.0) * half + 0.5)],
                Stroke::new(1.0_f32, Color32::from_rgb(58, 72, 92)),
            );
            let r = (rms * 1.6).clamp(0.0, 1.0) * half;
            painter.line_segment([Pos2::new(x, mid - r), Pos2::new(x, mid + r + 0.5)], Stroke::new(1.0_f32, Color32::from_rgb(112, 140, 178)));
        }
        if !self.test_lines.is_empty() {
            let matcher = Matcher::new(store, settings);
            for line in &self.test_lines {
                let (x0, x1) = (x_of(line.start), x_of(line.end));
                if x1 < rect.left() || x0 > rect.right() {
                    continue;
                }
                let color = line
                    .print
                    .as_ref()
                    .and_then(|p| matcher.compare(p).label)
                    .map(|l| if l.unsure { rgb(l.color).gamma_multiply(0.45) } else { rgb(l.color) })
                    .unwrap_or(Color32::from_gray(70));
                painter.rect_filled(Rect::from_min_max(Pos2::new(x0, rect.top() + 1.0), Pos2::new(x1.max(x0 + 1.0), rect.top() + 1.0 + band)), 0.0, color);
            }
        }
        for clip in &self.added {
            let color = store.card(clip.card).map(|c| rgb(c.color)).unwrap_or(Color32::from_gray(90));
            let y = wave_rect.bottom() + 2.0;
            painter.rect_filled(Rect::from_min_max(Pos2::new(x_of(clip.start), y), Pos2::new(x_of(clip.end).max(x_of(clip.start) + 1.0), y + band)), 0.0, color);
        }
        // Selection and its markers.
        if let Some((start, end)) = self.selection() {
            let sel = Rect::from_min_max(Pos2::new(x_of(start), rect.top()), Pos2::new(x_of(end), rect.bottom() - 12.0));
            painter.rect_filled(sel, 0.0, theme::accent().gamma_multiply(0.18));
        }
        for (mark, label) in [(self.in_mark, "I"), (self.out_mark, "O")] {
            if let Some(t) = mark {
                let x = x_of(t);
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom() - 12.0)], Stroke::new(1.5_f32, theme::accent()));
                painter.text(Pos2::new(x + 2.0, rect.top() + band + 2.0), Align2::LEFT_TOP, label, FontId::proportional(9.0), theme::accent());
            }
        }
        // Ruler.
        let step = nice_step(view_len / (rect.width() as f64 / 90.0).max(1.0));
        let mut t = (view_start / step).ceil() * step;
        while t <= view_start + view_len {
            let x = x_of(t);
            painter.line_segment([Pos2::new(x, rect.bottom() - 12.0), Pos2::new(x, rect.bottom() - 8.0)], Stroke::new(1.0_f32, Color32::from_gray(90)));
            painter.text(Pos2::new(x + 2.0, rect.bottom() - 1.0), Align2::LEFT_BOTTOM, clock(t), FontId::proportional(9.0), theme::muted());
            t += step;
        }
        // Playhead.
        let now = self.player.playback_info().0;
        let x = x_of(now);
        if x >= rect.left() && x <= rect.right() {
            painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.5_f32, Color32::WHITE));
        }
        // Keep the playhead in view while playing.
        if !self.player.is_paused() && self.drag == Drag::None && (now > view_start + view_len || now < view_start) {
            self.view_start = (now - self.view_len * 0.1).max(0.0);
        }

        // Mouse: click seeks, drag marks a part, drag a marker moves it,
        // wheel zooms, Shift+wheel or middle-drag scrolls.
        let near = |mark: Option<f64>, pos: Pos2| mark.is_some_and(|t| (x_of(t) - pos.x).abs() <= 5.0);
        if let Some(pos) = response.hover_pos() {
            if near(self.in_mark, pos) || near(self.out_mark, pos) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let (scroll, shift, ctrl) = ui.input(|i| (i.raw_scroll_delta, i.modifiers.shift, i.modifiers.ctrl));
            let wheel = if scroll.y != 0.0 { scroll.y } else { scroll.x };
            if wheel != 0.0 {
                if shift || scroll.x != 0.0 && scroll.y == 0.0 {
                    self.view_start = (self.view_start - wheel as f64 / rect.width() as f64 * self.view_len).clamp(0.0, (duration - self.view_len).max(0.0));
                } else if !ctrl {
                    let anchor = t_of(pos.x);
                    let factor = if wheel > 0.0 { 0.8 } else { 1.25 };
                    let new_len = (self.view_len * factor).clamp(1.0_f64.min(duration), duration);
                    let ratio = ((pos.x - rect.left()) / rect.width()) as f64;
                    self.view_len = new_len;
                    self.view_start = (anchor - ratio * new_len).clamp(0.0, (duration - new_len).max(0.0));
                }
            }
        }
        if response.drag_started() {
            // Where the button went down, not where the drag was noticed.
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some(pos) = origin.or_else(|| response.interact_pointer_pos()) {
                let middle = ui.input(|i| i.pointer.middle_down());
                self.drag = if middle {
                    Drag::Pan(pos.x as f64, self.view_start)
                } else if near(self.in_mark, pos) {
                    Drag::InMark
                } else if near(self.out_mark, pos) {
                    Drag::OutMark
                } else {
                    Drag::Select(t_of(pos.x))
                };
            }
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                match self.drag {
                    Drag::Select(anchor) => {
                        self.in_mark = Some(anchor);
                        self.out_mark = Some(t_of(pos.x));
                    }
                    Drag::InMark => self.in_mark = Some(t_of(pos.x)),
                    Drag::OutMark => self.out_mark = Some(t_of(pos.x)),
                    Drag::Pan(x0, start0) => {
                        self.view_start = (start0 - (pos.x as f64 - x0) / rect.width() as f64 * self.view_len).clamp(0.0, (duration - self.view_len).max(0.0));
                    }
                    Drag::None => {}
                }
            }
        }
        if response.drag_stopped() {
            if let (Some(a), Some(b)) = (self.in_mark, self.out_mark) {
                if a > b {
                    self.in_mark = Some(b);
                    self.out_mark = Some(a);
                }
            }
            self.drag = Drag::None;
        }
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let r = self.player.seek_absolute(t_of(pos.x));
                self.player_result(r);
            }
        }
        response.on_hover_text("Click: go there · Drag: mark a part · Drag I/O: adjust · Wheel: zoom · Shift+wheel or middle-drag: scroll");
    }

    fn selection_row(&mut self, ui: &mut egui::Ui, store: &mut Store, model_ready: bool) {
        let active = self.media.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.add_enabled_ui(active, |ui| {
                let now = self.player.playback_info().0;
                if ui.button("Set in").on_hover_text("Start the marked part here (I)").clicked() {
                    self.in_mark = Some(now);
                }
                if ui.button("Set out").on_hover_text("End the marked part here (O)").clicked() {
                    self.out_mark = Some(now);
                }
                let has_selection = self.selection().is_some();
                if ui.add_enabled(has_selection, egui::Button::new("Play part")).on_hover_text("Play only the marked part (P)").clicked() {
                    self.play_selection();
                }
                if ui.add_enabled(self.in_mark.is_some() || self.out_mark.is_some(), egui::Button::new("Clear")).on_hover_text("Remove the marks (Esc)").clicked() {
                    self.in_mark = None;
                    self.out_mark = None;
                }
                if ui.button("Fit").on_hover_text("Show the whole file on the timeline").clicked() {
                    self.view_start = 0.0;
                    self.view_len = self.media.as_ref().map(|m| m.duration).unwrap_or(0.0);
                }
                ui.label(RichText::new(match self.selection() {
                    Some((s, e)) => format!("{} – {} · {:.1} s", clock_fine(s), clock_fine(e), e - s),
                    None => "No part marked".to_owned(),
                }).size(11.0).color(theme::muted()));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has_voices = store.cards.iter().any(|c| !c.clips.is_empty());
                let can_test = active && model_ready && has_voices && self.testing.is_none();
                let hint = if !has_voices { "Add clips to at least one VoiceID first" } else { "Run the whole file through VoiceID and show who each line would be given to" };
                if ui.add_enabled(can_test, egui::Button::new("Test")).on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                    self.start_test();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let ready = active && model_ready && self.selection().is_some() && !self.clip_busy;
            let choices: Vec<(Option<u64>, String)> = std::iter::once((None, "Choose a VoiceID…".to_owned()))
                .chain(store.cards.iter().map(|card| (Some(card.id), card.name.clone())))
                .collect();
            if self.assign_to.is_some_and(|id| store.card(id).is_none()) {
                self.assign_to = None;
            }
            if self.assign_to.is_none() {
                self.assign_to = self.selected_card;
            }
            ui.label("Add the marked part to");
            let shown = choices.iter().find(|(c, _)| *c == self.assign_to).map(|(_, t)| t.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("salin_voiceid_assign")
                .selected_text(shown)
                .width(150.0)
                .truncate()
                .icon(controls::dropdown_icon)
                .show_ui(ui, |ui| {
                    for (choice, text) in &choices {
                        if ui.selectable_label(*choice == self.assign_to, text).clicked() {
                            self.assign_to = *choice;
                        }
                    }
                });
            if ui.add_enabled(ready && self.assign_to.is_some(), egui::Button::new(RichText::new("Add clip").strong())).on_hover_text("Make voiceprints from the marked part and add them to this VoiceID").clicked() {
                if let Some(card) = self.assign_to {
                    self.add_selection_to(card);
                }
            }
            ui.separator();
            if ui.add_enabled(ready, egui::Button::new("New VoiceID from part")).on_hover_text("Make a new VoiceID card from the marked part, then name it").clicked() {
                let collection = self.filter.flatten();
                let id = store.add_card(None, collection);
                self.selected_card = Some(id);
                self.assign_to = Some(id);
                self.side = Side::People;
                self.focus_name = true;
                self.new_card = Some(id);
                self.add_selection_to(id);
            }
            if self.clip_busy {
                ui.spinner();
            }
        });
        if !model_ready && active {
            ui.label(RichText::new("Download the voiceprint model (People side panel) to add clips.").size(10.0).color(WARN));
        }
    }

    fn test_panel(&mut self, ui: &mut egui::Ui, store: &Store, settings: &MatchSettings) {
        ui.horizontal(|ui| {
            controls::section_title(ui, "Test");
            if let Some(progress) = self.testing {
                ui.add(egui::ProgressBar::new(progress).desired_width(160.0).show_percentage());
            } else {
                ui.label(RichText::new("Who each line would be given to, with the Matching settings. Click a line to hear it.").size(10.0).color(theme::muted()));
            }
        });
        let matcher = Matcher::new(store, settings);
        let now = self.player.playback_info().0;
        let mut play: Option<(f64, f64)> = None;
        egui::ScrollArea::vertical().id_salt("salin_voiceid_test").auto_shrink([false, false]).max_height(ui.available_height()).show(ui, |ui| {
            for line in &self.test_lines {
                let current = now >= line.start && now < line.end;
                let (text, color) = match line.print.as_ref().map(|p| matcher.compare(p)) {
                    None => (format!("too short ({:.1} s of speech)", line.speech), theme::muted()),
                    Some(result) => {
                        let best = result.best.and_then(|(id, s)| Some((store.card(id)?.name.clone(), s)));
                        let second = result.second.and_then(|(id, s)| Some((store.card(id)?.name.clone(), s)));
                        let next = second.map(|(n, ns)| format!("  ·  next {n} {:.0}%", ns * 100.0)).unwrap_or_default();
                        match (result.label, best) {
                            (Some(label), _) => (
                                format!("{} {:.0}%{next}", voiceid::name_tag(&label, false), label.score * 100.0),
                                if label.unsure { rgb(label.color).gamma_multiply(0.7) } else { rgb(label.color) },
                            ),
                            (None, Some((b, bs))) => (format!("no name  ·  closest {b} {:.0}%{next}", bs * 100.0), Color32::from_gray(150)),
                            (None, None) => ("no name  ·  no VoiceIDs in use".to_owned(), Color32::from_gray(150)),
                        }
                    }
                };
                let row = ui.horizontal(|ui| {
                    ui.label(RichText::new(clock_fine(line.start)).monospace().size(10.0).color(if current { Color32::WHITE } else { theme::muted() }));
                    ui.label(RichText::new(text).size(11.0).color(color));
                });
                let response = ui.interact(row.response.rect, ui.id().with(("test_line", line.start.to_bits())), Sense::click());
                if current {
                    ui.painter().rect_stroke(row.response.rect.expand(1.0), 0.0, Stroke::new(1.0_f32, SELECTED.gamma_multiply(0.6)));
                }
                if response.clicked() {
                    play = Some((line.start, line.end));
                }
            }
        });
        if let Some((start, end)) = play {
            self.play_range(start, end);
        }
    }

    fn people(&mut self, ui: &mut egui::Ui, store: &mut Store, model_ready: bool) -> bool {
        let mut changed = false;
        controls::section_title(ui, "Collections");
        let mut filters: Vec<(Option<Option<u64>>, String)> = vec![(None, "All VoiceIDs".to_owned())];
        filters.extend(store.collections.iter().map(|c| (Some(Some(c.id)), c.name.clone())));
        filters.push((Some(None), "Not in a collection".to_owned()));
        if self.filter.flatten().is_some_and(|id| store.collections.iter().all(|c| c.id != id)) {
            self.filter = None;
        }
        controls::dropdown_row(ui, "salin_voiceid_filter", "Show", "Which cards are listed below. New cards go into the collection shown.", &mut self.filter, &filters);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if ui.button("New collection").on_hover_text("A group of people, for example one idol group. Live naming can use one collection at a time.").clicked() {
                let id = store.add_collection(None);
                self.filter = Some(Some(id));
                changed = true;
            }
            if let Some(Some(id)) = self.filter {
                if self.confirm_delete_collection == Some(id) {
                    if ui.button(RichText::new("Delete it").color(BAD)).on_hover_text("Its cards stay, with no collection").clicked() {
                        store.remove_collection(id);
                        self.filter = None;
                        self.confirm_delete_collection = None;
                        changed = true;
                    }
                    if ui.button("Keep").clicked() {
                        self.confirm_delete_collection = None;
                    }
                } else if ui.button("Delete collection").clicked() {
                    self.confirm_delete_collection = Some(id);
                }
            }
        });
        if let Some(Some(id)) = self.filter {
            if let Some(collection) = store.collections.iter_mut().find(|c| c.id == id) {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    if ui.add(egui::TextEdit::singleline(&mut collection.name).desired_width(f32::INFINITY)).changed() {
                        changed = true;
                    }
                });
            }
        }
        controls::section_divider(ui);
        ui.horizontal(|ui| {
            controls::section_title(ui, "VoiceIDs");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("New VoiceID").on_hover_text("An empty card; add clips to it from the timeline").clicked() {
                    let id = store.add_card(None, self.filter.flatten());
                    self.selected_card = Some(id);
                    self.assign_to = Some(id);
                    self.focus_name = true;
                    changed = true;
                }
            });
        });
        let shown: Vec<u64> = store
            .cards
            .iter()
            .filter(|card| match self.filter {
                None => true,
                Some(collection) => card.collection == collection,
            })
            .map(|card| card.id)
            .collect();
        if shown.is_empty() {
            ui.label(RichText::new(if store.cards.is_empty() {
                "No VoiceIDs yet. Open a video, mark a part where one person talks, then press \"New VoiceID from part\"."
            } else {
                "No VoiceIDs in this collection."
            }).size(11.0).color(theme::muted()));
        }
        let columns = 2;
        let gap = 6.0;
        let card_width = ((ui.available_width() - gap) / columns as f32).floor();
        for row in shown.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for id in row {
                    if let Some(card) = store.card(*id) {
                        let number = store.cards.iter().position(|c| c.id == *id).unwrap_or(0) + 1;
                        let collection = if self.filter.is_none() { store.collection_name(card.collection).map(str::to_owned) } else { None };
                        if paint_card(ui, card, number, card_width, self.selected_card == Some(*id), collection.as_deref()).clicked() {
                            self.selected_card = Some(*id);
                            self.assign_to = Some(*id);
                            self.confirm_delete = None;
                        }
                    }
                }
            });
            ui.add_space(gap - 4.0);
        }
        if let Some(id) = self.selected_card {
            if store.card(id).is_none() {
                self.selected_card = None;
            } else {
                controls::section_divider(ui);
                changed |= self.card_details(ui, store, id, model_ready);
            }
        }
        changed
    }

    fn card_details(&mut self, ui: &mut egui::Ui, store: &mut Store, id: u64, model_ready: bool) -> bool {
        let mut changed = false;
        let collections: Vec<(Option<u64>, String)> = std::iter::once((None, "None".to_owned()))
            .chain(store.collections.iter().map(|c| (Some(c.id), c.name.clone())))
            .collect();
        let Some(card) = store.card_mut(id) else { return false };
        controls::section_title(ui, "Selected VoiceID");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(92.0, 18.0), Sense::hover());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, "Name", egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color());
            let edit = ui.add(egui::TextEdit::singleline(&mut card.name).desired_width(f32::INFINITY).hint_text("Who is this?"));
            if self.focus_name {
                edit.request_focus();
                self.focus_name = false;
            }
            if edit.changed() {
                changed = true;
            }
        });
        let before = card.color;
        controls::color_row(ui, "Colour", "The colour of this person's lines.", &mut card.color, before);
        changed |= card.color != before;
        changed |= controls::dropdown_row(ui, &format!("salin_card_collection_{id}"), "Collection", "Which group this person belongs to.", &mut card.collection, &collections);
        changed |= ui.checkbox(&mut card.enabled, "Use for live names").on_hover_text("Off keeps the card but never names a line with it.").changed();
        let seconds = card.speech_seconds();
        let (hint, color) = match voiceid::quality(seconds) {
            Quality::Empty => ("No clips yet: mark a part where only this person talks and press Add clip.", BAD),
            Quality::Weak => ("Weak: add more clips (30 s of speech or more works best).", BAD),
            Quality::Fair => ("Fair: more clips from other videos will make it more reliable.", WARN),
            Quality::Good => ("Good.", GOOD),
        };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(140.0), 6.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::field_fill());
            ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(rect.width() * (seconds / voiceid::GOOD_SECONDS).clamp(0.0, 1.0), rect.height())), 0.0, color);
            ui.label(RichText::new(format!("{seconds:.0} s of speech")).size(10.0).color(theme::muted()));
        });
        ui.label(RichText::new(hint).size(10.0).color(color));
        if !model_ready {
            ui.label(RichText::new("The voiceprint model is needed to add clips.").size(10.0).color(WARN));
        }
        if !card.clips.is_empty() {
            controls::section_title(ui, "Clips");
            let mut remove = None;
            for (index, clip) in card.clips.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Clip {} · {:.1} s · {}", index + 1, clip.speech_seconds, added_label(clip.added))).size(11.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Remove this clip").clicked() {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                card.clips.remove(index);
                changed = true;
            }
        }
        ui.add_space(4.0);
        if self.confirm_delete == Some(id) {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Delete this VoiceID and its clips?").color(BAD));
                if ui.button(RichText::new("Delete").color(BAD)).clicked() {
                    store.cards.retain(|c| c.id != id);
                    self.added.retain(|c| c.card != id);
                    self.selected_card = None;
                    self.confirm_delete = None;
                    changed = true;
                }
                if ui.button("Keep").clicked() {
                    self.confirm_delete = None;
                }
            });
        } else if ui.button("Delete VoiceID").clicked() {
            self.confirm_delete = Some(id);
        }
        changed
    }
}

/// The Matching side: when a line gets a name and how it looks.
fn matching_settings(ui: &mut egui::Ui, store: &Store, s: &mut MatchSettings) {
    let d = MatchSettings::default();
    controls::section_title(ui, "Live names");
    ui.checkbox(&mut s.enabled, "Name who is speaking").on_hover_text("Adds the VoiceID name to each translated line.");
    let mut collections: Vec<(Option<u64>, String)> = vec![(None, "All VoiceIDs".to_owned())];
    collections.extend(store.collections.iter().map(|c| (Some(c.id), c.name.clone())));
    if s.collection.is_some_and(|id| store.collections.iter().all(|c| c.id != id)) {
        s.collection = None;
    }
    controls::dropdown_row(ui, "salin_match_collection", "Use", "Only these people are matched. Pick the group you are watching: fewer people means fewer mix-ups.", &mut s.collection, &collections);
    let styles = vec![
        (LabelStyle::Both, "Name and colour".to_owned()),
        (LabelStyle::Name, "Name only".to_owned()),
        (LabelStyle::Colour, "Colour only".to_owned()),
    ];
    controls::dropdown_row(ui, "salin_match_style", "Show as", "Name: \"Ana: text\". Colour: the line in Ana's colour.", &mut s.style, &styles);
    ui.checkbox(&mut s.show_percent, "Show how sure (%)").on_hover_text("Adds the match percentage, handy while tuning.");
    controls::section_divider(ui);
    controls::section_title(ui, "Matching");
    let mut confidence = s.confidence * 100.0;
    if controls::slider_f32(ui, &mut confidence, 10.0..=95.0, 1.0, "Needed", " %", "How alike a line's voice and a VoiceID must be to show the name. Higher: fewer wrong names, more lines without a name.", d.confidence * 100.0) {
        s.confidence = confidence / 100.0;
    }
    let mut lead = s.lead * 100.0;
    if controls::slider_f32(ui, &mut lead, 0.0..=30.0, 1.0, "Lead", " %", "How much better the best VoiceID must be than the next best. Raise it when two people who sound alike get mixed up.", d.lead * 100.0) {
        s.lead = lead / 100.0;
    }
    controls::slider_f32(ui, &mut s.min_speech, 0.5..=4.0, 0.1, "Shortest", " s", "Lines with less speech than this get no name. Very short lines (\"yes\", laughs) are hard to tell apart.", d.min_speech);
    let unsure = vec![(WhenUnsure::Nothing, "No name".to_owned()), (WhenUnsure::Guess, "Guess (Name?)".to_owned())];
    controls::dropdown_row(ui, "salin_match_unsure", "When unsure", "What a line shows when the best match is close but not sure.", &mut s.when_unsure, &unsure);
    if s.when_unsure == WhenUnsure::Guess {
        let mut range = s.guess_range * 100.0;
        if controls::slider_f32(ui, &mut range, 0.0..=30.0, 1.0, "Guess range", " %", "How far below Needed a match may be and still be shown as a guess.", d.guess_range * 100.0) {
            s.guess_range = range / 100.0;
        }
    }
    controls::section_divider(ui);
    let in_use = Matcher::new(store, s).card_count();
    ui.label(RichText::new(format!("{in_use} VoiceID{} with clips in use.", if in_use == 1 { "" } else { "s" })).size(10.0).color(theme::muted()));
    ui.label(RichText::new("Tip: open a video, press Test under the timeline, then move these sliders and watch the names change.").size(10.0).color(theme::muted()));
}

fn paint_card(ui: &mut egui::Ui, card: &Card, number: usize, width: f32, selected: bool, collection: Option<&str>) -> egui::Response {
    let height = if collection.is_some() { 66.0 } else { 54.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter_at(rect.expand(2.0));
    let hovered = response.hovered();
    painter.rect_filled(rect, 0.0, if hovered { Color32::from_rgb(32, 36, 45) } else { theme::grip_fill() });
    let color = rgb(card.color);
    let dim = if card.enabled { 1.0 } else { 0.4 };
    painter.rect_filled(Rect::from_min_size(rect.min, Vec2::new(4.0, rect.height())), 0.0, color.gamma_multiply(dim));
    // Bakal's Face ID badge, for the card number.
    let badge = Rect::from_min_size(rect.min + Vec2::new(8.0, 5.0), Vec2::new(22.0, 14.0));
    painter.rect_filled(badge, 0.0, Color32::from_rgb(70, 118, 178).gamma_multiply(dim));
    painter.text(badge.center(), Align2::CENTER_CENTER, format!("#{number}"), FontId::proportional(9.0), Color32::WHITE);
    let name = if card.name.trim().is_empty() { "(no name)" } else { card.name.as_str() };
    painter.text(Pos2::new(badge.right() + 5.0, badge.center().y), Align2::LEFT_CENTER, name, FontId::proportional(13.0), color.gamma_multiply(dim.max(0.6)));
    let seconds = card.speech_seconds();
    let clips = card.clips.len();
    let mut detail = format!("{clips} clip{} · {seconds:.0} s", if clips == 1 { "" } else { "s" });
    if !card.enabled {
        detail.push_str(" · off");
    }
    painter.text(Pos2::new(rect.left() + 9.0, rect.top() + 29.0), Align2::LEFT_CENTER, detail, FontId::proportional(10.0), theme::muted());
    if let Some(collection) = collection {
        painter.text(Pos2::new(rect.left() + 9.0, rect.top() + 43.0), Align2::LEFT_CENTER, collection, FontId::proportional(9.0), theme::muted().gamma_multiply(0.8));
    }
    let meter = Rect::from_min_size(Pos2::new(rect.left() + 9.0, rect.bottom() - 8.0), Vec2::new(rect.width() - 16.0, 3.0));
    painter.rect_filled(meter, 0.0, theme::field_fill());
    let fill = match voiceid::quality(seconds) {
        Quality::Empty | Quality::Weak => BAD,
        Quality::Fair => WARN,
        Quality::Good => GOOD,
    };
    painter.rect_filled(Rect::from_min_size(meter.min, Vec2::new(meter.width() * (seconds / voiceid::GOOD_SECONDS).clamp(0.0, 1.0), meter.height())), 0.0, fill);
    // Bakal's card frame: selected bright blue 2 px, otherwise grey.
    let (stroke_width, stroke_color) = if selected { (2.0_f32, SELECTED) } else { (1.0_f32, Color32::from_gray(60)) };
    painter.rect_stroke(rect, 0.0, Stroke::new(stroke_width, stroke_color));
    response.on_hover_text(if card.enabled { "Click to select" } else { "Click to select · not used for live names" })
}

/// Runs work with the voiceprint model, loading it the first time.
fn with_model<T>(model: &Mutex<Option<VoiceprintModel>>, path: &std::path::Path, work: impl FnOnce(&mut VoiceprintModel) -> Result<T, String>) -> Result<T, String> {
    let mut guard = model.lock().map_err(|_| "the voiceprint model is unavailable after an earlier failure".to_owned())?;
    if guard.is_none() {
        *guard = Some(VoiceprintModel::load(path)?);
    }
    work(guard.as_mut().expect("loaded above"))
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn clock_fine(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    let whole = seconds as u64;
    let hundredths = ((seconds - whole as f64) * 100.0) as u64;
    if whole >= 3600 {
        format!("{}:{:02}:{:02}.{:02}", whole / 3600, (whole % 3600) / 60, whole % 60, hundredths)
    } else {
        format!("{}:{:02}.{:02}", whole / 60, whole % 60, hundredths)
    }
}

fn added_label(unix: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(unix);
    let ago = now.saturating_sub(unix);
    match ago {
        0..=89 => "just now".to_owned(),
        90..=5399 => format!("{} min ago", ago / 60),
        5400..=129_599 => format!("{} h ago", ago / 3600),
        _ => format!("{} days ago", ago / 86_400),
    }
}

/// A ruler step (seconds) close to the wanted one: 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60…
fn nice_step(wanted: f64) -> f64 {
    for step in [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0] {
        if step >= wanted {
            return step;
        }
    }
    7200.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_and_steps() {
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock_fine(65.25), "1:05.25");
        assert_eq!(nice_step(0.7), 1.0);
        assert_eq!(nice_step(40.0), 60.0);
    }
}
