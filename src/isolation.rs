//! [Claude] 1.0.1: VoiceID voice isolation. Removes music, laughter and
//! sound effects so only voices remain, with Deezer's Spleeter 2-stems model
//! (MIT; the ONNX export by the sherpa-onnx project). Spleeter works at
//! 44.1 kHz on a 4096-point STFT; Salin's sound is 16 kHz, so each block is
//! raised to 44.1 kHz, separated, and brought back down. Voices never go
//! above 8 kHz in Salin's sound, so nothing is lost.
//!
//! The two models estimate the voices' and the music's spectra; the voices
//! keep v² / (v² + m²) of each spectrum bin (Spleeter's own soft mask).

use crate::dsp::{Resampler, Stft};
use ort::{session::Session, value::Tensor};
use rustfft::num_complex::Complex;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const RATE: usize = 44_100;
const SALIN_RATE: usize = 16_000;
const N_FFT: usize = 4096;
const HOP: usize = 1024;
const MODEL_BINS: usize = 1024;
const SPLIT_FRAMES: usize = 512;
/// Each block covers this much sound, plus a margin on both sides that is
/// thrown away (the edges of a block are less reliable).
const BLOCK_SECONDS: usize = 20;
const MARGIN_SECONDS: usize = 1;

pub struct VoiceIsolator {
    vocals: Session,
    music: Session,
    stft: Stft,
    up: Resampler,
    down: Resampler,
}

fn load_session(path: &Path, what: &str) -> Result<Session, String> {
    // [Claude] 1.0.6: ONNX Runtime's threads keep spinning after each run by
    // default, taking the processor from Whisper right after them (live
    // Music mode runs isolation and Whisper one after the other).
    let builder = Session::builder().map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
    let mut builder = builder.with_intra_op_spinning(false).map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
    builder.commit_from_file(path).map_err(|error| format!("could not load the {what}: {error}"))
}

impl VoiceIsolator {
    pub fn load(vocals: &Path, music: &Path) -> Result<Self, String> {
        Ok(Self {
            vocals: load_session(vocals, "voice isolation model (voices)")?,
            music: load_session(music, "voice isolation model (music)")?,
            stft: Stft::new(N_FFT, HOP),
            up: Resampler::new(SALIN_RATE, RATE),
            down: Resampler::new(RATE, SALIN_RATE),
        })
    }

    /// The voices of 16 kHz mono sound, same length. progress gets 0..1.
    pub fn isolate(&mut self, samples: &[f32], cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<Vec<f32>, String> {
        let block = BLOCK_SECONDS * SALIN_RATE;
        let margin = MARGIN_SECONDS * SALIN_RATE;
        let mut out = Vec::with_capacity(samples.len());
        let mut start = 0;
        while start < samples.len() {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let end = (start + block).min(samples.len());
            let from = start.saturating_sub(margin);
            let to = (end + margin).min(samples.len());
            let voices = self.block(&samples[from..to])?;
            out.extend_from_slice(&voices[start - from..end - from]);
            start = end;
            progress(start as f32 / samples.len().max(1) as f32);
        }
        Ok(out)
    }

    /// One block: 16 kHz in, 16 kHz voices out (same length).
    pub fn block(&mut self, samples: &[f32]) -> Result<Vec<f32>, String> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        // Silence on both sides so the first and last frames are complete.
        let mut raised = vec![0.0_f32; N_FFT];
        raised.extend(self.up.process(samples));
        let length = raised.len();
        raised.extend(std::iter::repeat_n(0.0, N_FFT + HOP));
        let (spectrum, frames) = self.stft.forward(&raised);
        let bins = self.stft.bins();
        let splits = frames.div_ceil(SPLIT_FRAMES).max(1);
        let per_channel = splits * SPLIT_FRAMES * MODEL_BINS;
        // Both of Spleeter's stereo channels get the same (mono) sound.
        let mut magnitude = vec![0.0_f32; 2 * per_channel];
        for f in 0..frames {
            for b in 0..MODEL_BINS {
                let value = spectrum[f * bins + b].norm();
                magnitude[f * MODEL_BINS + b] = value;
                magnitude[per_channel + f * MODEL_BINS + b] = value;
            }
        }
        let shape = [2_usize, splits, SPLIT_FRAMES, MODEL_BINS];
        let voices = run(&mut self.vocals, shape, magnitude.clone())?;
        let music = run(&mut self.music, shape, magnitude)?;
        let mut masked = vec![Complex::new(0.0_f32, 0.0); frames * bins];
        for f in 0..frames {
            for b in 0..MODEL_BINS {
                let v = voices[f * MODEL_BINS + b];
                let m = music[f * MODEL_BINS + b];
                let mask = (v * v + 0.5e-10) / (v * v + m * m + 1.0e-10);
                masked[f * bins + b] = spectrum[f * bins + b] * mask;
            }
        }
        let back = self.stft.inverse(&masked, frames, length);
        let mut lowered = self.down.process(&back[N_FFT.min(back.len())..]);
        lowered.resize(samples.len(), 0.0);
        Ok(lowered)
    }
}

