use crate::events::{TranscriptEntry, TranslationMode, UiEvent};
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, get_lang_str, get_lang_str_full};

const SAMPLE_RATE: usize = 16_000;
const WINDOW_SECONDS: usize = 8;
const COMMIT_SECONDS: usize = 6;
const WINDOW_SAMPLES: usize = SAMPLE_RATE * WINDOW_SECONDS;
const COMMIT_SAMPLES: usize = SAMPLE_RATE * COMMIT_SECONDS;
const MIN_CONFIDENCE: f32 = 0.52;

pub fn run_translation_worker(
    model_path: PathBuf,
    mode: TranslationMode,
    manual_language: String,
    audio_rx: Receiver<Vec<f32>>,
    events: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let _ = events.send(UiEvent::Status("Loading Whisper Medium".to_owned()));
    let mut context_parameters = WhisperContextParameters::default();
    context_parameters.use_gpu(cfg!(feature = "cuda"));
    let context = WhisperContext::new_with_params(&model_path, context_parameters)
        .with_context(|| format!("could not load Whisper model from {}", model_path.display()))?;
    let mut state = context.create_state().context("could not create the Whisper translation state")?;
    let backend = if cfg!(feature = "cuda") { "NVIDIA CUDA" } else { "CPU" };
    let _ = events.send(UiEvent::EngineReady { backend: backend.to_owned() });

    let mut samples = Vec::<f32>::with_capacity(WINDOW_SAMPLES * 2);
    let mut absolute_offset = 0_u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match audio_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(block) => samples.extend(block),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }

        while samples.len() >= WINDOW_SAMPLES {
            transcribe_window(
                &mut state,
                &samples[..WINDOW_SAMPLES],
                absolute_offset,
                COMMIT_SAMPLES,
                &mode,
                &manual_language,
                &events,
            )?;
            samples.drain(..COMMIT_SAMPLES);
            absolute_offset = absolute_offset.saturating_add(COMMIT_SAMPLES as u64);
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // Audio can arrive faster than inference; keep the queue moving one
            // overlapping window at a time rather than blocking the UI thread.
        }
    }

    // Keep a final partial utterance when it is long enough to be useful.
    if samples.len() >= SAMPLE_RATE * 2 {
        let commit = samples.len();
        transcribe_window(
            &mut state,
            &samples,
            absolute_offset,
            commit,
            &mode,
            &manual_language,
            &events,
        )?;
    }
    Ok(())
}

fn transcribe_window(
    state: &mut whisper_rs::WhisperState,
    audio: &[f32],
    absolute_offset_samples: u64,
    commit_samples: usize,
    mode: &TranslationMode,
    manual_language: &str,
    events: &Sender<UiEvent>,
) -> Result<()> {
    if audio.len() < SAMPLE_RATE * 2 {
        return Ok(());
    }

    let source_code: String;
    let source_name: String;
    let confidence: f32;
    if matches!(mode, TranslationMode::Manual) {
        source_code = manual_language.to_owned();
        source_name = whisper_rs::get_lang_id(manual_language)
            .and_then(get_lang_str_full)
            .unwrap_or("Unknown")
            .to_owned();
        confidence = 1.0;
    } else {
        state.pcm_to_mel(audio, 4).context("Whisper could not analyze the audio for language detection")?;
        let (language_id, probabilities) = state.lang_detect(0, 4).context("Whisper language detection failed")?;
        source_code = get_lang_str(language_id).unwrap_or("und").to_owned();
        source_name = get_lang_str_full(language_id).unwrap_or("Unknown").to_owned();
        confidence = probabilities.get(language_id as usize).copied().unwrap_or(0.0);
        let _ = events.send(UiEvent::LanguageDetected {
            code: source_code.clone(),
            name: source_name.clone(),
            confidence,
        });
        if confidence < MIN_CONFIDENCE {
            let _ = events.send(UiEvent::Status(format!(
                "Language uncertain ({:.0}% confidence); waiting for clearer speech",
                confidence * 100.0
            )));
            return Ok(());
        }
    }

    let translate = match mode {
        TranslationMode::AutoNonEnglish => source_code != "en",
        TranslationMode::AlwaysEnglish => true,
        TranslationMode::Manual => source_code != "en",
    };

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(4);
    params.set_language(Some(&source_code));
    params.set_translate(translate);
    params.set_no_context(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    state.full(params, audio).context("Whisper could not transcribe this audio window")?;

    let base_ms = absolute_offset_samples.saturating_mul(1_000) / SAMPLE_RATE as u64;
    let commit_ms = (commit_samples as u64).saturating_mul(1_000) / SAMPLE_RATE as u64;
    let window_end_ms = (audio.len() as u64).saturating_mul(1_000) / SAMPLE_RATE as u64;

    for segment in state.as_iter() {
        if segment.no_speech_probability() > 0.70 {
            continue;
        }
        let start_cs = segment.start_timestamp().max(0) as u64;
        let end_cs = segment.end_timestamp().max(0) as u64;
        let start_ms = start_cs.saturating_mul(10);
        let end_ms = end_cs.saturating_mul(10);
        // Do not commit the overlapped tail. It is decoded again in the next window.
        if end_ms > commit_ms && commit_samples < audio.len() {
            continue;
        }
        if end_ms > window_end_ms.saturating_add(100) {
            continue;
        }
        let text = segment.to_str().unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let start = Duration::from_millis(base_ms.saturating_add(start_ms));
        let end = Duration::from_millis(base_ms.saturating_add(end_ms.max(start_ms + 1)));
        let translated = translate;
        let _ = events.send(UiEvent::Transcript(TranscriptEntry {
            start,
            end,
            source_code: source_code.clone(),
            source_name: source_name.clone(),
            text,
            translated,
        }));
    }
    Ok(())
}

