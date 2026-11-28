use crate::events::{TranscriptEntry, TranslationMode, UiEvent};
use crate::voiceid::{Matcher, SpeakerLabel};
use crate::isolation::{self, VoiceIsolator};
use crate::model;
use crate::voiceprint::{self, VoiceprintModel};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::sync::atomic::{AtomicBool, Ordering};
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
/// Live (unfinished) line refresh interval.
const PARTIAL_INTERVAL: Duration = Duration::from_millis(1200);
const PARTIAL_MIN_AUDIO: usize = SAMPLE_RATE * 3 / 2;

pub(crate) struct Phrase {
    pub(crate) samples: Vec<f32>,
    pub(crate) start_sample: u64,
}

/// Splits the continuous PC audio into phrases at natural pauses.
pub(crate) struct PhraseSplitter {
    current: Vec<f32>,
    current_start: u64,
    position: u64,
    frame: Vec<f32>,
    in_speech: bool,
    speech_samples: usize,
    pause_samples: usize,
    noise_floor: f32,
}

impl PhraseSplitter {
    pub(crate) fn new() -> Self {
        Self {
            current: Vec::with_capacity(MAX_PHRASE + SAMPLE_RATE),
            current_start: 0,
            position: 0,
            frame: Vec::with_capacity(FRAME),
            in_speech: false,
            speech_samples: 0,
            pause_samples: 0,
            noise_floor: 0.01,
        }
    }

    pub(crate) fn push(&mut self, block: &[f32], out: &mut VecDeque<Phrase>) {
        for &sample in block {
            self.frame.push(sample);
            if self.frame.len() == FRAME {
                let frame = std::mem::take(&mut self.frame);
                self.push_frame(&frame, out);
                self.frame = frame;
                self.frame.clear();
            }
        }
    }

    fn push_frame(&mut self, frame: &[f32], out: &mut VecDeque<Phrase>) {
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        // Track the background level: fall quickly, rise slowly.
        if rms < self.noise_floor {
            self.noise_floor = self.noise_floor * 0.9 + rms * 0.1;
        } else {
            self.noise_floor = self.noise_floor * 0.999 + rms * 0.001;
        }
        // Never let steady loud audio (music, a busy scene) become the
        // "silence" level, or speech over it would be thrown away.
        self.noise_floor = self.noise_floor.min(0.015);
        let threshold = (self.noise_floor * 2.2).max(0.003);
        let is_speech = rms > threshold;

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

struct LanguageCache {
    code: Option<String>,
    checked_at: Option<Instant>,
    /// Manual mode: the chosen language never needs re-detection.
    fixed: bool,
}

impl LanguageCache {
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

pub fn run_translation_worker(
    model_path: PathBuf,
    mode: TranslationMode,
    manual_language: String,
    audio_rx: Receiver<Vec<f32>>,
    events: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
    voice: Option<VoiceSetup>,
) -> Result<()> {
    let mut namer = SpeakerNamer { setup: voice, model: None, reported: None, isolator: None, isolation_failed: false };
    let _ = events.send(UiEvent::Status("Loading Whisper Medium".to_owned()));
    let use_gpu = cfg!(feature = "cuda");
    let mut context_parameters = WhisperContextParameters::default();
    context_parameters.use_gpu(use_gpu);
    let context = WhisperContext::new_with_params(&model_path, context_parameters)
        .with_context(|| format!("could not load Whisper model from {}", model_path.display()))?;
    let mut state = context.create_state().context("could not create the Whisper translation state")?;
    let backend = if use_gpu { "NVIDIA CUDA" } else { "CPU" };
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    let _ = events.send(UiEvent::EngineReady { backend: backend.to_owned() });

    let mut splitter = PhraseSplitter::new();
    let mut ready = VecDeque::<Phrase>::new();
    let mut language = LanguageCache {
        code: matches!(mode, TranslationMode::Manual).then(|| manual_language.clone()),
        checked_at: None,
        fixed: matches!(mode, TranslationMode::Manual),
    };
    // Measured processing time per second of audio; drives the live line.
    let mut speed_ratio = 1.0_f32;
    let mut last_partial = Instant::now();
    let mut audio_open = true;

    while !stop.load(Ordering::Relaxed) {
        if audio_open {
            match audio_rx.recv_timeout(Duration::from_millis(60)) {
                Ok(block) => splitter.push(&block, &mut ready),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => audio_open = false,
            }
            while let Ok(block) = audio_rx.try_recv() {
                splitter.push(&block, &mut ready);
            }
        }
        if !audio_open {
            splitter.flush(&mut ready);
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
            let lines = transcribe(&mut state, &phrase.samples, mode, &mut language, threads, false, &events)?;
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
        if speed_ratio < 0.45 && last_partial.elapsed() >= PARTIAL_INTERVAL && !language.is_stale() {
            if let Some(audio) = splitter.in_progress() {
                let audio = audio.to_vec();
                last_partial = Instant::now();
                let lines = transcribe(&mut state, &audio, mode, &mut language, threads, true, &events)?;
                let _ = events.send(UiEvent::Partial(lines.join(" ")));
            }
        }
    }
    Ok(())
}

fn transcribe(
    state: &mut whisper_rs::WhisperState,
    audio: &[f32],
    mode: TranslationMode,
    language: &mut LanguageCache,
    threads: usize,
    partial: bool,
    events: &Sender<UiEvent>,
) -> Result<Vec<String>> {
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
    let detect = matches!(mode, TranslationMode::AutoNonEnglish) && !partial && language.is_stale();
    let code = if detect { None } else { language.code.clone() };
    let translate = match mode {
        TranslationMode::AlwaysEnglish => true,
        _ => code.as_deref() != Some("en"),
    };

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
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
    if !cfg!(feature = "cuda") {
        // CPU only: Whisper always encodes a 30 s window, padding short
        // phrases with silence. Encoding only the phrase's own length (plus
        // a margin) is several times faster; the GPU build keeps the full
        // window for best quality.
        params.set_audio_ctx(audio_context_for(audio.len()));
    }
    if partial {
        params.set_max_tokens(64);
        params.set_temperature_inc(0.0);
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
        if segment.no_speech_probability() > 0.6 {
            continue;
        }
        let text = segment.to_str_lossy().map(|t| t.trim().to_owned()).unwrap_or_default();
        if let Some(clean) = clean_text(&text) {
            lines.push(clean);
        }
    }
    Ok(lines)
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
    Some(trimmed.to_owned())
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
            run_translation_worker(model.into(), mode, "en".into(), audio_rx, events_tx, worker_stop, None)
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

    #[test]
    fn stock_phrases_and_markers_are_removed() {
        assert_eq!(clean_text("[BLANK_AUDIO]"), None);
        assert_eq!(clean_text("(music)"), None);
        assert_eq!(clean_text("Thanks for watching!"), None);
        assert_eq!(clean_text("Good morning, everyone."), Some("Good morning, everyone.".to_owned()));
    }
}
