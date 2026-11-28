//! [Claude] 1.0.1: VoiceID's automatic speaker finding on the VoiceID page.
//!
//! - Voice isolation: the open file's sound with music and background sound
//!   removed (isolation.rs), made once per file, used for Find speakers,
//!   clips, Test and the "Voices only" preview.
//! - Find speakers (diarize.rs): who speaks when, as pieces with start and end
//!   marks, grouped by voice. The grouping settings apply straight away.
//! - Speaker lanes under the timeline: one lane per voice with its own wave,
//!   shaded overlaps, "same voice?" links with Merge, and piece editing (drag
//!   the edges, right-click to move or add to a VoiceID).
//! - Wave badges on the video for whoever is talking.
//! - The voice map: every piece as a dot; alike voices sit close together.

use crate::controls;
use crate::diarize::{self, Analysis, Grouping, ScanDetail, Segmenter};
use crate::isolation::{self, VoiceIsolator};
use crate::model;
use crate::theme;
use crate::voiceid::{FindSettings, OverlapMode, Store};
use crate::voiceprint::{self, VoiceprintModel, SAMPLE_RATE};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// Lane colours for speakers not yet paired with a VoiceID (a paired speaker
/// takes its card's colour).
const LANE_COLOURS: [[u8; 3]; 10] = [
    [100, 181, 246],
    [255, 183, 77],
    [129, 199, 132],
    [240, 98, 146],
    [149, 117, 205],
    [77, 208, 225],
    [220, 231, 117],
    [255, 138, 101],
    [174, 213, 129],
    [186, 104, 200],
];
const UNSORTED: u32 = 0;
const UNSORTED_COLOUR: Color32 = Color32::from_rgb(130, 136, 148);
const LANE_HEIGHT: f32 = 22.0;
const LANES_SHOWN: usize = 6;
const LABEL_WIDTH: f32 = 104.0;
/// A piece whose voice is less alike than this to its own speaker is marked.
const ODD_PIECE: f32 = 0.30;
/// At most this much speech goes into one clip added from Find speakers.
const MAX_CLIP_SPEECH: f64 = 120.0;
/// Each piece's voiceprint uses at most this much of it.
const PIECE_PRINT_SECONDS: f64 = 10.0;
const WARN: Color32 = Color32::from_rgb(225, 170, 102);
const BAD: Color32 = Color32::from_rgb(225, 112, 102);
const SELECTED: Color32 = Color32::from_rgb(0, 210, 245);

/// One voice found in the file.
#[derive(Clone, Debug)]
pub struct Group {
    pub id: u32,
    pub label: String,
    pub color: [u8; 3],
    pub centroid: Vec<f32>,
    /// The VoiceID this speaker was added to.
    pub card: Option<u64>,
}

/// A stretch of one speaker's speech.
#[derive(Clone, Debug)]
pub struct Piece {
    pub id: u64,
    pub start: f64,
    pub end: f64,
    pub group: u32,
    pub print: Option<Vec<f32>>,
}

/// How the timeline maps time to the screen (shared with the lanes).
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub left: f32,
    pub width: f32,
    pub start: f64,
    pub len: f64,
}

impl View {
    pub fn x(&self, t: f64) -> f32 {
        self.left + ((t - self.start) / self.len.max(1.0e-6)) as f32 * self.width
    }

    pub fn t(&self, x: f32) -> f64 {
        self.start + ((x - self.left) / self.width.max(1.0)) as f64 * self.len
    }
}

/// What the page does after the finder's work or UI.
pub enum Action {
    Play(f64, f64),
    PlayAll(Vec<(f64, f64)>),
    Seek(f64),
    /// Wheel over the lanes: zoom or scroll like the timeline.
    Wheel { x: f32, left: f32, width: f32, scroll: Vec2 },
    /// Play this sound file in place of the clip's own sound.
    HearVoices(PathBuf),
    SelectTrack(i64),
    RemoveTrack(i64),
    NewCard(u64),
    ClipAdded { card: u64, ranges: Vec<(f64, f64)> },
    /// The cards changed: save them.
    Changed,
    /// [Claude] 1.0.3: take back the last change (Ctrl+Z or the Undo button).
    Undo,
    Note(String),
    Problem(String),
}

/// [Claude] 1.0.3: one step Ctrl+Z can take back.
pub enum Undo {
    /// The lanes as they were (pieces and speakers).
    Lanes { pieces: Vec<Piece>, groups: Vec<Group> },
    /// A deleted card, and where it was in the list.
    Card { index: usize, card: crate::voiceid::Card },
    CardName { id: u64, name: String },
    /// A deleted collection, where it was, and the cards that were in it.
    Collection { index: usize, collection: crate::voiceid::Collection, members: Vec<u64> },
    CollectionName { id: u64, name: String },
}

/// [Claude] 1.0.3: what a name box being typed in belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rename {
    Speaker(u32),
    Card(u64),
    Collection(u64),
}

/// [Claude] 1.0.3: drag-and-drop payloads. Pieces dropped on a lane move
/// there, on a person are given to them; a speaker dropped on a person is
/// paired with them, on another lane is merged into it; a card dropped on a
/// collection moves into it.
pub struct PieceDrag(pub Vec<u64>);
pub struct SpeakerDrag(pub u32);
pub struct CardDrag(pub u64);

/// How many steps Ctrl+Z remembers.
const UNDO_STEPS: usize = 60;
/// A cut must leave at least this much of a piece on each side (seconds).
const MIN_CUT: f64 = 0.1;

#[derive(Clone, Debug, PartialEq)]
struct AnalysisKey {
    detail: ScanDetail,
    isolate: bool,
    strength: u32,
}

impl AnalysisKey {
    fn of(s: &FindSettings, cleaned: bool) -> Self {
        Self { detail: s.detail, isolate: s.isolate && cleaned, strength: if s.isolate && cleaned { (s.strength * 100.0).round() as u32 } else { 0 } }
    }
}

enum Work {
    Download(u64, u64),
    DownloadDone(Result<(), String>),
    IsolateProgress(u64, f32),
    Isolated(u64, Result<Arc<Vec<f32>>, String>),
    FindProgress(u64, String, f32),
    Analysed(u64, AnalysisKey, Result<Arc<Analysis>, String>),
    PrintsProgress(u64, f32),
    Prints(u64, u64, Vec<(u64, Option<Vec<f32>>)>),
    Clip { media: u64, card: u64, whole_group: Option<u32>, new_card: bool, ranges: Vec<(f64, f64)>, cleaned: bool, result: Result<(Vec<Vec<f32>>, f32), String> },
    Preview(u64, f32, Result<PathBuf, String>),
}

struct Preview {
    path: PathBuf,
    strength: f32,
    /// The clip's own sound track and the added one, once added.
    tracks: Option<(i64, i64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Hear {
    Original,
    Voices,
}

pub struct SpeakerFinder {
    app_dir: PathBuf,
    models_dir: PathBuf,
    voiceprints: Arc<Mutex<Option<VoiceprintModel>>>,
    voiceprint_path: PathBuf,
    segmenter: Arc<Mutex<Option<Segmenter>>>,
    isolator: Arc<Mutex<Option<VoiceIsolator>>>,
    tx: Sender<Work>,
    rx: Receiver<Work>,
    cancel: Arc<AtomicBool>,
    download_cancel: Arc<AtomicBool>,
    downloading: Option<(u64, u64)>,
    media: u64,
    original: Option<Arc<Vec<f32>>>,
    voices: Option<Arc<Vec<f32>>>,
    /// Loudness of the voices per 10 ms.
    voice_levels: Vec<f32>,
    /// Loudness of the original per 10 ms.
    levels: Vec<f32>,
    isolating: Option<f32>,
    isolate_error: Option<String>,
    finding: Option<(String, f32)>,
    /// Find speakers was asked for while the voices were still being cleaned.
    find_after_isolation: bool,
    analysis: Option<(AnalysisKey, Arc<Analysis>)>,
    pub groups: Vec<Group>,
    pub pieces: Vec<Piece>,
    pub overlaps: Vec<(f64, f64)>,
    applied: Option<(Grouping, OverlapMode)>,
    edited: bool,
    next_piece: u64,
    next_group: u32,
    prints_generation: u64,
    prints_busy: Option<f32>,
    /// Stops the running voiceprint job when a newer one starts.
    prints_cancel: Arc<AtomicBool>,
    /// Voiceprints already made, by piece start/end (ms); kept while the
    /// sound used for them stays the same.
    print_cache: std::collections::HashMap<(u64, u64), Vec<f32>>,
    print_cache_key: (bool, u32, OverlapMode),
    /// Voiceprints for the pieces are made once the settings stop changing.
    prints_due: Option<std::time::Instant>,
    clip_busy: bool,
    /// [Claude] 1.0.3: the selected pieces (click, Shift/Ctrl-click, or
    /// circled on the map).
    pub selected: Vec<u64>,
    pub selected_group: Option<u32>,
    /// [Claude] 1.0.3: what Ctrl+Z puts back, newest last.
    pub undo: Vec<Undo>,
    /// [Claude] 1.0.3: the name being typed in place (double-click or F2).
    pub renaming: Option<(Rename, String)>,
    /// [Claude] 1.0.3: speech waiting to be added to a card (card, pieces,
    /// whole speaker) while another clip is being made.
    pending_clips: std::collections::VecDeque<(u64, Vec<u64>, Option<u32>)>,
    lasso: Vec<Pos2>,
    edge_drag: Option<(u64, bool)>,
    context_piece: Option<u64>,
    /// [Claude] 1.0.3: where the lanes were right-clicked (for Cut here).
    context_time: Option<f64>,
    map_cache: (u64, usize, Vec<(u64, [f32; 2])>),
    hear: Hear,
    preview: Option<Preview>,
    preview_counter: u32,
    /// Where the lanes and the map were drawn last (for tests).
    lanes_rect: Rect,
    map_rect: Rect,
}

fn letter(index: u32) -> String {
    let mut n = index;
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0);
    let whole = s as u64;
    format!("{}:{:02}.{:01}", whole / 60, whole % 60, ((s - whole as f64) * 10.0) as u64)
}

fn levels_of(samples: &[f32]) -> Vec<f32> {
    samples.chunks(SAMPLE_RATE / 100).map(|chunk| (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len().max(1) as f32).sqrt()).collect()
}

/// Writes 16 kHz mono 16-bit sound as a WAV file.
fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    use std::io::Write;
    let data = (samples.len() * 2) as u32;
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&(SAMPLE_RATE as u32).to_le_bytes())?;
    out.write_all(&(SAMPLE_RATE as u32 * 2).to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data.to_le_bytes())?;
    for s in samples {
        out.write_all(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
    }
    out.flush()
}

fn lock_or_load<T>(slot: &Mutex<Option<T>>, load: impl FnOnce() -> Result<T, String>) -> Result<std::sync::MutexGuard<'_, Option<T>>, String> {
    let mut guard = slot.lock().map_err(|_| "a VoiceID model is unavailable after an earlier failure; restart Salin".to_owned())?;
    if guard.is_none() {
        *guard = Some(load()?);
    }
    Ok(guard)
}

impl SpeakerFinder {
    pub fn new(app_dir: PathBuf, voiceprints: Arc<Mutex<Option<VoiceprintModel>>>, voiceprint_path: PathBuf) -> Self {
        let models_dir = voiceprint_path.parent().map(Path::to_path_buf).unwrap_or_else(|| app_dir.join("models"));
        let (tx, rx) = mpsc::channel();
        // Preview files left behind by a crash.
        if let Ok(entries) = std::fs::read_dir(crate::voiceid::folder(&app_dir)) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("voices-preview-") && name.ends_with(".wav") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Self {
            app_dir,
            models_dir,
            voiceprints,
            voiceprint_path,
            segmenter: Arc::new(Mutex::new(None)),
            isolator: Arc::new(Mutex::new(None)),
            tx,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            download_cancel: Arc::new(AtomicBool::new(false)),
            downloading: None,
            media: 0,
            original: None,
            voices: None,
            voice_levels: Vec::new(),
            levels: Vec::new(),
            isolating: None,
            isolate_error: None,
            finding: None,
            find_after_isolation: false,
            analysis: None,
            groups: Vec::new(),
            pieces: Vec::new(),
            overlaps: Vec::new(),
            applied: None,
            edited: false,
            next_piece: 1,
            next_group: 1,
            prints_generation: 0,
            prints_busy: None,
            prints_cancel: Arc::new(AtomicBool::new(false)),
            print_cache: std::collections::HashMap::new(),
            print_cache_key: (false, 0, OverlapMode::Skip),
            prints_due: None,
            clip_busy: false,
            selected: Vec::new(),
            selected_group: None,
            undo: Vec::new(),
            renaming: None,
            pending_clips: std::collections::VecDeque::new(),
            lasso: Vec::new(),
            edge_drag: None,
            context_piece: None,
            context_time: None,
            map_cache: (u64::MAX, 0, Vec::new()),
            hear: Hear::Original,
            preview: None,
            preview_counter: 0,
            lanes_rect: Rect::NOTHING,
            map_rect: Rect::NOTHING,
        }
    }

    pub fn segmentation_ready(&self) -> bool {
        model::file_is_ready(&model::SEGMENTATION, &self.models_dir.join(model::SEGMENTATION.file))
    }

    pub fn isolation_ready(&self) -> bool {
        model::file_is_ready(&model::ISOLATION_VOCALS, &self.models_dir.join(model::ISOLATION_VOCALS.file))
            && model::file_is_ready(&model::ISOLATION_MUSIC, &self.models_dir.join(model::ISOLATION_MUSIC.file))
    }

    /// The two isolation model files (for live naming).
    pub fn isolation_paths(models_dir: &Path) -> (PathBuf, PathBuf) {
        (models_dir.join(model::ISOLATION_VOCALS.file), models_dir.join(model::ISOLATION_MUSIC.file))
    }

    pub fn is_busy(&self) -> bool {
        self.isolating.is_some() || self.finding.is_some() || self.prints_busy.is_some() || self.prints_due.is_some() || self.clip_busy || self.downloading.is_some()
    }

    /// A new file was opened.
    pub fn media_opened(&mut self, samples: Arc<Vec<f32>>, s: &FindSettings) {
        self.media_closed();
        self.levels = levels_of(&samples);
        self.original = Some(samples);
        if s.isolate && self.isolation_ready() {
            self.start_isolation();
        }
    }

