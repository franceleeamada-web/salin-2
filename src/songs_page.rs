//! [Claude] 1.0.6: the Songs tab (the song library: names, lyrics, edits,
//! exports) and the song lyrics row under Media (Get lyrics, and saving the
//! lyrics beside the file or into it).

use crate::controls;
use crate::lyrics::{self, Outcome};
use crate::songs::{self, Library, Song};
use crate::theme;
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

const BAD: Color32 = Color32::from_rgb(225, 112, 102);
const GOOD: Color32 = Color32::from_rgb(145, 190, 150);
/// From this width the selected song's lines sit beside the list.
const SIDE_BY_SIDE: f32 = 640.0;
const LIST_WIDTH: f32 = 260.0;

enum JobMessage {
    Progress(String, f32),
    Done(PathBuf, Result<Outcome, String>),
    /// The file open under Media is (or is not) a song in the library:
    /// its number and where the file starts in it.
    Matched(PathBuf, Option<(u64, f64)>),
    /// [Claude] 1.0.6: Write into the file finished (it runs off the UI
    /// thread, so a big file does not freeze the window).
    Written(PathBuf, Result<songs::Written, String>),
}

struct Running {
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    stage: String,
    progress: f32,
}

/// What a click on the lyrics row asks for after a question.
#[derive(Clone)]
enum Confirm {
    /// Save beside the file over a file already there.
    Replace { path: PathBuf, text: String },
    /// Write into a file whose original was already copied by an earlier
    /// write: no new copy is made.
    Write { path: PathBuf, text: String },
}

pub struct SongsPage {
    pub library: Arc<Mutex<Library>>,
    selected: Option<u64>,
    renaming: Option<(u64, String)>,
    /// [Claude] 1.0.6: the song and the line's start and end (a line's
    /// place in the list can change while it is edited; its times do not).
    editing: Option<(u64, f64, f64, String)>,
    /// Deleted songs, newest last (Undo).
    deleted: Vec<Song>,
    message: Option<(String, Color32)>,
    media_message: Option<(String, Color32)>,
    running: Option<Running>,
    tx: mpsc::Sender<JobMessage>,
    rx: Receiver<JobMessage>,
    /// The file under Media, and the song it is in the library (if any).
    file: Option<PathBuf>,
    file_song: Option<(u64, f64)>,
    confirm: Option<Confirm>,
    /// Writing lyrics into this file now.
    writing: Option<PathBuf>,
    /// A Save LRC/SRT asked for while the library was locked: the save
    /// window opens after the lock is let go, so live listening never
    /// waits on it. (name, extension, text)
    pending_export: Option<(String, &'static str, String)>,
    /// Background work asks the window to redraw when it sends something.
    ctx: Option<egui::Context>,
}

impl SongsPage {
    pub fn new(library: Library) -> Self {
        let message = (!library.problems.is_empty()).then(|| (library.problems.join(" "), BAD));
        let (tx, rx) = mpsc::channel();
        Self {
            library: Arc::new(Mutex::new(library)),
            selected: None,
            renaming: None,
            editing: None,
            deleted: Vec::new(),
            message,
            media_message: None,
            running: None,
            tx,
            rx,
            file: None,
            file_song: None,
            confirm: None,
            writing: None,
            pending_export: None,
            ctx: None,
        }
    }

