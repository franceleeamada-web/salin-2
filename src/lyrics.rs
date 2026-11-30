//! [Claude] 1.0.6: Get lyrics. Reads a whole song file (loaded under
//! Media) in the background, without playing it: takes the singing out of
//! the music, finds the sung lines, writes each one out several times with
//! different decoding, keeps the wording that comes up most often, and saves
//! it all to the song library with the song's fingerprint. If the song is
//! already in the library (heard live before), its lines are used and
//! filled in; lines Franz edited are left alone.

use crate::engine::{self, Decode, LanguageCache, PhraseSplitter};
use crate::events::{TranslationMode, UiEvent};
use crate::isolation::{self, VoiceIsolator};
use crate::model;
use crate::songs::{self, Library, Song, FRAME_SECONDS, SAMPLE_RATE};
use crate::vad::SileroVad;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use whisper_rs::{WhisperContext, WhisperContextParameters};

/// Passes over each line, each decoding differently so two that agree are
/// two independent hearings. With an NVIDIA card: beam search on the full
/// window, greedy on a fitted window, then (lines still unsettled) beam
/// search with a little of the music left in. On the CPU, where beam search
/// and the full window cost several times more: greedy on the voices,
/// greedy with a little of the music left in, then beam search.
pub const PASSES: usize = 3;

fn pass_decoding(pass: usize, gpu: bool) -> (Decode, bool) {
    let d = |beam, full_window| Decode { partial: false, lyrics: true, beam, full_window, fallback: true };
    match (pass, gpu) {
        (0, true) => (d(true, true), false),
        (1, true) => (d(false, false), false),
        (_, true) => (d(true, false), true),
        (0, false) => (d(false, false), false),
        (1, false) => (d(false, false), true),
        (_, false) => (d(true, false), false),
    }
}
/// Lines shorter than this are padded by Whisper anyway; they are kept.
const VOICE_RMS: f32 = 0.004;

pub struct Job {
    pub samples: Arc<Vec<f32>>,
    pub library: Arc<Mutex<Library>>,
    pub model_path: PathBuf,
    pub model_name: &'static str,
    pub vad_path: PathBuf,
    pub isolation: (PathBuf, PathBuf),
    pub mode: TranslationMode,
    pub manual_language: String,
}

/// What Get lyrics did.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub id: u64,
    pub name: String,
    /// Song seconds = file seconds + offset.
    pub offset: f64,
    pub new_song: bool,
    pub lines: usize,
    pub settled: usize,
    /// Something it could not do but worked around (shown to Franz).
    pub notes: Vec<String>,
}

/// One line to write out: where it is in the file, and whether the library
/// already has it settled.
struct Slot {
    start: usize,
    end: usize,
    takes: Vec<String>,
    done: bool,
}

