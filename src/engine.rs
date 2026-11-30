use crate::events::{MusicSwitch, TranscriptEntry, TranslationMode, UiEvent};
use crate::music::{self, History, Label, MusicDetector, SongTracker, VocalStream};
use crate::songs::Library;
use crate::voiceid::{Matcher, SpeakerLabel};
use crate::isolation::{self, VoiceIsolator};
use crate::model;
use crate::vad::{self, SileroVad};
use crate::voiceprint::{self, VoiceprintModel};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, get_lang_str, get_lang_str_full};

pub const SAMPLE_RATE: usize = 16_000;
/// 20 ms analysis frames for the speech/pause detector.
const FRAME: usize = SAMPLE_RATE / 50;
/// Audio kept before the first speech frame so word onsets are not clipped.
const PRE_ROLL: usize = SAMPLE_RATE * 3 / 10;
/// A pause this long ends a phrase and sends it to Whisper.
const PAUSE_TO_COMMIT: usize = SAMPLE_RATE * 5 / 10;
/// Phrases are cut at the quietest point once they reach this length, so
/// continuous speech or speech over music still appears every few seconds.
const MAX_PHRASE: usize = SAMPLE_RATE * 7;
/// Where to look for the quietest cut point when a phrase reaches MAX_PHRASE.
const CUT_SEARCH: usize = SAMPLE_RATE * 2;
/// Very short bursts (clicks, notification blips) are ignored.
const MIN_SPEECH: usize = SAMPLE_RATE * 3 / 10;
/// Shortest phrase passed to Whisper. Shorter phrases are padded with silence.
const MIN_WHISPER_AUDIO: usize = SAMPLE_RATE + SAMPLE_RATE / 10;
/// When more than this much finished audio is waiting, the oldest phrases are
/// skipped so the subtitles stay close to what is playing now.
const MAX_BACKLOG: usize = SAMPLE_RATE * 12;
/// Re-check the spoken language this often in Automatic mode.
const LANGUAGE_REFRESH: Duration = Duration::from_secs(30);
/// [Claude] 1.0.5: the live (unfinished) line is refreshed as often as the
/// PC allows: at least this far apart, and never more often than twice the
/// time the last refresh took.
const PARTIAL_MIN_INTERVAL: Duration = Duration::from_millis(500);
const PARTIAL_MIN_AUDIO: usize = SAMPLE_RATE;
/// Live lines are made only while finished lines take less than this share
/// of real time, so they never hold up the finished text.
const PARTIAL_SPEED_LIMIT: f32 = 0.6;
/// [Claude] 1.0.5: beam search width for finished lines on the GPU (Whisper's
/// own default for best quality). The CPU build keeps greedy decoding.
const BEAM_SIZE: i32 = 5;

pub(crate) struct Phrase {
    pub(crate) samples: Vec<f32>,
    pub(crate) start_sample: u64,
}

/// [Claude] 1.0.5: what decides whether a frame is speech.
enum Detector {
    /// The loudness level against the background (before 1.0.5, and when the
    /// speech detector cannot be used).
    Loudness { noise_floor: f32 },
    /// Silero VAD; `speaking` gives it a lower bar to keep speech going.
    Silero { vad: Box<SileroVad>, speaking: bool },
}

/// Splits the continuous PC audio into phrases at natural pauses.
pub(crate) struct PhraseSplitter {
    current: Vec<f32>,
    current_start: u64,
    position: u64,
    frame: Vec<f32>,
    frame_len: usize,
    in_speech: bool,
    speech_samples: usize,
    pause_samples: usize,
    detector: Detector,
    /// [Claude] 1.0.5: the speech detector failed with this message and the
    /// loudness level took over; the worker reports it once.
    pub(crate) detector_failed: Option<String>,
}

impl PhraseSplitter {
    /// Loudness detection only.
    pub(crate) fn new() -> Self {
        Self::with_detector(Detector::Loudness { noise_floor: 0.01 }, FRAME)
    }

    /// [Claude] 1.0.5: Silero VAD decides what is speech.
    pub(crate) fn with_vad(vad: SileroVad) -> Self {
        Self::with_detector(Detector::Silero { vad: Box::new(vad), speaking: false }, vad::CHUNK)
    }

    fn with_detector(detector: Detector, frame_len: usize) -> Self {
        Self {
            current: Vec::with_capacity(MAX_PHRASE + SAMPLE_RATE),
            current_start: 0,
            position: 0,
            frame: Vec::with_capacity(frame_len),
            frame_len,
            in_speech: false,
            speech_samples: 0,
            pause_samples: 0,
            detector,
            detector_failed: None,
        }
    }