    /// The file was closed (another is being opened). The player has already
    /// stopped, so the preview file can be deleted.
    pub fn media_closed(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.media += 1;
        self.original = None;
        self.voices = None;
        self.voice_levels.clear();
        self.levels.clear();
        self.isolating = None;
        self.isolate_error = None;
        self.finding = None;
        self.find_after_isolation = false;
        self.analysis = None;
        self.groups.clear();
        self.pieces.clear();
        self.overlaps.clear();
        self.applied = None;
        self.edited = false;
        self.prints_busy = None;
        self.prints_cancel.store(true, Ordering::Relaxed);
        self.print_cache.clear();
        self.prints_due = None;
        self.selected.clear();
        self.selected_group = None;
        self.undo.clear();
        self.renaming = None;
        self.pending_clips.clear();
        self.lasso.clear();
        self.hear = Hear::Original;
        self.delete_preview();
    }

    /// Deletes the "Voices only" file (the player must not be using it).
    pub fn delete_preview(&mut self) {
        if let Some(preview) = self.preview.take() {
            let _ = std::fs::remove_file(&preview.path);
        }
    }

    /// The sound used for VoiceID: cleaned when isolation is on and ready.
    /// The flag says whether it was cleaned.
    pub fn sound_range(&self, original: &[f32], from: usize, to: usize, s: &FindSettings) -> (Vec<f32>, bool) {
        let to = to.min(original.len());
        let from = from.min(to);
        match (&self.voices, s.isolate) {
            (Some(voices), true) if voices.len() >= to => (isolation::blend(&original[from..to], &voices[from..to], s.strength), true),
            _ => (original[from..to].to_vec(), false),
        }
    }

    pub fn full_sound(&self, original: &Arc<Vec<f32>>, s: &FindSettings) -> Arc<Vec<f32>> {
        match (&self.voices, s.isolate) {
            (Some(voices), true) if voices.len() == original.len() => Arc::new(isolation::blend(original, voices, s.strength)),
            _ => original.clone(),
        }
    }

    fn start_isolation(&mut self) {
        let Some(original) = self.original.clone() else { return };
        if self.isolating.is_some() || self.voices.is_some() {
            return;
        }
        self.isolating = Some(0.0);
        self.isolate_error = None;
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        let isolator = self.isolator.clone();
        let (vocals, music) = Self::isolation_paths(&self.models_dir);
        let media = self.media;
        let spawned = thread::Builder::new().name("salin-voiceid-isolate".to_owned()).spawn(move || {
            let result = lock_or_load(&isolator, || VoiceIsolator::load(&vocals, &music)).and_then(|mut guard| {
                let isolator = guard.as_mut().expect("loaded above");
                let progress_tx = tx.clone();
                isolator.isolate(&original, &cancel, &mut |p| {
                    let _ = progress_tx.send(Work::IsolateProgress(media, p));
                })
            });
            let _ = tx.send(Work::Isolated(media, result.map(Arc::new)));
        });
        if let Err(error) = spawned {
            self.isolating = None;
            self.isolate_error = Some(format!("could not start: {error}"));
        }
    }

    pub fn start_find(&mut self, s: &FindSettings) -> Vec<Action> {
        let Some(original) = self.original.clone() else { return vec![Action::Problem("Open a file first.".to_owned())] };
        if !self.segmentation_ready() {
            return vec![Action::Problem("Download the speaker-finding model first (Speakers tab).".to_owned())];
        }
        if s.isolate && self.isolation_ready() && self.voices.is_none() {
            // Clean the voices first, then find.
            self.find_after_isolation = true;
            self.start_isolation();
            self.finding = Some(("Cleaning the voices first…".to_owned(), 0.0));
            return Vec::new();
        }
        let cleaned = s.isolate && self.voices.is_some();
        let key = AnalysisKey::of(s, cleaned);
        if let Some((have, _)) = &self.analysis {
            if *have == key {
                self.regroup(s);
                return vec![Action::Note(self.summary())];
            }
        }
        let sound = if cleaned { self.full_sound(&original, s) } else { original };
        self.finding = Some(("Finding speakers…".to_owned(), 0.0));
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        let segmenter = self.segmenter.clone();
        let voiceprints = self.voiceprints.clone();
        let segment_path = self.models_dir.join(model::SEGMENTATION.file);
        let voiceprint_path = self.voiceprint_path.clone();
        let media = self.media;
        let detail = s.detail;
        let spawned = thread::Builder::new().name("salin-voiceid-find".to_owned()).spawn(move || {
            let result = (|| {
                let mut seg = lock_or_load(&segmenter, || Segmenter::load(&segment_path))?;
                let mut voices = lock_or_load(&voiceprints, || VoiceprintModel::load(&voiceprint_path))?;
                let progress_tx = tx.clone();
                diarize::analyse(&sound, detail, seg.as_mut().expect("loaded"), voices.as_mut().expect("loaded"), &cancel, &mut |p| {
                    let _ = progress_tx.send(Work::FindProgress(media, "Finding speakers…".to_owned(), p));
                })
            })();
            let _ = tx.send(Work::Analysed(media, key, result.map(Arc::new)));
        });
        if let Err(error) = spawned {
            self.finding = None;
            return vec![Action::Problem(format!("Could not start Find speakers: {error}"))];
        }
        Vec::new()
    }

    pub fn cancel_work(&mut self) {
        // Cancels this file's jobs; the results already made stay.
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.media += 1;
        self.finding = None;
        self.find_after_isolation = false;
        self.isolating = None;
        self.prints_busy = None;
    }

    /// Groups the analysis with the current settings (replaces any edits).
    fn regroup(&mut self, s: &FindSettings) {
        let Some((_, analysis)) = &self.analysis else { return };
        let grouping = s.grouping();
        let found = diarize::group(analysis, &grouping);
        self.groups.clear();
        let mut ids = Vec::with_capacity(found.groups.len());
        for (index, group) in found.groups.iter().enumerate() {
            let id = index as u32 + 1;
            ids.push(id);
            self.groups.push(Group { id, label: format!("Speaker {}", letter(index as u32)), color: LANE_COLOURS[index % LANE_COLOURS.len()], centroid: group.centroid.clone(), card: None });
        }
        self.next_group = found.groups.len() as u32 + 1;
        if found.pieces.iter().any(|p| p.group.is_none()) {
            self.groups.push(Group { id: UNSORTED, label: "Unsorted".to_owned(), color: [130, 136, 148], centroid: Vec::new(), card: None });
        }
        self.pieces = found
            .pieces
            .iter()
            .map(|p| {
                let id = self.next_piece;
                self.next_piece += 1;
                Piece { id, start: p.start, end: p.end, group: p.group.map(|g| ids[g]).unwrap_or(UNSORTED), print: None }
            })
            .collect();
        self.overlaps = found.overlaps;
        self.applied = Some((grouping, s.overlap));
        self.edited = false;
        self.selected.clear();
        self.selected_group = None;
        // Reuse the voiceprints of pieces that did not change; the rest are
        // made once the settings stop changing.
        self.fill_from_cache(s);
        self.prints_generation += 1;
        self.prints_due = Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
    }

    fn cache_key(&self, s: &FindSettings) -> (bool, u32, OverlapMode) {
        let cleaned = s.isolate && self.voices.is_some();
        (cleaned, if cleaned { (s.strength * 100.0).round() as u32 } else { 0 }, s.overlap)
    }

    fn piece_key(piece: &Piece) -> (u64, u64) {
        ((piece.start * 1000.0).round() as u64, (piece.end * 1000.0).round() as u64)
    }

    fn fill_from_cache(&mut self, s: &FindSettings) {
        let key = self.cache_key(s);
        if key != self.print_cache_key {
            self.print_cache.clear();
            self.print_cache_key = key;
        }
        for piece in &mut self.pieces {
            if piece.print.is_none() {
                piece.print = self.print_cache.get(&Self::piece_key(piece)).cloned();
            }
        }
        self.refresh_centroids();
    }

    fn summary(&self) -> String {
        let speakers = self.groups.iter().filter(|g| g.id != UNSORTED).count();
        let unsorted = self.pieces.iter().filter(|p| p.group == UNSORTED).count();
        let mut text = format!("Found {speakers} speaker{} in {} pieces", if speakers == 1 { "" } else { "s" }, self.pieces.len());
        if !self.overlaps.is_empty() {
            text.push_str(&format!(", {} overlap{}", self.overlaps.len(), if self.overlaps.len() == 1 { "" } else { "s" }));
        }
        if unsorted > 0 {
            text.push_str(&format!(" ({unsorted} unsorted)"));
        }
        text.push('.');
        text
    }

    /// The parts of a piece used for voiceprints.
    fn usable(&self, start: f64, end: f64, mode: OverlapMode) -> Vec<(f64, f64)> {
        match mode {
            OverlapMode::Skip => diarize::without_overlaps(start, end, &self.overlaps),
            OverlapMode::Keep => vec![(start, end)],
        }
    }