fn run(session: &mut Session, shape: [usize; 4], input: Vec<f32>) -> Result<Vec<f32>, String> {
    let tensor = Tensor::from_array((shape, input)).map_err(|error| format!("could not prepare the voice isolation input: {error}"))?;
    let outputs = session.run(ort::inputs![tensor]).map_err(|error| format!("the voice isolation model failed: {error}"))?;
    let (_, raw) = outputs[0].try_extract_tensor::<f32>().map_err(|error| format!("could not read the voice isolation result: {error}"))?;
    let wanted = shape.iter().product::<usize>();
    if raw.len() != wanted {
        return Err(format!("the voice isolation model returned {} numbers instead of {wanted}", raw.len()));
    }
    // Only channel 0 is needed (both channels are the same sound).
    Ok(raw[..wanted / 2].to_vec())
}

/// The sound with the voices kept and the rest turned down: strength 1 keeps
/// voices only, 0 is the original.
pub fn blend(original: &[f32], voices: &[f32], strength: f32) -> Vec<f32> {
    let keep = 1.0 - strength.clamp(0.0, 1.0);
    original.iter().zip(voices).map(|(o, v)| v + keep * (o - v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_moves_between_original_and_voices() {
        let original = [1.0, 0.0];
        let voices = [0.5, 0.5];
        assert_eq!(blend(&original, &voices, 1.0), vec![0.5, 0.5]);
        assert_eq!(blend(&original, &voices, 0.0), vec![1.0, 0.0]);
        assert_eq!(blend(&original, &voices, 0.5), vec![0.75, 0.25]);
    }

    /// Real-model check: speech over a loud synthetic chord gets the chord
    /// removed. SALIN_ISOLATION_DIR = the models folder, SALIN_VOICE_A1 = a
    /// 16 kHz mono speech WAV. Run with -- --ignored --nocapture.
    #[test]
    #[ignore]
    fn isolation_removes_music() {
        let dir = std::path::PathBuf::from(std::env::var("SALIN_ISOLATION_DIR").unwrap());
        let bytes = std::fs::read(std::env::var("SALIN_VOICE_A1").unwrap()).unwrap();
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let speech: Vec<f32> = bytes[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let music: Vec<f32> = (0..speech.len())
            .map(|i| {
                let t = i as f32 / 16_000.0;
                0.12 * ((2.0 * std::f32::consts::PI * 220.0 * t).sin() + (2.0 * std::f32::consts::PI * 277.2 * t).sin() + (2.0 * std::f32::consts::PI * 329.6 * t).sin())
            })
            .collect();
        let mix: Vec<f32> = speech.iter().zip(&music).map(|(s, m)| s + m).collect();
        let mut isolator = VoiceIsolator::load(&dir.join(crate::model::ISOLATION_VOCALS.file), &dir.join(crate::model::ISOLATION_MUSIC.file)).unwrap();
        let started = std::time::Instant::now();
        let voices = isolator.isolate(&mix, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let took = started.elapsed();
        println!("{:.1} s of sound isolated in {took:?} ({:.2}× real time)", speech.len() as f32 / 16_000.0, took.as_secs_f32() / (speech.len() as f32 / 16_000.0));
        let error = |a: &[f32]| (a.iter().zip(&speech).map(|(x, s)| (x - s).powi(2)).sum::<f32>() / a.len() as f32).sqrt();
        let before = error(&mix);
        let after = error(&voices);
        println!("distance from the clean speech: before {before:.4}, after {after:.4}");
        assert!(after < before * 0.6);
    }
}
