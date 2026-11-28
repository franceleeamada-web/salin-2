//! VoiceID voiceprints: turns a stretch of speech into a 256-number voiceprint
//! with the WeSpeaker ResNet34 model (VoxCeleb2, CC BY 4.0) through ONNX
//! Runtime. Two stretches of the same voice give voiceprints that point the
//! same way (high cosine similarity); different voices point elsewhere.
//!
//! The model expects Kaldi-style log mel filter banks (80 bins, 25 ms frames
//! every 10 ms, Hamming window, 16-bit sample scale), with the mean of each
//! bin removed, exactly as WeSpeaker's own Python front end computes them.

use ort::{session::Session, value::Tensor};
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::path::Path;
use std::sync::Arc;

pub const SAMPLE_RATE: usize = 16_000;
/// The model family. Voiceprints made by a different model can't be compared,
/// so every saved voiceprint records it.
pub const MODEL_ID: &str = "wespeaker-voxceleb-resnet34-LM";
pub const EMBEDDING_SIZE: usize = 256;

const FRAME_LENGTH: usize = 400; // 25 ms
const FRAME_SHIFT: usize = 160; // 10 ms
const FFT_SIZE: usize = 512;
const MEL_BINS: usize = 80;
const LOW_FREQ: f32 = 20.0;
const PREEMPHASIS: f32 = 0.97;

/// Shortest speech a voiceprint is made from. Shorter stretches say very
/// little about a voice.
pub const MIN_SPEECH_SECONDS: f32 = 0.5;
/// Long clips are cut into pieces of about this length; each piece gets its
/// own voiceprint, so one long clip counts like several short ones.
pub const PIECE_SECONDS: f32 = 3.0;

/// Kaldi log mel filter bank front end.
pub struct Fbank {
    window: Vec<f32>,
    /// For each mel bin: the first FFT bin it uses and its weights.
    mel: Vec<(usize, Vec<f32>)>,
    fft: Arc<dyn Fft<f32>>,
}

fn mel_scale(hz: f32) -> f32 {
    1127.0 * (1.0 + hz / 700.0).ln()
}

impl Default for Fbank {
    fn default() -> Self {
        Self::new()
    }
}

impl Fbank {
    pub fn new() -> Self {
        let window = (0..FRAME_LENGTH)
            .map(|i| 0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / (FRAME_LENGTH - 1) as f32).cos())
            .collect();
        let fft_bins = FFT_SIZE / 2;
        let bin_width = SAMPLE_RATE as f32 / FFT_SIZE as f32;
        let mel_low = mel_scale(LOW_FREQ);
        let mel_high = mel_scale(SAMPLE_RATE as f32 / 2.0);
        let delta = (mel_high - mel_low) / (MEL_BINS + 1) as f32;
        let mut mel = Vec::with_capacity(MEL_BINS);
        for bin in 0..MEL_BINS {
            let left = mel_low + bin as f32 * delta;
            let center = left + delta;
            let right = center + delta;
            let mut first = None;
            let mut weights = Vec::new();
            for i in 0..fft_bins {
                let m = mel_scale(bin_width * i as f32);
                let up = (m - left) / (center - left);
                let down = (right - m) / (right - center);
                let weight = up.min(down).max(0.0);
                if weight > 0.0 {
                    if first.is_none() {
                        first = Some(i);
                    }
                    weights.push(weight);
                } else if first.is_some() {
                    break;
                }
            }
            mel.push((first.unwrap_or(0), weights));
        }
        let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
        Self { window, mel, fft }
    }

    /// Number of frames Kaldi makes from this many samples (edges snipped).
    pub fn frame_count(samples: usize) -> usize {
        if samples < FRAME_LENGTH { 0 } else { 1 + (samples - FRAME_LENGTH) / FRAME_SHIFT }
    }

    /// Features for 16 kHz mono audio in -1..1: frames × 80, row by row, with
    /// each bin's mean removed.
    pub fn compute(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        let frames = Self::frame_count(samples.len());
        let mut out = vec![0.0_f32; frames * MEL_BINS];
        let mut frame = [0.0_f32; FRAME_LENGTH];
        let mut buffer = vec![Complex::new(0.0_f32, 0.0); FFT_SIZE];
        let mut scratch = vec![Complex::new(0.0_f32, 0.0); self.fft.get_inplace_scratch_len()];
        let mut power = vec![0.0_f32; FFT_SIZE / 2];
        for f in 0..frames {
            let start = f * FRAME_SHIFT;
            for (i, value) in frame.iter_mut().enumerate() {
                *value = samples[start + i] * 32768.0;
            }
            let mean = frame.iter().sum::<f32>() / FRAME_LENGTH as f32;
            for value in frame.iter_mut() {
                *value -= mean;
            }
            for i in (1..FRAME_LENGTH).rev() {
                frame[i] -= PREEMPHASIS * frame[i - 1];
            }
            frame[0] -= PREEMPHASIS * frame[0];
            for (i, slot) in buffer.iter_mut().enumerate() {
                *slot = if i < FRAME_LENGTH { Complex::new(frame[i] * self.window[i], 0.0) } else { Complex::new(0.0, 0.0) };
            }
            self.fft.process_with_scratch(&mut buffer, &mut scratch);
            for (i, p) in power.iter_mut().enumerate() {
                *p = buffer[i].norm_sqr();
            }
            let row = &mut out[f * MEL_BINS..(f + 1) * MEL_BINS];
            for (bin, (first, weights)) in self.mel.iter().enumerate() {
                let energy: f32 = weights.iter().enumerate().map(|(k, w)| w * power[first + k]).sum();
                row[bin] = energy.max(f32::EPSILON).ln();
            }
        }
        if frames > 0 {
            for bin in 0..MEL_BINS {
                let mean = (0..frames).map(|f| out[f * MEL_BINS + bin]).sum::<f32>() / frames as f32;
                for f in 0..frames {
                    out[f * MEL_BINS + bin] -= mean;
                }
            }
        }
        (out, frames)
    }
}

