//! [Claude] 1.0.0: the VoiceID page. A media player (Itsurang Bakal's libmpv
//! player) with a waveform timeline: mark the part where one person talks,
//! then add it as a clip to that person's VoiceID card. Test runs the whole
//! file through VoiceID and shows who each line would be given to, so the
//! matching settings can be tuned while watching.

use crate::controls;
use crate::engine::PhraseSplitter;
use crate::speakers::{self, CardDrag, PieceDrag, Rename, SpeakerDrag, SpeakerFinder, Undo};
use crate::theme;
use crate::video_player::{self, VideoPlayer};
use crate::voiceid::{self, Card, FindSettings, LabelStyle, MatchSettings, Matcher, Quality, Store, WhenUnsure};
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
/// [Claude] 1.0.2: below this width the volume goes under the file name.
const TIGHT_TRANSPORT: f32 = 520.0;
const BAD: Color32 = Color32::from_rgb(225, 112, 102);
const GOOD: Color32 = Color32::from_rgb(145, 190, 150);

struct Media {
    name: String,
    /// [Claude] 1.0.6: the file (for Get lyrics and saving lyrics beside it).
    path: PathBuf,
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

/// [Claude] 1.0.3: which of the page's tabs are showing, for the keys.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    /// Media is showing: the player keys, C (cut) and the lane keys work.
    pub media: bool,
    /// People is showing: Delete and F2 also work on the selected card.
    pub people: bool,
}

/// [Claude] 1.0.3: the smallest a card gets in the People grid.
const CARD_MIN_WIDTH: f32 = 190.0;
/// [Claude] 1.0.3: the width of the selected person's details beside the grid.
const DETAILS_WIDTH: f32 = 340.0;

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
    /// [Claude] 1.0.3: Find speakers was pressed: the app shows the Speakers tab.
    pub show_speakers: bool,
    /// [Claude] 1.0.3: a new card was made: the app shows the People tab.
    pub show_people: bool,
    focus_name: bool,
    /// A card just made from a part; its first clip is still being made.
    new_card: Option<u64>,
    volume: f32,
    muted: bool,
    pub message: Option<(String, Color32)>,
    /// [Claude] 1.0.1: Find speakers, voice isolation, lanes, badges, map.
    pub finder: SpeakerFinder,
    /// Parts still to play after the current one (a speaker's pieces).
    play_queue: VecDeque<(f64, f64)>,
}