/// Runs the whole job. progress gets what it is doing and 0..1.
pub fn run(job: Job, cancel: &AtomicBool, progress: &mut dyn FnMut(&str, f32)) -> Result<Outcome, String> {
    let samples = job.samples.clone();
    let seconds = samples.len() as f64 / SAMPLE_RATE as f64;
    if seconds < 5.0 {
        return Err("the file is too short to be a song".to_owned());
    }
    let mut notes = Vec::new();
    progress("Taking the song's fingerprint", 0.0);
    let prints = songs::fingerprint_all(&samples);
    let (found, known): (Option<songs::Found>, Option<Song>) = {
        let library = job.library.lock().map_err(|_| "the song library is unavailable".to_owned())?;
        let found = library.find(&prints, None);
        let known = found.and_then(|f| library.get(f.id).cloned());
        (found, known)
    };
    let offset = found.map(|f| f.offset as f64 * FRAME_SECONDS).unwrap_or(0.0);
    check(cancel)?;

    // The singing without the music.
    let (vocals_path, music_path) = &job.isolation;
    let voices = if model::file_is_ready(&model::ISOLATION_VOCALS, vocals_path) && model::file_is_ready(&model::ISOLATION_MUSIC, music_path) {
        let mut isolator = VoiceIsolator::load(vocals_path, music_path)?;
        isolator.isolate(&samples, cancel, &mut |p| progress("Taking the singing out of the music", p))?
    } else {
        notes.push("Voice isolation is not installed (Speakers tab), so the lines were written out with the music in.".to_owned());
        samples.to_vec()
    };
    check(cancel)?;

    // The lines: the library's own (so every hearing lines up), then sung
    // parts it does not have yet.
    progress("Finding the sung lines", 0.0);
    let to_sample = |song_seconds: f64| (((song_seconds - offset) * SAMPLE_RATE as f64).max(0.0) as usize).min(samples.len());
    let mut slots: Vec<Slot> = Vec::new();
    if let Some(song) = &known {
        for line in &song.lines {
            let (start, end) = (to_sample(line.start), to_sample(line.end));
            if end > start + SAMPLE_RATE / 4 {
                slots.push(Slot { start, end, takes: line.takes.clone(), done: line.settled() });
            }
        }
    }
    let mut splitter = match SileroVad::load(&job.vad_path) {
        Ok(vad) => PhraseSplitter::with_vad(vad),
        Err(error) => {
            notes.push(format!("The speech detector could not be used, so lines were found by loudness: {error}"));
            PhraseSplitter::new()
        }
    };
    let mut phrases = VecDeque::new();
    splitter.push(&voices, &mut phrases);
    splitter.flush(&mut phrases);
    for phrase in phrases {
        let start = phrase.start_sample as usize;
        let end = (start + phrase.samples.len()).min(samples.len());
        let shared: usize = slots.iter().map(|s| end.min(s.end).saturating_sub(start.max(s.start))).sum();
        if shared * 2 < end - start {
            slots.push(Slot { start, end, takes: Vec::new(), done: false });
        }
    }
    slots.sort_by_key(|s| s.start);
    check(cancel)?;

    progress(&format!("Loading {}", job.model_name), 0.0);
    let mut parameters = WhisperContextParameters::default();
    parameters.use_gpu(cfg!(feature = "cuda"));
    let context = WhisperContext::new_with_params(&job.model_path, parameters).map_err(|e| format!("could not load {}: {e}", job.model_name))?;
    let mut state = context.create_state().map_err(|e| format!("could not set up {}: {e}", job.model_name))?;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    engine::warm_up(&mut state, threads);
    let mut language = LanguageCache::for_mode(job.mode, &job.manual_language);
    // Language notes go nowhere here; the lines carry the text.
    let (events, _unused) = std::sync::mpsc::channel::<UiEvent>();
    let mut new_takes: Vec<(usize, String)> = Vec::new();
    for pass in 0..PASSES {
        let todo: Vec<usize> = (0..slots.len()).filter(|&i| !slots[i].done).collect();
        for (n, &i) in todo.iter().enumerate() {
            check(cancel)?;
            progress(&format!("Writing out the lines (pass {} of {PASSES})", pass + 1), n as f32 / todo.len().max(1) as f32);
            let slot = &slots[i];
            let sung = &voices[slot.start..slot.end];
            let text = if isolation_used(&notes) && rms(sung) < VOICE_RMS {
                String::new()
            } else {
                let (how, with_music) = pass_decoding(pass, cfg!(feature = "cuda"));
                let blended;
                let sound = if with_music && isolation_used(&notes) {
                    blended = isolation::blend(&samples[slot.start..slot.end], sung, 0.8);
                    &blended[..]
                } else {
                    sung
                };
                engine::decode(&mut state, sound, job.mode, &mut language, threads, how, &events).map_err(|e| format!("{e:#}"))?.join(" ")
            };
            let slot = &mut slots[i];
            slot.takes.push(text.clone());
            new_takes.push((i, text));
            slot.done = agree(&slot.takes);
        }
    }
    check(cancel)?;

    // Into the library.
    progress("Saving to the song library", 1.0);
    let mut library = job.library.lock().map_err(|_| "the song library is unavailable".to_owned())?;
    let id = match found.filter(|f| library.get(f.id).is_some()) {
        Some(f) => f.id,
        None => library.create(),
    };
    let to_song = |sample: usize| sample as f64 / SAMPLE_RATE as f64 + offset;
    if let Some(song) = library.get_mut(id) {
        song.from_file = true;
        for (i, text) in new_takes {
            song.add_take(to_song(slots[i].start), to_song(slots[i].end), text);
        }
    }
    let shift = songs::frame_at(offset);
    let shifted: Vec<songs::Print> = prints.iter().filter_map(|&(h, f)| u32::try_from(f as i64 + shift).ok().map(|f| (h, f))).collect();
    library.add_prints(id, &shifted, offset.max(0.0), offset + seconds);
    library.save(id)?;
    let song = library.get(id).ok_or_else(|| "the song left the library while it was saved".to_owned())?;
    Ok(Outcome {
        id,
        name: song.name.clone(),
        offset,
        new_song: found.is_none(),
        lines: song.lyric_lines().count(),
        settled: song.settled_count(),
        notes,
    })
}