/// Keeps only the parts of the audio that are loud enough to be speech
/// (20 ms frames), so pauses and silence don't water down a voiceprint.
pub fn speech_only(samples: &[f32]) -> Vec<f32> {
    const FRAME: usize = SAMPLE_RATE / 50;
    let frames: Vec<f32> = samples
        .chunks(FRAME)
        .map(|chunk| (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len().max(1) as f32).sqrt())
        .collect();
    if frames.is_empty() {
        return Vec::new();
    }
    let mut sorted = frames.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let loud = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let threshold = (loud * 0.12).max(0.002);
    let mut kept = Vec::with_capacity(samples.len());
    for (index, chunk) in samples.chunks(FRAME).enumerate() {
        if frames[index] >= threshold {
            kept.extend_from_slice(chunk);
        }
    }
    kept
}

pub fn seconds(samples: usize) -> f32 {
    samples as f32 / SAMPLE_RATE as f32
}

/// Cosine similarity of two voiceprints (both already unit length).
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn normalized(mut values: Vec<f32>) -> Option<Vec<f32>> {
    let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !norm.is_finite() || norm < 1.0e-6 {
        return None;
    }
    for v in values.iter_mut() {
        *v /= norm;
    }
    Some(values)
}

/// The voiceprint model, loaded once and reused.
pub struct VoiceprintModel {
    session: Session,
    fbank: Fbank,
}

