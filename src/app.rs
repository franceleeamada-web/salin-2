use crate::audio;
use crate::engine;
use crate::events::{TranscriptEntry, TranslationMode, UiEvent};
use crate::model;
use crate::overlay::{self, OverlayState, SharedOverlay};
use crate::settings::{self, Settings};
use crate::theme;
use crate::transcript;
use eframe::egui::{self, Align, Color32, FontId, Layout, RichText, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SIDE_PANEL_WIDTH: f32 = 292.0;
const DETECTION_LABEL: &str = "Detected from the speech; re-checked every 30 s";

pub struct SalinApp {
    model_path: PathBuf,
    model_dir: PathBuf,
    events_tx: Sender<UiEvent>,
    events_rx: Receiver<UiEvent>,
    model_ready: bool,
    downloading: bool,
    download_cancel: Arc<AtomicBool>,
    download_handle: Option<JoinHandle<()>>,
    download_bytes: u64,
    download_total: Option<u64>,
    mode: TranslationMode,
    manual_language: String,
    languages: Vec<(String, String)>,
    entries: Vec<TranscriptEntry>,
    status: String,
    last_error: Option<String>,
    detected_language: String,
    detected_code: String,
    detected_confidence: f32,
    audio_level: f32,
    backend: String,
    starting: bool,
    running: bool,
    stop_flag: Option<Arc<AtomicBool>>,
    pending_audio_tx: Option<SyncSender<Vec<f32>>>,
    workers: Vec<JoinHandle<()>>,
    started_at: Option<Instant>,
    clipboard_notice: String,
    settings_tab: bool,
    panel_right: bool,
    partial: String,
    speed_ratio: Option<f32>,
    overlay: SharedOverlay,
    overlay_position: Option<egui::Pos2>,
    overlay_size: egui::Vec2,
    settings_path: PathBuf,
    saved_settings: Settings,
    settings_changed_at: Option<Instant>,
    /// The last save failed with this message; shown once, retried on the
    /// next change.
    settings_save_error: Option<String>,
}

impl SalinApp {
    pub fn new(model_path: PathBuf, data_dir: PathBuf) -> Self {
        let model_ready = model::model_is_ready(&model_path);
        let settings_path = settings::settings_path(&data_dir);
        let (saved, settings_problem) = match settings::load(&settings_path) {
            settings::Loaded::Ok(saved) => (saved, None),
            settings::Loaded::Missing => (Settings::default(), None),
            settings::Loaded::Damaged { error, kept_as } => {
                let kept = kept_as
                    .map(|path| format!(" The old file was kept as {}.", path.display()))
                    .unwrap_or_else(|| " The old file could not be copied aside.".to_owned());
                (Settings::default(), Some(format!("Settings could not be loaded, so the defaults are used: {error}.{kept}")))
            }
        };
        let model_dir = data_dir.join("models");
        let (events_tx, events_rx) = mpsc::channel();
        let mut languages = Vec::new();
        for id in 0..=whisper_rs::get_lang_max_id() {
            if let (Some(code), Some(name)) = (whisper_rs::get_lang_str(id), whisper_rs::get_lang_str_full(id)) {
                languages.push((code.to_owned(), title_case(name)));
            }
        }
        languages.sort_by(|a, b| a.1.cmp(&b.1));
        Self {
            model_ready,
            model_path,
            model_dir,
            events_tx,
            events_rx,
            downloading: false,
            download_cancel: Arc::new(AtomicBool::new(false)),
            download_handle: None,
            download_bytes: 0,
            download_total: None,
            mode: saved.mode,
            manual_language: saved.manual_language.clone(),
            languages,
            entries: Vec::new(),
            status: if model_ready {
                "Ready".to_owned()
            } else {
                "Whisper Medium model needs to be installed".to_owned()
            },
            last_error: settings_problem,
            detected_language: "Not detected".to_owned(),
            detected_code: String::new(),
            detected_confidence: 0.0,
            audio_level: 0.0,
            backend: "Not loaded".to_owned(),
            starting: false,
            running: false,
            stop_flag: None,
            pending_audio_tx: None,
            workers: Vec::new(),
            started_at: None,
            clipboard_notice: String::new(),
            settings_tab: false,
            panel_right: saved.panel_right,
            partial: String::new(),
            speed_ratio: None,
            overlay: Arc::new(Mutex::new(OverlayState::with_settings(saved.overlay))),
            overlay_position: saved.overlay_position.map(|[x, y]| egui::Pos2::new(x, y)),
            overlay_size: saved
                .overlay_size
                .map(|[w, h]| egui::Vec2::new(w, h))
                .unwrap_or(overlay::DEFAULT_SIZE),
            settings_path,
            saved_settings: saved,
            settings_changed_at: None,
            settings_save_error: None,
        }
    }

    fn poll_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                UiEvent::Status(status) => self.status = status,
                UiEvent::ModelProgress { downloaded, total } => {
                    self.download_bytes = downloaded;
                    self.download_total = total;
                    self.status = "Downloading Whisper Medium".to_owned();
                }
                UiEvent::ModelReady => {
                    self.model_ready = true;
                    self.downloading = false;
                    self.download_bytes = 0;
                    self.download_total = None;
                    self.status = "Whisper Medium installed".to_owned();
                    self.last_error = None;
                    self.join_finished_workers();
                }
                UiEvent::ModelError(error) => {
                    self.downloading = false;
                    if !error.to_ascii_lowercase().contains("cancelled") {
                        self.last_error = Some(error.clone());
                        self.status = "Model download failed".to_owned();
                    } else {
                        self.status = "Download cancelled".to_owned();
                    }
                    self.join_finished_workers();
                }
                UiEvent::EngineReady { backend } => {
                    self.backend = backend;
                    self.starting = false;
                    self.running = true;
                    self.status = "Listening to PC audio".to_owned();
                    self.started_at = Some(Instant::now());
                    if let (Some(audio_tx), Some(stop)) = (self.pending_audio_tx.take(), self.stop_flag.clone()) {
                        let events = self.events_tx.clone();
                        let handle = thread::Builder::new()
                            .name("salin-system-audio".to_owned())
                            .spawn(move || {
                                if let Err(error) = audio::run_system_loopback(stop.clone(), audio_tx, events.clone()) {
                                    let _ = events.send(UiEvent::Error(format!("System audio capture failed: {error:#}")));
                                    stop.store(true, Ordering::Relaxed);
                                }
                            });
                        if let Ok(handle) = handle {
                            self.workers.push(handle);
                        } else {
                            self.last_error = Some("Could not start the Windows audio capture thread".to_owned());
                            self.stop_session();
                        }
                    }
                }
                UiEvent::LanguageDetected { code, name, confidence } => {
                    self.detected_code = code;
                    self.detected_language = name;
                    self.detected_confidence = confidence;
                }
                UiEvent::Transcript(entry) => {
                    self.partial.clear();
                    if let Ok(mut overlay) = self.overlay.lock() {
                        overlay.push_line(&entry.text);
                    }
                    self.entries.push(entry);
                    if self.entries.len() > 100_000 {
                        self.entries.drain(..10_000);
                    }
                }
                UiEvent::Partial(text) => {
                    if let Ok(mut overlay) = self.overlay.lock() {
                        overlay.set_partial(&text);
                    }
                    self.partial = text;
                }
                UiEvent::Performance { speed_ratio, backlog_seconds: _ } => self.speed_ratio = Some(speed_ratio),
                UiEvent::AudioLevel(level) => self.audio_level = level,
                UiEvent::Error(error) => {
                    self.last_error = Some(error.clone());
                    self.status = "A problem stopped translation".to_owned();
                    if let Some(stop) = &self.stop_flag {
                        stop.store(true, Ordering::Relaxed);
                    }
                }
                UiEvent::SessionStopped => {
                    self.running = false;
                    self.starting = false;
                    self.stop_flag = None;
                    self.pending_audio_tx = None;
                    self.started_at = None;
                    self.partial.clear();
                    if let Ok(mut overlay) = self.overlay.lock() {
                        overlay.set_partial("");
                    }
                    if self.last_error.is_none() {
                        self.status = "Stopped".to_owned();
                    }
                    self.join_finished_workers();
                }
            }
        }
    }

    fn join_finished_workers(&mut self) {
        let mut index = 0;
        while index < self.workers.len() {
            if self.workers[index].is_finished() {
                let handle = self.workers.swap_remove(index);
                let _ = handle.join();
            } else {
                index += 1;
            }
        }
        if self.download_handle.as_ref().is_some_and(|handle| handle.is_finished()) {
            if let Some(handle) = self.download_handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn begin_download(&mut self) {
        if self.downloading || self.model_ready {
            return;
        }
        self.last_error = None;
        self.download_cancel = Arc::new(AtomicBool::new(false));
        self.downloading = true;
        self.download_bytes = 0;
        self.download_total = None;
        let path = model::model_path(&self.model_dir);
        self.download_handle = Some(model::start_download(
            path,
            self.events_tx.clone(),
            self.download_cancel.clone(),
        ));
    }

    fn cancel_download(&mut self) {
        self.download_cancel.store(true, Ordering::Relaxed);
        self.status = "Cancelling download".to_owned();
    }

    fn start_session(&mut self) {
        if self.running || self.starting || !self.model_ready {
            return;
        }
        self.last_error = None;
        self.entries.clear();
        self.partial.clear();
        self.speed_ratio = None;
        if let Ok(mut overlay) = self.overlay.lock() {
            overlay.clear();
        }
        self.detected_language = if self.mode == TranslationMode::Manual {
            self.languages.iter().find(|(code, _)| code == &self.manual_language).map(|(_, name)| name.clone()).unwrap_or_else(|| "Manual".to_owned())
        } else {
            "Listening for speech".to_owned()
        };
        self.detected_code = if self.mode == TranslationMode::Manual { self.manual_language.clone() } else { String::new() };
        self.detected_confidence = 0.0;
        self.starting = true;
        self.status = "Loading Whisper Medium".to_owned();
        let (audio_tx, audio_rx) = mpsc::sync_channel::<Vec<f32>>(600);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(stop.clone());
        self.pending_audio_tx = Some(audio_tx);

        let model_path = self.model_path.clone();
        let mode = self.mode;
        let manual = self.manual_language.clone();
        let events = self.events_tx.clone();
        let thread_stop = stop.clone();
        match thread::Builder::new()
            .name("salin-whisper-worker".to_owned())
            .spawn(move || {
                if let Err(error) = engine::run_translation_worker(
                    model_path,
                    mode,
                    manual,
                    audio_rx,
                    events.clone(),
                    thread_stop.clone(),
                ) {
                    let _ = events.send(UiEvent::Error(format!("Translation engine failed: {error:#}")));
                    thread_stop.store(true, Ordering::Relaxed);
                }
                let _ = events.send(UiEvent::SessionStopped);
            })
        {
            Ok(handle) => self.workers.push(handle),
            Err(error) => {
                self.starting = false;
                self.stop_flag = None;
                self.pending_audio_tx = None;
                self.last_error = Some(format!("Could not start the translation worker: {error}"));
                self.status = "Could not start translation".to_owned();
            }
        }
    }

    fn stop_session(&mut self) {
        if let Some(stop) = &self.stop_flag {
            stop.store(true, Ordering::Relaxed);
        }
        self.pending_audio_tx = None;
        if self.running || self.starting {
            self.status = "Stopping".to_owned();
        }
    }

    fn copy_transcript(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(transcript::as_plain_text(&self.entries))) {
            Ok(()) => self.clipboard_notice = "Copied".to_owned(),
            Err(error) => self.clipboard_notice = format!("Copy failed: {error}"),
        }
    }

    fn save_txt(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().set_file_name("Salin transcript.txt").add_filter("Text", &["txt"]).save_file() {
            match transcript::save_txt(&path, &self.entries) {
                Ok(()) => self.clipboard_notice = format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()),
                Err(error) => self.last_error = Some(format!("Could not save TXT: {error:#}")),
            }
        }
    }

    fn save_srt(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().set_file_name("Salin subtitles.srt").add_filter("SubRip subtitles", &["srt"]).save_file() {
            match transcript::save_srt(&path, &self.entries) {
                Ok(()) => self.clipboard_notice = format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()),
                Err(error) => self.last_error = Some(format!("Could not save SRT: {error:#}")),
            }
        }
    }

    fn language_label(&self) -> String {
        self.languages.iter().find(|(code, _)| code == &self.manual_language)
            .map(|(code, name)| format!("{name} ({code})"))
            .unwrap_or_else(|| "Malay (ms)".to_owned())
    }

    fn show_top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("salin_top_bar")
            .frame(egui::Frame::none().fill(theme::grip_fill()).inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Salin").font(FontId::proportional(19.0)).strong());
                    ui.label(RichText::new(env!("CARGO_PKG_VERSION")).size(11.0).color(theme::muted()));
                    ui.separator();
                    let status_color = if self.last_error.is_some() { Color32::from_rgb(225, 112, 102) } else if self.running { Color32::from_rgb(145, 190, 150) } else { theme::muted() };
                    ui.label(RichText::new(&self.status).color(status_color));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.running {
                            if let Some(ratio) = self.speed_ratio {
                                let (text, color) = if ratio <= 1.0 {
                                    (format!("{} · {:.1}× real time", self.backend, ratio), theme::muted())
                                } else {
                                    (format!("{} · {:.1}× real time — too slow", self.backend, ratio), Color32::from_rgb(225, 170, 102))
                                };
                                ui.label(RichText::new(text).size(10.0).color(color));
                            } else {
                                ui.label(RichText::new(&self.backend).size(10.0).color(theme::muted()));
                            }
                            ui.separator();
                        }
                        ui.label(RichText::new(format!("{}%", (self.audio_level * 100.0).round() as u32)).monospace().size(10.0).color(theme::muted()));
                        let width = (self.audio_level * 62.0).clamp(2.0, 62.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 0.0, theme::field_fill());
                        let level_rect = egui::Rect::from_min_size(rect.min, Vec2::new(width, rect.height()));
                        ui.painter().rect_filled(level_rect, 0.0, theme::accent());
                        ui.label(RichText::new(if self.running { "LIVE" } else { "LOCAL" }).size(10.0).strong().color(theme::muted()));
                    });
                });
            });
    }

    fn show_side_panel(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::none()
            .fill(theme::panel_fill())
            .stroke(Stroke::new(1.0, theme::panel_edge()))
            .inner_margin(egui::Margin::same(8.0));

        if self.panel_right {
            egui::SidePanel::right("salin_side_panel")
                .default_width(SIDE_PANEL_WIDTH)
                .resizable(true)
                .frame(frame)
                .show(ctx, |ui| self.side_panel_contents(ui));
        } else {
            egui::SidePanel::left("salin_side_panel")
                .default_width(SIDE_PANEL_WIDTH)
                .resizable(true)
                .frame(frame)
                .show(ctx, |ui| self.side_panel_contents(ui));
        }
    }

    fn side_panel_contents(&mut self, ui: &mut egui::Ui) {
        // Bakal 1.2.16's side-panel pattern: compact icon-style tabs on the
        // left, panel actions on the right, and one scrolling content area.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if ui.selectable_label(!self.settings_tab, "Translate").clicked() {
                self.settings_tab = false;
            }
            if ui.selectable_label(self.settings_tab, "Settings").clicked() {
                self.settings_tab = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let destination = if self.panel_right { "Move panel left" } else { "Move panel right" };
                if ui.small_button("↔").on_hover_text(destination).clicked() {
                    self.panel_right = !self.panel_right;
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_source(if self.settings_tab { "salin_settings_scroll" } else { "salin_translate_scroll" })
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                if self.settings_tab {
                    self.settings_panel_content(ui);
                } else {
                    self.translate_panel_content(ui);
                }
            });
    }

    fn translate_panel_content(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Translate").size(11.0).strong().color(theme::muted()));
        egui::ComboBox::from_id_source("salin_translation_mode")
            .selected_text(self.mode.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.mode, TranslationMode::AutoNonEnglish, "Automatic");
                ui.selectable_value(&mut self.mode, TranslationMode::AlwaysEnglish, "Always English");
                ui.selectable_value(&mut self.mode, TranslationMode::Manual, "Manual language");
            });
        if self.mode == TranslationMode::Manual {
            ui.add_space(5.0);
            ui.label(RichText::new("Language").size(11.0).strong().color(theme::muted()));
            egui::ComboBox::from_id_source("salin_manual_language")
                .selected_text(self.language_label())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (code, name) in &self.languages {
                        ui.selectable_value(&mut self.manual_language, code.clone(), format!("{name} ({code})"));
                    }
                });
        }
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new("Output").size(11.0).strong().color(theme::muted()));
        ui.horizontal(|ui| {
            ui.label("Target");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("English").color(theme::accent()).strong());
            });
        });
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new("Detected language").size(11.0).strong().color(theme::muted()));
        ui.label(RichText::new(if self.detected_code.is_empty() {
            self.detected_language.clone()
        } else {
            format!("{} ({})", self.detected_language, self.detected_code)
        }).strong());
        if self.mode != TranslationMode::Manual {
            ui.label(RichText::new(DETECTION_LABEL).size(10.0).color(theme::muted()));
        }
    }

    fn settings_panel_content(&mut self, ui: &mut egui::Ui) {
        self.overlay_settings_content(ui);
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new("Audio").size(11.0).strong().color(theme::muted()));
        ui.horizontal(|ui| {
            ui.label("Source");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("System output").color(theme::muted()));
            });
        });
        ui.horizontal(|ui| {
            ui.label("Capture");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("All PC audio").color(theme::muted()));
            });
        });
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new("Engine").size(11.0).strong().color(theme::muted()));
        ui.horizontal(|ui| {
            ui.label("Model");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("Whisper Medium").color(theme::muted()));
            });
        });
        ui.horizontal(|ui| {
            ui.label("Device");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let backend_text = if self.running || self.starting { self.backend.as_str() } else { "Auto" };
                ui.label(RichText::new(backend_text).color(theme::muted()));
            });
        });
        ui.horizontal(|ui| {
            ui.label("Model");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(if self.model_ready { "Installed" } else { "Not installed" }).color(theme::muted()));
            });
        });
        ui.add_space(8.0);
        ui.separator();
        ui.label(RichText::new("Local processing · No cloud API").size(10.0).color(theme::muted()));
        ui.label(RichText::new("Audio is processed on this PC and is not uploaded.").size(10.0).color(theme::muted()));
        ui.add_space(12.0);
        ui.separator();
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.label(RichText::new(concat!("SALIN ", env!("CARGO_PKG_VERSION"), " · WINDOWS")).size(9.0).color(theme::muted()));
        });
    }

    fn show_transcript(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::from_rgb(21, 23, 29)).inner_margin(egui::Margin::same(16.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("English transcript");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} lines", self.entries.len())).size(10.0).color(theme::muted()));
                    });
                });
                ui.separator();
                if let Some(error) = &self.last_error {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(56, 34, 35))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(125, 67, 68)))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(Color32::from_rgb(238, 164, 156)));
                        });
                    ui.add_space(8.0);
                }

                if !self.model_ready {
                    ui.add_space(14.0);
                    ui.heading("Whisper Medium is not installed");
                    ui.label(RichText::new(format!("Salin needs the multilingual speech model ({}) for offline translation.", model::MODEL_SIZE_LABEL)).color(theme::muted()));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if !self.downloading {
                            if ui.button("Download model").clicked() {
                                self.begin_download();
                            }
                        } else if ui.button("Cancel download").clicked() {
                            self.cancel_download();
                        }
                        ui.label(RichText::new("One-time download · about 1.53 GB").size(10.0).color(theme::muted()));
                    });
                    if self.downloading {
                        let fraction = self.download_total.map(|total| self.download_bytes as f32 / total.max(1) as f32).unwrap_or(0.0).clamp(0.0, 1.0);
                        ui.add(egui::ProgressBar::new(fraction).show_percentage().animate(true));
                        ui.label(RichText::new(format!("{} downloaded", format_bytes(self.download_bytes))).size(10.0).color(theme::muted()));
                    }
                    ui.add_space(14.0);
                    ui.separator();
                    ui.label(RichText::new("Salin will keep the audio and translation on this PC.").size(11.0).color(theme::muted()));
                } else if self.entries.is_empty() && self.partial.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(86.0);
                        ui.label(RichText::new("English text appears here").size(18.0).strong().color(Color32::from_rgb(174, 181, 193)));
                        ui.add_space(6.0);
                        ui.label(RichText::new(if self.running { "Play speech in any language. Salin is listening." } else if self.starting { "Loading the translation model…" } else { "Start listening, then play a video or audio source." }).size(12.0).color(theme::muted()));
                        ui.add_space(18.0);
                        ui.label(RichText::new("Malay · Japanese · Spanish · Arabic · and more").size(10.0).color(theme::muted()));
                    });
                } else {
                    let scroll = egui::ScrollArea::vertical()
                        .id_source("salin_transcript_scroll")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for entry in &self.entries {
                                ui.horizontal(|ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(RichText::new(transcript::format_timestamp(entry.start)).monospace().size(10.0).color(theme::muted()));
                                    let source = if entry.translated {
                                        format!("{} → EN", entry.source_name)
                                    } else {
                                        "EN · original".to_owned()
                                    };
                                    ui.label(RichText::new(source).size(9.0).color(theme::accent()));
                                });
                                ui.add_space(2.0);
                                ui.label(RichText::new(&entry.text).size(14.0));
                                ui.add_space(10.0);
                                ui.separator();
                            }
                            if !self.partial.is_empty() {
                                ui.label(RichText::new("listening…").size(9.0).color(theme::muted()));
                                ui.label(RichText::new(&self.partial).size(14.0).italics().color(theme::muted()));
                            }
                        });
                    let _ = scroll;
                }
            });
    }

    fn overlay_settings_content(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Subtitle overlay").size(11.0).strong().color(theme::muted()));
        let Ok(mut overlay) = self.overlay.lock() else { return };
        let settings = &mut overlay.settings;
        ui.checkbox(&mut settings.enabled, "Show subtitles over other windows");
        ui.add_enabled_ui(settings.enabled, |ui| {
            ui.checkbox(&mut settings.locked, "Lock position (clicks pass through)");
            ui.checkbox(&mut settings.show_live_line, "Show the line being spoken");
            ui.horizontal(|ui| {
                ui.label("Text size");
                ui.add(egui::Slider::new(&mut settings.text_size, 16.0..=64.0).step_by(1.0));
            });
            ui.horizontal(|ui| {
                ui.label("Lines");
                ui.add(egui::Slider::new(&mut settings.max_lines, 1..=4));
            });
            ui.checkbox(&mut settings.background_box, "Dark box behind the text");
            ui.horizontal(|ui| {
                ui.label("Keep text for");
                ui.add(egui::Slider::new(&mut settings.hold_seconds, 2.0..=20.0).step_by(1.0).suffix(" s"));
            });
        });
        ui.label(RichText::new("Unlock to drag or resize the overlay; lock it so clicks reach the video.").size(10.0).color(theme::muted()));
    }

    fn show_overlay(&mut self, ctx: &egui::Context) {
        let closed = self.overlay.lock().map(|mut overlay| overlay.take_closed_by_user()).unwrap_or(false);
        if closed {
            self.status = "Subtitle overlay hidden; turn it back on in Settings".to_owned();
        }
        let monitor = ctx.input(|input| input.viewport().monitor_size);
        let size = self.overlay_size;
        let position = *self.overlay_position.get_or_insert_with(|| overlay::default_position(monitor));
        let position = if overlay::is_on_screen(position, size, monitor) {
            position
        } else {
            // Saved on a monitor that is gone: back to the bottom centre.
            let fallback = overlay::default_position(monitor);
            self.overlay_position = Some(fallback);
            if let Ok(mut overlay) = self.overlay.lock() {
                overlay.position = None;
            }
            fallback
        };
        overlay::show(ctx, &self.overlay, position, size);
    }

    fn current_settings(&self) -> Settings {
        let (overlay_settings, position, size) = match self.overlay.lock() {
            Ok(overlay) => (overlay.settings, overlay.position, overlay.size),
            Err(_) => (self.saved_settings.overlay, None, None),
        };
        Settings {
            mode: self.mode,
            manual_language: self.manual_language.clone(),
            panel_right: self.panel_right,
            overlay: overlay_settings,
            overlay_position: position.or(self.overlay_position).map(|p| [p.x.round(), p.y.round()]),
            overlay_size: size.map(|s| [s.x.round(), s.y.round()]).or(self.saved_settings.overlay_size),
        }
    }

    /// Saves one second after the last change, so dragging a slider or the
    /// overlay writes the file once.
    fn save_settings_when_changed(&mut self, force: bool) {
        let current = self.current_settings();
        if current == self.saved_settings {
            self.settings_changed_at = None;
            return;
        }
        let changed_at = *self.settings_changed_at.get_or_insert_with(Instant::now);
        if !force && changed_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        match settings::save(&self.settings_path, &current) {
            Ok(()) => {
                self.settings_save_error = None;
                self.saved_settings = current;
                self.settings_changed_at = None;
            }
            Err(error) => {
                let message = format!("Settings were not saved: {error:#}");
                if self.settings_save_error.as_deref() != Some(message.as_str()) {
                    self.last_error = Some(message.clone());
                    self.settings_save_error = Some(message);
                }
                // Try again after the next change instead of every frame.
                self.saved_settings = current;
                self.settings_changed_at = None;
            }
        }
    }

    fn show_bottom_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("salin_bottom_bar")
            .frame(egui::Frame::none().fill(theme::grip_fill()).inner_margin(egui::Margin::symmetric(10.0, 8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let active = self.running || self.starting;
                    let start_text = if active { "Stop" } else { "Start" };
                    let start_color = if active { Color32::from_rgb(198, 96, 84) } else { theme::accent() };
                    let start_button = egui::Button::new(RichText::new(start_text).strong().color(Color32::from_rgb(20, 21, 24)))
                        .fill(start_color)
                        .stroke(Stroke::new(1.0, start_color))
                        .min_size(Vec2::new(82.0, 28.0));
                    if ui.add_enabled(self.model_ready && !self.downloading, start_button).clicked() {
                        if active { self.stop_session(); } else { self.start_session(); }
                    }
                    if self.starting {
                        ui.spinner();
                    }
                    ui.separator();
                    ui.label(RichText::new(if let Some(started) = self.started_at { format!("{}", elapsed_label(started.elapsed())) } else { "Ready".to_owned() }).monospace().size(10.0).color(theme::muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let has_text = !self.entries.is_empty();
                        if ui.add_enabled(has_text, egui::Button::new("Clear")).clicked() {
                            self.entries.clear();
                            if let Ok(mut overlay) = self.overlay.lock() {
                                overlay.clear();
                            }
                            self.clipboard_notice.clear();
                        }
                        if ui.add_enabled(has_text, egui::Button::new("SRT")).clicked() { self.save_srt(); }
                        if ui.add_enabled(has_text, egui::Button::new("TXT")).clicked() { self.save_txt(); }
                        if ui.add_enabled(has_text, egui::Button::new("Copy")).clicked() { self.copy_transcript(); }
                    });
                });
                if !self.clipboard_notice.is_empty() {
                    ui.label(RichText::new(&self.clipboard_notice).size(9.0).color(theme::muted()));
                }
            });
    }
}

impl eframe::App for SalinApp {
    // The subtitle overlay is cleared with the colour Windows makes
    // transparent. The main window is fully covered by opaque panels.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        overlay::TRANSPARENT_KEY.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings_when_changed(true);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();
        self.join_finished_workers();
        self.show_top_bar(ctx);
        self.show_side_panel(ctx);
        self.show_bottom_bar(ctx);
        self.show_transcript(ctx);
        self.show_overlay(ctx);
        self.save_settings_when_changed(false);
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

impl Drop for SalinApp {
    fn drop(&mut self) {
        self.save_settings_when_changed(true);
        self.download_cancel.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.stop_flag {
            stop.store(true, Ordering::Relaxed);
        }
        self.pending_audio_tx = None;
    }
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn format_bytes(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.2} GB", value as f64 / 1_000_000_000.0)
    } else {
        format!("{:.0} MB", value as f64 / 1_000_000.0)
    }
}

fn elapsed_label(value: Duration) -> String {
    let seconds = value.as_secs();
    format!("{:02}:{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60, seconds % 60)
}