fn isolation_used(notes: &[String]) -> bool {
    !notes.iter().any(|n| n.starts_with("Voice isolation is not installed"))
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// Two takes with the same wording.
fn agree(takes: &[String]) -> bool {
    let line = songs::Line { takes: takes.to_vec(), ..Default::default() };
    line.settled()
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("cancelled".to_owned()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole job on a real song (set SALIN_TEST_SONG to a song file's sound
    /// as 16 kHz mono WAV, SALIN_TEST_MODEL to a Whisper model, and
    /// SALIN_TEST_MODELS to the models folder).
    #[test]
    #[ignore]
    fn get_lyrics_on_a_real_song() {
        let wav = std::env::var("SALIN_TEST_SONG").expect("SALIN_TEST_SONG");
        let models = PathBuf::from(std::env::var("SALIN_TEST_MODELS").expect("SALIN_TEST_MODELS"));
        let model = PathBuf::from(std::env::var("SALIN_TEST_MODEL").expect("SALIN_TEST_MODEL"));
        let bytes = std::fs::read(&wav).unwrap();
        let data_at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let samples: Vec<f32> = bytes[data_at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let dir = std::env::temp_dir().join(format!("salin-lyrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let library = Arc::new(Mutex::new(Library::empty(dir.clone())));
        let job = || Job {
            samples: Arc::new(samples.clone()),
            library: library.clone(),
            model_path: model.clone(),
            model_name: "test model",
            vad_path: models.join(model::VAD.file),
            isolation: (models.join(model::ISOLATION_VOCALS.file), models.join(model::ISOLATION_MUSIC.file)),
            mode: TranslationMode::AutoNonEnglish,
            manual_language: "en".to_owned(),
        };
        let started = std::time::Instant::now();
        let first = run(job(), &AtomicBool::new(false), &mut |what, p| eprintln!("{:7.1} s  {what} {:.0}%", started.elapsed().as_secs_f32(), p * 100.0)).unwrap();
        eprintln!("first run {:.1} s for {:.1} s of song: {first:?}", started.elapsed().as_secs_f32(), samples.len() as f32 / 16000.0);
        for line in &library.lock().unwrap().get(first.id).unwrap().lines {
            eprintln!("{:6.1}-{:6.1} {:?} {}", line.start, line.end, line.takes, if line.settled() { "settled" } else { "" });
        }
        assert!(first.new_song && first.lines > 0);
        // A second run finds the same song and only works on what is unsettled.
        let second = run(job(), &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(second.id, first.id);
        assert!(!second.new_song);
        assert!(second.offset.abs() < 0.1);
        assert!(second.settled >= first.settled);
        eprintln!("second run {:.1} s in all", started.elapsed().as_secs_f32());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