    /// [Claude] 1.0.6: for the singing (the voices taken out of the music):
    /// the speech detector when it can be loaded, else loudness.
    fn for_lyrics(vad: Option<SileroVad>) -> Self {
        match vad {
            Some(vad) => Self::with_vad(vad),
            None => Self::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn uses_vad(&self) -> bool {
        matches!(self.detector, Detector::Silero { .. })
    }

    pub(crate) fn push(&mut self, block: &[f32], out: &mut VecDeque<Phrase>) {
        for &sample in block {
            self.frame.push(sample);
            if self.frame.len() == self.frame_len {
                let frame = std::mem::take(&mut self.frame);
                self.push_frame(&frame, out);
                self.frame = frame;
                self.frame.clear();
            }
        }
    }

    fn is_speech(&mut self, frame: &[f32]) -> bool {
        match &mut self.detector {
            Detector::Loudness { noise_floor } => {
                let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
                // Track the background level: fall quickly, rise slowly.
                if rms < *noise_floor {
                    *noise_floor = *noise_floor * 0.9 + rms * 0.1;
                } else {
                    *noise_floor = *noise_floor * 0.999 + rms * 0.001;
                }
                // Never let steady loud audio (music, a busy scene) become the
                // "silence" level, or speech over it would be thrown away.
                *noise_floor = noise_floor.min(0.015);
                let threshold = (*noise_floor * 2.2).max(0.003);
                rms > threshold
            }
            Detector::Silero { vad, speaking } => match vad.probability(frame) {
                Ok(probability) => {
                    *speaking = probability > if *speaking { vad::KEEP_THRESHOLD } else { vad::START_THRESHOLD };
                    *speaking
                }
                Err(error) => {
                    // Keep listening with the loudness level from here on.
                    self.detector_failed = Some(error);
                    self.detector = Detector::Loudness { noise_floor: 0.01 };
                    self.frame_len = FRAME;
                    true
                }
            },
        }
    }

    fn push_frame(&mut self, frame: &[f32], out: &mut VecDeque<Phrase>) {
        let is_speech = self.is_speech(frame);

        if self.current.is_empty() {
            self.current_start = self.position;
        }
        self.current.extend_from_slice(frame);
        self.position += frame.len() as u64;

        if !self.in_speech {
            if is_speech {
                self.in_speech = true;
                self.speech_samples = frame.len();
                self.pause_samples = 0;
            } else if self.current.len() > PRE_ROLL {
                let excess = self.current.len() - PRE_ROLL;
                self.current.drain(..excess);
                self.current_start += excess as u64;
            }
            return;
        }

        if is_speech {
            self.speech_samples += frame.len();
            self.pause_samples = 0;
        } else {
            self.pause_samples += frame.len();
        }

        if self.pause_samples >= PAUSE_TO_COMMIT {
            if self.speech_samples >= MIN_SPEECH {
                self.emit_all(out);
            } else {
                self.reset_to_pre_roll();
            }
            return;
        }

        if self.current.len() >= MAX_PHRASE {
            self.emit_at_quietest_point(out);
        }
    }

    fn emit_all(&mut self, out: &mut VecDeque<Phrase>) {
        let samples = std::mem::take(&mut self.current);
        out.push_back(Phrase { samples, start_sample: self.current_start });
        self.current_start = self.position;
        self.in_speech = false;
        self.speech_samples = 0;
        self.pause_samples = 0;
    }

    fn reset_to_pre_roll(&mut self) {
        self.in_speech = false;
        self.speech_samples = 0;
        self.pause_samples = 0;
        if self.current.len() > PRE_ROLL {
            let excess = self.current.len() - PRE_ROLL;
            self.current.drain(..excess);
            self.current_start += excess as u64;
        }
    }

    fn emit_at_quietest_point(&mut self, out: &mut VecDeque<Phrase>) {
        let len = self.current.len();
        let search_from = len.saturating_sub(CUT_SEARCH).max(SAMPLE_RATE * 2);
        let window = SAMPLE_RATE / 10;
        let mut best_cut = len;
        let mut best_energy = f32::MAX;
        let mut index = search_from;
        while index + window <= len {
            let energy: f32 = self.current[index..index + window].iter().map(|s| s * s).sum();
            if energy < best_energy {
                best_energy = energy;
                best_cut = index + window / 2;
            }
            index += window / 2;
        }
        let rest = self.current.split_off(best_cut);
        let samples = std::mem::replace(&mut self.current, rest);
        let start = self.current_start;
        self.current_start = start + samples.len() as u64;
        out.push_back(Phrase { samples, start_sample: start });
        // Still speaking: keep the remainder as the start of the next phrase.
        self.speech_samples = self.current.len();
        self.pause_samples = 0;
    }

    fn in_progress(&self) -> Option<&[f32]> {
        (self.in_speech && self.current.len() >= PARTIAL_MIN_AUDIO).then_some(self.current.as_slice())
    }

    pub(crate) fn flush(&mut self, out: &mut VecDeque<Phrase>) {
        if self.in_speech && self.speech_samples >= MIN_SPEECH {
            self.emit_all(out);
        }
    }
}

pub(crate) struct LanguageCache {
    code: Option<String>,
    checked_at: Option<Instant>,
    /// Manual mode: the chosen language never needs re-detection.
    fixed: bool,
    /// [Claude] 1.0.6: the sung lines' language is known for this song.
    /// Finding it is a second Whisper pass (it took about as long as the
    /// line itself on the CPU), so it is found once a song, from the first
    /// line with words.
    lyrics_found: bool,
}

impl LanguageCache {
    /// [Claude] 1.0.6: Manual mode's language, or none yet.
    pub(crate) fn for_mode(mode: TranslationMode, manual_language: &str) -> Self {
        Self {
            code: matches!(mode, TranslationMode::Manual).then(|| manual_language.to_owned()),
            checked_at: None,
            fixed: matches!(mode, TranslationMode::Manual),
            lyrics_found: false,
        }
    }

    fn is_stale(&self) -> bool {
        if self.fixed {
            return false;
        }
        self.code.is_none() || self.checked_at.is_none_or(|at| at.elapsed() >= LANGUAGE_REFRESH)
    }
}

/// [Claude] 1.0.0: what the engine needs to name speakers with VoiceID.
pub struct VoiceSetup {
    pub model_path: PathBuf,
    /// The cards and settings in use; the window replaces it when they change.
    pub matcher: Arc<RwLock<Matcher>>,
    /// [Claude] 1.0.1: the voice isolation model files (voices, music). Used
    /// when "Remove music before naming" is on and both are installed.
    pub isolation: (PathBuf, PathBuf),
}

/// Names the speaker of one finished phrase. The voiceprint model loads the
/// first time it is needed. A problem is reported once (as a warning; the
/// line is still shown, without a name).
struct SpeakerNamer {
    setup: Option<VoiceSetup>,
    model: Option<VoiceprintModel>,
    reported: Option<String>,
    /// [Claude] 1.0.1: loaded the first time a line is cleaned.
    isolator: Option<VoiceIsolator>,
    isolation_failed: bool,
}

impl SpeakerNamer {
    fn name(&mut self, samples: &[f32], events: &Sender<UiEvent>) -> Option<SpeakerLabel> {
        let setup = self.setup.as_ref()?;
        let matcher = setup.matcher.clone();
        let model_path = setup.model_path.clone();
        let (min_speech, clean, strength) = {
            let matcher = matcher.read().ok()?;
            if !matcher.is_active() {
                return None;
            }
            (matcher.settings.min_speech, matcher.settings.clean_live, matcher.settings.find.strength)
        };
        // [Claude] 1.0.1: music and background sound removed first.
        let (vocals, music) = setup.isolation.clone();
        let cleaned;
        let samples = if clean && !self.isolation_failed && model::file_is_ready(&model::ISOLATION_VOCALS, &vocals) && model::file_is_ready(&model::ISOLATION_MUSIC, &music) {
            if self.isolator.is_none() {
                match VoiceIsolator::load(&vocals, &music) {
                    Ok(isolator) => self.isolator = Some(isolator),
                    Err(error) => {
                        self.isolation_failed = true;
                        self.report(format!("VoiceID could not clean the voices, so lines are compared as they are: {error}"), events);
                    }
                }
            }
            match self.isolator.as_mut().map(|isolator| isolator.block(samples)) {
                Some(Ok(voices)) => {
                    cleaned = isolation::blend(samples, &voices, strength);
                    &cleaned[..]
                }
                Some(Err(error)) => {
                    self.report(format!("VoiceID could not clean this line's voice: {error}"), events);
                    samples
                }
                None => samples,
            }
        } else {
            samples
        };
        let speech = voiceprint::speech_only(samples);
        if voiceprint::seconds(speech.len()) < min_speech.max(voiceprint::MIN_SPEECH_SECONDS) {
            return None;
        }
        if self.model.is_none() {
            match VoiceprintModel::load(&model_path) {
                Ok(model) => self.model = Some(model),
                Err(error) => {
                    self.report(format!("VoiceID names are off: {error}"), events);
                    return None;
                }
            }
        }
        let model = self.model.as_mut()?;
        match model.embed(&speech) {
            Ok(print) => matcher.read().ok()?.compare(&print).label,
            Err(error) => {
                self.report(format!("VoiceID could not check who spoke: {error}"), events);
                None
            }
        }
    }

    fn report(&mut self, message: String, events: &Sender<UiEvent>) {
        if self.reported.as_deref() != Some(message.as_str()) {
            let _ = events.send(UiEvent::Warning(message.clone()));
            self.reported = Some(message);
        }
    }
}

/// [Claude] 1.0.5: the Whisper model to load and the speech detector file.
pub struct EngineModel {
    pub path: PathBuf,
    pub name: &'static str,
    pub vad_path: PathBuf,
}

/// [Claude] 1.0.6: what Music mode needs.
pub struct MusicSetup {
    /// Off, On or Auto (music::switch_value); the window changes it at any time.
    pub switch: Arc<AtomicU8>,
    pub library: Arc<Mutex<Library>>,
    /// The voice isolation model files (voices, music).
    pub isolation: (PathBuf, PathBuf),
    /// Whisper Large-v3 for lyrics, when it is installed and is not already
    /// the model in use.
    pub lyrics_model: Option<PathBuf>,
}

impl MusicSetup {
    /// Music mode off, with an empty library that is never saved (tests).
    #[cfg(test)]
    pub fn off() -> Self {
        Self {
            switch: Arc::new(AtomicU8::new(0)),
            library: Arc::new(Mutex::new(Library::empty(std::env::temp_dir().join("salin-test-songs-unused")))),
            isolation: (PathBuf::new(), PathBuf::new()),
            lyrics_model: None,
        }
    }
}

/// Below this loudness the separated voices are only bleed from the music:
/// that part has no singing and is not sent to Whisper.
const VOICE_RMS: f32 = 0.004;

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// [Claude] 1.0.6: Music mode inside the translation worker.
struct MusicWorker {
    setup: MusicSetup,
    history: History,
    tracker: SongTracker,
    detector: MusicDetector,
    isolator: Option<VoiceIsolator>,
    isolation_tried: bool,
    stream: Option<VocalStream>,
    splitter: Option<PhraseSplitter>,
    /// The listening's sample at the splitter's sample 0, and where the
    /// next block of voices is expected.
    origin: u64,
    expected: u64,
    stream_start: u64,
    ready: VecDeque<Phrase>,
    active: bool,
    whisper: Option<whisper_rs::WhisperState>,
    whisper_tried: bool,
    language: LanguageCache,
    vad_path: PathBuf,
    reported: Vec<String>,
    label: Option<Label>,
    /// [Claude] 1.0.6: the tracker's song serial the language was found for.
    song_serial: u64,
}

impl MusicWorker {
    fn new(setup: MusicSetup, vad_path: PathBuf, mode: TranslationMode, manual_language: &str) -> Self {
        let tracker = SongTracker::new(setup.library.clone());
        Self {
            setup,
            history: History::default(),
            tracker,
            detector: MusicDetector::default(),
            isolator: None,
            isolation_tried: false,
            stream: None,
            splitter: None,
            origin: 0,
            expected: 0,
            stream_start: 0,
            ready: VecDeque::new(),
            active: false,
            whisper: None,
            whisper_tried: false,
            language: LanguageCache::for_mode(mode, manual_language),
            vad_path,
            reported: Vec::new(),
            label: None,
            song_serial: 0,
        }
    }

    fn report(&mut self, message: String, events: &Sender<UiEvent>) {
        if !self.reported.contains(&message) {
            let _ = events.send(UiEvent::Warning(message.clone()));
            self.reported.push(message);
        }
    }

    fn switch(&self) -> MusicSwitch {
        music::switch_from(self.setup.switch.load(Ordering::Relaxed))
    }

    /// The isolation models, loaded the first time they are needed.
    fn isolator(&mut self, events: &Sender<UiEvent>) -> Option<&mut VoiceIsolator> {
        if !self.isolation_tried {
            self.isolation_tried = true;
            let (vocals, music) = self.setup.isolation.clone();
            if model::file_is_ready(&model::ISOLATION_VOCALS, &vocals) && model::file_is_ready(&model::ISOLATION_MUSIC, &music) {
                match VoiceIsolator::load(&vocals, &music) {
                    Ok(isolator) => self.isolator = Some(isolator),
                    Err(error) => self.report(format!("Music mode could not load voice isolation, so songs are written out with the music in: {error}"), events),
                }
            } else {
                self.report("Voice isolation is not installed (Speakers tab), so Music mode writes songs out with the music in, and Auto only switches on for songs already in the library.".to_owned(), events);
            }
        }
        self.isolator.as_mut()
    }

    /// Takes in new sound, switches Music mode on or off, and returns the
    /// saved lines due on screen now.
    fn update(&mut self, events: &Sender<UiEvent>) -> Vec<music::Show> {
        let switch = self.switch();
        if switch == MusicSwitch::Off && !self.active {
            if self.tracker.known() {
                self.tracker.finish(&self.history);
            }
            return Vec::new();
        }
        if switch == MusicSwitch::Auto && self.isolator(events).is_some() {
            let result = match self.isolator.as_mut() {
                Some(isolator) => self.detector.check(&self.history, isolator),
                None => Ok(()),
            };
            if let Err(error) = result {
                self.report(format!("Auto could not tell music from speech: {error}"), events);
            }
        }
        let want = match switch {
            MusicSwitch::Off => false,
            MusicSwitch::On => true,
            MusicSwitch::Auto => self.detector.is_music || self.tracker.known(),
        };
        if want != self.active {
            self.set_active(want, events);
        }
        let shows = if switch == MusicSwitch::Off { Vec::new() } else { self.tracker.tick(&self.history, self.active, self.stream_start) };
        if self.tracker.serial != self.song_serial {
            // Another song: its language is found again.
            self.song_serial = self.tracker.serial;
            self.language.lyrics_found = false;
        }
        if self.active {
            self.separate(events);
        }
        if let Some(problem) = self.tracker.problem.take() {
            self.report(problem, events);
        }
        let label = self.active.then(|| self.tracker.label());
        if label != self.label {
            let _ = events.send(UiEvent::Music { active: self.active, song: label.as_ref().and_then(|l| l.song.clone()), known: label.as_ref().is_some_and(|l| l.known) });
            self.label = label;
        }
        shows
    }

    fn set_active(&mut self, on: bool, events: &Sender<UiEvent>) {
        self.active = on;
        if on {
            let start = self.history.end().saturating_sub(music::BACKFILL).max(self.history.start());
            self.stream_start = start;
            self.stream = Some(VocalStream::starting_at(start));
            self.isolator(events);
            self.new_splitter(start, events);
            self.language.checked_at = None;
        } else {
            self.tracker.finish(&self.history);
            self.stream = None;
            self.splitter = None;
            self.ready.clear();
        }
    }

    fn new_splitter(&mut self, at: u64, events: &Sender<UiEvent>) {
        let vad = if self.isolator.is_some() {
            match SileroVad::load(&self.vad_path) {
                Ok(vad) => Some(vad),
                Err(error) => {
                    self.report(format!("Music mode finds the sung lines by loudness: {error}"), events);
                    None
                }
            }
        } else {
            None
        };
        self.splitter = Some(PhraseSplitter::for_lyrics(vad));
        self.origin = at;
        self.expected = at;
    }

    /// Separates the singing from the music as the sound comes in and cuts
    /// it into lines.
    fn separate(&mut self, events: &Sender<UiEvent>) {
        loop {
            let Some(stream) = self.stream.as_mut() else { return };
            let Some(result) = stream.next_block(&self.history, self.isolator.as_mut()) else { return };
            match result {
                Ok((start, voices)) => {
                    if start != self.expected {
                        // Fell behind and the sound in between is gone.
                        if start > self.expected && self.expected > 0 {
                            let lost = (start - self.expected) as f32 / SAMPLE_RATE as f32;
                            let _ = events.send(UiEvent::Status(format!("Lyrics fell behind; {lost:.0} s of the song were not written out")));
                        }
                        self.new_splitter(start, events);
                    }
                    self.expected = start + voices.len() as u64;
                    let mut out = VecDeque::new();
                    if let Some(splitter) = self.splitter.as_mut() {
                        splitter.push(&voices, &mut out);
                    }
                    for mut phrase in out {
                        phrase.start_sample += self.origin;
                        self.ready.push_back(phrase);
                    }
                }
                Err(error) => {
                    self.report(format!("Music mode could not separate the singing, so songs are written out with the music in: {error}"), events);
                    self.isolator = None;
                }
            }
        }
    }

    /// Writes out one sung line (the voices only). Empty: no words.
    fn lyric(&mut self, voices: &[f32], main: &mut whisper_rs::WhisperState, mode: TranslationMode, threads: usize, events: &Sender<UiEvent>) -> Result<String> {
        if self.isolator.is_some() && rms(voices) < VOICE_RMS {
            return Ok(String::new());
        }
        if !self.whisper_tried {
            self.whisper_tried = true;
            if let Some(path) = self.setup.lyrics_model.clone() {
                let _ = events.send(UiEvent::Status("Loading Whisper Large-v3 for lyrics".to_owned()));
                let mut parameters = WhisperContextParameters::default();
                parameters.use_gpu(cfg!(feature = "cuda"));
                let status = match WhisperContext::new_with_params(&path, parameters).map_err(|e| e.to_string()).and_then(|c| c.create_state().map_err(|e| e.to_string())) {
                    Ok(mut state) => {
                        warm_up(&mut state, threads);
                        self.whisper = Some(state);
                        "Listening to PC audio · lyrics by Whisper Large-v3"
                    }
                    Err(error) => {
                        self.report(format!("Whisper Large-v3 could not be loaded for lyrics, so the model in use writes them: {error}"), events);
                        "Listening to PC audio"
                    }
                };
                let _ = events.send(UiEvent::Status(status.to_owned()));
            }
        }
        let state = match self.whisper.as_mut() {
            Some(state) => state,
            None => main,
        };
        let debug_found = self.language.lyrics_found;
        let debug_started = Instant::now();
        let lines = transcribe(state, voices, mode, &mut self.language, threads, false, true, events)?;
        eprintln!("DEBUG lyric {:.1} s of sound: {:.1} s, language known before {debug_found}, serial {}, history end {:.1}", voices.len() as f32 / SAMPLE_RATE as f32, debug_started.elapsed().as_secs_f32(), self.tracker.serial, self.history.end() as f32 / SAMPLE_RATE as f32);
        Ok(lines.join(" "))
    }

    fn finish(&mut self) {
        self.tracker.finish(&self.history);
    }
}

fn lyric_entry(start_seconds: f64, end_seconds: f64, text: &str, source_code: String, source_name: String) -> TranscriptEntry {
    let start = Duration::from_secs_f64(start_seconds.max(0.0));
    let end = Duration::from_secs_f64(end_seconds.max(start_seconds).max(0.0));
    TranscriptEntry { start, end, translated: source_code != "en", source_code, source_name, text: format!("♪ {text}"), speaker: None }
}

pub fn run_translation_worker(
    model: EngineModel,
    mode: TranslationMode,
    manual_language: String,
    audio_rx: Receiver<Vec<f32>>,
    events: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
    voice: Option<VoiceSetup>,
    music_setup: MusicSetup,
) -> Result<()> {
    let mut music = MusicWorker::new(music_setup, model.vad_path.clone(), mode, &manual_language);
    let mut namer = SpeakerNamer { setup: voice, model: None, reported: None, isolator: None, isolation_failed: false };
    let _ = events.send(UiEvent::Status(format!("Loading {}", model.name)));
    let use_gpu = cfg!(feature = "cuda");
    let mut context_parameters = WhisperContextParameters::default();
    context_parameters.use_gpu(use_gpu);
    let context = WhisperContext::new_with_params(&model.path, context_parameters)
        .with_context(|| format!("could not load {} from the models folder", model.name))?;
    let mut state = context.create_state().context("could not create the Whisper translation state")?;
    let backend = if use_gpu { "NVIDIA CUDA" } else { "CPU" };
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    warm_up(&mut state, threads);
    let _ = events.send(UiEvent::EngineReady { backend: backend.to_owned() });

    // [Claude] 1.0.5: Silero VAD finds the speech; without it Salin listens
    // for loudness as before, and says so.
    let mut splitter = match SileroVad::load(&model.vad_path) {
        Ok(vad) => PhraseSplitter::with_vad(vad),
        Err(error) => {
            let _ = events.send(UiEvent::Warning(format!("The speech detector is off, so speech is found by loudness (music may be taken for speech): {error}")));
            PhraseSplitter::new()
        }
    };
    let mut ready = VecDeque::<Phrase>::new();
    let mut language = LanguageCache::for_mode(mode, &manual_language);
    // Measured processing time per second of audio; drives the live line.
    let mut speed_ratio = 1.0_f32;
    let mut last_partial = Instant::now();
    let mut partial_cost = Duration::ZERO;
    let mut audio_open = true;

    while !stop.load(Ordering::Relaxed) {
        if audio_open {
            match audio_rx.recv_timeout(Duration::from_millis(60)) {
                Ok(block) => {
                    splitter.push(&block, &mut ready);
                    music.history.push(&block);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => audio_open = false,
            }
            while let Ok(block) = audio_rx.try_recv() {
                splitter.push(&block, &mut ready);
                music.history.push(&block);
            }
        }
        if !audio_open {
            splitter.flush(&mut ready);
        }
        if let Some(error) = splitter.detector_failed.take() {
            let _ = events.send(UiEvent::Warning(format!("The speech detector stopped, so speech is now found by loudness: {error}")));
        }

        // [Claude] 1.0.6: Music mode: saved lines due now, and the sung lines.
        for show in music.update(&events) {
            let _ = events.send(UiEvent::Transcript(lyric_entry(show.start, show.end, &show.text, "und".to_owned(), show.song)));
        }
        if music.active {
            // Speech phrases are not used while songs are written out.
            ready.clear();
            let waiting: usize = music.ready.iter().map(|p| p.samples.len()).sum();
            if waiting > MAX_BACKLOG {
                let mut skipped = 0;
                while music.ready.len() > 1 && music.ready.iter().map(|p| p.samples.len()).sum::<usize>() > MAX_BACKLOG / 2 {
                    if let Some(old) = music.ready.pop_front() {
                        skipped += old.samples.len();
                    }
                }
                let _ = events.send(UiEvent::Status(format!("Lyrics fell behind; skipped {:.0} s of the song to catch up", skipped as f32 / SAMPLE_RATE as f32)));
            }
            if let Some(phrase) = music.ready.pop_front() {
                let from = phrase.start_sample;
                let to = from + phrase.samples.len() as u64;
                if music.tracker.wants(from, to) {
                    let started = Instant::now();
                    // [Claude] 1.0.6: one line Whisper could not write out
                    // is reported and skipped; listening goes on.
                    let text = match music.lyric(&phrase.samples, &mut state, mode, threads, &events) {
                        Ok(text) => text,
                        Err(error) => {
                            music.report(format!("A sung line could not be written out and was skipped: {error:#}"), &events);
                            continue;
                        }
                    };
                    let seconds = phrase.samples.len() as f32 / SAMPLE_RATE as f32;
                    speed_ratio = started.elapsed().as_secs_f32() / seconds.max(0.5);
                    music.tracker.heard(from, to, text.clone());
                    if !text.is_empty() {
                        let code = music.language.code.clone().unwrap_or_else(|| "und".to_owned());
                        let name = whisper_rs::get_lang_id(&code).and_then(get_lang_str_full).unwrap_or("Unknown").to_owned();
                        let at = |s: u64| s as f64 / SAMPLE_RATE as f64;
                        let _ = events.send(UiEvent::Transcript(lyric_entry(at(from), at(to), &text, code, name)));
                    }
                    let backlog = music.ready.iter().map(|p| p.samples.len()).sum::<usize>();
                    let _ = events.send(UiEvent::Performance { speed_ratio, backlog_seconds: backlog as f32 / SAMPLE_RATE as f32 });
                }
                continue;
            }
            // Nothing waiting: hear a saved line again that is not settled yet.
            // [Claude] 1.0.6: only when it is done before the next saved
            // line is due, so saved lines are never shown late for it.
            if let Some(retake) = music.tracker.next_retake(&music.history, speed_ratio) {
                // A second of sound on both sides, cut off again after the
                // singing is separated (block edges are less reliable).
                let from = retake.from.saturating_sub(music::VOCAL_MARGIN as u64).max(music.history.start());
                let to = (retake.to + music::VOCAL_MARGIN as u64).min(music.history.end());
                if let Some(sound) = music.history.range(from, to) {
                    let (a, b) = ((retake.from - from) as usize, (retake.to - from) as usize);
                    let voices = match music.isolator.as_mut().map(|isolator| isolator.block(&sound)) {
                        Some(Ok(voices)) => voices[a..b.min(voices.len())].to_vec(),
                        Some(Err(error)) => {
                            music.report(format!("A saved line was heard again with the music in, because the singing could not be separated: {error}"), &events);
                            sound[a..b].to_vec()
                        }
                        None => sound[a..b].to_vec(),
                    };
                    match music.lyric(&voices, &mut state, mode, threads, &events) {
                        Ok(text) => music.tracker.retake_done(&retake, text),
                        Err(error) => music.report(format!("A saved line could not be heard again: {error:#}"), &events),
                    }
                }
                continue;
            }
        }

        let waiting: usize = ready.iter().map(|p| p.samples.len()).sum();
        if waiting > MAX_BACKLOG {
            let mut skipped = 0;
            while ready.len() > 1 && ready.iter().map(|p| p.samples.len()).sum::<usize>() > MAX_BACKLOG / 2 {
                if let Some(old) = ready.pop_front() {
                    skipped += old.samples.len();
                }
            }
            let _ = events.send(UiEvent::Status(format!(
                "Translation fell behind; skipped {:.0} s of audio to catch up",
                skipped as f32 / SAMPLE_RATE as f32
            )));
        }

        if let Some(phrase) = ready.pop_front() {
            let started = Instant::now();
            let lines = transcribe(&mut state, &phrase.samples, mode, &mut language, threads, false, false, &events)?;
            let seconds = phrase.samples.len() as f32 / SAMPLE_RATE as f32;
            speed_ratio = started.elapsed().as_secs_f32() / seconds.max(0.5);
            let _ = events.send(UiEvent::Partial(String::new()));
            let start = Duration::from_millis(phrase.start_sample * 1_000 / SAMPLE_RATE as u64);
            let end = start + Duration::from_secs_f32(seconds);
            let source_code = language.code.clone().unwrap_or_else(|| "und".to_owned());
            let source_name = whisper_rs::get_lang_id(&source_code).and_then(get_lang_str_full).unwrap_or("Unknown").to_owned();
            let translated = source_code != "en";
            let text = lines.join(" ");
            if !text.is_empty() {
                let speaker = namer.name(&phrase.samples, &events);
                let _ = events.send(UiEvent::Transcript(TranscriptEntry {
                    start,
                    end,
                    source_code,
                    source_name,
                    text,
                    translated,
                    speaker,
                }));
            }
            let _ = events.send(UiEvent::Performance { speed_ratio, backlog_seconds: waiting as f32 / SAMPLE_RATE as f32 });
            continue;
        }

        if !audio_open {
            break;
        }

        // Nothing finished yet: show what is being said right now, but only
        // when this PC is fast enough that it will not delay the final text.
        let interval = PARTIAL_MIN_INTERVAL.max(partial_cost * 2);
        if !music.active && speed_ratio < PARTIAL_SPEED_LIMIT && last_partial.elapsed() >= interval && !language.is_stale() {
            if let Some(audio) = splitter.in_progress() {
                let audio = audio.to_vec();
                last_partial = Instant::now();
                let lines = transcribe(&mut state, &audio, mode, &mut language, threads, true, false, &events)?;
                partial_cost = last_partial.elapsed();
                let _ = events.send(UiEvent::Partial(lines.join(" ")));
            }
        }
    }
    music.finish();
    Ok(())
}

/// [Claude] 1.0.6: how one Whisper pass decodes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Decode {
    /// The live (unfinished) line: one short segment, quickly.
    pub partial: bool,
    /// A sung line (voices taken out of the music).
    pub lyrics: bool,
    /// Beam search instead of greedy decoding.
    pub beam: bool,
    /// Whisper's full 30 s window instead of one fitted to the sound.
    pub full_window: bool,
    /// [Claude] 1.0.6: Whisper decodes again at higher temperatures when a
    /// result looks unsure (up to 6 decodes). Off for live sung lines: the
    /// library's agreement between takes does that job, and the retries made
    /// a line take several times as long as the song.
    pub fallback: bool,
}

#[allow(clippy::too_many_arguments)]
fn transcribe(
    state: &mut whisper_rs::WhisperState,
    audio: &[f32],
    mode: TranslationMode,
    language: &mut LanguageCache,
    threads: usize,
    partial: bool,
    lyrics: bool,
    events: &Sender<UiEvent>,
) -> Result<Vec<String>> {
    // [Claude] 1.0.5: finished lines on the GPU use beam search, which
    // translates noticeably better, and the full window; live lines stay
    // greedy and short for speed.
    let gpu = cfg!(feature = "cuda") && !partial;
    // [Claude] 1.0.6: live sung lines are not decoded again at higher
    // temperatures either (Get lyrics still is).
    decode(state, audio, mode, language, threads, Decode { partial, lyrics, beam: gpu, full_window: gpu, fallback: !partial && !lyrics }, events)
}

/// One Whisper pass over a phrase, with the given decoding.
pub(crate) fn decode(
    state: &mut whisper_rs::WhisperState,
    audio: &[f32],
    mode: TranslationMode,
    language: &mut LanguageCache,
    threads: usize,
    how: Decode,
    events: &Sender<UiEvent>,
) -> Result<Vec<String>> {
    let Decode { partial, lyrics, .. } = how;
    let mut padded;
    let audio = if audio.len() < MIN_WHISPER_AUDIO {
        padded = audio.to_vec();
        padded.resize(MIN_WHISPER_AUDIO, 0.0);
        padded.as_slice()
    } else {
        audio
    };

    // Automatic mode: let Whisper detect the language inside the same pass
    // when the cached language is missing or old, instead of a separate
    // detection pass on every window.
    // [Claude] 1.0.6: sung lines: once for each song (see lyrics_found).
    let detect = matches!(mode, TranslationMode::AutoNonEnglish) && !partial && if lyrics { !language.lyrics_found || language.code.is_none() } else { language.is_stale() };
    let code = if detect { None } else { language.code.clone() };
    let translate = match mode {
        TranslationMode::AlwaysEnglish => true,
        _ => code.as_deref() != Some("en"),
    };

    let strategy = if how.beam {
        SamplingStrategy::BeamSearch { beam_size: BEAM_SIZE, patience: -1.0 }
    } else {
        SamplingStrategy::Greedy { best_of: 1 }
    };
    let mut params = FullParams::new(strategy);
    params.set_n_threads(threads as i32);
    params.set_language(Some(code.as_deref().unwrap_or("auto")));
    params.set_translate(translate);
    params.set_no_context(true);
    params.set_no_timestamps(true);
    params.set_single_segment(partial);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    if !how.full_window {
        // CPU only: Whisper always encodes a 30 s window, padding short
        // phrases with silence. Encoding only the phrase's own length (plus
        // a margin) is several times faster; the GPU build keeps the full
        // window for best quality on finished lines ([Claude] 1.0.5: live
        // lines use the short window on the GPU too, so they come sooner).
        params.set_audio_ctx(audio_context_for(audio.len()));
    }
    if !how.fallback {
        params.set_temperature_inc(0.0);
    }
    if partial {
        params.set_max_tokens(64);
    } else if lyrics {
        // [Claude] 1.0.6: no one sings more than a few words a second; this
        // stops a loop (and its retries) from running on for a minute.
        params.set_max_tokens(lyric_token_limit(audio.len()));
        // SAFETY: the callback only reads the tokens and writes the logits
        // whisper.cpp hands it, and needs no user data.
        unsafe {
            params.set_filter_logits_callback(Some(stop_lyric_loops));
        }
    }
    state.full(params, audio).context("Whisper could not transcribe this audio")?;

    if detect || matches!(mode, TranslationMode::AlwaysEnglish) && language.is_stale() {
        let id = state.full_lang_id_from_state();
        if let Some(found) = get_lang_str(id) {
            let name = get_lang_str_full(id).unwrap_or("Unknown").to_owned();
            language.code = Some(found.to_owned());
            language.checked_at = Some(Instant::now());
            let _ = events.send(UiEvent::LanguageDetected { code: found.to_owned(), name, confidence: 1.0 });
        }
    }

    let mut lines = Vec::new();
    for segment in state.as_iter() {
        // [Claude] 1.0.6: Whisper is less sure singing is speech.
        if segment.no_speech_probability() > if lyrics { 0.85 } else { 0.6 } {
            continue;
        }
        let text = segment.to_str_lossy().map(|t| t.trim().to_owned()).unwrap_or_default();
        let cleaned = if lyrics { clean_lyric(&text) } else { clean_text(&text) };
        if let Some(clean) = cleaned {
            // [Claude] 1.0.5: a segment repeated word for word is a loop.
            if lines.last() != Some(&clean) {
                lines.push(clean);
            }
        }
    }
    if detect && lyrics && !lines.is_empty() {
        language.lyrics_found = true;
    }
    Ok(lines)
}

/// [Claude] 1.0.6: Whisper's logits filter for sung lines. When the words so
/// far end in a run of the same 1 to 8 tokens said LOOP_REPEATS times, only
/// "end of text" is left possible, so a loop stops at once instead of
/// running on to the token limit (on the CPU a loop made one line take
/// several times as long as the song). clean_lyric keeps one copy.
unsafe extern "C" fn stop_lyric_loops(
    ctx: *mut whisper_rs::whisper_rs_sys::whisper_context,
    _state: *mut whisper_rs::whisper_rs_sys::whisper_state,
    tokens: *const whisper_rs::whisper_rs_sys::whisper_token_data,
    n_tokens: std::os::raw::c_int,
    logits: *mut f32,
    _user_data: *mut std::os::raw::c_void,
) {
    if ctx.is_null() || tokens.is_null() || logits.is_null() || n_tokens < LOOP_REPEATS as i32 {
        return;
    }
    // SAFETY: whisper.cpp passes n_tokens token entries and a logits array
    // of n_vocab entries, valid for the length of this call.
    unsafe {
        let ids: Vec<i32> = std::slice::from_raw_parts(tokens, n_tokens as usize).iter().map(|t| t.id).collect();
        if !ends_in_loop(&ids) {
            return;
        }
        let n_vocab = whisper_rs::whisper_rs_sys::whisper_n_vocab(ctx);
        let eot = whisper_rs::whisper_rs_sys::whisper_token_eot(ctx);
        let logits = std::slice::from_raw_parts_mut(logits, n_vocab.max(0) as usize);
        for (id, logit) in logits.iter_mut().enumerate() {
            if id as i32 != eot {
                *logit = f32::NEG_INFINITY;
            }
        }
    }
}

/// The tokens end in the same 1 to 8 tokens repeated LOOP_REPEATS times.
fn ends_in_loop(ids: &[i32]) -> bool {
    (1..=8).any(|n| {
        if ids.len() < n * LOOP_REPEATS {
            return false;
        }
        let tail = &ids[ids.len() - n..];
        (1..LOOP_REPEATS).all(|k| &ids[ids.len() - (k + 1) * n..ids.len() - k * n] == tail)
    })
}

/// [Claude] 1.0.6: one tiny pass when a Whisper state is made. whisper.cpp
/// finds the language before it applies the call's encoder size, so a new
/// state's first language check encoded a whole 30 s window (about 20 s on
/// the CPU). After this pass it uses a short one. A failure here is not
/// reported: the first real pass meets the same problem and reports it.
pub(crate) fn warm_up(state: &mut whisper_rs::WhisperState, threads: usize) {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(threads as i32);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_no_timestamps(true);
    params.set_single_segment(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_audio_ctx(audio_context_for(SAMPLE_RATE * 4));
    params.set_max_tokens(1);
    params.set_temperature_inc(0.0);
    let silence = vec![0.0_f32; MIN_WHISPER_AUDIO];
    if state.full(params, &silence).is_err() {
        // See above: the first real pass reports it.
    }
}

/// Whisper's encoder covers 30 s in 1500 positions (50 per second).
fn audio_context_for(samples: usize) -> i32 {
    let positions = samples * 50 / SAMPLE_RATE + 128;
    (positions.div_ceil(64) * 64).min(1500) as i32
}

/// Drops Whisper's non-speech markers and the stock phrases it invents on
/// silence or music.
fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bracketed = (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || (trimmed.starts_with('*') && trimmed.ends_with('*'));
    if bracketed || trimmed.chars().all(|c| !c.is_alphanumeric()) {
        return None;
    }
    let lower = trimmed.to_lowercase();
    const STOCK: [&str; 6] = [
        "thank you for watching",
        "thanks for watching",
        "please subscribe",
        "subtitles by",
        "amara.org",
        "transcribed by",
    ];
    if STOCK.iter().any(|stock| lower.contains(stock)) {
        return None;
    }
    Some(collapse_repeats(trimmed))
}

/// [Claude] 1.0.6: a sung line: Whisper's music notes around the words are
/// taken off (a line of only notes has no words).
/// A whole sung line repeated over and over (up to LYRIC_LOOP words) is
/// also a loop: no line is sung four times inside one phrase.
fn clean_lyric(text: &str) -> Option<String> {
    let words: String = text.chars().filter(|c| !matches!(c, '♪' | '♫' | '♬' | '🎵' | '🎶')).collect();
    clean_text(words.trim()).map(|t| collapse_repeats_upto(&t, LYRIC_LOOP))
}

const LYRIC_LOOP: usize = 24;

/// Tokens allowed for a sung line: 8 a second (fast rap is about 6 words a
/// second), and never fewer than 24.
fn lyric_token_limit(samples: usize) -> i32 {
    (samples as f32 / SAMPLE_RATE as f32 * 8.0).ceil() as i32 + 24
}

/// [Claude] 1.0.5: Whisper sometimes gets stuck and repeats a word or phrase
/// over and over. A run of the same one to eight words said LOOP_REPEATS or
/// more times in a row is kept once. Real speech rarely repeats that much.
const LOOP_REPEATS: usize = 4;

fn collapse_repeats(text: &str) -> String {
    collapse_repeats_upto(text, 8)
}

fn collapse_repeats_upto(text: &str, longest: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let keys: Vec<String> = words.iter().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let mut jumped = false;
        for n in 1..=longest {
            if i + n * LOOP_REPEATS > words.len() {
                break;
            }
            let mut repeats = 1;
            while i + (repeats + 1) * n <= words.len() && keys[i + repeats * n..i + (repeats + 1) * n] == keys[i..i + n] {
                repeats += 1;
            }
            if repeats >= LOOP_REPEATS {
                out.extend_from_slice(&words[i..i + n]);
                i += repeats * n;
                jumped = true;
                break;
            }
        }
        if !jumped {
            out.push(words[i]);
            i += 1;
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32, amplitude: f32) -> Vec<f32> {
        let n = (seconds * SAMPLE_RATE as f32) as usize;
        (0..n).map(|i| amplitude * ((i as f32) * 0.07).sin()).collect()
    }

    #[test]
    fn pause_after_speech_emits_phrase() {
        let mut splitter = PhraseSplitter::new();
        let mut out = VecDeque::new();
        splitter.push(&tone(1.0, 0.0), &mut out);
        splitter.push(&tone(2.0, 0.3), &mut out);
        assert!(out.is_empty());
        splitter.push(&tone(1.0, 0.0), &mut out);
        assert_eq!(out.len(), 1);
        let phrase = &out[0];
        let seconds = phrase.samples.len() as f32 / SAMPLE_RATE as f32;
        assert!(seconds > 2.0 && seconds < 3.0, "phrase was {seconds} s");
    }

    #[test]
    fn continuous_speech_is_cut_into_bounded_phrases() {
        let mut splitter = PhraseSplitter::new();
        let mut out = VecDeque::new();
        splitter.push(&tone(20.0, 0.3), &mut out);
        assert!(out.len() >= 2);
        assert!(out.iter().all(|p| p.samples.len() <= MAX_PHRASE));
        // Phrases are contiguous: nothing is dropped between them.
        for pair in out.iter().collect::<Vec<_>>().windows(2) {
            assert_eq!(pair[0].start_sample + pair[0].samples.len() as u64, pair[1].start_sample);
        }
    }

    #[test]
    fn steady_loud_audio_is_not_dropped() {
        let mut splitter = PhraseSplitter::new();
        let mut out = VecDeque::new();
        splitter.push(&tone(60.0, 0.1), &mut out);
        let kept: usize = out.iter().map(|p| p.samples.len()).sum();
        assert!(kept + MAX_PHRASE >= 60 * SAMPLE_RATE, "kept only {} s", kept / SAMPLE_RATE);
    }

    #[test]
    fn short_click_is_ignored() {
        let mut splitter = PhraseSplitter::new();
        let mut out = VecDeque::new();
        splitter.push(&tone(0.1, 0.5), &mut out);
        splitter.push(&tone(1.0, 0.0), &mut out);
        assert!(out.is_empty());
    }

    /// End-to-end check with a real model and a 16 kHz mono 16-bit WAV, fed at
    /// real-time pace. Run with:
    /// SALIN_TEST_MODEL=... SALIN_TEST_WAV=... cargo test --release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn wav_end_to_end_at_real_time() {
        use std::sync::mpsc;
        let model = std::env::var("SALIN_TEST_MODEL").expect("SALIN_TEST_MODEL");
        let wav = std::fs::read(std::env::var("SALIN_TEST_WAV").expect("SALIN_TEST_WAV")).unwrap();
        let data_at = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut samples: Vec<f32> = wav[data_at..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        let noise: f32 = std::env::var("SALIN_TEST_NOISE").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        for (i, s) in samples.iter_mut().enumerate() {
            *s += noise * ((i as f32) * 0.031).sin() * ((i as f32) * 0.0007).cos();
        }
        samples.extend(std::iter::repeat_n(0.0, SAMPLE_RATE * 3));
        let mode = match std::env::var("SALIN_TEST_MODE").as_deref() {
            Ok("always") => TranslationMode::AlwaysEnglish,
            _ => TranslationMode::AutoNonEnglish,
        };
        let (audio_tx, audio_rx) = mpsc::sync_channel(600);
        let (events_tx, events_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            let vad_path = std::env::var("SALIN_TEST_VAD").unwrap_or_default().into();
            run_translation_worker(EngineModel { path: model.into(), name: "test model", vad_path }, mode, "en".into(), audio_rx, events_tx, worker_stop, None, MusicSetup::off())
        });
        loop {
            match events_rx.recv().unwrap() {
                UiEvent::EngineReady { backend } => {
                    println!("engine ready: {backend}");
                    break;
                }
                UiEvent::Error(e) => panic!("{e}"),
                _ => {}
            }
        }
        let started = Instant::now();
        let feeder = std::thread::spawn(move || {
            for (n, block) in samples.chunks(SAMPLE_RATE / 10).enumerate() {
                audio_tx.send(block.to_vec()).unwrap();
                let due = Duration::from_millis(100 * (n as u64 + 1));
                if let Some(wait) = due.checked_sub(started.elapsed()) {
                    std::thread::sleep(wait);
                }
            }
        });
        let mut finals = 0;
        let mut partials = 0;
        while let Ok(event) = events_rx.recv_timeout(Duration::from_secs(150)) {
            let now = started.elapsed().as_secs_f32();
            match event {
                UiEvent::Transcript(entry) => {
                    finals += 1;
                    let lag = now - entry.end.as_secs_f32();
                    println!("[{now:5.1}s] FINAL ({:.1}-{:.1}s, lag {lag:.1}s, {}): {}", entry.start.as_secs_f32(), entry.end.as_secs_f32(), entry.source_code, entry.text);
                }
                UiEvent::Partial(text) if !text.is_empty() => {
                    partials += 1;
                    println!("[{now:5.1}s] live: {text}");
                }
                UiEvent::Performance { speed_ratio, backlog_seconds } => println!("          speed {speed_ratio:.2}x, waiting {backlog_seconds:.1}s"),
                UiEvent::Status(s) => println!("[{now:5.1}s] status: {s}"),
                UiEvent::Warning(w) => println!("[{now:5.1}s] warning: {w}"),
                UiEvent::LanguageDetected { code, .. } => println!("[{now:5.1}s] language: {code}"),
                UiEvent::Error(e) => panic!("{e}"),
                _ => {}
            }
            if feeder.is_finished() && now > 600.0 {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap().unwrap();
        println!("finals: {finals}, live updates: {partials}");
        assert!(finals > 0, "no text was produced");
    }

    /// [Claude] 1.0.6: Music mode end to end with real models: a song played
    /// twice at real-time pace (SALIN_TEST_SONG, 16 kHz mono WAV). The first
    /// play is written out and saved; the second is recognised and its
    /// saved lines are shown. SALIN_TEST_MODELS holds the speech detector
    /// and the voice isolation models; SALIN_TEST_MUSIC=auto tries Auto.
    #[test]
    #[ignore]
    fn music_mode_live_twice() {
        use std::sync::mpsc;
        let model = std::env::var("SALIN_TEST_MODEL").expect("SALIN_TEST_MODEL");
        let models = PathBuf::from(std::env::var("SALIN_TEST_MODELS").expect("SALIN_TEST_MODELS"));
        let wav = std::fs::read(std::env::var("SALIN_TEST_SONG").expect("SALIN_TEST_SONG")).unwrap();
        let data_at = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let song: Vec<f32> = wav[data_at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut samples = song.clone();
        samples.extend(std::iter::repeat_n(0.0, SAMPLE_RATE * 6));
        let second_from = samples.len() as f32 / SAMPLE_RATE as f32;
        samples.extend_from_slice(&song);
        samples.extend(std::iter::repeat_n(0.0, SAMPLE_RATE * 6));
        let auto = std::env::var("SALIN_TEST_MUSIC").as_deref() == Ok("auto");
        let dir = std::env::temp_dir().join(format!("salin-music-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let library = Arc::new(Mutex::new(Library::empty(dir.clone())));
        let setup = MusicSetup {
            switch: Arc::new(AtomicU8::new(music::switch_value(if auto { MusicSwitch::Auto } else { MusicSwitch::On }))),
            library: library.clone(),
            isolation: (models.join(model::ISOLATION_VOCALS.file), models.join(model::ISOLATION_MUSIC.file)),
            lyrics_model: None,
        };
        let (audio_tx, audio_rx) = mpsc::sync_channel(600);
        let (events_tx, events_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let vad_path = models.join(model::VAD.file);
        let worker = std::thread::spawn(move || {
            run_translation_worker(EngineModel { path: model.into(), name: "test model", vad_path }, TranslationMode::AutoNonEnglish, "en".into(), audio_rx, events_tx, worker_stop, None, setup)
        });
        loop {
            match events_rx.recv().unwrap() {
                UiEvent::EngineReady { .. } => break,
                UiEvent::Error(e) => panic!("{e}"),
                _ => {}
            }
        }
        let started = Instant::now();
        let feeder = std::thread::spawn(move || {
            for (n, block) in samples.chunks(SAMPLE_RATE / 10).enumerate() {
                if audio_tx.send(block.to_vec()).is_err() {
                    return;
                }
                let due = Duration::from_millis(100 * (n as u64 + 1));
                if let Some(wait) = due.checked_sub(started.elapsed()) {
                    std::thread::sleep(wait);
                }
            }
        });
        let (mut first, mut second) = (Vec::new(), Vec::new());
        loop {
            let event = match events_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(event) => Some(event),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let now = started.elapsed().as_secs_f32();
            match event {
                None => {}
                Some(UiEvent::Transcript(entry)) => {
                    println!("[{now:5.1}s] {:.1}-{:.1} ({}): {}", entry.start.as_secs_f32(), entry.end.as_secs_f32(), entry.source_name, entry.text);
                    if entry.start.as_secs_f32() < second_from { first.push(entry) } else { second.push(entry) }
                }
                Some(UiEvent::Music { active, song, known }) => println!("[{now:5.1}s] music {active} {song:?} known {known}"),
                Some(UiEvent::Warning(w)) => println!("[{now:5.1}s] warning: {w}"),
                Some(UiEvent::Performance { speed_ratio, .. }) => println!("          speed {speed_ratio:.2}x"),
                Some(UiEvent::Error(e)) => panic!("{e}"),
                Some(_) => {}
            }
            if feeder.is_finished() && now > second_from * 2.0 + 20.0 {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        let _ = feeder.join();
        worker.join().unwrap().unwrap();
        let library = library.lock().unwrap();
        for song in &library.songs {
            println!("{}: {} lines, {} settled, plays {}", song.name, song.lyric_lines().count(), song.settled_count(), song.plays);
            for line in &song.lines {
                println!("  {:5.1}-{:5.1} {:?}", line.start, line.end, line.takes);
            }
        }
        assert!(first.iter().filter(|e| e.text.starts_with("♪ ")).count() >= 2, "the first play is written out");
        assert_eq!(library.songs.len(), 1, "one song saved");
        assert!(library.songs[0].lyric_lines().count() >= 2);
        assert!(second.iter().filter(|e| e.source_name == library.songs[0].name).count() >= 2, "the second play shows saved lines");
        assert_eq!(library.songs[0].plays, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.6: what makes a live sung line slow. Times each part
    /// separately on a real song: isolation per live block, then each live
    /// line decoded from the live (5 s block) voices and from the whole-song
    /// voices, with and without Whisper's retries and language detection.
    /// SALIN_TEST_MODEL, SALIN_TEST_MODELS, SALIN_TEST_SONG as for
    /// music_mode_live_twice.
    #[test]
    #[ignore]
    fn music_line_speed_parts() {
        let model = std::env::var("SALIN_TEST_MODEL").expect("SALIN_TEST_MODEL");
        let models = PathBuf::from(std::env::var("SALIN_TEST_MODELS").expect("SALIN_TEST_MODELS"));
        let wav = std::fs::read(std::env::var("SALIN_TEST_SONG").expect("SALIN_TEST_SONG")).unwrap();
        let data_at = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let song: Vec<f32> = wav[data_at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut isolator = VoiceIsolator::load(&models.join(model::ISOLATION_VOCALS.file), &models.join(model::ISOLATION_MUSIC.file)).unwrap();
        // Live: 5 s blocks as Music mode makes them.
        let mut history = music::History::default();
        history.push(&song);
        let mut stream = VocalStream::starting_at(0);
        let mut live = Vec::new();
        loop {
            let t = Instant::now();
            let Some(block) = stream.next_block(&history, Some(&mut isolator)) else { break };
            let (_, voices) = block.unwrap();
            println!("live isolation block: {:.2} s", t.elapsed().as_secs_f32());
            live.extend(voices);
        }
        let t = Instant::now();
        let whole = isolator.isolate(&song, &AtomicBool::new(false), &mut |_| {}).unwrap();
        println!("whole isolation: {:.2} s for {:.1} s", t.elapsed().as_secs_f32(), song.len() as f32 / SAMPLE_RATE as f32);
        let mut splitter = PhraseSplitter::for_lyrics(Some(SileroVad::load(&models.join(model::VAD.file)).unwrap()));
        let mut phrases = VecDeque::new();
        splitter.push(&live, &mut phrases);
        splitter.flush(&mut phrases);
        let context = WhisperContext::new_with_params(&model, WhisperContextParameters::default()).unwrap();
        let mut state = context.create_state().unwrap();
        let threads: usize = std::env::var("SALIN_TEST_THREADS").ok().and_then(|t| t.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8));
        let t = Instant::now();
        warm_up(&mut state, threads);
        println!("warm-up {:.1} s, {threads} threads", t.elapsed().as_secs_f32());
        let (events, _unused) = std::sync::mpsc::channel();
        for phrase in phrases {
            let a = phrase.start_sample as usize;
            let b = (a + phrase.samples.len()).min(whole.len());
            if lyrics_rms(&live[a..b]) < VOICE_RMS {
                continue;
            }
            println!("line {:.1}-{:.1} s", a as f32 / SAMPLE_RATE as f32, b as f32 / SAMPLE_RATE as f32);
            for (name, sound) in [("live", &live[a..b]), ("whole", &whole[a..b])] {
                for (mode, lang) in [(TranslationMode::AutoNonEnglish, ""), (TranslationMode::Manual, "en"), (TranslationMode::Manual, "en")] {
                    let mut language = LanguageCache::for_mode(mode, lang);
                    let how = Decode { partial: false, lyrics: true, beam: false, full_window: false, fallback: false };
                    let t = Instant::now();
                    let text = decode(&mut state, sound, mode, &mut language, threads, how, &events).unwrap().join(" ");
                    let tokens: i32 = state.as_iter().map(|s| s.n_tokens()).sum();
                    println!("  {name:5} language {:4}: {:5.1} s {tokens:3} tokens  {text}", if lang.is_empty() { "auto" } else { lang }, t.elapsed().as_secs_f32());
                }
            }
        }
    }

    fn lyrics_rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn stock_phrases_and_markers_are_removed() {
        assert_eq!(clean_text("[BLANK_AUDIO]"), None);
        assert_eq!(clean_text("(music)"), None);
        assert_eq!(clean_text("Thanks for watching!"), None);
        assert_eq!(clean_text("Good morning, everyone."), Some("Good morning, everyone.".to_owned()));
    }

    #[test]
    fn sung_lines_keep_their_words() {
        assert_eq!(clean_lyric("♪ I walk alone ♪"), Some("I walk alone".to_owned()));
        assert_eq!(clean_lyric("♪♪"), None);
        assert_eq!(clean_lyric("(music)"), None);
        let line = "Every road I take will lead me back to you.";
        assert_eq!(clean_lyric(&[line; 18].join(" ")), Some(line.to_owned()), "a line looped over and over is kept once");
        assert_eq!(clean_lyric(&[line; 2].join(" ")), Some([line; 2].join(" ")), "a line sung twice stays");
        assert_eq!(clean_text("♪ I walk alone ♪"), Some("♪ I walk alone ♪".to_owned()), "speech lines are unchanged");
    }

    #[test]
    fn token_loops_are_seen() {
        assert!(ends_in_loop(&[1, 2, 3, 7, 8, 7, 8, 7, 8, 7, 8]));
        assert!(ends_in_loop(&[5, 5, 5, 5]));
        assert!(!ends_in_loop(&[1, 2, 3, 7, 8, 7, 8, 7, 8]), "three times is still singing");
        assert!(!ends_in_loop(&[1, 2, 3, 4, 5, 6, 7, 8, 9]));
    }

    #[test]
    fn repeated_loops_are_kept_once() {
        assert_eq!(collapse_repeats("I am going home home home home home home"), "I am going home");
        assert_eq!(collapse_repeats("Thank you. Thank you. Thank you. Thank you. Thank you."), "Thank you.");
        assert_eq!(collapse_repeats("we will go we will go we will go we will go now"), "we will go now");
        // Ordinary repetition stays.
        assert_eq!(collapse_repeats("no, no, no, I said"), "no, no, no, I said");
        assert_eq!(collapse_repeats("very very good"), "very very good");
        assert_eq!(collapse_repeats(""), "");
    }

    /// [Claude] 1.0.5: with the real speech detector, steady tones and silence
    /// make no phrases while a speech recording does.
    /// SALIN_TEST_VAD=<silero_vad.onnx> [SALIN_TEST_WAV=<16 kHz mono WAV>] cargo test --release vad_splitter -- --ignored --nocapture
    #[test]
    #[ignore]
    fn vad_splitter_on_real_model() {
        let path = std::env::var("SALIN_TEST_VAD").expect("SALIN_TEST_VAD");
        let load = || PhraseSplitter::with_vad(SileroVad::load(std::path::Path::new(&path)).unwrap());
        let mut splitter = load();
        let mut out = VecDeque::new();
        splitter.push(&tone(3.0, 0.0), &mut out);
        splitter.push(&tone(10.0, 0.2), &mut out);
        splitter.push(&tone(2.0, 0.0), &mut out);
        assert!(splitter.uses_vad(), "{:?}", splitter.detector_failed);
        println!("tone and silence: {} phrases", out.len());
        assert!(out.is_empty(), "a steady tone was taken for speech");
        if let Ok(wav) = std::env::var("SALIN_TEST_WAV") {
            let bytes = std::fs::read(wav).unwrap();
            let at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let samples: Vec<f32> = bytes[at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            let mut splitter = load();
            let mut out = VecDeque::new();
            for block in samples.chunks(SAMPLE_RATE / 10) {
                splitter.push(block, &mut out);
            }
            splitter.push(&tone(1.0, 0.0), &mut out);
            for p in &out {
                println!("phrase {:.2}-{:.2} s", p.start_sample as f32 / SAMPLE_RATE as f32, (p.start_sample as usize + p.samples.len()) as f32 / SAMPLE_RATE as f32);
            }
            assert!(!out.is_empty(), "no speech found in the recording");
        }
    }
}
