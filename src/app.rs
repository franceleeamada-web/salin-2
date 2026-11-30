use crate::audio;
use crate::controls;
use crate::dock::{self, DockState, PanelTab};
use crate::engine;
use crate::events::{MusicSwitch, TranscriptEntry, TranslationMode, UiEvent};
use crate::guide;
use crate::lyrics;
use crate::model;
use crate::music;
use crate::songs::{self, Library};
use crate::songs_page::SongsPage;
use crate::overlay::{self, BackgroundStyle, OverlaySettings, OverlayState, SharedOverlay, TextAlign};
use crate::settings::{self, Settings};
use crate::theme;
use crate::tray::{Live, Tray};
use crate::transcript;
use crate::voiceid::{self, MatchSettings, Matcher, Store};
use crate::voiceid_page::{self, VoiceIdPage};
use eframe::egui::{self, Align, Color32, FontId, Layout, RichText, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DETECTION_LABEL: &str = "Detected from the speech; re-checked every 30 s";

/// [Claude] 1.0.3: the narrowest a column of settings gets; wider panels
/// put the sections side by side.
const SECTION_WIDTH: f32 = 320.0;

pub struct SalinApp {
    /// [Claude] 1.0.5: the Whisper model chosen in Settings → Engine.
    whisper_model: model::WhisperModel,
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
    /// [Claude] 1.0.3: the two halves and their tabs (saved in settings).
    dock: DockState,
    panel_right: bool,
    partial: String,
    speed_ratio: Option<f32>,
    overlay: SharedOverlay,
    overlay_started: bool,
    settings_path: PathBuf,
    saved_settings: Settings,
    settings_changed_at: Option<Instant>,
    /// The last save failed with this message; shown once, retried on the
    /// next change.
    settings_save_error: Option<String>,
    /// [Claude] 1.0.0: a problem that did not stop anything (shown in amber).
    warning: Option<String>,
    voice_store: Store,
    voice_store_path: PathBuf,
    voice_settings: MatchSettings,
    /// What the engine matches against; rebuilt when cards or settings change.
    matcher: Arc<RwLock<Matcher>>,
    matcher_settings: MatchSettings,
    voice_model_path: PathBuf,
    voice_model_ready: bool,
    voice_downloading: bool,
    voice_download_bytes: u64,
    voice_download_total: Option<u64>,
    voice_download_cancel: Arc<AtomicBool>,
    voice_download_handle: Option<JoinHandle<()>>,
    voice_page: VoiceIdPage,
    guide: guide::GuideState,
    /// [Claude] 1.0.3: the Media tab was showing last frame (it pauses when hidden).
    media_was_shown: bool,
    /// [Claude] 1.0.2: the window as the user left it, saved in settings.
    window_size: Option<[f32; 2]>,
    window_maximized: bool,
    /// [Claude] 1.0.6: Music mode is on now: the song heard and whether it
    /// came from the library.
    music_now: Option<(Option<String>, bool)>,
    /// [Claude] 1.0.6: the Music switch (saved), shared with the engine so a
    /// change applies at once.
    music_switch: MusicSwitch,
    music_flag: Arc<AtomicU8>,
    /// [Claude] 1.0.6: the song library and the Songs tab.
    songs: SongsPage,
    /// [Claude] 1.0.9: the tray icon and its panel, and whether minimizing
    /// sends Salin to the tray (saved).
    tray: Tray,
    minimize_to_tray: bool,
}

impl SalinApp {
    pub fn new(data_dir: PathBuf) -> Self {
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
        let whisper_model = saved.whisper_model;
        let model_ready = whisper_model.is_ready(&model_dir);
        let voice_store_path = voiceid::store_path(&data_dir);
        let mut warning = None;
        let voice_store = match voiceid::load(&voice_store_path) {
            voiceid::Loaded::Ok(store) => store,
            voiceid::Loaded::Missing => Store::default(),
            voiceid::Loaded::Damaged { error, kept_as } => {
                let kept = kept_as
                    .map(|path| format!(" The old file was kept as {}.", path.display()))
                    .unwrap_or_else(|| " The old file could not be copied aside.".to_owned());
                warning = Some(format!("VoiceID cards could not be loaded, so none are shown: {error}.{kept}"));
                Store::default()
            }
        };
        let voice_model_path = model_dir.join(model::VOICEPRINT.file);
        let voice_model_ready = model::file_is_ready(&model::VOICEPRINT, &voice_model_path);
        let voice_settings = saved.voiceid.clone();
        let (saved_window_size, saved_window_maximized) = (saved.window_size, saved.window_maximized);
        let mut saved_dock = saved.dock.clone();
        saved_dock.sanitize();
        let matcher = Arc::new(RwLock::new(Matcher::new(&voice_store, &voice_settings)));
        let voice_page = VoiceIdPage::new(data_dir.clone(), voice_model_path.clone());
        let songs = SongsPage::new(Library::load(songs::folder(&data_dir)));
        if let Some(problem) = songs.load_problems() {
            warning = Some(match warning {
                Some(before) => format!("{before} {problem}"),
                None => problem,
            });
        }
        let music_switch = saved.music;
        let minimize_to_tray = saved.minimize_to_tray;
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
            whisper_model,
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
                format!("{} needs to be installed", whisper_model.name())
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
            dock: saved_dock,
            panel_right: saved.panel_right,
            partial: String::new(),
            speed_ratio: None,
            overlay: Arc::new(Mutex::new({
                let mut state = OverlayState::with_settings(saved.overlay.clone());
                state.position = saved.overlay_position;
                state.size = saved.overlay_size;
                state
            })),
            overlay_started: false,
            settings_path,
            saved_settings: saved,
            settings_changed_at: None,
            settings_save_error: None,
            warning,
            voice_store,
            voice_store_path,
            matcher_settings: voice_settings.clone(),
            voice_settings,
            matcher,
            voice_model_path,
            voice_model_ready,
            voice_downloading: false,
            voice_download_bytes: 0,
            voice_download_total: None,
            voice_download_cancel: Arc::new(AtomicBool::new(false)),
            voice_download_handle: None,
            voice_page,
            guide: guide::GuideState::default(),
            media_was_shown: false,
            window_size: saved_window_size,
            window_maximized: saved_window_maximized,
            music_now: None,
            music_flag: Arc::new(AtomicU8::new(music::switch_value(music_switch))),
            music_switch,
            songs,
            tray: Tray::default(),
            minimize_to_tray,
        }
    }

    fn poll_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                UiEvent::Status(status) => self.status = status,
                UiEvent::ModelProgress { downloaded, total } => {
                    self.download_bytes = downloaded;
                    self.download_total = total;
                    self.status = format!("Downloading {}", self.whisper_model.name());
                }
                UiEvent::ModelReady => {
                    self.model_ready = self.whisper_model.is_ready(&self.model_dir);
                    self.downloading = false;
                    self.download_bytes = 0;
                    self.download_total = None;
                    self.status = format!("{} installed", self.whisper_model.name());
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
                    let (text, color) = voiceid::shown_line(&entry.text, entry.speaker.as_ref(), &self.voice_settings);
                    if let Ok(mut overlay) = self.overlay.lock() {
                        overlay.push_line(&text, color);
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
                UiEvent::Warning(text) => self.warning = Some(text),
                UiEvent::VoiceModelProgress { downloaded, total } => {
                    self.voice_download_bytes = downloaded;
                    self.voice_download_total = total;
                }
                UiEvent::VoiceModelReady => {
                    self.voice_downloading = false;
                    self.voice_model_ready = true;
                    self.voice_page.message = Some(("Voiceprint model installed. You can add clips now.".to_owned(), theme::muted()));
                    self.join_finished_workers();
                }
                UiEvent::VoiceModelError(error) => {
                    self.voice_downloading = false;
                    if !error.to_ascii_lowercase().contains("cancelled") {
                        self.warning = Some(format!("The voiceprint model was not downloaded: {error}"));
                    }
                    self.join_finished_workers();
                }
                UiEvent::Error(error) => {
                    self.last_error = Some(error.clone());
                    self.status = "A problem stopped translation".to_owned();
                    if let Some(stop) = &self.stop_flag {
                        stop.store(true, Ordering::Relaxed);
                    }
                }
                UiEvent::Music { active, song, known } => self.music_now = active.then_some((song, known)),
                UiEvent::SessionStopped => {
                    self.music_now = None;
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
        if self.voice_download_handle.as_ref().is_some_and(|handle| handle.is_finished()) {
            if let Some(handle) = self.voice_download_handle.take() {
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
        match model::start_download(self.whisper_model, self.model_dir.clone(), self.events_tx.clone(), self.download_cancel.clone()) {
            Ok(handle) => self.download_handle = Some(handle),
            Err(error) => {
                self.downloading = false;
                self.last_error = Some(format!("The model download could not start: {error}"));
                self.status = "Model download failed".to_owned();
            }
        }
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
        self.status = format!("Loading {}", self.whisper_model.name());
        let (audio_tx, audio_rx) = mpsc::sync_channel::<Vec<f32>>(600);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(stop.clone());
        self.pending_audio_tx = Some(audio_tx);

        let engine_model = engine::EngineModel {
            path: self.whisper_model.path(&self.model_dir),
            name: self.whisper_model.name(),
            vad_path: self.model_dir.join(model::VAD.file),
        };
        let mode = self.mode;
        let manual = self.manual_language.clone();
        let events = self.events_tx.clone();
        let thread_stop = stop.clone();
        // [Claude] 1.0.6: Music mode writes lyrics with Large-v3 when it is installed.
        let music_setup = engine::MusicSetup {
            switch: self.music_flag.clone(),
            library: self.songs.library.clone(),
            isolation: crate::speakers::SpeakerFinder::isolation_paths(&self.model_dir),
            lyrics_model: (self.whisper_model != model::WhisperModel::LargeV3 && model::WhisperModel::LargeV3.is_ready(&self.model_dir)).then(|| model::WhisperModel::LargeV3.path(&self.model_dir)),
        };
        self.music_now = None;
        let voice = self.voice_model_ready.then(|| engine::VoiceSetup {
            model_path: self.voice_model_path.clone(),
            matcher: self.matcher.clone(),
            isolation: crate::speakers::SpeakerFinder::isolation_paths(self.voice_model_path.parent().unwrap_or(std::path::Path::new("models"))),
        });
        match thread::Builder::new()
            .name("salin-whisper-worker".to_owned())
            .spawn(move || {
                if let Err(error) = engine::run_translation_worker(
                    engine_model,
                    mode,
                    manual,
                    audio_rx,
                    events.clone(),
                    thread_stop.clone(),
                    voice,
                    music_setup,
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


    /// [Claude] 1.0.0: the VoiceID page (player, timeline, cards, matching).
    /// The voiceprint model download, shown on the People and Speakers tabs
    /// until the model is installed.
    fn voiceprint_download_block(&mut self, ui: &mut egui::Ui) {
        controls::section_title(ui, "Voiceprint model");
        ui.label(RichText::new(format!("VoiceID needs the voiceprint model ({}). It is downloaded once and checked before use.", model::VOICEPRINT.size_label)).size(11.0));
        if self.voice_downloading {
            if ui.button("Cancel download").clicked() {
                self.voice_download_cancel.store(true, Ordering::Relaxed);
            }
            let fraction = self.voice_download_total.map(|t| self.voice_download_bytes as f32 / t.max(1) as f32).unwrap_or(0.0).clamp(0.0, 1.0);
            ui.add(egui::ProgressBar::new(fraction).show_percentage().animate(true));
        } else if ui.button("Download voiceprint model").clicked() {
            self.voice_download_cancel = Arc::new(AtomicBool::new(false));
            self.voice_downloading = true;
            self.voice_download_bytes = 0;
            self.voice_download_total = None;
            self.voice_download_handle = Some(model::start_voiceprint_download(self.voice_model_path.clone(), self.events_tx.clone(), self.voice_download_cancel.clone()));
        }
        controls::section_divider(ui);
    }

    fn save_voice_store(&mut self) {
        if let Err(error) = voiceid::save(&self.voice_store_path, &self.voice_store) {
            self.warning = Some(format!("VoiceID cards were not saved: {error:#}"));
        }
        self.rebuild_matcher();
    }

    fn rebuild_matcher(&mut self) {
        match self.matcher.write() {
            Ok(mut matcher) => *matcher = Matcher::new(&self.voice_store, &self.voice_settings),
            Err(_) => self.warning = Some("VoiceID names stopped working after an error; restart Salin.".to_owned()),
        }
        self.matcher_settings = self.voice_settings.clone();
    }

    /// [Claude] 1.0.3: hiding the Media tab (another tab in front, or the
    /// other half filling the window) pauses its player. The window is never
    /// resized for a tab.
    fn pause_hidden_media(&mut self) {
        let shown = self.dock.is_shown(PanelTab::Media);
        if self.media_was_shown && !shown && !self.voice_page.player.is_paused() {
            if let Err(error) = self.voice_page.player.pause() {
                self.warning = Some(format!("The VoiceID player could not be paused: {error}"));
            }
        }
        self.media_was_shown = shown;
    }

    /// [Claude] 1.0.2: remembers the window size (while not maximized or
    /// minimized) and whether it is maximized, so it opens that way again.
    fn track_window(&mut self, ctx: &egui::Context) {
        let (inner, maximized, minimized) = ctx.input(|i| {
            let viewport = i.viewport();
            (viewport.inner_rect, viewport.maximized, viewport.minimized)
        });
        if minimized == Some(true) {
            return;
        }
        if let Some(maximized) = maximized {
            self.window_maximized = maximized;
        }
        if !self.window_maximized {
            if let Some(rect) = inner {
                if rect.width() >= 1.0 && rect.height() >= 1.0 {
                    self.window_size = Some([rect.width().round(), rect.height().round()]);
                }
            }
        }
    }

    /// [Claude] 1.0.9: starts the tray on the first frame, tells it the live
    /// state and handles what was asked from it (the switch, Close).
    fn tray_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.tray.started() {
            self.tray.start(ctx.clone(), main_window(frame));
        }
        let live = if self.starting {
            Live::Starting
        } else if self.running && self.stop_flag.as_ref().is_some_and(|stop| stop.load(Ordering::Relaxed)) {
            Live::Stopping
        } else if self.running {
            Live::On
        } else {
            Live::Off
        };
        let can_start = self.model_ready && !self.downloading;
        let (toggle, close, problem) = match self.tray.shared.lock() {
            Ok(mut state) => {
                state.minimize_to_tray = self.minimize_to_tray;
                state.live = live;
                state.can_start = can_start;
                if state.status != self.status {
                    state.status = self.status.clone();
                }
                (std::mem::take(&mut state.toggle_requested), std::mem::take(&mut state.close_requested), state.problem.take())
            }
            Err(_) => (false, false, None),
        };
        if let Some(problem) = problem {
            self.warning = Some(problem);
        }
        if toggle {
            match live {
                Live::Off if can_start => self.start_session(),
                Live::Starting | Live::On => self.stop_session(),
                _ => {}
            }
        }
        if close {
            // Close from the tray icon: quit completely, as the window's X does.
            self.stop_session();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn overlay_enabled(&self) -> bool {
        self.overlay.lock().map(|overlay| overlay.settings.enabled).unwrap_or(false)
    }

    fn show_top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("salin_top_bar")
            .frame(egui::Frame::none().fill(theme::grip_fill()).inner_margin(egui::Margin::symmetric(10.0, 6.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Salin").font(FontId::proportional(17.0)).strong());
                    ui.label(RichText::new(env!("CARGO_PKG_VERSION")).size(10.0).color(theme::muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{}%", (self.audio_level * 100.0).round() as u32)).monospace().size(10.0).color(theme::muted()));
                        let width = (self.audio_level * 62.0).clamp(2.0, 62.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 0.0, theme::field_fill());
                        let level_rect = egui::Rect::from_min_size(rect.min, Vec2::new(width, rect.height()));
                        ui.painter().rect_filled(level_rect, 0.0, theme::accent());
                        ui.label(RichText::new(if self.running { "LIVE" } else { "LOCAL" }).size(10.0).strong().color(theme::muted()));
                    });
                });
                let status_color = if self.last_error.is_some() {
                    Color32::from_rgb(225, 112, 102)
                } else if self.running {
                    Color32::from_rgb(145, 190, 150)
                } else {
                    theme::muted()
                };
                ui.label(RichText::new(&self.status).size(11.0).color(status_color));
                if self.running {
                    let (text, color) = match self.speed_ratio {
                        Some(ratio) if ratio > 1.0 => (format!("{} · {:.1}× real time — too slow", self.backend, ratio), Color32::from_rgb(225, 170, 102)),
                        Some(ratio) => (format!("{} · {:.1}× real time", self.backend, ratio), theme::muted()),
                        None => (self.backend.clone(), theme::muted()),
                    };
                    ui.label(RichText::new(text).size(10.0).color(color));
                }
                // [Claude] 1.0.6: Music mode, and the song if it is known.
                if let Some((song, known)) = &self.music_now {
                    let text = match (song, known) {
                        (Some(name), true) => format!("♪ Music mode · {name} (from the song library)"),
                        (Some(name), false) => format!("♪ Music mode · {name} (being saved)"),
                        (None, _) => "♪ Music mode · writing out the song".to_owned(),
                    };
                    ui.label(RichText::new(text).size(10.0).strong().color(theme::accent()));
                }
            });
    }

    /// [Claude] 1.0.3: the two halves (Lalim-style dock with two panels) under
    /// any error or warning.
    fn show_main(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::panel_fill())).show(ctx, |ui| {
            if self.last_error.is_some() || self.warning.is_some() {
                ui.add_space(4.0);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(8.0, 0.0)).show(ui, |ui| {
                    self.banners(ui);
                });
            }
            let area = ui.available_rect_before_wrap();
            let overlay_on = self.overlay_enabled();
            let hidden = move |t: PanelTab| t == PanelTab::Transcript && overlay_on;
            let mut layout = std::mem::take(&mut self.dock);
            let moved = dock::dock_ui(ui, &mut layout, area, &hidden, &mut |ui, t, body| self.tab_contents(ui, t, body));
            self.dock = layout;
            if moved {
                self.dock.sanitize();
            }
            ui.allocate_rect(area, egui::Sense::hover());
        });
    }

    fn banners(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = self.last_error.clone() {
            egui::Frame::none()
                .fill(Color32::from_rgb(56, 34, 35))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(125, 67, 68)))
                .inner_margin(egui::Margin::same(6.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&error).size(11.0).color(Color32::from_rgb(238, 164, 156)));
                        if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                            self.last_error = None;
                        }
                    });
                });
            ui.add_space(4.0);
        }
        if let Some(warning) = self.warning.clone() {
            egui::Frame::none()
                .fill(Color32::from_rgb(52, 44, 30))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(122, 98, 58)))
                .inner_margin(egui::Margin::same(6.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&warning).size(11.0).color(Color32::from_rgb(232, 196, 136)));
                        if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                            self.warning = None;
                        }
                    });
                });
            ui.add_space(4.0);
        }
    }

    /// A scrolling page inside a half (lists and settings), with a margin.
    fn dock_page(&mut self, ui: &mut egui::Ui, t: PanelTab, body: egui::Rect, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let inner = body.shrink2(Vec2::new(10.0, 6.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("salin_dock_scroll", t))
                .auto_shrink([false, false])
                .drag_to_scroll(false)
                .show(ui, |ui| {
                    ui.set_max_width(inner.width() - 6.0);
                    add(self, ui);
                });
        });
    }

    /// [Claude] 1.0.3: what each tab shows.
    fn tab_contents(&mut self, ui: &mut egui::Ui, t: PanelTab, body: egui::Rect) {
        let mut changed = false;
        match t {
            PanelTab::Media => {
                // [Claude] 1.0.6: the song lyrics row under the controls.
                let media = self.voice_page.media_file();
                let make_job = self.lyrics_job_maker();
                let songs = &mut self.songs;
                changed |= self.voice_page.media_tab(ui, &mut self.voice_store, &self.voice_settings, self.voice_model_ready, &mut |ui| songs.media_row(ui, media.clone(), &make_job));
            }
            PanelTab::Songs => self.dock_page(ui, t, body, |app, ui| app.songs.songs_tab(ui)),
            PanelTab::People => self.dock_page(ui, t, body, |app, ui| {
                if !app.voice_model_ready {
                    app.voiceprint_download_block(ui);
                }
                changed |= app.voice_page.people_tab(ui, &mut app.voice_store, &app.voice_settings, app.voice_model_ready);
            }),
            PanelTab::Speakers => self.dock_page(ui, t, body, |app, ui| {
                if !app.voice_model_ready {
                    app.voiceprint_download_block(ui);
                }
                changed |= app.voice_page.speakers_tab(ui, &mut app.voice_store, &mut app.voice_settings, app.voice_model_ready);
            }),
            PanelTab::Map => self.dock_page(ui, t, body, |app, ui| {
                changed |= app.voice_page.map_tab(ui, &mut app.voice_store, &app.voice_settings);
            }),
            PanelTab::Matching => self.dock_page(ui, t, body, |app, ui| {
                app.voice_page.matching_tab(ui, &app.voice_store, &mut app.voice_settings);
            }),
            PanelTab::Translate => self.dock_page(ui, t, body, |app, ui| app.translate_tab(ui)),
            PanelTab::Overlay => self.dock_page(ui, t, body, |app, ui| app.overlay_tab(ui)),
            PanelTab::Settings => self.dock_page(ui, t, body, |app, ui| app.settings_tab(ui)),
            PanelTab::Transcript => {
                let inner = body.shrink2(Vec2::new(10.0, 6.0));
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| self.transcript_tab(ui));
            }
            PanelTab::Guide => {
                let inner = body.shrink2(Vec2::new(10.0, 6.0));
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| guide::show_tab(ui, &mut self.guide));
            }
        }
        if changed {
            self.save_voice_store();
        }
    }

    /// [Claude] 1.0.6: what Get lyrics needs for a file's sound, or why it
    /// cannot run yet.
    fn lyrics_job_maker(&self) -> impl Fn(Arc<Vec<f32>>) -> Result<lyrics::Job, String> + use<> {
        let large = model::WhisperModel::LargeV3;
        let chosen = if large.is_ready(&self.model_dir) {
            Some(large)
        } else if self.model_ready {
            Some(self.whisper_model)
        } else {
            None
        };
        let model_dir = self.model_dir.clone();
        let library = self.songs.library.clone();
        let (mode, manual) = (self.mode, self.manual_language.clone());
        move |samples| {
            let chosen = chosen.ok_or_else(|| "Install the speech model first (Settings → Engine).".to_owned())?;
            Ok(lyrics::Job {
                samples,
                library: library.clone(),
                model_path: chosen.path(&model_dir),
                model_name: chosen.name(),
                vad_path: model_dir.join(model::VAD.file),
                isolation: crate::speakers::SpeakerFinder::isolation_paths(&model_dir),
                mode,
                manual_language: manual.clone(),
            })
        }
    }

    fn model_download_block(&mut self, ui: &mut egui::Ui) {
        controls::section_title(ui, "Speech model");
        let missing: Vec<String> = self.whisper_model.missing(&self.model_dir).iter().map(|m| format!("{} ({})", m.name, m.size_label)).collect();
        ui.label(RichText::new(format!("Not installed yet: {}.", missing.join(" and "))).size(11.0));
        ui.horizontal(|ui| {
            if !self.downloading {
                if ui.button("Download model").clicked() {
                    self.begin_download();
                }
            } else if ui.button("Cancel download").clicked() {
                self.cancel_download();
            }
        });
        if self.downloading {
            let fraction = self.download_total.map(|total| self.download_bytes as f32 / total.max(1) as f32).unwrap_or(0.0).clamp(0.0, 1.0);
            ui.add(egui::ProgressBar::new(fraction).show_percentage().animate(true));
            ui.label(RichText::new(format!("{} downloaded", format_bytes(self.download_bytes))).size(10.0).color(theme::muted()));
        }
        controls::section_divider(ui);
    }

    /// [Claude] 1.0.3: its sections sit side by side when the panel is wide.
    fn translate_tab(&mut self, ui: &mut egui::Ui) {
        if !self.model_ready {
            self.model_download_block(ui);
        }
        controls::flow_sections(ui, "salin_translate", 4, SECTION_WIDTH, |ui, i| match i {
            0 => {
                controls::section_title(ui, "Translate");
                let modes = vec![
                    (TranslationMode::AutoNonEnglish, "Automatic".to_owned()),
                    (TranslationMode::AlwaysEnglish, "Always English".to_owned()),
                    (TranslationMode::Manual, "Manual language".to_owned()),
                ];
                controls::dropdown_row(ui, "salin_mode", "Mode", "Automatic detects the language; Manual uses the language you pick.", &mut self.mode, &modes);
                if self.mode == TranslationMode::Manual {
                    let languages: Vec<(String, String)> = self.languages.iter().map(|(code, name)| (code.clone(), format!("{name} ({code})"))).collect();
                    controls::dropdown_row(ui, "salin_language", "Language", "The language being spoken.", &mut self.manual_language, &languages);
                }
                ui.horizontal(|ui| {
                    ui.label("Output");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("English").color(theme::accent()).strong());
                    });
                });
            }
            1 => {
                controls::section_title(ui, "Detected language");
                ui.label(RichText::new(if self.detected_code.is_empty() {
                    self.detected_language.clone()
                } else {
                    format!("{} ({})", title_case(&self.detected_language), self.detected_code)
                }).strong());
                if self.mode != TranslationMode::Manual {
                    ui.label(RichText::new(DETECTION_LABEL).size(10.0).color(theme::muted()));
                }
            }
            2 => {
                // [Claude] 1.0.6: song lyrics.
                controls::section_title(ui, "Music");
                let choices = vec![
                    (MusicSwitch::Off, "Off".to_owned()),
                    (MusicSwitch::On, "On".to_owned()),
                    (MusicSwitch::Auto, "Auto".to_owned()),
                ];
                if controls::dropdown_row(ui, "salin_music", "Song lyrics", "On: write out the lyrics of songs. Auto: switch on by itself while a song plays. Off: speech only (music is ignored).", &mut self.music_switch, &choices) {
                    self.music_flag.store(music::switch_value(self.music_switch), Ordering::Relaxed);
                }
                let large = model::WhisperModel::LargeV3;
                let writer = if large.is_ready(&self.model_dir) { large.name() } else { self.whisper_model.name() };
                let isolation = self.voice_page.finder.isolation_ready();
                let mut notes = vec![format!("Lyrics are written by {writer}{}.", if large.is_ready(&self.model_dir) || self.whisper_model == large { "" } else { " (install Whisper Large-v3 in Settings for better lyrics)" })];
                if !isolation {
                    notes.push("Install voice isolation (Speakers tab) so the singing is taken out of the music first; without it Auto only switches on for songs already in the Songs tab.".to_owned());
                }
                notes.push("Every song is saved in the Songs tab (a small fingerprint and the lines, no sound), recognised the next time it plays and shown in time with it.".to_owned());
                ui.label(RichText::new(notes.join(" ")).size(10.0).color(theme::muted()));
            }
            _ => {
                controls::section_title(ui, "Speaker names (VoiceID)");
                ui.checkbox(&mut self.voice_settings.enabled, "Name who is speaking").on_hover_text("Adds the VoiceID name to each line. Set people up in the People tab.");
                let mut collections: Vec<(Option<u64>, String)> = vec![(None, "All VoiceIDs".to_owned())];
                collections.extend(self.voice_store.collections.iter().map(|c| (Some(c.id), c.name.clone())));
                controls::dropdown_row(ui, "salin_translate_collection", "Use", "Only these people are matched. Pick the group you are watching.", &mut self.voice_settings.collection, &collections);
                let in_use = Matcher::new(&self.voice_store, &self.voice_settings).card_count();
                let note = if !self.voice_model_ready {
                    "Open the People tab to download the voiceprint model and add people.".to_owned()
                } else if in_use == 0 {
                    "No VoiceIDs with clips yet: add people in the People tab.".to_owned()
                } else {
                    format!("{in_use} VoiceID{} in use. Changes apply to the next line.", if in_use == 1 { "" } else { "s" })
                };
                ui.label(RichText::new(note).size(10.0).color(theme::muted()));
                if self.overlay_enabled() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!(
                        "Subtitles are shown in the overlay. {} lines so far; Copy, TXT and SRT export them.",
                        self.entries.len()
                    )).size(10.0).color(theme::muted()));
                }
            }
        });
    }

    /// [Claude] 1.0.3: its sections sit side by side when the panel is wide.
    fn overlay_tab(&mut self, ui: &mut egui::Ui) {
        let (mut s, families) = match self.overlay.lock() {
            Ok(overlay) => (overlay.settings.clone(), overlay.font_families.clone()),
            Err(_) => return,
        };
        let before = s.clone();
        let d = OverlaySettings::default();
        controls::flow_sections(ui, "salin_overlay", 5, SECTION_WIDTH, |ui, i| {
            if i == 0 {
                controls::section_title(ui, "Overlay");
                ui.checkbox(&mut s.enabled, "Show subtitles over other windows");
                ui.add_enabled_ui(s.enabled, |ui| {
                    ui.checkbox(&mut s.locked, "Lock position (clicks pass through)");
                    ui.checkbox(&mut s.show_live_line, "Show the line being spoken");
                    ui.label(RichText::new("Unlocked: drag the bar along its top to move it, the corner grip to resize it; the rest lets clicks through. The text keeps its size; the overlay grows when it needs more room.").size(10.0).color(theme::muted()));
                    controls::slider_percent(ui, &mut s.opacity, "Opacity", "Fades the whole overlay.", d.opacity);
                    if s.opacity < 0.05 {
                        s.opacity = 0.05;
                    }
                });
                return;
            }
            ui.add_enabled_ui(s.enabled, |ui| match i {
                1 => {
                    controls::section_title(ui, "Text");
                    let mut fonts: Vec<(String, String)> = families.iter().map(|f| (f.clone(), f.clone())).collect();
                    if !fonts.iter().any(|(f, _)| *f == s.font_family) {
                        fonts.insert(0, (s.font_family.clone(), s.font_family.clone()));
                    }
                    controls::dropdown_row(ui, "salin_font", "Font", "Any font installed in Windows.", &mut s.font_family, &fonts);
                    controls::slider_f32(ui, &mut s.text_size, 12.0..=96.0, 1.0, "Size", " pt", "Text size. It stays this size; the overlay grows to fit more lines.", d.text_size);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.bold, "Bold");
                        ui.checkbox(&mut s.italic, "Italic");
                    });
                    let aligns = vec![(TextAlign::Left, "Left".to_owned()), (TextAlign::Center, "Centre".to_owned()), (TextAlign::Right, "Right".to_owned())];
                    controls::dropdown_row(ui, "salin_align", "Align", "Where lines sit across the overlay.", &mut s.align, &aligns);
                    controls::color_row(ui, "Colour", "Text colour.", &mut s.text_color, d.text_color);
                    controls::slider_percent(ui, &mut s.text_alpha, "Text opacity", "0 % is invisible text.", d.text_alpha);
                    controls::color_row(ui, "Live line", "Colour of the line still being spoken.", &mut s.live_color, d.live_color);
                }
                2 => {
                    controls::section_title(ui, "Background");
                    let styles = vec![
                        (BackgroundStyle::PerLine, "Box per line".to_owned()),
                        (BackgroundStyle::Block, "One box".to_owned()),
                        (BackgroundStyle::None, "None".to_owned()),
                    ];
                    controls::dropdown_row(ui, "salin_background", "Style", "A box behind each line, one behind all lines, or none.", &mut s.background, &styles);
                    controls::color_row(ui, "Colour", "Background colour.", &mut s.background_color, d.background_color);
                    controls::slider_percent(ui, &mut s.background_alpha, "Opacity", "0 % is a fully see-through background.", d.background_alpha);
                }
                3 => {
                    controls::section_title(ui, "Outline and shadow");
                    controls::slider_f32(ui, &mut s.outline_width, 0.0..=8.0, 0.5, "Outline", " px", "Thickness of the edge around the letters; 0 turns it off.", d.outline_width);
                    controls::color_row(ui, "Outline colour", "Colour of the edge around the letters.", &mut s.outline_color, d.outline_color);
                    controls::slider_percent(ui, &mut s.outline_alpha, "Outline opacity", "", d.outline_alpha);
                    controls::color_row(ui, "Shadow colour", "Colour of the drop shadow.", &mut s.shadow_color, d.shadow_color);
                    controls::slider_percent(ui, &mut s.shadow_alpha, "Shadow", "Drop shadow opacity; 0 % turns it off.", d.shadow_alpha);
                }
                _ => {
                    controls::section_title(ui, "Lines");
                    controls::slider_u32(ui, &mut s.max_lines, 1..=6, 1, "Lines", "", "How many finished lines are shown.", d.max_lines);
                    controls::slider_f32(ui, &mut s.hold_seconds, 2.0..=20.0, 1.0, "Keep for", " s", "How long a line stays on screen.", d.hold_seconds);
                    controls::slider_f32(ui, &mut s.line_spacing, 0.0..=30.0, 1.0, "Line gap", " px", "Space between lines.", d.line_spacing);
                }
            });
        });

        if s != before {
            if let Ok(mut overlay) = self.overlay.lock() {
                overlay.settings = s;
            }
        }
    }

    /// [Claude] 1.0.3: its sections sit side by side when the panel is wide.
    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let row = |ui: &mut egui::Ui, name: &str, value: &str| {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(value).color(theme::muted()));
                });
            });
        };
        let mut kinds = vec![0, 1];
        if !self.model_ready {
            kinds.push(2);
        }
        kinds.push(4);
        kinds.push(3);
        controls::flow_sections(ui, "salin_settings", kinds.len(), SECTION_WIDTH, |ui, i| match kinds[i] {
            0 => {
                controls::section_title(ui, "Audio");
                row(ui, "Source", "System output");
                row(ui, "Capture", "All PC audio");
            }
            1 => {
                controls::section_title(ui, "Engine");
                // [Claude] 1.0.5: the model list.
                let mut choice = self.whisper_model;
                let choices: Vec<(model::WhisperModel, String)> = model::WhisperModel::ALL.iter().map(|m| (*m, m.choice_label())).collect();
                ui.add_enabled_ui(!self.downloading, |ui| {
                    controls::dropdown_row(ui, "salin_whisper_model", "Model", "Large models translate better and need an NVIDIA GPU to keep up. Each model is its own download; switching back does not download again.", &mut choice, &choices);
                });
                if choice != self.whisper_model {
                    self.whisper_model = choice;
                    self.model_ready = choice.is_ready(&self.model_dir);
                    if !self.running && !self.starting {
                        self.status = if self.model_ready { "Ready".to_owned() } else { format!("{} needs to be installed", choice.name()) };
                    }
                }
                if self.running || self.starting {
                    ui.label(RichText::new("A new model is used the next time you press Start.").size(10.0).color(theme::muted()));
                }
                let backend = if self.running || self.starting { self.backend.clone() } else { "Auto".to_owned() };
                row(ui, "Device", &backend);
                row(ui, "Model file", if self.model_ready { "Installed" } else { "Not installed" });
                row(ui, "VoiceID model", if self.voice_model_ready { "Installed (runs on the CPU)" } else { "Not installed" });
                // [Claude] 1.0.1: Find speakers and voice isolation models.
                row(ui, "Speaker finding", if self.voice_page.finder.segmentation_ready() { "Installed (runs on the CPU)" } else { "Not installed (Speakers tab)" });
                row(ui, "Voice isolation", if self.voice_page.finder.isolation_ready() { "Installed (runs on the CPU)" } else { "Not installed (Speakers tab)" });
                let cards = self.voice_store.cards.len();
                row(ui, "VoiceIDs", &format!("{cards} card{}, {} collection{}", if cards == 1 { "" } else { "s" }, self.voice_store.collections.len(), if self.voice_store.collections.len() == 1 { "" } else { "s" }));
            }
            2 => self.model_download_block(ui),
            4 => {
                // [Claude] 1.0.9: the tray icon.
                controls::section_title(ui, "Tray");
                ui.checkbox(&mut self.minimize_to_tray, "Minimize to the tray")
                    .on_hover_text("Minimizing takes Salin off the taskbar; it keeps translating.");
                ui.label(RichText::new("Click Salin's icon by the clock for Live translate on/off and Show full app. Right-click it to close Salin completely.").size(10.0).color(theme::muted()));
            }
            _ => {
                controls::section_title(ui, "Layout");
                ui.label(RichText::new("Drag a tab to the other half, or right-click it to move it. Double-click a tab to let its half fill the window. Closed tabs wait in the + menu.").size(10.0).color(theme::muted()));
                if ui.button("Reset layout").on_hover_text("Media on the left, everything else on the right, as Salin starts.").clicked() {
                    self.dock = DockState::default();
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Local processing · No cloud API").size(10.0).color(theme::muted()));
                ui.label(RichText::new("Audio is processed on this PC and is not uploaded.").size(10.0).color(theme::muted()));
                ui.label(RichText::new(concat!("SALIN ", env!("CARGO_PKG_VERSION"), " · WINDOWS")).size(9.0).color(theme::muted()));
            }
        });
    }

    fn transcript_tab(&mut self, ui: &mut egui::Ui) {
        if self.entries.is_empty() && self.partial.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(RichText::new("English text appears here").size(15.0).strong().color(Color32::from_rgb(174, 181, 193)));
                ui.label(RichText::new(if self.running { "Play speech in any language." } else { "Press Start, then play a video or audio." }).size(11.0).color(theme::muted()));
            });
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("salin_transcript_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for entry in &self.entries {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(transcript::format_timestamp(entry.start)).monospace().size(10.0).color(theme::muted()));
                        let source = if entry.translated { format!("{} → EN", entry.source_name) } else { "EN · original".to_owned() };
                        ui.label(RichText::new(source).size(9.0).color(theme::accent()));
                    });
                    match &entry.speaker {
                        Some(label) => {
                            let tag = voiceid::name_tag(label, self.voice_settings.show_percent);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(format!("{tag}:")).size(13.0).strong().color(Color32::from_rgb(label.color[0], label.color[1], label.color[2])));
                                ui.label(RichText::new(&entry.text).size(13.0));
                            });
                        }
                        None => {
                            ui.label(RichText::new(&entry.text).size(13.0));
                        }
                    }
                    ui.add_space(6.0);
                }
                if !self.partial.is_empty() {
                    ui.label(RichText::new(&self.partial).size(13.0).italics().color(theme::muted()));
                }
            });
    }

    fn show_overlay(&mut self) {
        if !self.overlay_started {
            overlay::start(self.overlay.clone());
            self.overlay_started = true;
        }
        let closed = self.overlay.lock().map(|mut overlay| overlay.take_closed_by_user()).unwrap_or(false);
        if closed {
            self.status = "Subtitle overlay hidden; turn it back on in the Overlay tab".to_owned();
        }
    }

    fn current_settings(&self) -> Settings {
        let (overlay_settings, position, size) = match self.overlay.lock() {
            Ok(overlay) => (overlay.settings.clone(), overlay.position, overlay.size),
            Err(_) => (self.saved_settings.overlay.clone(), None, None),
        };
        Settings {
            mode: self.mode,
            manual_language: self.manual_language.clone(),
            panel_right: self.panel_right,
            overlay: overlay_settings,
            overlay_position: position.or(self.saved_settings.overlay_position),
            overlay_size: size.or(self.saved_settings.overlay_size),
            voiceid: self.voice_settings.clone(),
            whisper_model: self.whisper_model,
            window_size: self.window_size,
            window_maximized: self.window_maximized,
            dock: self.dock.clone(),
            music: self.music_switch,
            minimize_to_tray: self.minimize_to_tray,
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
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.save_settings_when_changed(true);
        self.tray.shutdown();
        if let Some(gl) = gl {
            self.voice_page.player.shutdown_with_gl(gl);
        }
        self.voice_page.cleanup();
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_events();
        self.join_finished_workers();
        self.tray_frame(ctx, frame);
        self.show_top_bar(ctx);
        self.show_bottom_bar(ctx);
        // [Claude] 1.0.3: the VoiceID work and keys run whichever tabs show.
        let keys = voiceid_page::Keys { media: self.dock.is_shown(PanelTab::Media), people: self.dock.is_shown(PanelTab::People) };
        if self.voice_page.tick(ctx, &mut self.voice_store, &mut self.voice_settings, keys) {
            self.save_voice_store();
        }
        self.songs.tick(self.voice_page.media_file());
        if self.songs.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.show_main(ctx);
        if std::mem::take(&mut self.voice_page.show_speakers) {
            self.dock.reveal(PanelTab::Speakers);
        }
        if std::mem::take(&mut self.voice_page.show_people) {
            self.dock.reveal(PanelTab::People);
        }
        self.pause_hidden_media();
        self.track_window(ctx);
        if self.voice_settings != self.matcher_settings {
            self.rebuild_matcher();
        }
        self.show_overlay();
        self.save_settings_when_changed(false);
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}


impl Drop for SalinApp {
    fn drop(&mut self) {
        self.save_settings_when_changed(true);
        self.download_cancel.store(true, Ordering::Relaxed);
        self.voice_download_cancel.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.stop_flag {
            stop.store(true, Ordering::Relaxed);
        }
        self.pending_audio_tx = None;
    }
}

/// [Claude] 1.0.9: the HWND of Salin's window (0 when it can't be read).
fn main_window(frame: &eframe::Frame) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// [Claude] 1.0.3: the whole window off screen: every tab at the front of
    /// each panel in turn (1.0.4: both quarters, then the half; with the half
    /// on the left and on the right), at a desktop, a maximized and the
    /// smallest window. Nothing panics and nothing is wider than the window.
    #[test]
    fn every_tab_draws_in_both_halves_headless() {
        let dir = std::env::temp_dir().join(format!("salin-app-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("models")).unwrap();
        let mut app = SalinApp::new(dir.clone());
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut time = 0.0;
        for (half, half_right) in [(1, false), (2, false), (0, false), (2, true), (0, true)] {
            app.dock.half_right = half_right;
            for tab in dock::ALL_TABS {
                app.dock.move_to(tab, half, None);
                for size in [Vec2::new(1280.0, 800.0), Vec2::new(1920.0, 1080.0), Vec2::new(760.0, 480.0)] {
                    for frame in 0..3 {
                        time += 0.05;
                        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), time: Some(time), ..Default::default() };
                        let output = ctx.run(input, |ctx| {
                            app.show_top_bar(ctx);
                            app.show_bottom_bar(ctx);
                            app.show_main(ctx);
                        });
                        let _ = output;
                        // used_rect is the frame before's, so look after the first.
                        let used = ctx.used_rect();
                        if frame > 0 && used.right().is_finite() {
                            assert!(used.right() <= size.x + 1.0, "{tab:?} in half {half} at {size:?} reaches {}", used.right());
                        }
                    }
                }
            }
        }
        app.dock = DockState::default();
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