    /// Library problems found at start (shown once in the window too).
    pub fn load_problems(&self) -> Option<String> {
        self.library.lock().ok().and_then(|l| (!l.problems.is_empty()).then(|| format!("Some songs could not be loaded: {}", l.problems.join(" "))))
    }

    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// Finished background work; called every frame.
    pub fn tick(&mut self, ctx: &egui::Context, media: Option<(PathBuf, Arc<Vec<f32>>)>) {
        self.ctx = Some(ctx.clone());
        while let Ok(message) = self.rx.try_recv() {
            match message {
                JobMessage::Progress(stage, p) => {
                    if let Some(running) = self.running.as_mut() {
                        running.stage = stage;
                        running.progress = p;
                    }
                }
                JobMessage::Done(path, result) => {
                    self.running = None;
                    match result {
                        Ok(outcome) => {
                            let what = if outcome.new_song { "Added to the library as" } else { "Filled in" };
                            let mut text = format!("{what} {}: {} lines, {} settled.", outcome.name, outcome.lines, outcome.settled);
                            for note in &outcome.notes {
                                text.push(' ');
                                text.push_str(note);
                            }
                            self.media_message = Some((text, GOOD));
                            if self.file.as_deref() == Some(path.as_path()) {
                                self.file_song = Some((outcome.id, outcome.offset));
                            }
                            self.selected = Some(outcome.id);
                        }
                        Err(error) if error == "cancelled" => self.media_message = Some(("Get lyrics was stopped; nothing was saved.".to_owned(), theme::muted())),
                        Err(error) => self.media_message = Some((format!("Get lyrics stopped: {error}"), BAD)),
                    }
                }
                JobMessage::Matched(path, found) => {
                    if self.file.as_deref() == Some(path.as_path()) {
                        self.file_song = found;
                    }
                }
                JobMessage::Written(path, result) => {
                    self.writing = None;
                    let mine = self.file.as_deref() == Some(path.as_path());
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let text = match result {
                        Ok(written) => match written.backup {
                            Some(backup) => (format!("Lyrics written into {name}. The original was kept as {}.", backup.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), GOOD),
                            None => (format!("Lyrics written into {name}. The copy of the original from the first time is still kept beside it."), GOOD),
                        },
                        Err(error) => (format!("Nothing was written into {name}: {error}"), BAD),
                    };
                    if mine {
                        self.media_message = Some(text);
                    } else {
                        self.message = Some(text);
                    }
                }
            }
        }
        // A new file under Media: is it a song already in the library?
        let path = media.as_ref().map(|(p, _)| p.clone());
        if path != self.file {
            self.file = path.clone();
            self.file_song = None;
            self.confirm = None;
            self.media_message = None;
            if let Some((path, samples)) = media {
                let library = self.library.clone();
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                let spawned = thread::Builder::new().name("salin-song-match".to_owned()).spawn(move || {
                    let prints = songs::fingerprint_all(&samples);
                    let found = library.lock().ok().and_then(|l| l.find(&prints, None)).map(|f| (f.id, f.offset as f64 * songs::FRAME_SECONDS));
                    let _ = tx.send(JobMessage::Matched(path, found));
                    ctx.request_repaint();
                });
                if let Err(error) = spawned {
                    self.media_message = Some((format!("Could not check whether this file is in the song library: {error}"), BAD));
                }
            }
        }
    }

    fn start(&mut self, path: PathBuf, job: lyrics::Job) {
        let cancel = Arc::new(AtomicBool::new(false));
        let tx = self.tx.clone();
        let flag = cancel.clone();
        let job_path = path.clone();
        let ctx = self.ctx.clone();
        let spawned = thread::Builder::new().name("salin-get-lyrics".to_owned()).spawn(move || {
            let progress_tx = tx.clone();
            let repaint = |ctx: &Option<egui::Context>| {
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            };
            let result = lyrics::run(job, &flag, &mut |stage, p| {
                let _ = progress_tx.send(JobMessage::Progress(stage.to_owned(), p));
                repaint(&ctx);
            });
            let _ = tx.send(JobMessage::Done(job_path, result));
            repaint(&ctx);
        });
        match spawned {
            Ok(_) => {
                self.media_message = None;
                self.running = Some(Running { path, cancel, stage: "Starting".to_owned(), progress: 0.0 });
            }
            Err(error) => self.media_message = Some((format!("Get lyrics could not start: {error}"), BAD)),
        }
    }