impl VoiceprintModel {
    /// Loads the model on the CPU.
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut builder = Session::builder().map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
        let session = builder
            .commit_from_file(path)
            .map_err(|error| format!("could not load the voiceprint model: {error}"))?;
        Ok(Self { session, fbank: Fbank::new() })
    }

    /// One voiceprint for this audio (16 kHz mono, -1..1). The audio should
    /// already be speech only (see speech_only).
    pub fn embed(&mut self, speech: &[f32]) -> Result<Vec<f32>, String> {
        if seconds(speech.len()) < MIN_SPEECH_SECONDS {
            return Err("too little speech for a voiceprint".to_owned());
        }
        let (features, frames) = self.fbank.compute(speech);
        let input = Tensor::from_array(([1_usize, frames, MEL_BINS], features))
            .map_err(|error| format!("could not prepare the voiceprint input: {error}"))?;
        let outputs = self
            .session
            .run(ort::inputs![input])
            .map_err(|error| format!("the voiceprint model failed: {error}"))?;
        let (_, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|error| format!("could not read the voiceprint: {error}"))?;
        if raw.len() != EMBEDDING_SIZE {
            return Err(format!("the voiceprint model returned {} numbers instead of {EMBEDDING_SIZE}", raw.len()));
        }
        normalized(raw.to_vec()).ok_or_else(|| "the voiceprint model returned an empty voiceprint".to_owned())
    }

    /// Voiceprints for a clip: silence removed, then cut into pieces of about
    /// PIECE_SECONDS (a short last piece joins the one before it). Returns the
    /// voiceprints and how many seconds of speech they came from.
    pub fn embed_clip(&mut self, samples: &[f32]) -> Result<(Vec<Vec<f32>>, f32), String> {
        let speech = speech_only(samples);
        let speech_seconds = seconds(speech.len());
        if speech_seconds < MIN_SPEECH_SECONDS {
            return Err(format!(
                "the selection has only {speech_seconds:.1} s of speech; at least {MIN_SPEECH_SECONDS:.1} s is needed"
            ));
        }
        let piece = (PIECE_SECONDS * SAMPLE_RATE as f32) as usize;
        let mut bounds = Vec::new();
        let mut start = 0;
        while start < speech.len() {
            let mut end = (start + piece).min(speech.len());
            if speech.len() - end < piece / 2 {
                end = speech.len();
            }
            bounds.push((start, end));
            start = end;
        }
        let mut prints = Vec::with_capacity(bounds.len());
        for (start, end) in bounds {
            prints.push(self.embed(&speech[start..end])?);
        }
        Ok((prints, speech_seconds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_count_matches_kaldi() {
        assert_eq!(Fbank::frame_count(399), 0);
        assert_eq!(Fbank::frame_count(400), 1);
        assert_eq!(Fbank::frame_count(16_000), 98);
    }

    #[test]
    fn mel_bins_cover_the_spectrum_in_order() {
        let fbank = Fbank::new();
        assert_eq!(fbank.mel.len(), MEL_BINS);
        let mut last = 0;
        for (first, weights) in &fbank.mel {
            assert!(!weights.is_empty());
            assert!(*first >= last);
            assert!(weights.iter().all(|w| *w > 0.0 && *w <= 1.0));
            last = *first;
        }
    }

    #[test]
    fn features_have_zero_mean_per_bin() {
        let fbank = Fbank::new();
        let audio: Vec<f32> = (0..16_000).map(|i| 0.3 * ((i as f32) * 0.05).sin() + 0.01 * ((i * 7919 % 101) as f32 / 101.0 - 0.5)).collect();
        let (features, frames) = fbank.compute(&audio);
        assert_eq!(frames, 98);
        for bin in 0..MEL_BINS {
            let mean: f32 = (0..frames).map(|f| features[f * MEL_BINS + bin]).sum::<f32>() / frames as f32;
            assert!(mean.abs() < 1.0e-3, "bin {bin} mean {mean}");
        }
        assert!(features.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn speech_only_drops_silence() {
        let mut audio = vec![0.0_f32; 16_000];
        audio.extend((0..16_000).map(|i| 0.3 * ((i as f32) * 0.05).sin()));
        audio.extend(vec![0.0_f32; 16_000]);
        let kept = speech_only(&audio);
        assert!((kept.len() as i64 - 16_000).abs() <= 320, "kept {}", kept.len());
    }

    /// Real-model check: voiceprints of the same voice are closer than those of
    /// different voices. Needs the model and three 16 kHz mono WAVs:
    /// SALIN_VOICE_MODEL, SALIN_VOICE_A1, SALIN_VOICE_A2 (same speaker as A1),
    /// SALIN_VOICE_B (another speaker). Run with -- --ignored --nocapture.
    #[test]
    #[ignore]
    fn same_voice_is_closer_than_other_voice() {
        let load = |name: &str| {
            let bytes = std::fs::read(std::env::var(name).expect(name)).unwrap();
            let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            bytes[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect::<Vec<f32>>()
        };
        let mut model = VoiceprintModel::load(Path::new(&std::env::var("SALIN_VOICE_MODEL").unwrap())).unwrap();
        let started = std::time::Instant::now();
        let a1 = model.embed(&speech_only(&load("SALIN_VOICE_A1"))).unwrap();
        println!("one voiceprint took {:?}", started.elapsed());
        let a2 = model.embed(&speech_only(&load("SALIN_VOICE_A2"))).unwrap();
        let b = model.embed(&speech_only(&load("SALIN_VOICE_B"))).unwrap();
        let same = similarity(&a1, &a2);
        let other = similarity(&a1, &b);
        println!("same voice {same:.3}, other voice {other:.3}");
        assert!(same > other + 0.1);
    }
}
