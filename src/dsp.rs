//! [Claude] 1.0.1: small signal helpers for VoiceID's voice isolation: a
//! windowed-sinc resampler and a short-time Fourier transform with its
//! inverse.

use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::f64::consts::PI;
use std::sync::Arc;

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1.0e-9 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

/// Changes the sample rate with a windowed-sinc filter (Blackman window, 24
/// zero crossings each side). Clean enough for speech in both directions.
pub struct Resampler {
    up: usize,
    down: usize,
    half: usize,
    taps: usize,
    /// One row of taps per output phase.
    table: Vec<f32>,
}

impl Resampler {
    pub fn new(from: usize, to: usize) -> Self {
        let g = gcd(from, to).max(1);
        let up = to / g;
        let down = from / g;
        // Cut a little below the lower Nyquist so nothing folds back.
        let cutoff = if to < from { to as f64 / from as f64 } else { 1.0 } * 0.94;
        let half = (24.0 / cutoff).ceil() as usize;
        let taps = 2 * half;
        let mut table = vec![0.0_f32; up * taps];
        for phase in 0..up {
            let fraction = phase as f64 / up as f64;
            for k in 0..taps {
                let x = k as f64 - half as f64 + 1.0 - fraction;
                let w = x / half as f64;
                let window = if w.abs() >= 1.0 { 0.0 } else { 0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos() };
                table[phase * taps + k] = (cutoff * sinc(cutoff * x) * window) as f32;
            }
        }
        Self { up, down, half, taps, table }
    }

    /// Number of output samples for this many input samples.
    pub fn output_len(&self, input: usize) -> usize {
        input * self.up / self.down
    }

    pub fn process(&self, input: &[f32]) -> Vec<f32> {
        let out_len = self.output_len(input.len());
        let mut out = vec![0.0_f32; out_len];
        let len = input.len() as isize;
        for (n, slot) in out.iter_mut().enumerate() {
            let position = n * self.down;
            let base = (position / self.up) as isize;
            let phase = position % self.up;
            let row = &self.table[phase * self.taps..(phase + 1) * self.taps];
            let first = base - self.half as isize + 1;
            let k0 = (-first).max(0) as usize;
            let k1 = ((len - first).max(0) as usize).min(self.taps);
            if k0 >= k1 {
                continue;
            }
            let from = (first + k0 as isize) as usize;
            let mut acc = 0.0_f32;
            for (x, h) in input[from..from + (k1 - k0)].iter().zip(&row[k0..k1]) {
                acc += x * h;
            }
            *slot = acc;
        }
        out
    }
}

/// Short-time Fourier transform without centring (frames start at sample 0),
/// periodic Hann window, as Spleeter uses it.
pub struct Stft {
    pub n_fft: usize,
    pub hop: usize,
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
}

impl Stft {
    pub fn new(n_fft: usize, hop: usize) -> Self {
        let window = (0..n_fft).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n_fft as f64).cos()) as f32).collect();
        let mut planner = FftPlanner::new();
        Self { n_fft, hop, window, forward: planner.plan_fft_forward(n_fft), inverse: planner.plan_fft_inverse(n_fft) }
    }

    pub fn bins(&self) -> usize {
        self.n_fft / 2 + 1
    }

    pub fn frame_count(&self, samples: usize) -> usize {
        if samples < self.n_fft { 0 } else { 1 + (samples - self.n_fft) / self.hop }
    }

    /// Frames × bins, row by row.
    pub fn forward(&self, samples: &[f32]) -> (Vec<Complex<f32>>, usize) {
        let frames = self.frame_count(samples.len());
        let bins = self.bins();
        let mut out = Vec::with_capacity(frames * bins);
        let mut buffer = vec![Complex::new(0.0_f32, 0.0); self.n_fft];
        let mut scratch = vec![Complex::new(0.0_f32, 0.0); self.forward.get_inplace_scratch_len()];
        for f in 0..frames {
            let start = f * self.hop;
            for (i, slot) in buffer.iter_mut().enumerate() {
                *slot = Complex::new(samples[start + i] * self.window[i], 0.0);
            }
            self.forward.process_with_scratch(&mut buffer, &mut scratch);
            out.extend_from_slice(&buffer[..bins]);
        }
        (out, frames)
    }

    /// Overlap-add inverse, divided by the summed squared window, so an
    /// unchanged spectrum gives back the input wherever frames cover it.
    pub fn inverse(&self, spectrum: &[Complex<f32>], frames: usize, length: usize) -> Vec<f32> {
        let bins = self.bins();
        let mut out = vec![0.0_f32; length.max(frames.saturating_sub(1) * self.hop + self.n_fft)];
        let mut weight = vec![0.0_f32; out.len()];
        let mut buffer = vec![Complex::new(0.0_f32, 0.0); self.n_fft];
        let mut scratch = vec![Complex::new(0.0_f32, 0.0); self.inverse.get_inplace_scratch_len()];
        let scale = 1.0 / self.n_fft as f32;
        for f in 0..frames {
            let row = &spectrum[f * bins..(f + 1) * bins];
            buffer[..bins].copy_from_slice(row);
            for k in 1..self.n_fft - bins + 1 {
                buffer[self.n_fft - k] = row[k].conj();
            }
            self.inverse.process_with_scratch(&mut buffer, &mut scratch);
            let start = f * self.hop;
            for i in 0..self.n_fft {
                out[start + i] += buffer[i].re * scale * self.window[i];
                weight[start + i] += self.window[i] * self.window[i];
            }
        }
        for (value, w) in out.iter_mut().zip(&weight) {
            if *w > 1.0e-6 {
                *value /= w;
            }
        }
        out.truncate(length);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: usize, hz: f64, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize).map(|i| (0.5 * (2.0 * PI * hz * i as f64 / rate as f64).sin()) as f32).collect()
    }

    #[test]
    fn resampling_keeps_a_tone() {
        let input = tone(16_000, 440.0, 1.0);
        let up = Resampler::new(16_000, 44_100).process(&input);
        assert_eq!(up.len(), 44_100);
        let expected = tone(44_100, 440.0, 1.0);
        let error: f32 = up[2000..42_000].iter().zip(&expected[2000..42_000]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(error < 0.01, "upsampling error {error}");
        let down = Resampler::new(44_100, 16_000).process(&up);
        assert_eq!(down.len(), 16_000);
        let error: f32 = down[1000..15_000].iter().zip(&input[1000..15_000]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(error < 0.01, "round trip error {error}");
    }

    #[test]
    fn downsampling_removes_what_cannot_be_kept() {
        // 12 kHz cannot exist at 16 kHz; it must not fold back as 4 kHz.
        let high = tone(44_100, 12_000.0, 0.5);
        let down = Resampler::new(44_100, 16_000).process(&high);
        let loudest = down[500..7500].iter().map(|s| s.abs()).fold(0.0, f32::max);
        assert!(loudest < 0.01, "aliasing {loudest}");
    }

    #[test]
    fn stft_round_trip() {
        let stft = Stft::new(4096, 1024);
        let input: Vec<f32> = (0..30_000).map(|i| ((i * 7919 % 1000) as f32 / 1000.0 - 0.5) * 0.4).collect();
        let (spectrum, frames) = stft.forward(&input);
        let back = stft.inverse(&spectrum, frames, input.len());
        let covered = (frames - 1) * 1024 + 4096;
        let error: f32 = back[1024..covered - 1024].iter().zip(&input[1024..covered - 1024]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(error < 1.0e-4, "error {error}");
    }
}