    /// Makes voiceprints for the pieces that have none yet (or only these).
    fn start_prints(&mut self, only: Option<Vec<u64>>, s: &FindSettings) {
        let Some(original) = self.original.clone() else { return };
        self.prints_due = None;
        self.fill_from_cache(s);
        let jobs: Vec<(u64, Vec<(f64, f64)>)> = self
            .pieces
            .iter()
            .filter(|p| match &only {
                Some(ids) => ids.contains(&p.id),
                None => p.print.is_none(),
            })
            .map(|p| (p.id, self.usable(p.start, p.end, s.overlap)))
            .collect();
        if jobs.is_empty() {
            self.prints_busy = None;
            return;
        }
        let sound = self.full_sound(&original, s);
        let generation = self.prints_generation;
        if only.is_none() {
            // A newer full job replaces the running one.
            self.prints_cancel.store(true, Ordering::Relaxed);
            self.prints_cancel = Arc::new(AtomicBool::new(false));
        }
        self.prints_busy = Some(0.0);
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        let replaced = self.prints_cancel.clone();
        let voiceprints = self.voiceprints.clone();
        let path = self.voiceprint_path.clone();
        let media = self.media;
        let _ = thread::Builder::new().name("salin-voiceid-pieces".to_owned()).spawn(move || {
            let total = jobs.len();
            let mut out = Vec::with_capacity(total);
            for (index, (id, parts)) in jobs.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) || replaced.load(Ordering::Relaxed) {
                    return;
                }
                // The model is locked per piece so clips can be made meanwhile.
                let Ok(mut guard) = lock_or_load(&voiceprints, || VoiceprintModel::load(&path)) else {
                    let _ = tx.send(Work::Prints(media, generation, out));
                    return;
                };
                let model = guard.as_mut().expect("loaded");
                let mut audio = Vec::new();
                for (s, e) in parts {
                    let from = (s * SAMPLE_RATE as f64) as usize;
                    let to = ((e * SAMPLE_RATE as f64) as usize).min(sound.len());
                    if from < to {
                        audio.extend_from_slice(&sound[from..to]);
                    }
                    if audio.len() as f64 >= PIECE_PRINT_SECONDS * SAMPLE_RATE as f64 {
                        break;
                    }
                }
                audio.truncate((PIECE_PRINT_SECONDS * SAMPLE_RATE as f64) as usize);
                let print = if voiceprint::seconds(audio.len()) >= voiceprint::MIN_SPEECH_SECONDS { model.embed(&audio).ok() } else { None };
                drop(guard);
                out.push((id, print));
                if index % 8 == 0 {
                    let _ = tx.send(Work::PrintsProgress(media, (index + 1) as f32 / total as f32));
                }
            }
            let _ = tx.send(Work::Prints(media, generation, out));
        });
    }

    /// Each speaker's voice from its pieces' voiceprints (when there are any).
    fn refresh_centroids(&mut self) {
        for group in &mut self.groups {
            if group.id == UNSORTED {
                continue;
            }
            let mut sum = vec![0.0_f32; voiceprint::EMBEDDING_SIZE];
            let mut count = 0;
            for piece in self.pieces.iter().filter(|p| p.group == group.id) {
                if let Some(print) = &piece.print {
                    for (t, v) in sum.iter_mut().zip(print) {
                        *t += v;
                    }
                    count += 1;
                }
            }
            if count > 0 {
                if let Some(c) = voiceprint::normalized(sum) {
                    group.centroid = c;
                }
            }
        }
    }

    pub fn poll(&mut self, store: &mut Store, s: &FindSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        while let Ok(work) = self.rx.try_recv() {
            match work {
                Work::Download(done, total) => self.downloading = Some((done, total)),
                Work::DownloadDone(result) => {
                    self.downloading = None;
                    match result {
                        Ok(()) => {
                            actions.push(Action::Note("VoiceID models installed.".to_owned()));
                            if s.isolate && self.isolation_ready() && self.original.is_some() {
                                self.start_isolation();
                            }
                        }
                        Err(error) if error.to_ascii_lowercase().contains("cancelled") => {}
                        Err(error) => actions.push(Action::Problem(format!("Download failed: {error}"))),
                    }
                }
                Work::IsolateProgress(media, p) if media == self.media => {
                    self.isolating = Some(p);
                    if self.find_after_isolation {
                        self.finding = Some(("Cleaning the voices first…".to_owned(), p * 0.5));
                    }
                }
                Work::Isolated(media, result) if media == self.media => {
                    self.isolating = None;
                    match result {
                        Ok(voices) => {
                            self.voice_levels = levels_of(&voices);
                            self.voices = Some(voices);
                            if self.find_after_isolation {
                                self.find_after_isolation = false;
                                self.finding = None;
                                actions.extend(self.start_find(s));
                            }
                        }
                        Err(error) if error == "cancelled" => {}
                        Err(error) => {
                            self.isolate_error = Some(error.clone());
                            actions.push(Action::Problem(format!("Voice isolation failed: {error}")));
                            if self.find_after_isolation {
                                // Find speakers on the original sound instead.
                                self.find_after_isolation = false;
                                self.finding = None;
                                let mut plain = s.clone();
                                plain.isolate = false;
                                actions.extend(self.start_find(&plain));
                            }
                        }
                    }
                }
                Work::FindProgress(media, text, p) if media == self.media => self.finding = Some((text, p)),
                Work::Analysed(media, key, result) if media == self.media => {
                    self.finding = None;
                    match result {
                        Ok(analysis) => {
                            self.analysis = Some((key, analysis));
                            self.regroup(s);
                            actions.push(Action::Note(self.summary()));
                        }
                        Err(error) if error == "cancelled" => {}
                        Err(error) => actions.push(Action::Problem(format!("Find speakers stopped: {error}"))),
                    }
                }
                Work::PrintsProgress(media, p) if media == self.media => self.prints_busy = Some(p),
                Work::Prints(media, generation, prints) if media == self.media => {
                    if generation == self.prints_generation {
                        self.prints_busy = None;
                        for (id, print) in prints {
                            if let Some(piece) = self.pieces.iter_mut().find(|p| p.id == id) {
                                if let Some(print) = &print {
                                    self.print_cache.insert(Self::piece_key(piece), print.clone());
                                }
                                piece.print = print;
                            }
                        }
                        self.refresh_centroids();
                    }
                }
                Work::Clip { media, card, whole_group, new_card, ranges, cleaned, result } => {
                    self.clip_busy = false;
                    match result {
                        Ok((prints, speech)) => {
                            if store.add_clip(card, prints, speech).is_some() {
                                store.model = voiceprint::MODEL_ID.to_owned();
                                if media == self.media {
                                    if let Some(g) = whole_group {
                                        if let Some(group) = self.groups.iter_mut().find(|x| x.id == g) {
                                            group.card = Some(card);
                                        }
                                    }
                                    actions.push(Action::ClipAdded { card, ranges });
                                }
                                let name = store.card(card).map(|c| c.name.clone()).unwrap_or_default();
                                let how = if cleaned { " (voices cleaned)" } else { "" };
                                actions.push(Action::Note(if new_card {
                                    format!("Made a new VoiceID from {speech:.1} s of speech{how}. Type the person's name in the People tab.")
                                } else {
                                    format!("Added {speech:.1} s of speech to {name}{how}.")
                                }));
                                actions.push(Action::Changed);
                            } else {
                                actions.push(Action::Problem("That VoiceID was deleted before the clip was ready; the clip was not added.".to_owned()));
                            }
                        }
                        Err(error) => {
                            if new_card && store.card(card).is_some_and(|c| c.clips.is_empty()) {
                                store.cards.retain(|c| c.id != card);
                                actions.push(Action::Changed);
                            }
                            actions.push(Action::Problem(format!("The clip was not added: {error}")));
                        }
                    }
                }
                Work::Preview(media, strength, result) if media == self.media => match result {
                    Ok(path) => {
                        self.preview = Some(Preview { path: path.clone(), strength, tracks: None });
                        actions.push(Action::HearVoices(path));
                    }
                    Err(error) => {
                        self.hear = Hear::Original;
                        actions.push(Action::Problem(format!("Could not make the voices-only sound: {error}")));
                    }
                },
                Work::Preview(_, _, Ok(path)) => {
                    let _ = std::fs::remove_file(path);
                }
                _ => {}
            }
        }
        // Grouping settings apply straight away unless the lanes were edited.
        if let Some((applied, overlap)) = self.applied.clone() {
            if !self.edited && applied != s.grouping() && self.analysis.is_some() {
                self.regroup(s);
            } else if overlap != s.overlap && self.finding.is_none() {
                self.applied = Some((applied, s.overlap));
                for piece in &mut self.pieces {
                    piece.print = None;
                }
                self.prints_generation += 1;
                self.prints_due = Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
            }
        }
        if self.prints_due.is_some_and(|due| std::time::Instant::now() >= due) {
            self.start_prints(None, s);
        }
        // Strength changed while hearing the voices: back to the original.
        if self.hear == Hear::Voices {
            if let Some(preview) = &self.preview {
                if (preview.strength - s.strength).abs() > 1.0e-3 || !s.isolate {
                    self.hear = Hear::Original;
                    if let Some((original, _)) = preview.tracks {
                        actions.push(Action::SelectTrack(original));
                    }
                }
            }
        }
        // [Claude] 1.0.3: speech given to a card while another clip was being made.
        if !self.clip_busy {
            if let Some((card, ids, whole)) = self.pending_clips.pop_front() {
                if store.card(card).is_some() {
                    actions.extend(self.add_to_card(store, Some(card), ids, whole, s));
                }
            }
        }
        actions
    }

    /// The page added the voices-only track.
    pub fn preview_added(&mut self, tracks: (i64, i64)) {
        if let Some(preview) = &mut self.preview {
            preview.tracks = Some(tracks);
        }
    }

    fn hear_voices(&mut self, s: &FindSettings) -> Vec<Action> {
        let (Some(original), Some(voices)) = (self.original.clone(), self.voices.clone()) else { return Vec::new() };
        if let Some(preview) = &self.preview {
            if (preview.strength - s.strength).abs() < 1.0e-3 {
                if let Some((_, added)) = preview.tracks {
                    self.hear = Hear::Voices;
                    return vec![Action::SelectTrack(added)];
                }
                return Vec::new();
            }
        }
        let mut actions = Vec::new();
        if let Some(preview) = self.preview.take() {
            if let Some((original_track, added)) = preview.tracks {
                actions.push(Action::SelectTrack(original_track));
                actions.push(Action::RemoveTrack(added));
            }
            // The player lets go of the file once its track is removed.
            let path = preview.path.clone();
            let _ = thread::Builder::new().name("salin-voiceid-preview-delete".to_owned()).spawn(move || {
                for _ in 0..20 {
                    if std::fs::remove_file(&path).is_ok() || !path.exists() {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(250));
                }
            });
        }
        self.hear = Hear::Voices;
        self.preview_counter += 1;
        let path = crate::voiceid::folder(&self.app_dir).join(format!("voices-preview-{}-{}.wav", std::process::id(), self.preview_counter));
        let tx = self.tx.clone();
        let media = self.media;
        let strength = s.strength;
        let _ = thread::Builder::new().name("salin-voiceid-preview".to_owned()).spawn(move || {
            let sound = isolation::blend(&original, &voices, strength);
            let result = std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).and_then(|_| write_wav(&path, &sound)).map(|_| path.clone()).map_err(|e| e.to_string());
            let _ = tx.send(Work::Preview(media, strength, result));
        });
        actions
    }

    fn group(&self, id: u32) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// The name and colour a speaker is shown with.
    pub fn group_look(&self, id: u32, store: &Store) -> (String, Color32) {
        match self.group(id) {
            Some(group) if group.id == UNSORTED => (group.label.clone(), UNSORTED_COLOUR),
            Some(group) => match group.card.and_then(|c| store.card(c)) {
                Some(card) if !card.name.trim().is_empty() => (card.name.clone(), rgb(card.color)),
                Some(card) => (group.label.clone(), rgb(card.color)),
                None => (group.label.clone(), rgb(group.color)),
            },
            None => ("?".to_owned(), UNSORTED_COLOUR),
        }
    }

    /// Speaker pairs that may be one voice, most alike first.
    fn links(&self, at: f32) -> Vec<(u32, u32, f32)> {
        let real: Vec<&Group> = self.groups.iter().filter(|g| g.id != UNSORTED && !g.centroid.is_empty()).collect();
        let mut links = Vec::new();
        for (i, a) in real.iter().enumerate() {
            for b in &real[i + 1..] {
                let score = voiceprint::similarity(&a.centroid, &b.centroid);
                if score >= at {
                    links.push((a.id, b.id, score));
                }
            }
        }
        links.sort_by(|x, y| y.2.total_cmp(&x.2));
        links
    }

    /// The VoiceID a speaker sounds most like.
    fn suggestion(&self, id: u32, store: &Store) -> Option<(u64, String, f32)> {
        let group = self.group(id)?;
        if group.centroid.is_empty() {
            return None;
        }
        store
            .cards
            .iter()
            .filter_map(|card| Some((card.id, card.name.clone(), voiceprint::similarity(&group.centroid, &card.centroid()?))))
            .filter(|(_, _, score)| *score >= 0.45)
            .max_by(|a, b| a.2.total_cmp(&b.2))
    }

    fn odd(&self, piece: &Piece) -> Option<f32> {
        let print = piece.print.as_ref()?;
        let group = self.group(piece.group)?;
        if group.centroid.is_empty() || self.pieces.iter().filter(|p| p.group == piece.group).count() < 3 {
            return None;
        }
        let score = voiceprint::similarity(print, &group.centroid);
        (score < ODD_PIECE).then_some(score)
    }

    /// [Claude] 1.0.3: keeps the lanes as they are now, for Ctrl+Z.
    pub fn remember(&mut self) {
        let step = Undo::Lanes { pieces: self.pieces.clone(), groups: self.groups.clone() };
        self.remember_step(step);
    }

    pub fn remember_step(&mut self, step: Undo) {
        self.undo.push(step);
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
    }

    /// [Claude] 1.0.3: puts the lanes back as they were (Ctrl+Z). The page
    /// takes back the card steps itself.
    pub fn restore_lanes(&mut self, pieces: Vec<Piece>, groups: Vec<Group>, s: &FindSettings) {
        self.pieces = pieces;
        self.groups = groups;
        let pieces = &self.pieces;
        self.selected.retain(|id| pieces.iter().any(|p| p.id == *id));
        if self.selected_group.is_some_and(|g| !self.groups.iter().any(|x| x.id == g)) {
            self.selected_group = None;
        }
        self.renaming = None;
        self.edited = true;
        self.refresh_centroids();
        let missing: Vec<u64> = self.pieces.iter().filter(|p| p.print.is_none()).map(|p| p.id).collect();
        if !missing.is_empty() {
            self.start_prints(Some(missing), s);
        }
    }

    /// [Claude] 1.0.3: selects a piece (click), or adds or takes it away
    /// from the selection (Shift or Ctrl + click).
    pub fn click_piece(&mut self, id: u64, extend: bool) {
        if extend {
            if let Some(at) = self.selected.iter().position(|x| *x == id) {
                self.selected.remove(at);
            } else {
                self.selected.push(id);
            }
        } else {
            self.selected = vec![id];
        }
        self.selected_group = None;
    }

    /// [Claude] 1.0.3: what Cut would cut at `at`: the selected pieces the
    /// playhead is inside, or every piece it is inside when none of them is.
    pub fn cut_targets(&self, at: f64) -> Vec<u64> {
        let inside = |p: &Piece| at > p.start + MIN_CUT && at < p.end - MIN_CUT;
        let selected: Vec<u64> = self.pieces.iter().filter(|p| self.selected.contains(&p.id) && inside(p)).map(|p| p.id).collect();
        if !selected.is_empty() {
            return selected;
        }
        self.pieces.iter().filter(|p| inside(p)).map(|p| p.id).collect()
    }

    /// [Claude] 1.0.3: cuts pieces in two at `at` (see cut_targets); both
    /// halves stay with their speaker and end up selected. Returns how many
    /// pieces were cut.
    pub fn cut(&mut self, at: f64, s: &FindSettings) -> usize {
        let targets = self.cut_targets(at);
        if targets.is_empty() {
            return 0;
        }
        self.remember();
        let mut halves = Vec::new();
        let mut added = Vec::new();
        for piece in self.pieces.iter_mut().filter(|p| targets.contains(&p.id)) {
            let id = self.next_piece;
            self.next_piece += 1;
            added.push(Piece { id, start: at, end: piece.end, group: piece.group, print: None });
            piece.end = at;
            piece.print = None;
            halves.push(piece.id);
            halves.push(id);
        }
        self.pieces.extend(added);
        self.pieces.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.selected = halves.clone();
        self.selected_group = None;
        self.edited = true;
        self.start_prints(Some(halves), s);
        targets.len()
    }

    /// [Claude] 1.0.3: the pieces Delete, Play and Give to work on: the
    /// selected ones, or the selected speaker's.
    pub fn chosen(&self) -> Vec<u64> {
        if !self.selected.is_empty() {
            return self.selected.clone();
        }
        match self.selected_group {
            Some(g) => self.pieces.iter().filter(|p| p.group == g).map(|p| p.id).collect(),
            None => Vec::new(),
        }
    }

    /// [Claude] 1.0.3: deletes the chosen pieces. Returns how many.
    pub fn delete_chosen(&mut self) -> usize {
        let ids = self.chosen();
        if ids.is_empty() {
            return 0;
        }
        self.remember();
        self.delete_pieces(&ids);
        self.selected.clear();
        ids.len()
    }

    /// [Claude] 1.0.3: gives pieces to a person. They move to the lane paired
    /// with that card (a whole speaker is paired instead; a new lane is made
    /// when there is none) and their speech is added to the card.
    pub fn assign(&mut self, store: &mut Store, card: u64, ids: Vec<u64>, s: &FindSettings) -> Vec<Action> {
        if ids.is_empty() || store.card(card).is_none() {
            return Vec::new();
        }
        self.remember();
        let target = self.groups.iter().find(|g| g.card == Some(card) && g.id != UNSORTED).map(|g| g.id);
        let lanes: Vec<u32> = ids.iter().filter_map(|id| self.pieces.iter().find(|p| p.id == *id).map(|p| p.group)).collect();
        let whole = lanes
            .first()
            .copied()
            .filter(|g| *g != UNSORTED && lanes.iter().all(|x| x == g) && self.pieces.iter().filter(|p| p.group == *g).count() == ids.len());
        match (target, whole) {
            (Some(t), _) => self.move_pieces(&ids, Some(t)),
            (None, Some(g)) => {
                if let Some(group) = self.groups.iter_mut().find(|x| x.id == g) {
                    group.card = Some(card);
                }
                self.edited = true;
            }
            (None, None) => {
                let g = self.new_group();
                if let Some(group) = self.groups.iter_mut().find(|x| x.id == g) {
                    group.card = Some(card);
                }
                self.move_pieces(&ids, Some(g));
            }
        }
        self.selected = ids.clone();
        self.selected_group = None;
        self.queue_clip(store, card, ids, None, s)
    }

    /// [Claude] 1.0.3: pairs a whole speaker with a person: the lane takes the
    /// person's name and colour (it joins the person's lane when there is one)
    /// and its speech is added to the card.
    pub fn pair(&mut self, store: &mut Store, group: u32, card: u64, s: &FindSettings) -> Vec<Action> {
        let ids: Vec<u64> = self.pieces.iter().filter(|p| p.group == group).map(|p| p.id).collect();
        if group == UNSORTED {
            return self.assign(store, card, ids, s);
        }
        if ids.is_empty() || store.card(card).is_none() {
            return Vec::new();
        }
        self.remember();
        let lane = match self.groups.iter().find(|g| g.card == Some(card) && g.id != group).map(|g| g.id) {
            Some(other) => {
                self.merge(group, other);
                other
            }
            None => {
                if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
                    g.card = Some(card);
                }
                group
            }
        };
        self.edited = true;
        self.selected.clear();
        self.selected_group = Some(lane);
        self.queue_clip(store, card, ids, None, s)
    }

    /// Adds speech to a card now, or once the clip being made is ready.
    fn queue_clip(&mut self, store: &mut Store, card: u64, ids: Vec<u64>, whole: Option<u32>, s: &FindSettings) -> Vec<Action> {
        let name = store.card(card).map(|c| c.name.clone()).unwrap_or_default();
        if !self.voiceprint_path.exists() {
            return vec![Action::Note(format!("Given to {name}. Download the voiceprint model (People tab) so {name}'s card can learn this voice."))];
        }
        if self.clip_busy {
            self.pending_clips.push_back((card, ids, whole));
            return vec![Action::Note(format!("Given to {name}. The speech is added to the card once the clip being made is ready."))];
        }
        self.add_to_card(store, Some(card), ids, whole, s)
    }

    /// [Claude] 1.0.3: renames a speaker. A speaker paired with a card
    /// renames the card. Returns true when the cards changed.
    pub fn rename_group(&mut self, store: &mut Store, id: u32, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let card = self.group(id).and_then(|g| g.card).filter(|c| store.card(*c).is_some());
        if let Some(card) = card {
            let old = store.card(card).map(|c| c.name.clone()).unwrap_or_default();
            if old != name {
                self.remember_step(Undo::CardName { id: card, name: old });
                if let Some(c) = store.card_mut(card) {
                    c.name = name.to_owned();
                }
                return true;
            }
            return false;
        }
        if self.group(id).is_some_and(|g| g.label != name) {
            self.remember();
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
                g.label = name.to_owned();
            }
            self.edited = true;
        }
        false
    }

    /// [Claude] 1.0.3: the bar over the lanes: what is selected and what can
    /// be done with it, each with its key.
    pub fn toolbar(&mut self, ui: &mut egui::Ui, now: f64, store: &mut Store, s: &FindSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.groups.is_empty() {
            return actions;
        }
        let chosen = self.chosen();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let what = if !self.selected.is_empty() {
                format!("{} piece{} selected", self.selected.len(), if self.selected.len() == 1 { "" } else { "s" })
            } else if let Some(g) = self.selected_group {
                format!("{} selected", self.group_look(g, store).0)
            } else {
                "Click a piece to select it (Shift or Ctrl: more)".to_owned()
            };
            ui.label(RichText::new(what).size(11.0).color(if chosen.is_empty() { theme::muted() } else { SELECTED }));
            ui.add_space(6.0);
            let some = !chosen.is_empty();
            if ui.add_enabled(some, egui::Button::new("▶ Play")).on_hover_text("Play the selected pieces one after another (P plays the marked part)").clicked() {
                let mut ranges: Vec<(f64, f64)> = self.pieces.iter().filter(|p| chosen.contains(&p.id)).map(|p| (p.start, p.end)).collect();
                ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
                actions.push(Action::PlayAll(ranges));
            }
            let can_cut = !self.cut_targets(now).is_empty();
            let cut_hint = "Cut in two at the playhead (C): the selected pieces, or every piece under the playhead";
            if ui.add_enabled(can_cut, egui::Button::new("✂ Cut")).on_hover_text(cut_hint).on_disabled_hover_text("Put the playhead inside a piece to cut it there (C)").clicked() {
                self.cut(now, s);
            }
            if ui.add_enabled(some, egui::Button::new("🗑 Delete")).on_hover_text("Delete the selected pieces (Delete key). Ctrl+Z brings them back.").clicked() {
                self.delete_chosen();
            }
            let give = ui.add_enabled_ui(some, |ui| {
                ui.menu_button("Give to ▾", |ui| {
                    ui.set_min_width(180.0);
                    let cards: Vec<(usize, u64, String)> = store.cards.iter().enumerate().map(|(i, c)| (i + 1, c.id, c.name.clone())).collect();
                    for (number, card, name) in cards {
                        let label = if number <= 9 { format!("{number}  {name}") } else { name };
                        if ui.button(label).clicked() {
                            actions.extend(self.give(store, card, s));
                            ui.close_menu();
                        }
                    }
                    if ui.button("New person").clicked() {
                        let card = store.add_card(None, None);
                        actions.push(Action::NewCard(card));
                        actions.push(Action::Changed);
                        actions.extend(self.give(store, card, s));
                        ui.close_menu();
                    }
                })
            });
            give.response.on_hover_text("Give the selection to a person: press their number (1–9), or drag the pieces onto their card in People");
            if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("↶ Undo")).on_hover_text("Take back the last change (Ctrl+Z)").clicked() {
                actions.push(Action::Undo);
            }
        });
        actions
    }

    /// [Claude] 1.0.3: gives what is chosen to a card: a whole selected
    /// speaker is paired, selected pieces are assigned.
    pub fn give(&mut self, store: &mut Store, card: u64, s: &FindSettings) -> Vec<Action> {
        match (self.selected.is_empty(), self.selected_group) {
            (true, Some(g)) => self.pair(store, g, card, s),
            _ => {
                let ids = self.selected.clone();
                self.assign(store, card, ids, s)
            }
        }
    }

    fn merge(&mut self, from: u32, into: u32) {
        if from == into {
            return;
        }
        for piece in &mut self.pieces {
            if piece.group == from {
                piece.group = into;
            }
        }
        let card = self.group(from).and_then(|g| g.card);
        self.groups.retain(|g| g.id != from);
        if let Some(target) = self.groups.iter_mut().find(|g| g.id == into) {
            if target.card.is_none() {
                target.card = card;
            }
        }
        self.edited = true;
        self.refresh_centroids();
    }

    fn new_group(&mut self) -> u32 {
        // [Claude] 1.0.3: never an id a lane already has.
        let mut id = self.next_group.max(1);
        while id == UNSORTED || self.groups.iter().any(|g| g.id == id) {
            id += 1;
        }
        self.next_group = id + 1;
        let index = self.groups.iter().filter(|g| g.id != UNSORTED).count() as u32;
        let mut label = format!("Speaker {}", letter(index));
        let mut n = index;
        while self.groups.iter().any(|g| g.label == label) {
            n += 1;
            label = format!("Speaker {}", letter(n));
        }
        let position = self.groups.iter().position(|g| g.id == UNSORTED).unwrap_or(self.groups.len());
        self.groups.insert(position, Group { id, label, color: LANE_COLOURS[(id as usize - 1) % LANE_COLOURS.len()], centroid: Vec::new(), card: None });
        id
    }

    fn move_pieces(&mut self, ids: &[u64], to: Option<u32>) {
        let target = match to {
            Some(g) => g,
            None => self.new_group(),
        };
        if target == UNSORTED && !self.groups.iter().any(|g| g.id == UNSORTED) {
            self.groups.push(Group { id: UNSORTED, label: "Unsorted".to_owned(), color: [130, 136, 148], centroid: Vec::new(), card: None });
        }
        for piece in &mut self.pieces {
            if ids.contains(&piece.id) {
                piece.group = target;
            }
        }
        // Speakers left with no pieces go away.
        let used: Vec<u32> = self.pieces.iter().map(|p| p.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
        self.edited = true;
        self.refresh_centroids();
    }

    fn delete_pieces(&mut self, ids: &[u64]) {
        self.pieces.retain(|p| !ids.contains(&p.id));
        let used: Vec<u32> = self.pieces.iter().map(|p| p.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
        self.selected.retain(|id| !ids.contains(id));
        if self.selected_group.is_some_and(|g| !self.groups.iter().any(|x| x.id == g)) {
            self.selected_group = None;
        }
        self.edited = true;
        self.refresh_centroids();
    }

    /// Adds pieces' speech to a VoiceID (a new one when card is None).
    fn add_to_card(&mut self, store: &mut Store, card: Option<u64>, piece_ids: Vec<u64>, whole_group: Option<u32>, s: &FindSettings) -> Vec<Action> {
        let Some(original) = self.original.clone() else { return Vec::new() };
        if self.clip_busy {
            return vec![Action::Problem("A clip is still being made; try again in a moment.".to_owned())];
        }
        let mut pieces: Vec<&Piece> = self.pieces.iter().filter(|p| piece_ids.contains(&p.id)).collect();
        pieces.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut ranges = Vec::new();
        let mut speech = 0.0;
        for piece in pieces {
            for (a, b) in self.usable(piece.start, piece.end, s.overlap) {
                if speech >= MAX_CLIP_SPEECH {
                    break;
                }
                let b = b.min(a + (MAX_CLIP_SPEECH - speech));
                ranges.push((a, b));
                speech += b - a;
            }
        }
        if ranges.is_empty() {
            return vec![Action::Problem("Those pieces have no speech left once the overlaps are left out.".to_owned())];
        }
        let mut audio = Vec::new();
        let mut cleaned = false;
        for (a, b) in &ranges {
            let (part, was_cleaned) = self.sound_range(&original, (a * SAMPLE_RATE as f64) as usize, (b * SAMPLE_RATE as f64) as usize, s);
            cleaned |= was_cleaned;
            audio.extend(part);
        }
        let mut actions = Vec::new();
        let new_card = card.is_none();
        let card = match card {
            Some(card) => card,
            None => {
                let id = store.add_card(None, None);
                actions.push(Action::NewCard(id));
                actions.push(Action::Changed);
                id
            }
        };
        self.clip_busy = true;
        actions.push(Action::Note("Making voiceprints…".to_owned()));
        let tx = self.tx.clone();
        let voiceprints = self.voiceprints.clone();
        let path = self.voiceprint_path.clone();
        let media = self.media;
        let spawned = thread::Builder::new().name("salin-voiceid-group-clip".to_owned()).spawn(move || {
            let result = lock_or_load(&voiceprints, || VoiceprintModel::load(&path)).and_then(|mut guard| guard.as_mut().expect("loaded").embed_clip(&audio));
            let _ = tx.send(Work::Clip { media, card, whole_group, new_card, ranges, cleaned, result });
        });
        if let Err(error) = spawned {
            self.clip_busy = false;
            actions.push(Action::Problem(format!("Could not start making voiceprints: {error}")));
        }
        actions
    }

    fn start_download(&mut self, models: Vec<&'static model::ModelFile>) {
        self.download_cancel = Arc::new(AtomicBool::new(false));
        self.downloading = Some((0, models.iter().map(|m| m.min_bytes).sum()));
        let tx = self.tx.clone();
        let done_tx = self.tx.clone();
        let started = model::start_models_download(
            models,
            self.models_dir.clone(),
            self.download_cancel.clone(),
            move |done, total| {
                let _ = tx.send(Work::Download(done, total));
            },
            move |result| {
                let _ = done_tx.send(Work::DownloadDone(result));
            },
        );
        if let Err(error) = started {
            self.downloading = None;
            let _ = self.tx.send(Work::DownloadDone(Err(format!("could not start the download: {error}"))));
        }
    }

    // ---------------------------------------------------------------- side

    /// The Speakers tab: isolation, Find speakers and the speakers.
    pub fn side(&mut self, ui: &mut egui::Ui, store: &mut Store, s: &mut FindSettings, voiceprint_ready: bool) -> Vec<Action> {
        let mut actions = Vec::new();
        let d = FindSettings::default();
        let have_media = self.original.is_some();

        let need_segment = !self.segmentation_ready();
        let need_isolation = s.isolate && !self.isolation_ready();
        // [Claude] 1.0.3: the sections sit side by side when the panel is wide.
        let mut kinds: Vec<u8> = Vec::new();
        if need_segment || need_isolation || self.downloading.is_some() {
            kinds.push(0);
        }
        kinds.extend([1, 2]);
        if !self.groups.is_empty() {
            kinds.push(3);
        }
        controls::flow_sections(ui, "salin_speakers_tab", kinds.len(), 320.0, |ui, i| match kinds[i] {
            0 => {
                controls::section_title(ui, "Models");
                let mut wanted: Vec<&'static model::ModelFile> = Vec::new();
                if need_segment {
                    ui.label(RichText::new(format!("Find speakers needs the speaker-finding model ({}).", model::SEGMENTATION.size_label)).size(11.0));
                    wanted.push(&model::SEGMENTATION);
                }
                if need_isolation {
                    ui.label(RichText::new("Voice isolation needs two models (about 79 MB). You can also switch isolation off below.").size(11.0));
                    wanted.push(&model::ISOLATION_VOCALS);
                    wanted.push(&model::ISOLATION_MUSIC);
                }
                if let Some((done, total)) = self.downloading {
                    ui.horizontal(|ui| {
                        if ui.button("Cancel download").clicked() {
                            self.download_cancel.store(true, Ordering::Relaxed);
                        }
                        ui.add(egui::ProgressBar::new((done as f32 / total.max(1) as f32).clamp(0.0, 1.0)).show_percentage().animate(true));
                    });
                } else if !wanted.is_empty() && ui.button("Download").on_hover_text("Downloaded once into the models folder and checked before use").clicked() {
                    self.start_download(wanted);
                }
            }
            1 => {
                // Voice isolation.
                controls::section_title(ui, "Voice isolation");
                if ui.checkbox(&mut s.isolate, "Remove music and background sound").on_hover_text("Strips background music, laughter and sound effects so only voices are left, before finding speakers and making voiceprints. Live lines are cleaned too (Matching tab).").changed() && s.isolate && self.isolation_ready() && have_media {
                    self.start_isolation();
                }
                ui.add_enabled_ui(s.isolate, |ui| {
                    controls::slider_percent(ui, &mut s.strength, "Strength", "How much of the non-voice sound is removed. Lower it if voices sound thin or robotic.", d.strength);
                    let ready = self.voices.is_some();
                    let mut hear = self.hear;
                    let choices = vec![(Hear::Original, "Original".to_owned()), (Hear::Voices, "Voices only".to_owned())];
                    ui.add_enabled_ui(ready && have_media, |ui| {
                        if controls::dropdown_row(ui, "salin_speakers_hear", "Hear", "Listen to the cleaned voices in the player (with the Strength above) or the original sound.", &mut hear, &choices) {
                            match hear {
                                Hear::Voices => actions.extend(self.hear_voices(s)),
                                Hear::Original => {
                                    self.hear = Hear::Original;
                                    if let Some((original, _)) = self.preview.as_ref().and_then(|p| p.tracks) {
                                        actions.push(Action::SelectTrack(original));
                                    }
                                }
                            }
                        }
                    });
                    let status = if !have_media {
                        ("Open a file to clean its voices.".to_owned(), theme::muted())
                    } else if let Some(p) = self.isolating {
                        (format!("Cleaning the voices… {:.0}%", p * 100.0), theme::muted())
                    } else if let Some(error) = &self.isolate_error {
                        (format!("Isolation failed: {error}"), BAD)
                    } else if ready {
                        ("Voices cleaned.".to_owned(), theme::muted())
                    } else if !self.isolation_ready() {
                        ("Download the isolation models to use this.".to_owned(), WARN)
                    } else {
                        ("".to_owned(), theme::muted())
                    };
                    if !status.0.is_empty() {
                        ui.label(RichText::new(status.0).size(10.0).color(status.1));
                    }
                    if self.isolating.is_some() {
                        ctx_repaint(ui);
                    }
                });
                if s.isolate && have_media && self.voices.is_none() && self.isolating.is_none() && self.isolation_ready() && self.isolate_error.is_none() && self.downloading.is_none() {
                    self.start_isolation();
                }

            }
            2 => {
                // Find speakers.
                controls::section_title(ui, "Find speakers");
                let mut count_choices: Vec<(u32, String)> = vec![(0, "Automatic".to_owned())];
                count_choices.extend((1..=15).map(|n| (n, format!("{n}"))));
                controls::dropdown_row(ui, "salin_speakers_count", "Speakers", "How many people talk in the file. Automatic finds out; a fixed number (for example 4 members + 1 host = 5) groups much more accurately.", &mut s.speakers, &count_choices);
                ui.add_enabled_ui(s.speakers == 0, |ui| {
                    controls::slider_percent(ui, &mut s.strictness, "Strictness", "Higher keeps similar voices apart but may split one person into two speakers. Lower joins them but may merge two people. Only used with Automatic.", d.strictness);
                });
                controls::slider_f32(ui, &mut s.shortest, 0.2..=3.0, 0.1, "Shortest", " s", "Pieces shorter than this are left out (\"eh?\", laughs).", d.shortest);
                controls::slider_f32(ui, &mut s.gap, 0.0..=3.0, 0.1, "Fill gaps", " s", "A silence shorter than this inside one person's speech doesn't split it into two pieces.", d.gap);
                controls::slider_f32(ui, &mut s.padding, 0.0..=0.5, 0.05, "Padding", " s", "A little extra before and after each piece so words aren't clipped.", d.padding);
                let overlap_choices = vec![(OverlapMode::Skip, "Leave out".to_owned()), (OverlapMode::Keep, "Use".to_owned())];
                controls::dropdown_row(ui, "salin_speakers_overlap", "Overlaps", "Where two people talk at once. Leave out keeps each voice clean (recommended); Use keeps that speech in the voiceprints.", &mut s.overlap, &overlap_choices);
                controls::slider_f32(ui, &mut s.smallest_group, 0.0..=20.0, 0.5, "Smallest", " s", "Speakers with less speech than this go to Unsorted (often laughter or noise). Move their pieces by right-clicking them.", d.smallest_group);
                let detail_choices = vec![(ScanDetail::Fast, "Fast".to_owned()), (ScanDetail::Normal, "Normal".to_owned()), (ScanDetail::Fine, "Fine".to_owned())];
                controls::dropdown_row(ui, "salin_speakers_detail", "Scan detail", "How closely the file is looked at. Fine catches quick back-and-forth best but takes about twice as long as Normal.", &mut s.detail, &detail_choices);
                controls::slider_percent(ui, &mut s.link_at, "Same voice?", "Speakers at least this alike get a link on the lanes with a Merge button.", d.link_at);
                ui.checkbox(&mut s.badges, "Wave badges on the video").on_hover_text("A coloured badge with a moving wave for whoever is talking, so you can match the voice to the face.");
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let can = have_media && self.segmentation_ready() && voiceprint_ready && self.finding.is_none();
                    let hint = if !voiceprint_ready {
                        "Download the voiceprint model first (People tab)"
                    } else if !self.segmentation_ready() {
                        "Download the speaker-finding model first"
                    } else {
                        "Find who speaks when in the whole file"
                    };
                    if ui.add_enabled(can, egui::Button::new(RichText::new("Find speakers").strong())).on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                        actions.extend(self.start_find(s));
                    }
                    if let Some((text, p)) = &self.finding {
                        ui.add(egui::ProgressBar::new(*p).desired_width(110.0).show_percentage());
                        ui.label(RichText::new(text).size(10.0).color(theme::muted()));
                        if ui.small_button("Cancel").clicked() {
                            self.cancel_work();
                        }
                        ctx_repaint(ui);
                    }
                });
                if let Some((key, _)) = &self.analysis {
                    let cleaned = s.isolate && self.voices.is_some();
                    if *key != AnalysisKey::of(s, cleaned) && self.finding.is_none() {
                        ui.label(RichText::new("Scan detail or isolation changed: press Find speakers again to use them.").size(10.0).color(WARN));
                    }
                }
                let settings_changed = self.applied.as_ref().is_some_and(|(applied, _)| *applied != s.grouping());
                if self.edited && settings_changed {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Settings changed.").size(10.0).color(WARN));
                        if ui.small_button("Apply").on_hover_text("Group again with the new settings. This replaces your changes to the lanes (Ctrl+Z brings them back).").clicked() {
                            self.remember();
                            self.regroup(s);
                        }
                    });
                }
                if let Some(p) = self.prints_busy {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Making each piece's voiceprint (for the map and the checks)…").size(10.0).color(theme::muted()));
                        ui.add(egui::ProgressBar::new(p).desired_width(60.0));
                    });
                    ctx_repaint(ui);
                }
                if self.clip_busy || self.downloading.is_some() {
                    ctx_repaint(ui);
                }

            }
            _ => {
                // The speakers found.
                {
                    ui.horizontal(|ui| {
                        controls::section_title(ui, "Speakers");
                        ui.label(RichText::new(self.summary()).size(10.0).color(theme::muted()));
                    });
                    let ids: Vec<u32> = self.groups.iter().map(|g| g.id).collect();
                    for id in ids {
                        actions.extend(self.group_row(ui, store, id, s));
                    }
                }
            }
        });
        actions
    }

    fn group_row(&mut self, ui: &mut egui::Ui, store: &mut Store, id: u32, s: &FindSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        let (name, color) = self.group_look(id, store);
        let pieces: Vec<(u64, f64, f64)> = self.pieces.iter().filter(|p| p.group == id).map(|p| (p.id, p.start, p.end)).collect();
        let speech: f64 = pieces.iter().map(|(_, a, b)| b - a).sum();
        let selected = self.selected_group == Some(id);
        let frame = egui::Frame::none()
            .fill(if selected { Color32::from_rgb(32, 36, 45) } else { theme::grip_fill() })
            .stroke(Stroke::new(if selected { 2.0_f32 } else { 1.0_f32 }, if selected { SELECTED } else { Color32::from_gray(60) }))
            .inner_margin(egui::Margin::symmetric(6.0, 4.0));
        frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(dot, 0.0, color);
                    // [Claude] 1.0.3: click selects, double-click renames, drag pairs.
                    let renaming = matches!(&self.renaming, Some((Rename::Speaker(g), _)) if *g == id);
                    if renaming {
                        if let Some((_, text)) = &mut self.renaming {
                            let mut text_now = text.clone();
                            let done = controls::rename_box(ui, None, &mut text_now);
                            *text = text_now.clone();
                            if let Some(keep) = done {
                                self.renaming = None;
                                if keep && self.rename_group(store, id, &text_now) {
                                    actions.push(Action::Changed);
                                }
                            }
                        }
                    } else {
                        let label = ui.add(egui::Label::new(RichText::new(&name).color(color).strong()).sense(Sense::click_and_drag()));
                        if label.double_clicked() {
                            self.renaming = Some((Rename::Speaker(id), name.clone()));
                        } else if label.clicked() {
                            self.selected_group = if selected { None } else { Some(id) };
                            self.selected.clear();
                        }
                        if label.drag_started() {
                            egui::DragAndDrop::set_payload(ui.ctx(), SpeakerDrag(id));
                        }
                        if label.dragged() {
                            drag_hint(ui, &format!("{name}: drop on a person to pair, or on another lane to merge"));
                        }
                        label.on_hover_text("Click: select this speaker · Double-click or F2: rename · Drag onto a person (People) to pair them");
                    }
                    if let Some(number) = self.group(id).and_then(|g| g.card).and_then(|c| store.cards.iter().position(|x| x.id == c)) {
                        ui.label(RichText::new(format!("#{}", number + 1)).size(10.0).color(theme::muted())).on_hover_text("Paired with this person (their number in People)");
                    }
                    if let Some(group) = self.group(id) {
                        if group.card.is_some_and(|c| store.card(c).is_some()) && group.label != name {
                            ui.label(RichText::new(format!("({})", group.label)).size(10.0).color(theme::muted()));
                        }
                    }
                    ui.label(RichText::new(format!("{} piece{} · {speech:.0} s", pieces.len(), if pieces.len() == 1 { "" } else { "s" })).size(10.0).color(theme::muted()));
                });
                if id != UNSORTED {
                    if let Some((card, card_name, score)) = self.suggestion(id, store) {
                        if self.group(id).and_then(|g| g.card) != Some(card) {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Sounds like {card_name} ({:.0}%)", score * 100.0)).size(10.0).color(GOOD_HINT));
                                if ui.small_button(format!("Give to {card_name}")).on_hover_text("Pair this speaker with that person and add the speech to their card").clicked() {
                                    actions.extend(self.pair(store, id, card, s));
                                }
                            });
                        }
                    }
                    let odd = self.pieces.iter().filter(|p| p.group == id && self.odd(p).is_some()).count();
                    if odd > 0 {
                        ui.label(RichText::new(format!("⚠ {odd} piece{} may be someone else (marked on the lane)", if odd == 1 { "" } else { "s" })).size(10.0).color(WARN));
                    }
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if ui.small_button("▶ Play").on_hover_text("Play this speaker's pieces one after another").clicked() {
                        actions.push(Action::PlayAll(pieces.iter().map(|p| (p.1, p.2)).collect()));
                    }
                    // [Claude] 1.0.3: Give to pairs the speaker with a person.
                    ui.menu_button("Give to ▾", |ui| {
                        ui.set_min_width(180.0);
                        let cards: Vec<(usize, u64, String)> = store.cards.iter().enumerate().map(|(i, c)| (i + 1, c.id, c.name.clone())).collect();
                        for (number, card, card_name) in cards {
                            let label = if number <= 9 { format!("{number}  {card_name}") } else { card_name };
                            if ui.button(label).clicked() {
                                actions.extend(self.pair(store, id, card, s));
                                ui.close_menu();
                            }
                        }
                        if ui.button("New person").clicked() {
                            let card = store.add_card(None, None);
                            actions.push(Action::NewCard(card));
                            actions.push(Action::Changed);
                            actions.extend(self.pair(store, id, card, s));
                            ui.close_menu();
                        }
                    })
                    .response
                    .on_hover_text("Pair this speaker with a person: the lane takes their name and the speech is added to their card. Or select the speaker and press the person's number (1–9).");
                    let others: Vec<(u32, String)> = self.groups.iter().filter(|g| g.id != id && g.id != UNSORTED).map(|g| (g.id, self.group_look(g.id, store).0)).collect();
                    if !others.is_empty() {
                        ui.menu_button("Merge into ▾", |ui| {
                            for (other, other_name) in others {
                                if ui.button(other_name).clicked() {
                                    self.remember();
                                    self.merge(id, other);
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    if ui.small_button("✎").on_hover_text("Rename this speaker (double-click its name or F2)").clicked() {
                        self.renaming = Some((Rename::Speaker(id), name.clone()));
                    }
                    if ui.small_button("🗑").on_hover_text("Delete this speaker's pieces. Ctrl+Z brings them back.").clicked() {
                        let ids: Vec<u64> = pieces.iter().map(|p| p.0).collect();
                        self.remember();
                        self.delete_pieces(&ids);
                    }
                });
        });
        ui.add_space(3.0);
        actions
    }

    // ---------------------------------------------------------------- lanes

    pub fn lanes_height(&self) -> f32 {
        if self.groups.is_empty() {
            return 0.0;
        }
        let lanes = self.groups.len().min(LANES_SHOWN) as f32 * LANE_HEIGHT;
        lanes + 24.0
    }

    /// Speaker lanes under the timeline (same time scale).
    pub fn lanes(&mut self, ui: &mut egui::Ui, view: View, now: f64, store: &mut Store, s: &FindSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.groups.is_empty() {
            return actions;
        }
        // "Same voice?" links with Merge.
        let links = self.links(s.link_at);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if links.is_empty() {
                ui.label(RichText::new("Speaker lanes · click a piece to select it · double-click: play · drag it to a lane or a person · drag its edges · right-click: more").size(10.0).color(theme::muted()));
            } else {
                ui.label(RichText::new("Same voice?").size(10.0).color(WARN));
                for (a, b, score) in links.iter().take(4) {
                    let (na, ca) = self.group_look(*a, store);
                    let (nb, cb) = self.group_look(*b, store);
                    ui.label(RichText::new(na).size(10.0).color(ca));
                    ui.label(RichText::new(format!("↔ {:.0}%", score * 100.0)).size(10.0).color(theme::muted()));
                    ui.label(RichText::new(nb).size(10.0).color(cb));
                    if ui.small_button("Merge").on_hover_text("These two sound alike: make them one speaker").clicked() {
                        self.remember();
                        self.merge(*b, *a);
                    }
                    ui.add_space(6.0);
                }
            }
        });
        let groups: Vec<u32> = self.groups.iter().map(|g| g.id).collect();
        let scroll_height = groups.len().min(LANES_SHOWN) as f32 * LANE_HEIGHT;
        egui::ScrollArea::vertical().id_salt("salin_speaker_lanes").max_height(scroll_height).auto_shrink([false, true]).show(ui, |ui| {
            let height = groups.len() as f32 * LANE_HEIGHT;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(view.width, height), Sense::click_and_drag());
            let view = View { left: rect.left(), ..view };
            self.lanes_rect = rect;
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::field_fill());
            let levels = if s.isolate && !self.voice_levels.is_empty() { &self.voice_levels } else { &self.levels };
            let lane_of = |y: f32| ((y - rect.top()) / LANE_HEIGHT).floor() as isize;
            let t0 = view.start;
            let t1 = view.start + view.len;
            // Overlap shading across all lanes.
            for (os, oe) in &self.overlaps {
                if *oe < t0 || *os > t1 {
                    continue;
                }
                let band = Rect::from_min_max(Pos2::new(view.x(*os).max(rect.left()), rect.top()), Pos2::new(view.x(*oe).min(rect.right()).max(view.x(*os) + 1.0), rect.bottom()));
                painter.rect_filled(band, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 12));
                let mut x = band.left();
                while x < band.right() {
                    painter.line_segment([Pos2::new(x, band.top()), Pos2::new((x + 6.0).min(band.right()), band.top() + 6.0)], Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28)));
                    x += 6.0;
                }
            }
            for (row, gid) in groups.iter().enumerate() {
                let top = rect.top() + row as f32 * LANE_HEIGHT;
                let lane = Rect::from_min_size(Pos2::new(rect.left(), top), Vec2::new(rect.width(), LANE_HEIGHT));
                if row % 2 == 1 {
                    painter.rect_filled(lane, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 5));
                }
                let (name, color) = self.group_look(*gid, store);
                let mid = lane.center().y;
                let half = LANE_HEIGHT / 2.0 - 3.0;
                for piece in self.pieces.iter().filter(|p| p.group == *gid) {
                    if piece.end < t0 || piece.start > t1 {
                        continue;
                    }
                    let x0 = view.x(piece.start).max(rect.left());
                    let x1 = view.x(piece.end).min(rect.right()).max(x0 + 1.0);
                    let body = Rect::from_min_max(Pos2::new(x0, top + 2.0), Pos2::new(x1, top + LANE_HEIGHT - 2.0));
                    painter.rect_filled(body, 0.0, color.gamma_multiply(0.16));
                    let mut x = x0;
                    while x < x1 {
                        let ta = view.t(x).max(0.0);
                        let tb = view.t(x + 1.0);
                        let a = (ta * 100.0) as usize;
                        let b = ((tb * 100.0).ceil() as usize).max(a + 1).min(levels.len());
                        let level = if a < b { levels[a..b].iter().copied().fold(0.0_f32, f32::max) } else { 0.0 };
                        let h = (level * 2.2).clamp(0.04, 1.0) * half;
                        painter.line_segment([Pos2::new(x + 0.5, mid - h), Pos2::new(x + 0.5, mid + h + 0.5)], Stroke::new(1.0_f32, color));
                        x += 1.0;
                    }
                    let odd = self.odd(piece).is_some();
                    let (width, stroke) = if self.selected.contains(&piece.id) {
                        (2.0_f32, Color32::WHITE)
                    } else if odd {
                        (1.0_f32, WARN)
                    } else {
                        (1.0_f32, color.gamma_multiply(0.5))
                    };
                    painter.rect_stroke(body, 0.0, Stroke::new(width, stroke));
                    if odd && x1 - x0 > 10.0 {
                        painter.text(Pos2::new(x0 + 2.0, top + 1.0), Align2::LEFT_TOP, "!", FontId::proportional(10.0), WARN);
                    }
                }
                // Lane name, over the left edge.
                let galley = ui.fonts(|f| f.layout_no_wrap(name.clone(), FontId::proportional(10.0), color));
                let label_w = (galley.size().x + 16.0).min(LABEL_WIDTH);
                let label = Rect::from_min_size(Pos2::new(rect.left() + 2.0, top + 3.0), Vec2::new(label_w, LANE_HEIGHT - 6.0));
                let selected = self.selected_group == Some(*gid);
                if selected {
                    painter.rect_stroke(lane.shrink(0.5), 0.0, Stroke::new(1.0_f32, SELECTED.gamma_multiply(0.6)));
                }
                painter.rect_filled(label, 0.0, Color32::from_rgba_unmultiplied(20, 22, 28, 220));
                painter.rect_filled(Rect::from_min_size(label.min, Vec2::new(3.0, label.height())), 0.0, color);
                if selected {
                    painter.rect_stroke(label, 0.0, Stroke::new(1.0_f32, SELECTED));
                }
                painter.with_clip_rect(label).galley(Pos2::new(label.left() + 7.0, label.center().y - galley.size().y / 2.0), galley, color);
            }
            // Playhead.
            let x = view.x(now);
            if x >= rect.left() && x <= rect.right() {
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.5_f32, Color32::WHITE));
            }

            // Mouse.
            let hit = |pos: Pos2, pieces: &[Piece]| -> Option<(u64, bool, bool)> {
                let row = lane_of(pos.y);
                let gid = *groups.get(usize::try_from(row).ok()?)?;
                let mut best = None;
                for piece in pieces.iter().filter(|p| p.group == gid) {
                    let (x0, x1) = (view.x(piece.start), view.x(piece.end));
                    let near_start = (pos.x - x0).abs() <= 5.0;
                    let near_end = (pos.x - x1).abs() <= 5.0;
                    if near_start || near_end || (pos.x >= x0 && pos.x <= x1) {
                        best = Some((piece.id, near_start && !near_end, near_end));
                        if near_start || near_end {
                            break;
                        }
                    }
                }
                best
            };
            let label_hit = |pos: Pos2| -> Option<u32> {
                let row = lane_of(pos.y);
                (pos.x < rect.left() + 2.0 + LABEL_WIDTH && row >= 0).then(|| groups.get(row as usize).copied()).flatten()
            };
            let modifiers = ui.input(|i| i.modifiers);
            let extend = modifiers.shift || modifiers.command;
            if let Some(pos) = response.hover_pos() {
                let on_label = pos.x < rect.left() + LABEL_WIDTH && lane_of(pos.y) >= 0;
                match hit(pos, &self.pieces) {
                    Some((_, true, _)) | Some((_, _, true)) if !on_label => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
                    _ => {}
                }
                let scroll = ui.input(|i| i.raw_scroll_delta);
                // With more lanes than fit, the wheel scrolls the lanes instead.
                let scrolls_lanes = groups.len() > LANES_SHOWN && !ui.input(|i| i.modifiers.shift);
                if scroll != Vec2::ZERO && !ui.input(|i| i.modifiers.ctrl) && !scrolls_lanes {
                    actions.push(Action::Wheel { x: pos.x, left: rect.left(), width: rect.width(), scroll });
                    // [Claude] 1.0.2: zooming the lanes must not also scroll the page.
                    ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
                }
            }
            // [Claude] 1.0.3: a drag on an edge resizes the piece; on a piece it
            // moves it (and the other selected pieces); on a name it moves the
            // whole speaker.
            if response.drag_started() {
                let origin = ui.input(|i| i.pointer.press_origin()).or_else(|| response.interact_pointer_pos());
                self.edge_drag = None;
                if let Some(pos) = origin {
                    if let Some(gid) = label_hit(pos) {
                        egui::DragAndDrop::set_payload(ui.ctx(), SpeakerDrag(gid));
                    } else {
                        match hit(pos, &self.pieces) {
                            Some((id, true, _)) => {
                                self.remember();
                                self.edge_drag = Some((id, true));
                            }
                            Some((id, _, true)) => {
                                self.remember();
                                self.edge_drag = Some((id, false));
                            }
                            Some((id, false, false)) => {
                                if !self.selected.contains(&id) {
                                    self.click_piece(id, extend);
                                }
                                egui::DragAndDrop::set_payload(ui.ctx(), PieceDrag(self.selected.clone()));
                            }
                            None => {}
                        }
                    }
                }
            }
            if response.dragged() {
                if let (Some((id, start_edge)), Some(pos)) = (self.edge_drag, response.interact_pointer_pos()) {
                    let t = view.t(pos.x).max(0.0);
                    if let Some(piece) = self.pieces.iter_mut().find(|p| p.id == id) {
                        if start_edge {
                            piece.start = t.min(piece.end - 0.1);
                        } else {
                            piece.end = t.max(piece.start + 0.1);
                        }
                    }
                }
            }
            if response.drag_stopped() {
                if let Some((id, _)) = self.edge_drag.take() {
                    if let Some(piece) = self.pieces.iter_mut().find(|p| p.id == id) {
                        piece.print = None;
                    }
                    self.edited = true;
                    self.start_prints(Some(vec![id]), s);
                }
            }
            // Something dragged over the lanes: show where it goes, and drop it.
            let pointer = ui.ctx().pointer_hover_pos();
            let released = ui.input(|i| i.pointer.any_released());
            let over_lane = pointer.filter(|p| rect.contains(*p)).and_then(|p| groups.get(usize::try_from(lane_of(p.y)).ok()?).copied().map(|g| (g, p)));
            if let Some(PieceDrag(ids)) = egui::DragAndDrop::payload::<PieceDrag>(ui.ctx()).as_deref() {
                let n = ids.len();
                drag_hint(ui, &format!("{n} piece{}: drop on a lane to move, or on a person to give", if n == 1 { "" } else { "s" }));
                if let Some((gid, _)) = over_lane {
                    let row = groups.iter().position(|g| *g == gid).unwrap_or(0);
                    let lane = Rect::from_min_size(Pos2::new(rect.left(), rect.top() + row as f32 * LANE_HEIGHT), Vec2::new(rect.width(), LANE_HEIGHT));
                    painter.rect_stroke(lane.shrink(1.0), 0.0, Stroke::new(1.5_f32, theme::accent()));
                    if released {
                        let ids = ids.clone();
                        if ids.iter().any(|id| self.pieces.iter().any(|p| p.id == *id && p.group != gid)) {
                            self.remember();
                            self.move_pieces(&ids, Some(gid));
                            self.selected = ids;
                        }
                        egui::DragAndDrop::clear_payload(ui.ctx());
                    }
                }
            }
            if let Some(SpeakerDrag(from)) = egui::DragAndDrop::payload::<SpeakerDrag>(ui.ctx()).as_deref().map(|d| SpeakerDrag(d.0)) {
                drag_hint(ui, &format!("{}: drop on a person to pair, or on another lane to merge", self.group_look(from, store).0));
                if let Some((gid, _)) = over_lane.filter(|(g, _)| *g != from) {
                    let row = groups.iter().position(|g| *g == gid).unwrap_or(0);
                    let lane = Rect::from_min_size(Pos2::new(rect.left(), rect.top() + row as f32 * LANE_HEIGHT), Vec2::new(rect.width(), LANE_HEIGHT));
                    painter.rect_stroke(lane.shrink(1.0), 0.0, Stroke::new(1.5_f32, theme::accent()));
                    if released {
                        self.remember();
                        self.merge(from, gid);
                        self.selected_group = Some(gid);
                        egui::DragAndDrop::clear_payload(ui.ctx());
                    }
                }
            }
            // Clicks: select (Shift/Ctrl: add), double-click: play or rename.
            if response.double_clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    if let Some(gid) = label_hit(pos) {
                        let name = self.group_look(gid, store).0;
                        self.renaming = Some((Rename::Speaker(gid), name));
                    } else if let Some((id, _, _)) = hit(pos, &self.pieces) {
                        if let Some(piece) = self.pieces.iter().find(|p| p.id == id) {
                            actions.push(Action::Play(piece.start, piece.end));
                        }
                    }
                }
            } else if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    if let Some(gid) = label_hit(pos) {
                        self.selected_group = if self.selected_group == Some(gid) { None } else { Some(gid) };
                        self.selected.clear();
                    } else if let Some((id, _, _)) = hit(pos, &self.pieces) {
                        self.click_piece(id, extend);
                        actions.push(Action::Seek(view.t(pos.x).max(0.0)));
                    } else {
                        if !extend {
                            self.selected.clear();
                            self.selected_group = None;
                        }
                        actions.push(Action::Seek(view.t(pos.x).max(0.0)));
                    }
                }
            }
            if response.secondary_clicked() {
                let pos = response.interact_pointer_pos();
                self.context_piece = pos.and_then(|pos| hit(pos, &self.pieces)).map(|h| h.0);
                self.context_time = pos.map(|p| view.t(p.x).max(0.0));
                if let Some(id) = self.context_piece {
                    if !self.selected.contains(&id) {
                        self.click_piece(id, false);
                    }
                }
            }
            let hover_text = response.hover_pos().and_then(|pos| hit(pos, &self.pieces)).and_then(|(id, _, _)| {
                let piece = self.pieces.iter().find(|p| p.id == id)?;
                let (name, _) = self.group_look(piece.group, store);
                let mut text = format!("{name} · {} – {} · {:.1} s", clock(piece.start), clock(piece.end), piece.end - piece.start);
                if let Some(score) = self.odd(piece) {
                    text.push_str(&format!("\n⚠ only {:.0}% like the rest of {name}: maybe someone else", score * 100.0));
                }
                text.push_str("\nClick: select (Shift/Ctrl: more) · Double-click: play · Drag: move to a lane or a person · Edges: adjust · C: cut at the playhead · Delete · 1–9: give to a person · Right-click: more");
                Some(text)
            });
            let response = match hover_text {
                Some(text) => response.on_hover_text(text),
                None => response.on_hover_text("Click: go there · Click a name: select the speaker · Double-click a name: rename · Drag a name onto a person: pair · Wheel: zoom (Shift: scroll)"),
            };
            if let Some(id) = self.context_piece {
                let cards: Vec<(usize, u64, String)> = store.cards.iter().enumerate().map(|(i, c)| (i + 1, c.id, c.name.clone())).collect();
                let targets: Vec<(u32, String)> = self.groups.iter().map(|g| (g.id, self.group_look(g.id, store).0)).collect();
                let at = self.context_time.unwrap_or(0.0);
                let can_cut = self.pieces.iter().any(|p| p.id == id && at > p.start + MIN_CUT && at < p.end - MIN_CUT);
                let count = self.selected.len().max(1);
                let many = if count > 1 { format!(" ({count} pieces)") } else { String::new() };
                let mut menu_actions: Vec<MenuChoice> = Vec::new();
                response.context_menu(|ui| {
                    if ui.button("Play").clicked() {
                        menu_actions.push(MenuChoice::Play);
                        ui.close_menu();
                    }
                    if ui.add_enabled(can_cut, egui::Button::new("✂ Cut here")).on_hover_text("Cut this piece in two where you right-clicked").clicked() {
                        menu_actions.push(MenuChoice::Cut(at));
                        ui.close_menu();
                    }
                    ui.menu_button(format!("Give to{many}"), |ui| {
                        for (number, card, name) in &cards {
                            let label = if *number <= 9 { format!("{number}  {name}") } else { name.clone() };
                            if ui.button(label).clicked() {
                                menu_actions.push(MenuChoice::Card(Some(*card)));
                                ui.close_menu();
                            }
                        }
                        if ui.button("New person").clicked() {
                            menu_actions.push(MenuChoice::Card(None));
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(format!("Move to lane{many}"), |ui| {
                        for (gid, name) in &targets {
                            if ui.button(name).clicked() {
                                menu_actions.push(MenuChoice::Move(Some(*gid)));
                                ui.close_menu();
                            }
                        }
                        if ui.button("New speaker").clicked() {
                            menu_actions.push(MenuChoice::Move(None));
                            ui.close_menu();
                        }
                    });
                    if ui.button("Rename speaker").clicked() {
                        menu_actions.push(MenuChoice::Rename);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button(format!("🗑 Delete{many}")).clicked() {
                        menu_actions.push(MenuChoice::Delete);
                        ui.close_menu();
                    }
                });
                for choice in menu_actions {
                    let ids = if self.selected.contains(&id) { self.selected.clone() } else { vec![id] };
                    match choice {
                        MenuChoice::Play => {
                            let mut ranges: Vec<(f64, f64)> = self.pieces.iter().filter(|p| ids.contains(&p.id)).map(|p| (p.start, p.end)).collect();
                            ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
                            actions.push(Action::PlayAll(ranges));
                        }
                        MenuChoice::Cut(at) => {
                            self.selected = vec![id];
                            self.cut(at, s);
                        }
                        MenuChoice::Move(to) => {
                            self.remember();
                            self.move_pieces(&ids, to);
                        }
                        MenuChoice::Card(card) => {
                            let card = match card {
                                Some(card) => card,
                                None => {
                                    let card = store.add_card(None, None);
                                    actions.push(Action::NewCard(card));
                                    actions.push(Action::Changed);
                                    card
                                }
                            };
                            actions.extend(self.assign(store, card, ids, s));
                        }
                        MenuChoice::Rename => {
                            if let Some(piece) = self.pieces.iter().find(|p| p.id == id) {
                                let gid = piece.group;
                                self.renaming = Some((Rename::Speaker(gid), self.group_look(gid, store).0));
                            }
                        }
                        MenuChoice::Delete => {
                            self.remember();
                            self.delete_pieces(&ids);
                        }
                    }
                }
            }
            // The speaker name being typed in place, over its lane label.
            if let Some((Rename::Speaker(gid), _)) = &self.renaming {
                let gid = *gid;
                if let Some(row) = groups.iter().position(|g| *g == gid) {
                    let top = rect.top() + row as f32 * LANE_HEIGHT;
                    let field = Rect::from_min_size(Pos2::new(rect.left() + 2.0, top + 2.0), Vec2::new(LABEL_WIDTH.max(140.0), LANE_HEIGHT - 4.0));
                    if let Some((_, text)) = &mut self.renaming {
                        let mut text_now = text.clone();
                        let done = controls::rename_box(ui, Some(field), &mut text_now);
                        *text = text_now.clone();
                        if let Some(keep) = done {
                            self.renaming = None;
                            if keep && self.rename_group(store, gid, &text_now) {
                                actions.push(Action::Changed);
                            }
                        }
                    }
                }
            }
        });
        actions
    }

    // ---------------------------------------------------------------- badges

    /// Wave badges on the video for whoever is talking at "now".
    pub fn badges(&self, ui: &egui::Ui, video: Rect, now: f64, store: &Store, s: &FindSettings) {
        if self.pieces.is_empty() {
            return;
        }
        let mut talking: Vec<u32> = Vec::new();
        for piece in &self.pieces {
            if now >= piece.start && now < piece.end && !talking.contains(&piece.group) {
                talking.push(piece.group);
            }
        }
        if talking.is_empty() {
            return;
        }
        let levels = if s.isolate && !self.voice_levels.is_empty() { &self.voice_levels } else { &self.levels };
        let level_at = |t: f64| -> f32 {
            let i = (t.max(0.0) * 100.0) as usize;
            levels.get(i).copied().unwrap_or(0.0)
        };
        let painter = ui.painter_at(video);
        let overlap = talking.len() >= 2;
        for (row, gid) in talking.iter().enumerate() {
            let (name, color) = self.group_look(*gid, store);
            let font = FontId::proportional(12.0);
            let galley = ui.fonts(|f| f.layout_no_wrap(name, font, color));
            let width = galley.size().x + 52.0;
            let badge = Rect::from_min_size(video.left_top() + Vec2::new(10.0, 10.0 + row as f32 * 28.0), Vec2::new(width, 22.0));
            painter.rect_filled(badge, 0.0, Color32::from_rgba_unmultiplied(18, 20, 26, 215));
            painter.rect_filled(Rect::from_min_size(badge.min, Vec2::new(3.0, badge.height())), 0.0, color);
            // Five bars that move with the voice.
            for k in 0..5 {
                let level = level_at(now - 0.08 + k as f64 * 0.04);
                let h = (level * 30.0).clamp(0.12, 1.0) * 7.0;
                let x = badge.left() + 10.0 + k as f32 * 5.0;
                painter.line_segment([Pos2::new(x, badge.center().y - h), Pos2::new(x, badge.center().y + h)], Stroke::new(2.5_f32, color));
            }
            painter.galley(Pos2::new(badge.left() + 40.0, badge.center().y - galley.size().y / 2.0), galley, color);
            if overlap {
                painter.rect_stroke(badge, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.6)));
            }
        }
    }

    // ---------------------------------------------------------------- map

    fn map_points(&mut self) -> Vec<(u64, [f32; 2])> {
        let with_prints = self.pieces.iter().filter(|p| p.print.is_some()).count();
        if self.map_cache.0 != self.prints_generation || self.map_cache.1 != with_prints {
            let ids: Vec<u64> = self.pieces.iter().filter(|p| p.print.is_some()).map(|p| p.id).collect();
            let prints: Vec<Vec<f32>> = self.pieces.iter().filter_map(|p| p.print.clone()).collect();
            let points = diarize::map_points(&prints);
            self.map_cache = (self.prints_generation, with_prints, ids.into_iter().zip(points).collect());
        }
        self.map_cache.2.clone()
    }

    /// The voice map tab.
    pub fn map(&mut self, ui: &mut egui::Ui, store: &mut Store, s: &FindSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        controls::section_title(ui, "Voice map");
        if self.pieces.is_empty() {
            ui.label(RichText::new("Press Find speakers (Media, under the timeline, or the Speakers tab) first. Every piece then shows up here as a dot; pieces that sound alike sit close together.").size(11.0).color(theme::muted()));
            return actions;
        }
        let points = self.map_points();
        if points.is_empty() {
            ui.label(RichText::new("Making each piece's voiceprint…").size(11.0).color(theme::muted()));
            ctx_repaint(ui);
            return actions;
        }
        ui.label(RichText::new("Each dot is a piece, coloured by speaker. Two colours mixed together: probably one person, or two very alike voices. A dot far from its colour: probably given to the wrong speaker. Drag to circle dots, click one to hear it.").size(10.0).color(theme::muted()));
        // [Claude] 1.0.3: the map grows with its panel.
        let size = ui.available_width().min((ui.available_height() - 60.0).max(240.0)).min(900.0).max(120.0);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(size, size), Sense::click_and_drag());
        self.map_rect = rect;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::field_fill());
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, Color32::from_gray(60)));
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for (_, p) in &points {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0e-6);
        let inner = rect.shrink(10.0);
        let place = |p: [f32; 2]| -> Pos2 {
            Pos2::new(
                inner.left() + ((p[0] - (lo[0] + hi[0]) / 2.0) / span + 0.5) * inner.width(),
                inner.top() + ((p[1] - (lo[1] + hi[1]) / 2.0) / span + 0.5) * inner.height(),
            )
        };
        let mut screen: Vec<(u64, Pos2)> = Vec::with_capacity(points.len());
        for (id, p) in &points {
            screen.push((*id, place(*p)));
        }
        for (id, pos) in &screen {
            let Some(piece) = self.pieces.iter().find(|p| p.id == *id) else { continue };
            let (_, color) = self.group_look(piece.group, store);
            painter.circle_filled(*pos, 3.5, color);
            if self.selected.contains(id) {
                painter.circle_stroke(*pos, 5.5, Stroke::new(1.5_f32, Color32::WHITE));
            } else if self.odd(piece).is_some() {
                painter.circle_stroke(*pos, 5.5, Stroke::new(1.0_f32, WARN));
            }
        }
        if self.lasso.len() >= 2 {
            painter.add(egui::Shape::closed_line(self.lasso.clone(), Stroke::new(1.0_f32, SELECTED)));
        }
        let nearest = |pos: Pos2| screen.iter().map(|(id, p)| (*id, p.distance(pos))).filter(|(_, d)| *d <= 7.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id);
        if response.drag_started() {
            self.lasso.clear();
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                if self.lasso.last().is_none_or(|last| last.distance(pos) > 3.0) {
                    self.lasso.push(pos);
                }
            }
        }
        if response.drag_stopped() {
            let lasso = std::mem::take(&mut self.lasso);
            if lasso.len() >= 3 {
                self.selected = screen.iter().filter(|(_, p)| inside(&lasso, *p)).map(|(id, _)| *id).collect();
                self.selected_group = None;
            }
        }
        if response.clicked() {
            match response.interact_pointer_pos().and_then(nearest) {
                Some(id) => {
                    let extend = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                    self.click_piece(id, extend);
                    if let Some(piece) = self.pieces.iter().find(|p| p.id == id) {
                        actions.push(Action::Play(piece.start, piece.end));
                    }
                }
                None => self.selected.clear(),
            }
        }
        if let Some(id) = response.hover_pos().and_then(nearest) {
            if let Some(piece) = self.pieces.iter().find(|p| p.id == id) {
                let (name, _) = self.group_look(piece.group, store);
                response.on_hover_text(format!("{name} · {} – {}", clock(piece.start), clock(piece.end)));
            }
        }
        // Speakers legend.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for group in &self.groups {
                let (name, color) = self.group_look(group.id, store);
                ui.label(RichText::new(format!("● {name}")).size(10.0).color(color));
            }
        });
        if !self.selected.is_empty() {
            controls::section_divider(ui);
            let selected = self.selected.clone();
            ui.label(RichText::new(format!("{} piece{} selected", selected.len(), if selected.len() == 1 { "" } else { "s" })).size(11.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let targets: Vec<(u32, String)> = self.groups.iter().map(|g| (g.id, self.group_look(g.id, store).0)).collect();
                ui.menu_button("Give to ▾", |ui| {
                    let cards: Vec<(usize, u64, String)> = store.cards.iter().enumerate().map(|(i, c)| (i + 1, c.id, c.name.clone())).collect();
                    for (number, card, name) in cards {
                        let label = if number <= 9 { format!("{number}  {name}") } else { name };
                        if ui.button(label).clicked() {
                            actions.extend(self.assign(store, card, selected.clone(), s));
                            ui.close_menu();
                        }
                    }
                    if ui.button("New person").clicked() {
                        let card = store.add_card(None, None);
                        actions.push(Action::NewCard(card));
                        actions.push(Action::Changed);
                        actions.extend(self.assign(store, card, selected.clone(), s));
                        ui.close_menu();
                    }
                });
                ui.menu_button("Move to lane ▾", |ui| {
                    for (gid, name) in &targets {
                        if ui.button(name).clicked() {
                            self.remember();
                            self.move_pieces(&selected, Some(*gid));
                            ui.close_menu();
                        }
                    }
                    if ui.button("New speaker").clicked() {
                        self.remember();
                        self.move_pieces(&selected, None);
                        ui.close_menu();
                    }
                });
                if ui.button("🗑 Delete").on_hover_text("Delete these pieces. Ctrl+Z brings them back.").clicked() {
                    self.remember();
                    self.delete_pieces(&selected);
                }
                if ui.button("Play").clicked() {
                    let mut ranges: Vec<(f64, f64)> = self.pieces.iter().filter(|p| selected.contains(&p.id)).map(|p| (p.start, p.end)).collect();
                    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
                    actions.push(Action::PlayAll(ranges));
                }
                if ui.button("Clear").clicked() {
                    self.selected.clear();
                }
            });
        }
        actions
    }
}