    /// The song lyrics row under Media. make_job gives the job for the
    /// file's sound, or why it cannot run.
    pub fn media_row(&mut self, ui: &mut egui::Ui, media: Option<(PathBuf, Arc<Vec<f32>>)>, make_job: &dyn Fn(Arc<Vec<f32>>) -> Result<lyrics::Job, String>) {
        let Some((path, samples)) = media else { return };
        controls::section_divider(ui);
        controls::section_title(ui, "Song lyrics");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            match self.running.as_ref() {
                Some(running) => {
                    let mine = running.path == path;
                    ui.add(egui::ProgressBar::new(running.progress).desired_width(140.0).show_percentage());
                    ui.label(RichText::new(if mine { running.stage.clone() } else { format!("Busy with another file: {}", running.stage) }).size(11.0).color(theme::muted()));
                    if ui.button("Stop").on_hover_text("Stop Get lyrics; nothing is saved").clicked() {
                        running.cancel.store(true, Ordering::Relaxed);
                    }
                }
                None => {
                    let job = make_job(samples.clone());
                    let hint = match &job {
                        Ok(_) => "Read the whole song in the background (no need to play it): takes the singing out of the music, writes out every line several times and keeps the wording heard most often. Saved to the Songs tab.".to_owned(),
                        Err(why) => why.clone(),
                    };
                    let can = job.is_ok();
                    if ui.add_enabled(can, egui::Button::new(RichText::new("Get lyrics").strong())).on_hover_text(&hint).on_disabled_hover_text(&hint).clicked() {
                        if let Ok(job) = job {
                            self.start(path.clone(), job);
                        }
                    }
                }
            }
            let status = match self.file_song.and_then(|(id, _)| self.library.lock().ok().and_then(|l| l.get(id).map(|s| (s.name.clone(), s.settled_count(), s.lyric_lines().count())))) {
                Some((name, settled, lines)) => format!("In the library as {name} · {settled} of {lines} lines settled"),
                None => "Not in the song library yet".to_owned(),
            };
            ui.label(RichText::new(status).size(11.0).color(theme::muted()));
        });
        if let Some((id, offset)) = self.file_song {
            let lyrics = self.library.lock().ok().and_then(|l| l.get(id).map(|s| (s.to_lrc(-offset), s.to_srt(-offset), s.to_lrc_lines(-offset), s.lyric_lines().count())));
            if let Some((lrc, srt, tag_text, lines)) = lyrics {
                let beside = songs::beside_path(&path);
                let beside_name = beside.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let text = if songs::extension(&beside) == "lrc" { lrc.clone() } else { srt };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let has = lines > 0;
                    if ui.add_enabled(has, egui::Button::new("Save beside the file")).on_hover_text(format!("Saves the lyrics as {beside_name} next to the file. Your file is not changed.")).clicked() {
                        if beside.exists() {
                            self.confirm = Some(Confirm::Replace { path: beside.clone(), text: text.clone() });
                        } else {
                            self.save_beside(&beside, &text);
                        }
                    }
                    let taggable = songs::TAGGABLE.contains(&songs::extension(&path).as_str());
                    let hint = if taggable {
                        format!("Writes the lyrics into the song file's own tags, so they travel with it. A copy of the original is kept as {} until you remove it.", songs::backup_path(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                    } else {
                        "Only MP3, FLAC, M4A, OGG, Opus and AAC files can hold lyrics; use Save beside the file.".to_owned()
                    };
                    let writing = self.writing.is_some();
                    if writing {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                    if ui.add_enabled(has && taggable && !writing, egui::Button::new("Write into the file")).on_hover_text(&hint).on_disabled_hover_text(&hint).clicked() {
                        if songs::backup_path(&path).exists() {
                            self.confirm = Some(Confirm::Write { path: path.clone(), text: tag_text.clone() });
                        } else {
                            self.write_into(path.clone(), tag_text.clone());
                        }
                    }
                });
            }
        }
        match self.confirm.clone() {
            Some(Confirm::Replace { path: target, text }) => {
                ui.horizontal_wrapped(|ui| {
                    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(RichText::new(format!("{name} is already there. Replace it?")).size(11.0).color(Color32::from_rgb(232, 196, 136)));
                    if ui.button("Replace").clicked() {
                        self.confirm = None;
                        self.save_beside(&target, &text);
                    }
                    if ui.button("Keep it").clicked() {
                        self.confirm = None;
                        self.media_message = Some((format!("{name} was left as it was."), theme::muted()));
                    }
                });
            }
            Some(Confirm::Write { path: target, text }) => {
                ui.horizontal_wrapped(|ui| {
                    let copy = songs::backup_path(&target).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(RichText::new(format!("{copy} from an earlier write is still there, so no new copy is made: the file is changed in place. Write the lyrics?")).size(11.0).color(Color32::from_rgb(232, 196, 136)));
                    if ui.button("Write").clicked() {
                        self.confirm = None;
                        self.write_into(target.clone(), text.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm = None;
                        self.media_message = Some(("Nothing was written into the file.".to_owned(), theme::muted()));
                    }
                });
            }
            None => {}
        }
        if let Some((text, color)) = &self.media_message {
            ui.label(RichText::new(text).size(11.0).color(*color));
        }
    }

    /// Writes the lyrics into the file's tag in the background.
    fn write_into(&mut self, path: PathBuf, text: String) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let target = path.clone();
        let spawned = thread::Builder::new().name("salin-write-lyrics".to_owned()).spawn(move || {
            let result = songs::write_into_file(&target, &text);
            let _ = tx.send(JobMessage::Written(target, result));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        match spawned {
            Ok(_) => {
                self.writing = Some(path);
                self.media_message = None;
            }
            Err(error) => self.media_message = Some((format!("Nothing was written into the file: could not start: {error}"), BAD)),
        }
    }

    fn save_beside(&mut self, path: &Path, text: &str) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.media_message = Some(match std::fs::write(path, text) {
            Ok(()) => (format!("Saved {name} beside the file."), GOOD),
            Err(error) => (format!("{name} was not saved: {error}"), BAD),
        });
    }

    fn save(&mut self, library: &Library, id: u64) {
        if let Err(error) = library.save(id) {
            self.message = Some((format!("The change was not saved: {error}"), BAD));
        }
    }

    /// The Songs tab.
    pub fn songs_tab(&mut self, ui: &mut egui::Ui) {
        self.ctx = Some(ui.ctx().clone());
        self.songs_tab_locked(ui);
        // [Claude] 1.0.6: the save window waits for Franz; the library is
        // not locked meanwhile, so live listening goes on.
        if let Some((name, extension, text)) = self.pending_export.take() {
            self.export(&name, extension, &text);
        }
    }

    fn songs_tab_locked(&mut self, ui: &mut egui::Ui) {
        let library = self.library.clone();
        let Ok(mut library) = library.lock() else {
            ui.label(RichText::new("The song library is unavailable.").color(BAD));
            return;
        };
        if let Some((text, color)) = self.message.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(text).size(11.0).color(color));
                if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                    self.message = None;
                }
            });
        }
        if let Some(last) = self.deleted.last() {
            let name = last.name.clone();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Deleted {name}.")).size(11.0).color(theme::muted()));
                if ui.button("Undo").clicked() {
                    if let Some(song) = self.deleted.pop() {
                        let before: Vec<u64> = library.songs.iter().map(|s| s.id).collect();
                        match library.restore(song) {
                            Ok(()) => self.selected = library.songs.iter().map(|s| s.id).find(|id| !before.contains(id)),
                            Err((song, error)) => {
                                // Kept for another try.
                                self.deleted.push(song);
                                self.message = Some((format!("{name} could not be brought back: {error}"), BAD));
                            }
                        }
                    }
                }
            });
        }
        if library.songs.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No songs yet").size(14.0).strong());
                ui.label(RichText::new("Set Music to On or Auto in the Translate tab and play a song, or open a song under Media and press Get lyrics.").size(11.0).color(theme::muted()));
            });
            return;
        }
        if self.selected.is_some_and(|id| library.get(id).is_none()) {
            self.selected = None;
        }
        let wide = ui.available_width() >= SIDE_BY_SIDE;
        if wide {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(LIST_WIDTH, ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(LIST_WIDTH);
                    self.song_list(ui, &mut library);
                });
                ui.separator();
                ui.vertical(|ui| self.song_details(ui, &mut library));
            });
        } else {
            self.song_list(ui, &mut library);
            controls::section_divider(ui);
            self.song_details(ui, &mut library);
        }
    }

    fn song_list(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        controls::section_title(ui, &format!("{} song{}", library.songs.len(), if library.songs.len() == 1 { "" } else { "s" }));
        let mut delete = None;
        let ids: Vec<u64> = library.songs.iter().rev().map(|s| s.id).collect();
        for id in ids {
            let Some(song) = library.get(id) else { continue };
            let (name, settled, lines, plays, from_file) = (song.name.clone(), song.settled_count(), song.lyric_lines().count(), song.plays, song.from_file);
            let selected = self.selected == Some(id);
            if self.renaming.as_ref().is_some_and(|(r, _)| *r == id) {
                let mut text = self.renaming.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
                let done = controls::rename_box(ui, None, &mut text);
                self.renaming = Some((id, text.clone()));
                match done {
                    Some(true) => {
                        let text = text.trim().to_owned();
                        if !text.is_empty() {
                            if let Some(song) = library.get_mut(id) {
                                song.name = text;
                            }
                            self.save(library, id);
                        }
                        self.renaming = None;
                    }
                    Some(false) => self.renaming = None,
                    None => {}
                }
                continue;
            }
            let heard = match (plays, from_file) {
                (0, true) => "from a file".to_owned(),
                (n, true) => format!("heard {n}× · from a file"),
                (n, false) => format!("heard {}×", n + 1),
            };
            let response = ui
                .add(egui::Button::new(RichText::new(format!("{name}\n{settled} of {lines} lines settled · {heard}")).size(11.0)).selected(selected).min_size(egui::vec2(ui.available_width(), 34.0)).wrap())
                .on_hover_text("Click to see its lyrics; double-click to rename");
            if response.clicked() {
                self.selected = Some(id);
            }
            if response.double_clicked() {
                self.renaming = Some((id, name.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Rename").clicked() {
                    self.renaming = Some((id, name.clone()));
                    ui.close_menu();
                }
                if ui.button("Delete").clicked() {
                    delete = Some(id);
                    ui.close_menu();
                }
            });
        }
        if let Some(id) = delete {
            self.delete(library, id);
        }
    }

    fn delete(&mut self, library: &mut Library, id: u64) {
        match library.delete(id) {
            Ok(song) => {
                self.deleted.push(song);
                if self.selected == Some(id) {
                    self.selected = None;
                }
            }
            Err(error) => self.message = Some((format!("The song was not deleted: {error}"), BAD)),
        }
    }

    fn song_details(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        let Some(id) = self.selected else {
            ui.label(RichText::new("Pick a song to see its lyrics.").size(11.0).color(theme::muted()));
            return;
        };
        let Some(song) = library.get(id).cloned() else { return };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&song.name).size(14.0).strong());
            if ui.small_button("✎").on_hover_text("Rename").clicked() {
                self.renaming = Some((id, song.name.clone()));
            }
            if ui.small_button("🗑").on_hover_text("Delete this song (Undo brings it back)").clicked() {
                self.delete(library, id);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let has = song.lyric_lines().count() > 0;
            if ui.add_enabled(has, egui::Button::new("Save LRC…")).on_hover_text("Timed lyrics for music players").clicked() {
                self.pending_export = Some((song.name.clone(), "lrc", song.to_lrc(0.0)));
            }
            if ui.add_enabled(has, egui::Button::new("Save SRT…")).on_hover_text("Subtitles, timed from the start of the song").clicked() {
                self.pending_export = Some((song.name.clone(), "srt", song.to_srt(0.0)));
            }
        });
        ui.label(RichText::new("Each line shows the wording heard most often. ✓: heard the same way twice (settled). Double-click a line to fix it; your wording is never changed by later hearings.").size(10.0).color(theme::muted()));
        ui.add_space(4.0);
        let mut save = false;
        let mut lost_edit = false;
        for line in song.lines.iter() {
            let best = line.best().trim().to_owned();
            let (start, end) = (line.start, line.end);
            let same = move |l: &&mut songs::Line| l.start == start && l.end == end;
            if best.is_empty() && line.edited.is_none() {
                continue;
            }
            ui.horizontal(|ui| {
                let at = line.start.max(0.0);
                ui.label(RichText::new(format!("{}:{:04.1}", (at / 60.0) as u32, at % 60.0)).monospace().size(10.0).color(theme::muted()));
                let mark = if line.edited.is_some() { "✎" } else if line.settled() { "✓" } else { "·" };
                ui.label(RichText::new(mark).size(11.0).color(if line.settled() { GOOD } else { theme::muted() }));
                if self.editing.as_ref().is_some_and(|(s, a, b, _)| *s == id && *a == start && *b == end) {
                    let mut text = self.editing.as_ref().map(|(_, _, _, t)| t.clone()).unwrap_or_default();
                    let done = controls::rename_box(ui, None, &mut text);
                    self.editing = Some((id, start, end, text.clone()));
                    match done {
                        Some(true) => {
                            match library.get_mut(id).and_then(|s| s.lines.iter_mut().find(same)) {
                                Some(line) => {
                                    let text = text.trim().to_owned();
                                    line.edited = (!text.is_empty() || !line.takes.is_empty()).then_some(text);
                                    save = true;
                                }
                                None => lost_edit = true,
                            }
                            self.editing = None;
                        }
                        Some(false) => self.editing = None,
                        None => {}
                    }
                } else {
                    let takes: Vec<String> = line.takes.iter().rev().map(|t| if t.trim().is_empty() { "(no words)".to_owned() } else { t.clone() }).collect();
                    let hover = format!("Heard as (newest first):\n{}", takes.join("\n"));
                    let response = ui.add(egui::Label::new(RichText::new(&best).size(12.0)).sense(egui::Sense::click())).on_hover_text(hover);
                    if response.double_clicked() {
                        self.editing = Some((id, start, end, best.clone()));
                    }
                    if line.edited.is_some() && ui.small_button("↺").on_hover_text("Go back to the wording heard most often").clicked() {
                        match library.get_mut(id).and_then(|s| s.lines.iter_mut().find(same)) {
                            Some(line) => {
                                line.edited = None;
                                save = true;
                            }
                            None => lost_edit = true,
                        }
                    }
                }
            });
        }
        if save {
            self.save(library, id);
        }
        if lost_edit {
            self.message = Some(("That line is no longer in the song (it was joined with another while you were editing), so the change was not made.".to_owned(), BAD));
        }
    }

    fn export(&mut self, name: &str, extension: &str, text: &str) {
        let Some(path) = rfd::FileDialog::new().set_file_name(format!("{name}.{extension}")).add_filter(extension.to_uppercase(), &[extension]).save_file() else {
            return;
        };
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.message = Some(match std::fs::write(&path, text) {
            Ok(()) => (format!("Saved {file}."), GOOD),
            Err(error) => (format!("{file} was not saved: {error}"), BAD),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Songs tab and the lyrics row draw at many sizes, with songs, an
    /// edit in progress and a deleted song waiting for Undo.
    #[test]
    fn songs_tab_and_lyrics_row_draw_headless() {
        let dir = std::env::temp_dir().join(format!("salin-songs-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut library = Library::empty(dir.clone());
        for n in 0..3 {
            let id = library.create();
            let song = library.get_mut(id).unwrap();
            for l in 0..12 {
                let t = l as f64 * 4.0;
                song.add_take(t, t + 3.0, format!("line {l} of song {n}, with some words to wrap around"));
                if l % 2 == 0 {
                    song.add_take(t, t + 3.0, format!("line {l} of song {n}, with some words to wrap around"));
                }
            }
        }
        let mut page = SongsPage::new(library);
        page.selected = Some(2);
        let doomed = 3;
        {
            let library = page.library.clone();
            let mut l = library.lock().unwrap();
            page.delete(&mut l, doomed);
        }
        assert_eq!(page.deleted.len(), 1);
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let media = Some((dir.join("song.mp3"), Arc::new(vec![0.0_f32; 16_000 * 10])));
        page.file = media.as_ref().map(|m| m.0.clone());
        page.file_song = Some((2, 0.0));
        for size in [egui::vec2(1240.0, 820.0), egui::vec2(640.0, 560.0), egui::vec2(380.0, 340.0)] {
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
                let mut used = 0.0_f32;
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        page.songs_tab(ui);
                        page.media_row(ui, media.clone(), &|_| Err("not in this test".to_owned()));
                        used = ui.min_rect().width();
                    });
                });
                assert!(used <= size.x + 0.5, "{used} wide at {size:?}");
            }
        }
        assert_eq!(page.library.lock().unwrap().songs.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