impl VoiceIdPage {
    pub fn new(app_dir: PathBuf, model_path: PathBuf) -> Self {
        let (jobs_tx, jobs_rx) = mpsc::channel();
        let model = Arc::new(Mutex::new(None));
        let finder = SpeakerFinder::new(app_dir.clone(), model.clone(), model_path.clone());
        Self {
            player: VideoPlayer::default(),
            app_dir,
            model_path,
            model,
            finder,
            play_queue: VecDeque::new(),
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
            show_speakers: false,
            show_people: false,
            focus_name: false,
            new_card: None,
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
    fn poll_jobs(&mut self, store: &mut Store, settings: &MatchSettings) -> bool {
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
                            let samples = media.samples.clone();
                            self.media = Some(media);
                            self.finder.media_opened(samples, &settings.find);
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
                                    self.note(format!("Made a new VoiceID from {speech:.1} s of speech ({prints}). Type the person's name in the People tab."));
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
        self.finder.media_closed();
        self.play_queue.clear();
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
                Media { name, path: path.clone(), samples: Arc::new(samples), peaks, duration }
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

    /// The marked part's sound (voices cleaned when isolation is on and ready).
    fn selection_samples(&self, find: &FindSettings) -> Option<(f64, f64, Vec<f32>)> {
        let media = self.media.as_ref()?;
        let (start, end) = self.selection()?;
        let from = ((start * SAMPLE_RATE as f64) as usize).min(media.samples.len());
        let to = ((end * SAMPLE_RATE as f64) as usize).min(media.samples.len());
        Some((start, end, self.finder.sound_range(&media.samples, from, to, find).0))
    }

    fn add_selection_to(&mut self, card: u64, find: &FindSettings) {
        let Some((start, end, samples)) = self.selection_samples(find) else {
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

    fn start_test(&mut self, find: &FindSettings) {
        let Some(media) = self.media.as_ref() else { return };
        let samples = self.finder.full_sound(&media.samples, find);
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
    /// [Claude] 1.0.3: the keys. Player keys need the Media tab; the editing
    /// keys work while Media or People shows:
    /// Ctrl+Z undo · Delete · C cut at the playhead · 1–9 give to that person ·
    /// F2 rename · Esc clear the marks and the selection.
    fn shortcuts(&mut self, ctx: &egui::Context, store: &mut Store, settings: &MatchSettings, keys: Keys) -> bool {
        if !(keys.media || keys.people) || ctx.memory(|m| m.focused().is_some()) {
            return false;
        }
        let mut changed = false;
        const NUMBERS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        let (undo, delete, cut, f2, number) = ctx.input(|i| {
            let plain = !i.modifiers.command && !i.modifiers.alt;
            (
                i.modifiers.command && i.key_pressed(Key::Z),
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                plain && i.key_pressed(Key::C),
                i.key_pressed(Key::F2),
                if plain { NUMBERS.iter().position(|k| i.key_pressed(*k)).map(|n| n + 1) } else { None },
            )
        });
        if undo {
            changed |= self.undo(store, &settings.find);
        }
        if delete {
            let removed = self.finder.delete_chosen();
            if removed > 0 {
                self.note(format!("Deleted {removed} piece{}. Ctrl+Z brings them back.", if removed == 1 { "" } else { "s" }));
            } else if keys.people {
                if let Some(id) = self.selected_card {
                    changed |= self.delete_card(store, id);
                }
            }
        }
        if cut && keys.media {
            let now = self.player.playback_info().0;
            match self.finder.cut(now, &settings.find) {
                0 => self.note("Put the playhead inside a piece to cut it there (C)."),
                n => self.note(format!("Cut {n} piece{} at {}. Ctrl+Z puts {} back.", if n == 1 { "" } else { "s" }, clock_fine(now), if n == 1 { "it" } else { "them" })),
            }
        }
        if f2 {
            self.start_rename(store);
        }
        if let Some(n) = number {
            changed |= self.give_number(ctx, store, settings, n);
        }
        if keys.media && self.player.is_active() {
            self.player_keys(ctx);
        }
        changed
    }

    /// Space, ← →, Shift+← →, I, O, P and Esc in the Media tab.
    fn player_keys(&mut self, ctx: &egui::Context) {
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
            self.finder.selected.clear();
            self.finder.selected_group = None;
        }
        if key_p {
            self.play_selection();
        }
    }

    /// [Claude] 1.0.3: F2: rename the selected speaker, or else the selected card.
    fn start_rename(&mut self, store: &Store) {
        if let Some(g) = self.finder.selected_group {
            let name = self.finder.group_look(g, store).0;
            self.finder.renaming = Some((Rename::Speaker(g), name));
        } else if let Some(card) = self.selected_card.and_then(|id| store.card(id)) {
            self.finder.renaming = Some((Rename::Card(card.id), card.name.clone()));
        }
    }

    /// [Claude] 1.0.3: number n (1–9): give the selected pieces or speaker to
    /// person n (a new person when there are fewer). With nothing selected but
    /// a marked part, the part is added to that person's card.
    fn give_number(&mut self, ctx: &egui::Context, store: &mut Store, settings: &MatchSettings, n: usize) -> bool {
        let chosen = !self.finder.chosen().is_empty();
        let marked = self.selection().is_some();
        if !chosen && !marked {
            self.note(format!("Select pieces or a speaker (or mark a part), then press {n} to give them to person {n}."));
            return false;
        }
        let mut changed = false;
        let card = match store.cards.get(n - 1) {
            Some(card) => card.id,
            None => {
                let id = store.add_card(None, self.filter.flatten());
                self.selected_card = Some(id);
                changed = true;
                id
            }
        };
        if chosen {
            let actions = self.finder.give(store, card, &settings.find);
            changed |= self.act(actions, store, ctx, &settings.find);
        } else {
            self.add_selection_to(card, &settings.find);
        }
        changed
    }

    /// [Claude] 1.0.3: deletes a card now; Ctrl+Z brings it back.
    fn delete_card(&mut self, store: &mut Store, id: u64) -> bool {
        let Some(index) = store.cards.iter().position(|c| c.id == id) else { return false };
        let card = store.cards.remove(index);
        let name = card.name.clone();
        self.finder.remember_step(Undo::Card { index, card });
        self.added.retain(|c| c.card != id);
        if self.selected_card == Some(id) {
            self.selected_card = None;
        }
        if self.assign_to == Some(id) {
            self.assign_to = None;
        }
        self.note(format!("Deleted {name}. Ctrl+Z brings it back."));
        true
    }

    /// [Claude] 1.0.3: deletes a collection now (its cards stay); Ctrl+Z brings it back.
    fn delete_collection(&mut self, store: &mut Store, id: u64) -> bool {
        let Some(index) = store.collections.iter().position(|c| c.id == id) else { return false };
        let collection = store.collections[index].clone();
        let members: Vec<u64> = store.cards.iter().filter(|c| c.collection == Some(id)).map(|c| c.id).collect();
        store.remove_collection(id);
        if self.filter == Some(Some(id)) {
            self.filter = None;
        }
        self.note(format!("Deleted the collection {}. Its people stay. Ctrl+Z brings it back.", collection.name));
        self.finder.remember_step(Undo::Collection { index, collection, members });
        true
    }

    /// [Claude] 1.0.3: Ctrl+Z. Returns true when the cards changed.
    fn undo(&mut self, store: &mut Store, find: &FindSettings) -> bool {
        match self.finder.undo.pop() {
            None => {
                self.note("Nothing to undo.");
                false
            }
            Some(Undo::Lanes { pieces, groups }) => {
                self.finder.restore_lanes(pieces, groups, find);
                self.note("Undone.");
                false
            }
            Some(Undo::Card { index, card }) => {
                let name = card.name.clone();
                let id = card.id;
                store.cards.insert(index.min(store.cards.len()), card);
                self.selected_card = Some(id);
                self.note(format!("{name} is back."));
                true
            }
            Some(Undo::CardName { id, name }) => {
                if let Some(card) = store.card_mut(id) {
                    card.name = name;
                }
                self.note("Undone.");
                true
            }
            Some(Undo::Collection { index, collection, members }) => {
                let id = collection.id;
                let name = collection.name.clone();
                store.collections.insert(index.min(store.collections.len()), collection);
                for card in store.cards.iter_mut().filter(|c| members.contains(&c.id)) {
                    card.collection = Some(id);
                }
                self.note(format!("The collection {name} is back."));
                true
            }
            Some(Undo::CollectionName { id, name }) => {
                if let Some(c) = store.collections.iter_mut().find(|c| c.id == id) {
                    c.name = name;
                }
                self.note("Undone.");
                true
            }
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
        self.play_queue.clear();
        let result = self.player.seek_absolute(start).and_then(|_| self.player.play());
        self.player_result(result);
        self.play_until = Some(end);
    }

    /// [Claude] 1.0.1: wheel over the timeline or the lanes: zoom around the
    /// pointer, or scroll with Shift (or a sideways wheel).
    fn wheel(&mut self, x: f32, left: f32, width: f32, scroll: Vec2, shift: bool, ctrl: bool) {
        let Some(duration) = self.media.as_ref().map(|m| m.duration.max(0.1)) else { return };
        let wheel = if scroll.y != 0.0 { scroll.y } else { scroll.x };
        if wheel == 0.0 || width < 2.0 {
            return;
        }
        if shift || scroll.x != 0.0 && scroll.y == 0.0 {
            self.view_start = (self.view_start - wheel as f64 / width as f64 * self.view_len).clamp(0.0, (duration - self.view_len).max(0.0));
        } else if !ctrl {
            let ratio = ((x - left) / width).clamp(0.0, 1.0) as f64;
            let anchor = self.view_start + ratio * self.view_len;
            let factor = if wheel > 0.0 { 0.8 } else { 1.25 };
            let new_len = (self.view_len * factor).clamp(1.0_f64.min(duration), duration);
            self.view_len = new_len;
            self.view_start = (anchor - ratio * new_len).clamp(0.0, (duration - new_len).max(0.0));
        }
    }

    /// [Claude] 1.0.1: carries out what the speaker finder asked for.
    /// Returns true when the cards changed.
    fn act(&mut self, actions: Vec<speakers::Action>, store: &mut Store, ctx: &egui::Context, find: &FindSettings) -> bool {
        use speakers::Action;
        let mut changed = false;
        for action in actions {
            match action {
                Action::Play(start, end) => self.play_range(start, end),
                Action::PlayAll(mut ranges) => {
                    if !ranges.is_empty() {
                        let (start, end) = ranges.remove(0);
                        self.play_range(start, end);
                        self.play_queue = ranges.into();
                    }
                }
                Action::Seek(t) => {
                    let r = self.player.seek_absolute(t);
                    self.player_result(r);
                }
                Action::Wheel { x, left, width, scroll } => {
                    let (shift, ctrl) = ctx.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
                    self.wheel(x, left, width, scroll, shift, ctrl);
                }
                Action::HearVoices(path) => match self.player.add_sound_track(&path) {
                    Ok(tracks) => self.finder.preview_added(tracks),
                    Err(error) => self.problem(format!("Could not play the voices-only sound: {error}")),
                },
                Action::SelectTrack(id) => {
                    let r = self.player.select_sound_track(id);
                    self.player_result(r);
                }
                Action::RemoveTrack(id) => {
                    let r = self.player.remove_sound_track(id);
                    self.player_result(r);
                }
                Action::NewCard(id) => {
                    if let Some(card) = store.card_mut(id) {
                        card.collection = self.filter.flatten();
                    }
                    self.selected_card = Some(id);
                    self.assign_to = Some(id);
                    self.focus_name = true;
                    changed = true;
                }
                Action::ClipAdded { card, ranges } => {
                    for (start, end) in ranges {
                        self.added.push(AddedClip { start, end, card });
                    }
                }
                Action::Changed => changed = true,
                Action::Undo => changed |= self.undo(store, find),
                Action::Note(text) => self.note(text),
                Action::Problem(text) => self.problem(text),
            }
        }
        changed
    }

    /// [Claude] 1.0.1: deletes VoiceID's temporary files (call after the
    /// player has shut down).
    /// [Claude] 1.0.6: the file open under Media and its sound (16 kHz mono).
    pub fn media_file(&self) -> Option<(PathBuf, Arc<Vec<f32>>)> {
        self.media.as_ref().map(|m| (m.path.clone(), m.samples.clone()))
    }

    pub fn cleanup(&mut self) {
        self.finder.delete_preview();
    }

    /// [Claude] 1.0.3: the page's work every frame, whichever of its tabs are
    /// showing: finished jobs, the speaker finder, the play queue and the keys.
    /// Returns true when the cards changed (save them).
    pub fn tick(&mut self, ctx: &egui::Context, store: &mut Store, settings: &mut MatchSettings, keys: Keys) -> bool {
        let mut changed = self.poll_jobs(store, settings);
        let finder_actions = self.finder.poll(store, &settings.find);
        changed |= self.act(finder_actions, store, ctx, &settings.find);
        changed |= self.shortcuts(ctx, store, settings, keys);
        for (text, kind) in self.player.take_console_notes() {
            if kind >= 2 {
                self.problem(text);
            }
        }
        if let Some(until) = self.play_until {
            if self.player.is_paused() {
                self.play_until = None;
                self.play_queue.clear();
            } else if self.player.playback_info().0 >= until {
                if let Some((start, end)) = self.play_queue.pop_front() {
                    let r = self.player.seek_absolute(start);
                    self.player_result(r);
                    self.play_until = Some(end);
                } else {
                    let _ = self.player.pause();
                    self.play_until = None;
                }
            }
        }
        if self.decoding.is_some() || self.testing.is_some() || self.clip_busy || self.finder.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        changed
    }

    /// [Claude] 1.0.3: the Media tab: the video fills the top of the panel;
    /// the controls, timeline, speaker lanes and Test scroll under it.
    /// [Claude] 1.0.6: extra draws the song lyrics row under the controls.
    pub fn media_tab(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings, model_ready: bool, extra: &mut dyn FnMut(&mut egui::Ui)) -> bool {
        let mut changed = false;
        let inner = ui.max_rect().shrink2(Vec2::new(8.0, 6.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| {
            let width = ui.available_width();
            let test_height = if self.test_lines.is_empty() && self.testing.is_none() { 0.0 } else { 150.0 };
            let toolbar = if self.finder.groups.is_empty() { 0.0 } else { 30.0 };
            let below = 240.0 + test_height + self.finder.lanes_height() + toolbar;
            let video_height = (ui.available_height() - below).min(width * 9.0 / 16.0).max((ui.available_height() * 0.35).min(120.0));
            self.video(ui, store, settings, Vec2::new(width, video_height));
            egui::ScrollArea::vertical().id_salt("salin_media_scroll").auto_shrink([false, false]).drag_to_scroll(false).show(ui, |ui| {
                ui.set_max_width(width);
                changed |= self.player_area(ui, store, settings, model_ready, extra);
            });
        });
        changed
    }

    /// [Claude] 1.0.3: the Speakers tab.
    pub fn speakers_tab(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &mut MatchSettings, model_ready: bool) -> bool {
        let ctx = ui.ctx().clone();
        let actions = self.finder.side(ui, store, &mut settings.find, model_ready);
        self.act(actions, store, &ctx, &settings.find)
    }

    /// [Claude] 1.0.3: the Map tab.
    pub fn map_tab(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings) -> bool {
        let ctx = ui.ctx().clone();
        let actions = self.finder.map(ui, store, &settings.find);
        self.act(actions, store, &ctx, &settings.find)
    }

    /// [Claude] 1.0.3: the Matching tab.
    pub fn matching_tab(&self, ui: &mut egui::Ui, store: &Store, settings: &mut MatchSettings) {
        matching_settings(ui, store, settings, self.finder.isolation_ready());
    }

    /// The video with its badges and the "Reading the sound" card.
    fn video(&mut self, ui: &mut egui::Ui, store: &Store, settings: &MatchSettings, size: Vec2) {
        let (video_rect, _) = ui.allocate_exact_size(size, Sense::hover());
        video_player::render_video_canvas_at(ui, &mut self.player, video_rect);
        if self.player.is_active() && self.player.display_size().is_none() {
            ui.painter().text(video_rect.center(), Align2::CENTER_CENTER, "Sound only", FontId::proportional(14.0), theme::muted());
        }
        if settings.find.badges && self.player.is_active() {
            let now = self.player.playback_info().0;
            self.finder.badges(ui, video_rect, now, store, &settings.find);
        }
        if let Some(progress) = self.decoding {
            let card = Rect::from_center_size(video_rect.center(), Vec2::new(260.0, 54.0));
            ui.painter().rect_filled(card, 0.0, Color32::from_rgba_unmultiplied(28, 31, 38, 240));
            ui.painter().text(card.center() - Vec2::new(0.0, 10.0), Align2::CENTER_CENTER, "Reading the sound…", FontId::proportional(13.0), Color32::from_rgb(232, 234, 238));
            let bar = Rect::from_min_size(card.left_bottom() + Vec2::new(16.0, -18.0), Vec2::new(card.width() - 32.0, 4.0));
            ui.painter().rect_filled(bar, 0.0, theme::field_fill());
            ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * progress, bar.height())), 0.0, theme::accent());
        }
    }

    /// Everything under the video: transport, timeline, lanes, marks, Test.
    fn player_area(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings, model_ready: bool, extra: &mut dyn FnMut(&mut egui::Ui)) -> bool {
        let mut changed = false;
        let test_height = if self.test_lines.is_empty() && self.testing.is_none() { 0.0 } else { 150.0 };
        let lanes_height = self.finder.lanes_height();
        ui.add_space(4.0);
        self.transport(ui);
        ui.add_space(2.0);
        self.timeline(ui, store, settings);
        if lanes_height > 0.0 && self.media.is_some() {
            ui.add_space(2.0);
            let now = self.player.playback_info().0;
            let ctx = ui.ctx().clone();
            // [Claude] 1.0.3: what is selected and what can be done with it.
            let actions = self.finder.toolbar(ui, now, store, &settings.find);
            changed |= self.act(actions, store, &ctx, &settings.find);
            let view = speakers::View { left: ui.min_rect().left(), width: ui.available_width(), start: self.view_start, len: self.view_len };
            let actions = self.finder.lanes(ui, view, now, store, &settings.find);
            changed |= self.act(actions, store, &ctx, &settings.find);
        }
        ui.add_space(4.0);
        changed |= self.selection_row(ui, store, model_ready, settings);
        if let Some((text, color)) = &self.message {
            ui.label(RichText::new(text).size(11.0).color(*color));
        }
        extra(ui);
        if test_height > 0.0 {
            controls::section_divider(ui);
            self.test_panel(ui, store, settings);
        }
        changed
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if ui.button("Open…").on_hover_text("Open a video or audio file. Only its sound is used for VoiceID.").clicked() {
                self.open_dialog();
            }
            let tight = ui.available_width() < TIGHT_TRANSPORT;
            if let Some(media) = &self.media {
                let name_room = if tight { ui.available_width() } else { (ui.available_width() - 306.0).max(40.0) };
                ui.allocate_ui_with_layout(Vec2::new(name_room, 20.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&media.name).size(11.0).color(theme::muted())).truncate()).on_hover_text(&media.name);
                });
            }
            if tight {
                // [Claude] 1.0.2: a narrow window puts the volume on its own row.
                ui.end_row();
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
        ui.horizontal_wrapped(|ui| {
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
            // [Claude] 1.0.2: in a narrow window the speeds get their own row,
            // slowest first; in a wide one they sit on the right as before.
            let tight = ui.available_width() < 190.0;
            if tight {
                ui.end_row();
            }
            let layout = if tight { Layout::left_to_right(Align::Center) } else { Layout::right_to_left(Align::Center) };
            let mut speeds = [2.0, 1.5, 1.0, 0.75, 0.5, 0.25];
            if tight {
                speeds.reverse();
            }
            ui.with_layout(layout, |ui| {
                ui.add_enabled_ui(active, |ui| {
                    let speed = self.player.speed();
                    for choice in speeds {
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
            self.wheel(pos.x, rect.left(), rect.width(), scroll, shift, ctrl);
            // [Claude] 1.0.2: the wheel zooms here; it must not also scroll
            // the page in a narrow window.
            if scroll != Vec2::ZERO && !ctrl {
                ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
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

    fn selection_row(&mut self, ui: &mut egui::Ui, store: &mut Store, model_ready: bool, settings: &MatchSettings) -> bool {
        let mut changed = false;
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
                    self.start_test(&settings.find);
                }
                // [Claude] 1.0.1: Find speakers (its settings are on the Speakers tab).
                let can_find = active && model_ready;
                let find_hint = if !model_ready { "Download the voiceprint model first" } else { "Find who speaks when in the whole file, with start and end marks (settings: Speakers tab)" };
                if ui.add_enabled(can_find, egui::Button::new("Find speakers")).on_hover_text(find_hint).on_disabled_hover_text(find_hint).clicked() {
                    self.show_speakers = true;
                    let actions = self.finder.start_find(&settings.find);
                    let ctx = ui.ctx().clone();
                    changed |= self.act(actions, store, &ctx, &settings.find);
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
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
                    self.add_selection_to(card, &settings.find);
                }
            }
            ui.separator();
            if ui.add_enabled(ready, egui::Button::new("New person from part")).on_hover_text("Make a new person (VoiceID card) from the marked part, then name them").clicked() {
                let collection = self.filter.flatten();
                let id = store.add_card(None, collection);
                self.selected_card = Some(id);
                self.assign_to = Some(id);
                self.show_people = true;
                self.focus_name = true;
                self.new_card = Some(id);
                self.add_selection_to(id, &settings.find);
            }
            if self.clip_busy {
                ui.spinner();
            }
        });
        if !model_ready && active {
            ui.label(RichText::new("Download the voiceprint model (People tab) to add clips.").size(10.0).color(WARN));
        }
        changed
    }

    fn test_panel(&mut self, ui: &mut egui::Ui, store: &Store, settings: &MatchSettings) {
        ui.horizontal_wrapped(|ui| {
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
        egui::ScrollArea::vertical().id_salt("salin_voiceid_test").auto_shrink([false, false]).max_height(220.0).show(ui, |ui| {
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

    /// [Claude] 1.0.3: the People tab. Collections as chips (drop a card on one
    /// to move it there), the cards in a grid that fills the panel, and the
    /// selected person's details beside the grid when there is room, else
    /// under it. Every card shows its number: press it to give the selected
    /// pieces to that person. Double-click a name (or F2) to rename it; drag
    /// pieces or a speaker from the lanes onto a card to give them.
    pub fn people_tab(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings, model_ready: bool) -> bool {
        let mut changed = false;
        let ctx = ui.ctx().clone();
        if store.model_mismatch() {
            ui.label(RichText::new("These voiceprints were made with a different voiceprint model and can't be used. Add new clips to each card.").size(11.0).color(WARN));
            controls::section_divider(ui);
        }
        ui.horizontal(|ui| {
            controls::section_title(ui, "People");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("New collection").on_hover_text("A group of people, for example one idol group. Live naming can use one collection at a time.").clicked() {
                    let id = store.add_collection(None);
                    self.filter = Some(Some(id));
                    let name = store.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
                    self.finder.renaming = Some((Rename::Collection(id), name));
                    changed = true;
                }
                if ui.button("New person").on_hover_text("An empty card. Give it pieces from the lanes (drag them here, or select them and press its number), or add a marked part.").clicked() {
                    let id = store.add_card(None, self.filter.flatten());
                    self.selected_card = Some(id);
                    self.assign_to = Some(id);
                    let name = store.card(id).map(|c| c.name.clone()).unwrap_or_default();
                    self.finder.renaming = Some((Rename::Card(id), name));
                    changed = true;
                }
            });
        });
        changed |= self.collection_chips(ui, store);
        if let Some((text, color)) = self.message.clone() {
            ui.label(RichText::new(text).size(10.0).color(color));
        }
        // [Claude] 1.0.1: cards that sound very alike.
        for (a, b, score) in voiceid::similar_cards(store).into_iter().take(3) {
            let (Some(a), Some(b)) = (store.card(a), store.card(b)) else { continue };
            ui.label(RichText::new(format!("⚠ {} and {} sound very alike ({:.0}%). Add clips from other videos to both, and raise Lead (Matching).", a.name, b.name, score * 100.0)).size(10.0).color(WARN));
        }
        controls::section_divider(ui);
        if self.selected_card.is_some_and(|id| store.card(id).is_none()) {
            self.selected_card = None;
        }
        let width = ui.available_width();
        let beside = self.selected_card.is_some() && width >= CARD_MIN_WIDTH * 2.0 + DETAILS_WIDTH + 2.0 * controls::COLUMN_GAP;
        if beside {
            let grid_width = width - DETAILS_WIDTH - controls::COLUMN_GAP;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = controls::COLUMN_GAP;
                ui.allocate_ui_with_layout(Vec2::new(grid_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(grid_width);
                    changed |= self.card_grid(ui, store, settings, &ctx);
                });
                ui.allocate_ui_with_layout(Vec2::new(DETAILS_WIDTH, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(DETAILS_WIDTH);
                    if let Some(id) = self.selected_card {
                        changed |= self.card_details(ui, store, id, model_ready);
                    }
                });
            });
        } else {
            changed |= self.card_grid(ui, store, settings, &ctx);
            if let Some(id) = self.selected_card {
                controls::section_divider(ui);
                changed |= self.card_details(ui, store, id, model_ready);
            }
        }
        changed
    }

    /// The collection chips: All, each collection, Not in a collection.
    fn collection_chips(&mut self, ui: &mut egui::Ui, store: &mut Store) -> bool {
        let mut changed = false;
        if self.filter.flatten().is_some_and(|id| store.collections.iter().all(|c| c.id != id)) {
            self.filter = None;
        }
        let card_drag = egui::DragAndDrop::payload::<CardDrag>(ui.ctx()).map(|d| d.0);
        let released = ui.input(|i| i.pointer.any_released());
        let pointer = ui.ctx().pointer_hover_pos();
        let mut chips: Vec<(Option<Option<u64>>, String)> = vec![(None, "All".to_owned())];
        chips.extend(store.collections.iter().map(|c| (Some(Some(c.id)), c.name.clone())));
        chips.push((Some(None), "Not in a collection".to_owned()));
        let mut delete = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (filter, name) in chips {
                let collection = filter.flatten();
                let renaming = matches!((&self.finder.renaming, collection), (Some((Rename::Collection(r), _)), Some(c)) if *r == c);
                if renaming {
                    if let (Some((_, text)), Some(id)) = (&mut self.finder.renaming, collection) {
                        let mut text_now = text.clone();
                        let done = controls::rename_box(ui, None, &mut text_now);
                        *text = text_now.clone();
                        if let Some(keep) = done {
                            self.finder.renaming = None;
                            let name = text_now.trim().to_owned();
                            if keep && !name.is_empty() {
                                if let Some(c) = store.collections.iter_mut().find(|c| c.id == id) {
                                    if c.name != name {
                                        let old = std::mem::replace(&mut c.name, name);
                                        self.finder.remember_step(Undo::CollectionName { id, name: old });
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
                let count = store.cards.iter().filter(|c| filter.is_none_or(|f| c.collection == f)).count();
                let chip = ui.add(egui::Button::new(RichText::new(format!("{name}  {count}")).size(11.0)).selected(self.filter == filter));
                // A card dropped on a chip moves into that collection.
                if let Some(card) = card_drag.filter(|_| filter.is_some()) {
                    if pointer.is_some_and(|p| chip.rect.contains(p)) {
                        ui.painter().rect_stroke(chip.rect.expand(1.0), 0.0, Stroke::new(1.5_f32, theme::accent()));
                        if released {
                            if let Some(c) = store.card_mut(card) {
                                c.collection = collection;
                                changed = true;
                            }
                            egui::DragAndDrop::clear_payload(ui.ctx());
                        }
                    }
                }
                if chip.double_clicked() {
                    if let Some(id) = collection {
                        self.finder.renaming = Some((Rename::Collection(id), name.clone()));
                    }
                } else if chip.clicked() {
                    self.filter = filter;
                }
                let chip = chip.on_hover_text(match collection {
                    Some(_) => "Click: show this collection · Double-click: rename · Drop a card here to move it in · Right-click: more",
                    None => "Click: show these cards · Drop a card here to move it",
                });
                if let Some(id) = collection {
                    chip.context_menu(|ui| {
                        if ui.button("✎ Rename").clicked() {
                            self.finder.renaming = Some((Rename::Collection(id), name.clone()));
                            ui.close_menu();
                        }
                        if ui.button("🗑 Delete collection").on_hover_text("Its people stay, with no collection. Ctrl+Z brings it back.").clicked() {
                            delete = Some(id);
                            ui.close_menu();
                        }
                    });
                }
            }
        });
        if let Some(id) = delete {
            changed |= self.delete_collection(store, id);
        }
        changed
    }

    /// The cards, as many across as fit.
    fn card_grid(&mut self, ui: &mut egui::Ui, store: &mut Store, settings: &MatchSettings, ctx: &egui::Context) -> bool {
        let mut changed = false;
        let shown: Vec<u64> = store.cards.iter().filter(|card| self.filter.is_none_or(|f| card.collection == f)).map(|card| card.id).collect();
        if shown.is_empty() {
            ui.label(RichText::new(if store.cards.is_empty() {
                "No people yet. Find speakers in a video, then drag a speaker onto New person, or select pieces and press 1. You can also mark a part and press New person from part."
            } else {
                "No people in this collection. Drag a card onto its chip to move it here."
            }).size(11.0).color(theme::muted()));
        }
        let gap = 6.0;
        let columns = (((ui.available_width() + gap) / (CARD_MIN_WIDTH + gap)).floor() as usize).max(1);
        let card_width = ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).floor();
        let piece_drag = egui::DragAndDrop::payload::<PieceDrag>(ui.ctx()).map(|d| d.0.clone());
        let speaker_drag = egui::DragAndDrop::payload::<SpeakerDrag>(ui.ctx()).map(|d| d.0);
        let released = ui.input(|i| i.pointer.any_released());
        let pointer = ui.ctx().pointer_hover_pos();
        let mut give: Option<(u64, Option<Vec<u64>>, Option<u32>)> = None;
        let mut delete = None;
        for row in shown.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for id in row {
                    let Some(card) = store.card(*id) else { continue };
                    let number = store.cards.iter().position(|c| c.id == *id).unwrap_or(0) + 1;
                    let collection = if self.filter.is_none() { store.collection_name(card.collection).map(str::to_owned) } else { None };
                    let dropping = (piece_drag.is_some() || speaker_drag.is_some()) && pointer.is_some_and(|p| ui.max_rect().contains(p));
                    let response = paint_card(ui, card, number, card_width, self.selected_card == Some(*id), collection.as_deref());
                    let hot = dropping && pointer.is_some_and(|p| response.rect.contains(p));
                    if hot {
                        ui.painter().rect_stroke(response.rect.expand(1.0), 0.0, Stroke::new(2.0_f32, theme::accent()));
                        if released {
                            give = Some((*id, piece_drag.clone(), speaker_drag));
                            egui::DragAndDrop::clear_payload(ui.ctx());
                        }
                    }
                    // Rename and delete, at the card's top right.
                    let show_tools = response.hovered() || self.selected_card == Some(*id);
                    let delete_rect = Rect::from_min_size(Pos2::new(response.rect.right() - 40.0, response.rect.top() + 3.0), Vec2::new(16.0, 16.0));
                    let rename_rect = Rect::from_min_size(Pos2::new(response.rect.right() - 58.0, response.rect.top() + 3.0), Vec2::new(16.0, 16.0));
                    if show_tools {
                        let d = ui.interact(delete_rect, egui::Id::new(("salin_card_delete", *id)), Sense::click()).on_hover_text("Delete this person (Delete key). Ctrl+Z brings them back.");
                        let r = ui.interact(rename_rect, egui::Id::new(("salin_card_rename", *id)), Sense::click()).on_hover_text("Rename (double-click the card or F2)");
                        let tint = |hot: bool| if hot { Color32::WHITE } else { theme::muted() };
                        ui.painter().text(delete_rect.center(), Align2::CENTER_CENTER, "🗑", FontId::proportional(11.0), tint(d.hovered()));
                        ui.painter().text(rename_rect.center(), Align2::CENTER_CENTER, "✎", FontId::proportional(12.0), tint(r.hovered()));
                        if d.clicked() {
                            delete = Some(*id);
                        }
                        if r.clicked() {
                            self.selected_card = Some(*id);
                            self.finder.renaming = Some((Rename::Card(*id), card.name.clone()));
                        }
                    }
                    let renaming = matches!(&self.finder.renaming, Some((Rename::Card(r), _)) if r == id);
                    if renaming {
                        let field = Rect::from_min_size(response.rect.min + Vec2::new(34.0, 3.0), Vec2::new((card_width - 98.0).max(60.0), 18.0));
                        if let Some((_, text)) = &mut self.finder.renaming {
                            let mut text_now = text.clone();
                            let done = controls::rename_box(ui, Some(field), &mut text_now);
                            *text = text_now.clone();
                            if let Some(keep) = done {
                                self.finder.renaming = None;
                                let name = text_now.trim().to_owned();
                                if keep && !name.is_empty() && card.name != name {
                                    let old = card.name.clone();
                                    self.finder.remember_step(Undo::CardName { id: *id, name: old });
                                    if let Some(c) = store.card_mut(*id) {
                                        c.name = name;
                                    }
                                    changed = true;
                                }
                            }
                        }
                        continue;
                    }
                    if response.double_clicked() {
                        self.selected_card = Some(*id);
                        self.finder.renaming = Some((Rename::Card(*id), card.name.clone()));
                    } else if response.clicked() {
                        self.selected_card = Some(*id);
                        self.assign_to = Some(*id);
                    }
                    if response.drag_started() {
                        egui::DragAndDrop::set_payload(ui.ctx(), CardDrag(*id));
                    }
                    if response.dragged() {
                        speakers::drag_hint(ui, &format!("{}: drop on a collection", card.name));
                    }
                    let name = card.name.clone();
                    let enabled = card.enabled;
                    let collections: Vec<(Option<u64>, String)> = std::iter::once((None, "No collection".to_owned())).chain(store.collections.iter().map(|c| (Some(c.id), c.name.clone()))).collect();
                    let mut move_to = None;
                    let mut toggle = false;
                    response.context_menu(|ui| {
                        if ui.button("✎ Rename").clicked() {
                            self.finder.renaming = Some((Rename::Card(*id), name.clone()));
                            ui.close_menu();
                        }
                        if ui.button(if enabled { "Don't use for live names" } else { "Use for live names" }).clicked() {
                            toggle = true;
                            ui.close_menu();
                        }
                        ui.menu_button("Move to collection", |ui| {
                            for (c, cname) in &collections {
                                if ui.button(cname).clicked() {
                                    move_to = Some(*c);
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.separator();
                        if ui.button("🗑 Delete").clicked() {
                            delete = Some(*id);
                            ui.close_menu();
                        }
                    });
                    if let Some(c) = store.card_mut(*id) {
                        if toggle {
                            c.enabled = !c.enabled;
                            changed = true;
                        }
                        if let Some(collection) = move_to {
                            c.collection = collection;
                            changed = true;
                        }
                    }
                }
            });
            ui.add_space(gap - 4.0);
        }
        let gave = give.is_some();
        if let Some((card, pieces, speaker)) = give {
            let actions = match (pieces, speaker) {
                (Some(ids), _) => self.finder.assign(store, card, ids, &settings.find),
                (None, Some(g)) => self.finder.pair(store, g, card, &settings.find),
                _ => Vec::new(),
            };
            self.selected_card = Some(card);
            changed |= self.act(actions, store, ctx, &settings.find);
        }
        // While pieces or a speaker are dragged: a place to drop them for a new person.
        let mut new_zone = false;
        if piece_drag.is_some() || speaker_drag.is_some() {
            let (zone, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
            let hot = pointer.is_some_and(|p| zone.contains(p));
            ui.painter().rect_stroke(zone.shrink(1.0), 0.0, Stroke::new(if hot { 2.0_f32 } else { 1.0_f32 }, if hot { theme::accent() } else { theme::muted() }));
            ui.painter().text(zone.center(), Align2::CENTER_CENTER, "Drop here for a new person", FontId::proportional(12.0), if hot { theme::accent() } else { theme::muted() });
            new_zone = hot && released;
        }
        if !gave && new_zone {
            let card = store.add_card(None, self.filter.flatten());
            let actions = match (piece_drag, speaker_drag) {
                (Some(ids), _) => self.finder.assign(store, card, ids, &settings.find),
                (None, Some(g)) => self.finder.pair(store, g, card, &settings.find),
                _ => Vec::new(),
            };
            egui::DragAndDrop::clear_payload(ui.ctx());
            self.selected_card = Some(card);
            changed = true;
            changed |= self.act(actions, store, ctx, &settings.find);
        }
        if let Some(id) = delete {
            changed |= self.delete_card(store, id);
        }
        changed
    }

    fn card_details(&mut self, ui: &mut egui::Ui, store: &mut Store, id: u64, model_ready: bool) -> bool {
        let mut changed = false;
        let collections: Vec<(Option<u64>, String)> = std::iter::once((None, "None".to_owned()))
            .chain(store.collections.iter().map(|c| (Some(c.id), c.name.clone())))
            .collect();
        let number = store.cards.iter().position(|c| c.id == id).map(|i| i + 1).unwrap_or(0);
        let Some(card) = store.card_mut(id) else { return false };
        ui.horizontal(|ui| {
            controls::section_title(ui, &format!("Person #{number}"));
            if number <= 9 {
                ui.label(RichText::new(format!("press {number} to give the selected pieces to them")).size(10.0).color(theme::muted()));
            }
        });
        let mut old_name = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(92.0, 18.0), Sense::hover());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, "Name", egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color());
            let before = card.name.clone();
            let edit = ui.add(egui::TextEdit::singleline(&mut card.name).desired_width(f32::INFINITY).hint_text("Who is this?"));
            if self.focus_name {
                edit.request_focus();
                self.focus_name = false;
            }
            if edit.gained_focus() {
                old_name = Some(before);
            }
            if edit.changed() {
                changed = true;
            }
        });
        if let Some(name) = old_name {
            self.finder.remember_step(Undo::CardName { id, name });
        }
        let Some(card) = store.card_mut(id) else { return changed };
        let before = card.color;
        controls::color_row(ui, "Colour", "The colour of this person's lines.", &mut card.color, before);
        changed |= card.color != before;
        changed |= controls::dropdown_row(ui, &format!("salin_card_collection_{id}"), "Collection", "Which group this person belongs to.", &mut card.collection, &collections);
        changed |= ui.checkbox(&mut card.enabled, "Use for live names").on_hover_text("Off keeps the card but never names a line with it.").changed();
        let seconds = card.speech_seconds();
        let (hint, color) = match voiceid::quality(seconds) {
            Quality::Empty => ("No speech yet: give this person pieces from the lanes, or mark a part and press Add.", BAD),
            Quality::Weak => ("Weak: add more speech (30 s or more works best).", BAD),
            Quality::Fair => ("Fair: more speech from other videos will make it more reliable.", WARN),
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
            ui.label(RichText::new("The voiceprint model is needed to add speech.").size(10.0).color(WARN));
        }
        if !card.clips.is_empty() {
            controls::section_title(ui, "Clips");
            // [Claude] 1.0.1: clips that don't sound like the rest of the card.
            let odd = voiceid::odd_clips(card);
            if !odd.is_empty() {
                ui.label(RichText::new("⚠ A clip marked below doesn't sound like the rest of this card. It was probably given to the wrong person: remove it, or add more clips so the card is sure.").size(10.0).color(WARN));
            }
            let mut remove = None;
            for (index, clip) in card.clips.iter().enumerate() {
                let odd_score = odd.iter().find(|(i, _)| *i == index).map(|(_, s)| *s);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Clip {} · {:.1} s · {}", index + 1, clip.speech_seconds, added_label(clip.added))).size(11.0));
                    if let Some(score) = odd_score {
                        ui.label(RichText::new(format!("⚠ {:.0}% like the rest", score * 100.0)).size(10.0).color(WARN)).on_hover_text("This clip's voice is far from the card's other clips.");
                    }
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
        if ui.button(RichText::new("🗑 Delete person").color(BAD)).on_hover_text("Delete this card and its clips (Delete key). Ctrl+Z brings it back.").clicked() {
            changed |= self.delete_card(store, id);
        }
        changed
    }
}

/// The Matching tab: when a line gets a name and how it looks.
fn matching_settings(ui: &mut egui::Ui, store: &Store, s: &mut MatchSettings, isolation_ready: bool) {
    let d = MatchSettings::default();
    // [Claude] 1.0.3: the sections sit side by side when the panel is wide.
    controls::flow_sections(ui, "salin_matching", 3, 320.0, |ui, i| match i {
        0 => {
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
            // [Claude] 1.0.1: voice isolation for live lines.
            ui.checkbox(&mut s.clean_live, "Remove music before naming").on_hover_text("Cleans each translated line's sound (music, laughter, effects) before comparing its voice, with the Strength from the Speakers tab. Only the naming uses it; the translation hears the normal sound. Adds about 0.2 s per line.");
            if s.clean_live && !isolation_ready {
                ui.label(RichText::new("Needs the voice isolation models (download them on the Speakers tab). Until then lines are compared as they are.").size(10.0).color(WARN));
            }
        }
        1 => {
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
        }
        _ => {
            let in_use = Matcher::new(store, s).card_count();
            ui.label(RichText::new(format!("{in_use} VoiceID{} with clips in use.", if in_use == 1 { "" } else { "s" })).size(10.0).color(theme::muted()));
            ui.label(RichText::new("Tip: open a video, press Test under the timeline, then move these sliders and watch the names change.").size(10.0).color(theme::muted()));
        }
    });
}

fn paint_card(ui: &mut egui::Ui, card: &Card, number: usize, width: f32, selected: bool, collection: Option<&str>) -> egui::Response {
    let height = if collection.is_some() { 66.0 } else { 54.0 };
    // [Claude] 1.0.3: cards can be dragged onto a collection.
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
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
    // [Claude] 1.0.1: a clip that doesn't sound like the rest.
    if !voiceid::odd_clips(card).is_empty() {
        painter.text(Pos2::new(rect.right() - 6.0, rect.top() + 12.0), Align2::RIGHT_CENTER, "⚠", FontId::proportional(11.0), WARN);
    }
    // Bakal's card frame: selected bright blue 2 px, otherwise grey.
    let (stroke_width, stroke_color) = if selected { (2.0_f32, SELECTED) } else { (1.0_f32, Color32::from_gray(60)) };
    painter.rect_stroke(rect, 0.0, Stroke::new(stroke_width, stroke_color));
    let tip = format!(
        "#{number} {}{}\nClick: select · Double-click or F2: rename · Drag onto a collection · Right-click: more\nSelect pieces in the lanes and press {number} to give them to this person, or drag them here",
        card.name,
        if card.enabled { "" } else { " (not used for live names)" }
    );
    response.on_hover_text(tip)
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

    /// A page with a file open, speakers found and cards with an odd clip.
    fn page_with_speakers(dir: &std::path::Path) -> (VoiceIdPage, Store, MatchSettings, u64) {
        let mut page = VoiceIdPage::new(dir.to_path_buf(), dir.join("models").join("none.onnx"));
        let samples: Vec<f32> = (0..SAMPLE_RATE * 30).map(|i| 0.3 * ((i as f32) * 0.03).sin() * (((i / 8000) % 3) as f32 / 2.0)).collect();
        let peaks = samples
            .chunks(PEAK_SAMPLES)
            .map(|chunk| {
                let (lo, hi, sq) = chunk.iter().fold((0.0_f32, 0.0_f32, 0.0_f32), |(lo, hi, sq), s| (lo.min(*s), hi.max(*s), sq + s * s));
                (lo, hi, (sq / chunk.len().max(1) as f32).sqrt())
            })
            .collect();
        let samples = Arc::new(samples);
        page.media = Some(Media { name: "test.wav".to_owned(), path: dir.join("test.wav"), samples: samples.clone(), peaks, duration: 30.0 });
        page.view_len = 30.0;
        let mut settings = MatchSettings::default();
        settings.find.isolate = false;
        page.finder.media_opened(samples, &settings.find);
        let print = |d: usize| {
            let mut v = vec![0.0_f32; voiceprint::EMBEDDING_SIZE];
            v[d] = 1.0;
            v
        };
        page.finder.groups = vec![
            speakers::Group { id: 1, label: "Speaker A".into(), color: [100, 181, 246], centroid: print(0), card: None },
            speakers::Group { id: 2, label: "Speaker B".into(), color: [255, 183, 77], centroid: print(0), card: None },
            speakers::Group { id: 0, label: "Unsorted".into(), color: [130, 136, 148], centroid: Vec::new(), card: None },
        ];
        page.finder.pieces = (0..12)
            .map(|i| speakers::Piece { id: i + 1, start: i as f64 * 2.4, end: i as f64 * 2.4 + 2.0, group: [1, 2, 1, 0][i as usize % 4], print: Some(print(i as usize % 3)) })
            .collect();
        page.finder.overlaps = vec![(4.5, 5.5)];
        let mut store = Store::default();
        let a = store.add_card(Some("Ana".to_owned()), None);
        store.add_clip(a, vec![print(0)], 12.0);
        store.add_clip(a, vec![print(0)], 12.0);
        store.add_clip(a, vec![print(5)], 3.0);
        let b = store.add_card(Some("Bea".to_owned()), None);
        store.add_clip(b, vec![print(0)], 8.0);
        page.selected_card = Some(a);
        page.test_lines = vec![TestLine { start: 1.0, end: 3.0, speech: 1.8, print: Some(print(0)) }, TestLine { start: 4.0, end: 4.3, speech: 0.2, print: None }];
        (page, store, settings, a)
    }

    /// [Claude] 1.0.3: every one of the page's tabs, off screen, at panel sizes
    /// from a phone-sized corner to a maximized window: nothing panics and
    /// nothing is wider than its panel.
    #[test]
    fn page_tabs_draw_headless() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let dir = std::env::temp_dir().join(format!("salin-page-test-{}", std::process::id()));
        let (mut page, mut store, mut settings, a) = page_with_speakers(&dir);
        page.finder.groups[0].card = Some(a);
        page.finder.selected = vec![1, 3];
        let mut time = 0.0;
        for tab in 0..5 {
            for size in [Vec2::new(1240.0, 820.0), Vec2::new(640.0, 560.0), Vec2::new(1920.0, 1080.0), Vec2::new(380.0, 340.0), Vec2::new(300.0, 200.0)] {
                for _ in 0..3 {
                    time += 0.05;
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        time: Some(time),
                        events: vec![egui::Event::PointerMoved(Pos2::new(size.x * 0.4, size.y * 0.75))],
                        ..Default::default()
                    };
                    let mut used = 0.0_f32;
                    let _ = ctx.run(input, |ctx| {
                        page.tick(ctx, &mut store, &mut settings, Keys { media: true, people: true });
                        egui::CentralPanel::default().show(ctx, |ui| {
                            match tab {
                                0 => {
                                    page.media_tab(ui, &mut store, &settings, true, &mut |_| {});
                                }
                                1 => {
                                    page.people_tab(ui, &mut store, &settings, true);
                                }
                                2 => {
                                    page.speakers_tab(ui, &mut store, &mut settings, true);
                                }
                                3 => {
                                    page.map_tab(ui, &mut store, &settings);
                                }
                                _ => page.matching_tab(ui, &store, &mut settings),
                            }
                            used = ui.min_rect().width();
                        });
                    });
                    if size.x >= 380.0 {
                        assert!(used <= size.x + 0.5, "tab {tab} at {size:?} is {used} wide");
                    }
                }
            }
        }
        page.cleanup();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.3: pressing a number gives the selection to that person
    /// (a new person past the last card); deleting a card and Ctrl+Z.
    #[test]
    fn numbers_give_pieces_and_undo_brings_cards_back() {
        let dir = std::env::temp_dir().join(format!("salin-page-numbers-{}", std::process::id()));
        let (mut page, mut store, settings, a) = page_with_speakers(&dir);
        let ctx = egui::Context::default();
        // Speaker B (lane 2) has pieces 2, 6, 10: all of them selected pairs the lane.
        page.finder.selected = vec![2, 6, 10];
        page.give_number(&ctx, &mut store, &settings, 1);
        assert_eq!(page.finder.groups.iter().find(|g| g.id == 2).and_then(|g| g.card), Some(a), "the whole speaker is paired with person 1");
        // One of Speaker A's pieces to person 3, who doesn't exist yet.
        page.finder.selected = vec![3];
        assert!(page.give_number(&ctx, &mut store, &settings, 3), "a new card was made");
        assert_eq!(store.cards.len(), 3);
        let new_card = store.cards[2].id;
        let lane = page.finder.pieces.iter().find(|p| p.id == 3).unwrap().group;
        assert_eq!(page.finder.groups.iter().find(|g| g.id == lane).and_then(|g| g.card), Some(new_card));
        assert_ne!(lane, 1, "the piece moved to the new person's lane");
        // Nothing selected and nothing marked: a hint, no change.
        page.finder.selected.clear();
        page.finder.selected_group = None;
        assert!(!page.give_number(&ctx, &mut store, &settings, 1));
        // Delete Ana, then Ctrl+Z.
        assert!(page.delete_card(&mut store, a));
        assert!(store.card(a).is_none());
        assert!(page.undo(&mut store, &settings.find));
        assert_eq!(store.cards[0].name, "Ana", "Ana is back in her place");
        // The next Ctrl+Z takes back giving piece 3.
        page.undo(&mut store, &settings.find);
        assert_eq!(page.finder.pieces.iter().find(|p| p.id == 3).unwrap().group, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clocks_and_steps() {
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock_fine(65.25), "1:05.25");
        assert_eq!(nice_step(0.7), 1.0);
        assert_eq!(nice_step(40.0), 60.0);
    }
}