enum MenuChoice {
    Play,
    Cut(f64),
    Move(Option<u32>),
    Card(Option<u64>),
    Rename,
    Delete,
}

const GOOD_HINT: Color32 = Color32::from_rgb(145, 190, 150);

/// [Claude] 1.0.3: a note by the mouse while something is dragged.
pub fn drag_hint(ui: &egui::Ui, text: &str) {
    if let Some(pt) = ui.ctx().pointer_interact_pos() {
        egui::Area::new(egui::Id::new("salin_drag_hint")).order(egui::Order::Tooltip).fixed_pos(pt + Vec2::new(14.0, 8.0)).interactable(false).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(text).size(11.0).color(theme::accent()));
            });
        });
    }
}

fn ctx_repaint(ui: &egui::Ui) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

/// Point in polygon (even-odd rule).
fn inside(polygon: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_letters() {
        assert_eq!(letter(0), "A");
        assert_eq!(letter(25), "Z");
        assert_eq!(letter(26), "AA");
        assert_eq!(letter(27), "AB");
    }

    #[test]
    fn lasso_contains_points() {
        let square = [Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(10.0, 10.0), Pos2::new(0.0, 10.0)];
        assert!(inside(&square, Pos2::new(5.0, 5.0)));
        assert!(!inside(&square, Pos2::new(15.0, 5.0)));
    }

    #[test]
    fn preview_wav_is_valid() {
        let path = std::env::temp_dir().join(format!("salin-preview-test-{}.wav", std::process::id()));
        write_wav(&path, &[0.5, -0.5, 0.0]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(bytes.len(), 44 + 6);
        let _ = std::fs::remove_file(&path);
    }

    fn finder_with_speakers() -> SpeakerFinder {
        let dir = std::env::temp_dir().join(format!("salin-finder-test-{}", std::process::id()));
        let mut f = SpeakerFinder::new(dir.clone(), Arc::new(Mutex::new(None)), dir.join("models").join("none.onnx"));
        let print = |d: usize| {
            let mut v = vec![0.0_f32; voiceprint::EMBEDDING_SIZE];
            v[d] = 1.0;
            v
        };
        f.groups = vec![
            Group { id: 1, label: "Speaker A".into(), color: LANE_COLOURS[0], centroid: print(0), card: None },
            Group { id: 2, label: "Speaker B".into(), color: LANE_COLOURS[1], centroid: print(1), card: None },
        ];
        f.pieces = vec![
            Piece { id: 1, start: 0.0, end: 2.0, group: 1, print: Some(print(0)) },
            Piece { id: 2, start: 3.0, end: 5.0, group: 2, print: Some(print(1)) },
            Piece { id: 3, start: 6.0, end: 8.0, group: 1, print: Some(print(0)) },
        ];
        f.next_group = 3;
        f
    }

    #[test]
    fn merge_and_move_keep_the_lanes_tidy() {
        let mut f = finder_with_speakers();
        f.move_pieces(&[2], Some(1));
        assert_eq!(f.groups.len(), 1, "an empty speaker goes away");
        assert!(f.edited);
        let mut f = finder_with_speakers();
        f.move_pieces(&[3], None);
        assert_eq!(f.groups.len(), 3);
        assert_eq!(f.groups[2].label, "Speaker C");
        let mut f = finder_with_speakers();
        f.merge(2, 1);
        assert_eq!(f.groups.len(), 1);
        assert!(f.pieces.iter().all(|p| p.group == 1));
    }

    /// [Claude] 1.0.3: cut, delete and Ctrl+Z.
    #[test]
    fn cut_delete_and_undo() {
        let mut f = finder_with_speakers();
        let s = FindSettings::default();
        f.selected = vec![1];
        assert_eq!(f.cut_targets(1.0), vec![1]);
        assert!(f.cut_targets(0.05).is_empty(), "too close to the edge");
        assert_eq!(f.cut(1.0, &s), 1);
        assert_eq!(f.pieces.len(), 4);
        assert_eq!(f.selected.len(), 2, "both halves are selected");
        let halves: Vec<(f64, f64)> = f.pieces.iter().filter(|p| f.selected.contains(&p.id)).map(|p| (p.start, p.end)).collect();
        assert_eq!(halves, vec![(0.0, 1.0), (1.0, 2.0)]);
        // With nothing selected, the cut goes through every piece under the playhead.
        f.selected.clear();
        assert_eq!(f.cut_targets(4.0), vec![2]);
        f.selected = vec![2];
        assert_eq!(f.delete_chosen(), 1);
        assert_eq!(f.pieces.len(), 3);
        assert_eq!(f.groups.len(), 1, "Speaker B had no pieces left");
        for expected in [4, 3] {
            match f.undo.pop() {
                Some(Undo::Lanes { pieces, groups }) => f.restore_lanes(pieces, groups, &s),
                _ => panic!("expected a lanes step"),
            }
            assert_eq!(f.pieces.len(), expected);
        }
        assert_eq!(f.groups.len(), 2);
    }

    /// [Claude] 1.0.3: giving pieces to a person and pairing a speaker.
    #[test]
    fn assign_and_pair() {
        let mut f = finder_with_speakers();
        let s = FindSettings::default();
        let mut store = Store::default();
        let ana = store.add_card(Some("Ana".to_owned()), None);
        // All of Speaker B's pieces: the lane itself is paired.
        let actions = f.assign(&mut store, ana, vec![2], &s);
        assert_eq!(f.group(2).and_then(|g| g.card), Some(ana));
        assert!(actions.iter().any(|a| matches!(a, Action::Note(_))), "no voiceprint model: a note says so");
        // One of Speaker A's two pieces: it moves to Ana's lane.
        f.assign(&mut store, ana, vec![3], &s);
        assert_eq!(f.pieces.iter().find(|p| p.id == 3).unwrap().group, 2);
        assert_eq!(f.pieces.iter().find(|p| p.id == 1).unwrap().group, 1);
        // Pairing Speaker A with Ana joins it to her lane.
        f.pair(&mut store, 1, ana, &s);
        assert_eq!(f.groups.len(), 1);
        assert!(f.pieces.iter().all(|p| p.group == 2));
        // A paired speaker's name is the card's: renaming it renames the card.
        assert!(f.rename_group(&mut store, 2, "Ana Lee"));
        assert_eq!(store.card(ana).unwrap().name, "Ana Lee");
        assert!(matches!(f.undo.last(), Some(Undo::CardName { name, .. }) if name == "Ana"));
    }

    /// Runs one frame of a panel off screen with these input events.
    fn frame(ctx: &egui::Context, time: f64, events: Vec<egui::Event>, mut draw: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui));
        });
    }

    fn press(pos: Pos2, pressed: bool, button: egui::PointerButton) -> egui::Event {
        egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() }
    }

    #[test]
    fn lanes_play_and_edit_pieces_headless() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut f = finder_with_speakers();
        f.levels = vec![0.2; 1000];
        let mut store = Store::default();
        let s = FindSettings::default();
        let view = View { left: 0.0, width: 900.0, start: 0.0, len: 10.0 };
        let mut got = Vec::new();
        let mut t = 0.0;
        let mut step = |f: &mut SpeakerFinder, store: &mut Store, events: Vec<egui::Event>, got: &mut Vec<Action>| {
            t += 0.05;
            frame(&ctx, t, events, |ui| got.extend(f.lanes(ui, View { width: ui.available_width(), ..view }, 1.0, store, &s)));
        };
        step(&mut f, &mut store, vec![], &mut got);
        let rect = f.lanes_rect;
        assert!(rect.width() > 100.0 && rect.height() >= 2.0 * LANE_HEIGHT, "{rect:?}");
        let v = View { left: rect.left(), width: rect.width(), start: 0.0, len: 10.0 };
        // Click the middle of Speaker A's first piece (0–2 s, lane 0): it plays.
        let at = Pos2::new(v.x(1.5), rect.top() + LANE_HEIGHT * 0.5);
        step(&mut f, &mut store, vec![egui::Event::PointerMoved(at)], &mut got);
        step(&mut f, &mut store, vec![press(at, true, egui::PointerButton::Primary)], &mut got);
        step(&mut f, &mut store, vec![press(at, false, egui::PointerButton::Primary)], &mut got);
        assert!(got.iter().any(|a| matches!(a, Action::Seek(t) if (*t - 1.5).abs() < 0.05)), "clicking a piece moves the playhead there");
        assert_eq!(f.selected, vec![1], "and selects it");
        // Double-click plays it.
        step(&mut f, &mut store, vec![press(at, true, egui::PointerButton::Primary)], &mut got);
        step(&mut f, &mut store, vec![press(at, false, egui::PointerButton::Primary)], &mut got);
        assert!(got.iter().any(|a| matches!(a, Action::Play(s, e) if *s == 0.0 && *e == 2.0)), "double-clicking a piece plays it");
        // Drag the start edge of Speaker B's piece (3–5 s, lane 1) to the right.
        let edge = Pos2::new(v.x(3.0), rect.top() + LANE_HEIGHT * 1.5);
        step(&mut f, &mut store, vec![egui::Event::PointerMoved(edge)], &mut got);
        step(&mut f, &mut store, vec![press(edge, true, egui::PointerButton::Primary)], &mut got);
        for k in 1..=6 {
            step(&mut f, &mut store, vec![egui::Event::PointerMoved(edge + Vec2::new(k as f32 * 8.0, 0.0))], &mut got);
        }
        let end = edge + Vec2::new(48.0, 0.0);
        step(&mut f, &mut store, vec![press(end, false, egui::PointerButton::Primary)], &mut got);
        let piece = f.pieces.iter().find(|p| p.id == 2).unwrap();
        assert!(piece.start > 3.2 && piece.start < 3.8, "start moved to {}", piece.start);
        assert!(f.edited);
        // Right-click opens the piece menu without panicking.
        let b = Pos2::new(v.x(7.0), rect.top() + LANE_HEIGHT * 0.5);
        step(&mut f, &mut store, vec![egui::Event::PointerMoved(b), press(b, true, egui::PointerButton::Secondary)], &mut got);
        step(&mut f, &mut store, vec![press(b, false, egui::PointerButton::Secondary)], &mut got);
        step(&mut f, &mut store, vec![], &mut got);
        assert_eq!(f.context_piece, Some(3));
    }

    /// [Claude] 1.0.3: dragging a piece onto another lane moves it there.
    #[test]
    fn drag_piece_to_another_lane_headless() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut f = finder_with_speakers();
        f.levels = vec![0.2; 1000];
        let mut store = Store::default();
        let s = FindSettings::default();
        let view = View { left: 0.0, width: 900.0, start: 0.0, len: 10.0 };
        let mut t = 0.0;
        let mut step = |f: &mut SpeakerFinder, store: &mut Store, events: Vec<egui::Event>| {
            t += 0.05;
            frame(&ctx, t, events, |ui| {
                let _ = f.lanes(ui, View { width: ui.available_width(), ..view }, 9.5, store, &s);
            });
        };
        step(&mut f, &mut store, vec![]);
        let rect = f.lanes_rect;
        let v = View { left: rect.left(), width: rect.width(), start: 0.0, len: 10.0 };
        // Piece 3 (6–8 s) is on Speaker A's lane (lane 0); drag it down to lane 1.
        let from = Pos2::new(v.x(7.0), rect.top() + LANE_HEIGHT * 0.5);
        step(&mut f, &mut store, vec![egui::Event::PointerMoved(from)]);
        step(&mut f, &mut store, vec![press(from, true, egui::PointerButton::Primary)]);
        for k in 1..=8 {
            step(&mut f, &mut store, vec![egui::Event::PointerMoved(from + Vec2::new(0.0, LANE_HEIGHT * k as f32 / 8.0))]);
        }
        let to = from + Vec2::new(0.0, LANE_HEIGHT);
        step(&mut f, &mut store, vec![press(to, false, egui::PointerButton::Primary)]);
        step(&mut f, &mut store, vec![]);
        assert_eq!(f.pieces.iter().find(|p| p.id == 3).unwrap().group, 2, "the piece moved to Speaker B");
        assert!(matches!(f.undo.last(), Some(Undo::Lanes { .. })), "and Ctrl+Z can take it back");
    }

    #[test]
    fn map_lasso_selects_dots_headless() {
        let ctx = egui::Context::default();
        let mut f = finder_with_speakers();
        let mut store = Store::default();
        let s = FindSettings::default();
        let mut t = 0.0;
        let mut run = |f: &mut SpeakerFinder, store: &mut Store, events: Vec<egui::Event>| {
            t += 0.05;
            frame(&ctx, t, events, |ui| {
                let _ = f.map(ui, store, &s);
            });
        };
        run(&mut f, &mut store, vec![]);
        let r = f.map_rect;
        assert!(r.width() > 100.0, "{r:?}");
        let corners = [r.left_top() + Vec2::splat(2.0), r.right_top() + Vec2::new(-2.0, 2.0), r.right_bottom() - Vec2::splat(2.0), r.left_bottom() + Vec2::new(2.0, -2.0), r.left_top() + Vec2::new(2.0, 4.0)];
        run(&mut f, &mut store, vec![egui::Event::PointerMoved(corners[0])]);
        run(&mut f, &mut store, vec![press(corners[0], true, egui::PointerButton::Primary)]);
        for c in &corners[1..] {
            for k in 1..=4 {
                let from = f.lasso.last().copied().unwrap_or(corners[0]);
                run(&mut f, &mut store, vec![egui::Event::PointerMoved(from + (*c - from) * (k as f32 / 4.0))]);
            }
        }
        run(&mut f, &mut store, vec![press(*corners.last().unwrap(), false, egui::PointerButton::Primary)]);
        assert_eq!(f.selected.len(), 3, "every dot inside the circle is selected");
        run(&mut f, &mut store, vec![]);
    }

    /// Real file, real models, the finder's own background jobs: read the
    /// sound, clean the voices, find speakers, make the pieces' voiceprints.
    /// SALIN_TEST_MEDIA = a video, SALIN_ISOLATION_DIR = the models folder.
    /// Run with -- --ignored --nocapture.
    #[test]
    #[ignore]
    fn real_file_end_to_end() {
        let media = PathBuf::from(std::env::var("SALIN_TEST_MEDIA").unwrap());
        let models = PathBuf::from(std::env::var("SALIN_ISOLATION_DIR").unwrap());
        let dir = std::env::temp_dir().join(format!("salin-finder-real-{}", std::process::id()));
        let started = std::time::Instant::now();
        let samples = crate::video_player::decode_audio(&media, &dir.join("reading.wav"), &AtomicBool::new(false), &mut |_| {}).unwrap();
        let seconds = samples.len() as f64 / SAMPLE_RATE as f64;
        println!("read {seconds:.1} s of sound in {:?}", started.elapsed());
        let mut f = SpeakerFinder::new(dir.clone(), Arc::new(Mutex::new(None)), models.join(model::VOICEPRINT.file));
        let mut store = Store::default();
        let s = FindSettings::default();
        assert!(f.segmentation_ready() && f.isolation_ready());
        let wait = |f: &mut SpeakerFinder, store: &mut Store, done: &dyn Fn(&SpeakerFinder) -> bool| {
            let t = std::time::Instant::now();
            while !done(f) {
                for a in f.poll(store, &s) {
                    if let Action::Problem(p) = a {
                        panic!("{p}");
                    }
                }
                thread::sleep(std::time::Duration::from_millis(50));
                assert!(t.elapsed().as_secs() < 900, "timed out");
            }
            t.elapsed()
        };
        f.media_opened(Arc::new(samples), &s);
        let took = wait(&mut f, &mut store, &|f| f.voices.is_some());
        println!("voices cleaned in {took:?} ({:.3}x real time)", took.as_secs_f64() / seconds);
        let _ = f.start_find(&s);
        let took = wait(&mut f, &mut store, &|f| f.finding.is_none() && f.analysis.is_some());
        println!("speakers found in {took:?} ({:.3}x real time): {}", took.as_secs_f64() / seconds, f.summary());
        let took = wait(&mut f, &mut store, &|f| f.prints_busy.is_none() && f.prints_due.is_none());
        println!("piece voiceprints made in {took:?}: {} of {} pieces", f.pieces.iter().filter(|p| p.print.is_some()).count(), f.pieces.len());
        for g in &f.groups {
            let pieces: Vec<&Piece> = f.pieces.iter().filter(|p| p.group == g.id).collect();
            let speech: f64 = pieces.iter().map(|p| p.end - p.start).sum();
            let odd = pieces.iter().filter(|p| f.odd(p).is_some()).count();
            println!("  {}: {} pieces, {speech:.1} s, {odd} odd", g.label, pieces.len());
        }
        for (a, b, score) in f.links(s.link_at) {
            println!("  same voice? {a} <-> {b} {:.0}%", score * 100.0);
        }
        // Grouping settings apply straight away.
        let mut fixed = s.clone();
        fixed.speakers = 2;
        let t = std::time::Instant::now();
        let _ = f.poll(&mut store, &fixed);
        println!("regrouped as 2 speakers in {:?}: {}", t.elapsed(), f.summary());
        f.media_closed();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn links_and_odd_pieces() {
        let mut f = finder_with_speakers();
        assert!(f.links(0.6).is_empty());
        f.groups[1].centroid = f.groups[0].centroid.clone();
        assert_eq!(f.links(0.6).len(), 1);
        let mut f = finder_with_speakers();
        f.pieces.push(Piece { id: 4, start: 9.0, end: 10.0, group: 1, print: f.pieces[1].print.clone() });
        let odd = f.pieces.iter().filter(|p| f.odd(p).is_some()).map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(odd, vec![4]);
    }
}
