//! [Claude] 1.0.5: speech detection with Silero VAD (v6.2.3, MIT) through
//! ONNX Runtime on the CPU. It tells speech from music, noise and silence far
//! better than a loudness level, so phrases start and end on real speech,
//! quiet words are not lost and music alone never reaches Whisper.
//!
//! The model is stateful: it is fed 512-sample chunks (32 ms at 16 kHz) in
//! order, each with the last 64 samples of the chunk before it in front, and
//! hands back its state for the next chunk, as Silero's own wrapper does.

use ort::{session::Session, value::Tensor};
use std::path::Path;

pub const SAMPLE_RATE: usize = 16_000;
/// Samples per chunk the model judges.
pub const CHUNK: usize = 512;
/// Samples from the previous chunk put in front of each chunk.
const CONTEXT: usize = 64;
/// The LSTM state: 2 × 1 × 128.
const STATE: usize = 2 * 128;
/// A chunk starts speech above this probability...
pub const START_THRESHOLD: f32 = 0.5;
/// ...and speech goes on while it stays above this one (Silero's own gap).
pub const KEEP_THRESHOLD: f32 = 0.35;

pub struct SileroVad {
    session: Session,
    state: Vec<f32>,
    context: Vec<f32>,
}

impl SileroVad {
    pub fn load(path: &Path) -> Result<Self, String> {
        // [Claude] 1.0.6: the model is tiny (one thread is plenty, as Silero
        // recommends), and ONNX Runtime's threads must not keep spinning
        // after each 32 ms chunk while Whisper works.
        let builder = Session::builder().map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
        let builder = builder.with_intra_threads(1).map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
        let mut builder = builder.with_intra_op_spinning(false).map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
        let session = builder.commit_from_file(path).map_err(|error| format!("could not load the speech detector: {error}"))?;
        Ok(Self { session, state: vec![0.0; STATE], context: vec![0.0; CONTEXT] })
    }

    /// Forgets everything heard so far.
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.state.iter_mut().for_each(|v| *v = 0.0);
        self.context.iter_mut().for_each(|v| *v = 0.0);
    }

    /// How likely this chunk (CHUNK samples, 16 kHz, -1..1) is speech, 0..1.
    pub fn probability(&mut self, chunk: &[f32]) -> Result<f32, String> {
        if chunk.len() != CHUNK {
            return Err(format!("the speech detector needs {CHUNK} samples, not {}", chunk.len()));
        }
        let mut input = Vec::with_capacity(CONTEXT + CHUNK);
        input.extend_from_slice(&self.context);
        input.extend_from_slice(chunk);
        let audio = Tensor::from_array(([1_usize, CONTEXT + CHUNK], input)).map_err(|error| format!("could not prepare the speech detector input: {error}"))?;
        let state = Tensor::from_array(([2_usize, 1, 128], self.state.clone())).map_err(|error| format!("could not prepare the speech detector state: {error}"))?;
        let rate = Tensor::from_array(((), vec![SAMPLE_RATE as i64])).map_err(|error| format!("could not prepare the speech detector rate: {error}"))?;
        let outputs = self
            .session
            .run(ort::inputs!["input" => audio, "state" => state, "sr" => rate])
            .map_err(|error| format!("the speech detector failed: {error}"))?;
        let (_, probability) = outputs["output"].try_extract_tensor::<f32>().map_err(|error| format!("could not read the speech detector result: {error}"))?;
        let (_, next) = outputs["stateN"].try_extract_tensor::<f32>().map_err(|error| format!("could not read the speech detector state: {error}"))?;
        if next.len() != STATE || probability.is_empty() {
            return Err("the speech detector returned an unexpected result".to_owned());
        }
        let probability = probability[0];
        self.state.copy_from_slice(next);
        self.context.copy_from_slice(&chunk[CHUNK - CONTEXT..]);
        Ok(probability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the real model on silence and a tone, and (when SALIN_TEST_WAV is
    /// set) prints the share of a speech recording judged to be speech.
    /// SALIN_TEST_VAD=<path to silero_vad.onnx> cargo test --release vad -- --ignored --nocapture
    #[test]
    #[ignore]
    fn silero_runs_on_real_model() {
        let path = std::env::var("SALIN_TEST_VAD").expect("SALIN_TEST_VAD");
        let mut vad = SileroVad::load(Path::new(&path)).unwrap();
        let silence = vec![0.0_f32; CHUNK];
        let mut quiet = 0.0_f32;
        for _ in 0..30 {
            quiet = quiet.max(vad.probability(&silence).unwrap());
        }
        println!("silence: highest {quiet:.3}");
        assert!(quiet < START_THRESHOLD);
        vad.reset();
        let tone: Vec<f32> = (0..CHUNK * 30).map(|i| 0.3 * (i as f32 * 0.07).sin()).collect();
        let tone_max = tone.chunks(CHUNK).map(|c| vad.probability(c).unwrap()).fold(0.0_f32, f32::max);
        println!("steady tone: highest {tone_max:.3}");
        if let Ok(wav) = std::env::var("SALIN_TEST_WAV") {
            vad.reset();
            let bytes = std::fs::read(wav).unwrap();
            let at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let samples: Vec<f32> = bytes[at..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            let probs: Vec<f32> = samples.chunks_exact(CHUNK).map(|c| vad.probability(c).unwrap()).collect();
            let speech = probs.iter().filter(|p| **p > START_THRESHOLD).count();
            println!("recording: {speech} of {} chunks are speech", probs.len());
            assert!(speech > 0);
        }
    }
}
