//! Audio features for the local speaker models.
//!
//! - Kaldi-compatible log-mel filter banks, as kaldi-native-fbank computes them for sherpa-onnx speaker embeddings
//!   (WeSpeaker ResNet34). Samples are scaled to the 16-bit range because the exported model reports
//!   normalize_samples=0.
//! - python_speech_features 0.6 MFCC with its defaults, which Light-ASD (talking-face detection) was trained on.
//!
//! Both are pure functions so they can be checked against the Python references outside the application.
use realfft::RealFftPlanner;

pub const RATE: usize = 16_000;
const FRAME: usize = 400;
const SHIFT: usize = 160;
const NFFT: usize = 512;

#[derive(Clone, Copy, Debug)]
pub struct FbankOptions {
    pub num_bins: usize,
    pub low_freq: f32,
    /// Values <= 0 are offsets from the Nyquist frequency (Kaldi convention).
    pub high_freq: f32,
    pub snip_edges: bool,
}

impl Default for FbankOptions {
    fn default() -> Self {
        Self { num_bins: 80, low_freq: 20.0, high_freq: 0.0, snip_edges: true }
    }
}

fn mel(freq: f32) -> f32 {
    1127.0 * (1.0 + freq / 700.0).ln()
}

fn mel_banks(options: &FbankOptions) -> Vec<Vec<f32>> {
    let nyquist = RATE as f32 / 2.0;
    let high = if options.high_freq <= 0.0 { nyquist + options.high_freq } else { options.high_freq };
    let (low_mel, high_mel) = (mel(options.low_freq), mel(high));
    let delta = (high_mel - low_mel) / (options.num_bins as f32 + 1.0);
    let width = RATE as f32 / NFFT as f32;
    (0..options.num_bins)
        .map(|bin| {
            let left = low_mel + bin as f32 * delta;
            let center = left + delta;
            let right = center + delta;
            (0..NFFT / 2)
                .map(|index| {
                    let value = mel(width * index as f32);
                    if value > left && value < right {
                        if value <= center { (value - left) / (center - left) } else { (right - value) / (right - center) }
                    } else {
                        0.0
                    }
                })
                .collect()
        })
        .collect()
}

/// Log-mel filter banks, frames x num_bins, row major. Samples are floats in [-1, 1).
pub fn kaldi_fbank(samples: &[f32], options: &FbankOptions) -> (usize, Vec<f32>) {
    let frames = if options.snip_edges {
        if samples.len() < FRAME { 0 } else { 1 + (samples.len() - FRAME) / SHIFT }
    } else {
        (samples.len() + SHIFT / 2) / SHIFT
    };
    if frames == 0 || samples.is_empty() {
        return (0, Vec::new());
    }
    let window: Vec<f32> = (0..FRAME)
        .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FRAME as f64 - 1.0)).cos()).powf(0.85) as f32)
        .collect();
    let banks = mel_banks(options);
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(NFFT);
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut power = vec![0f32; NFFT / 2 + 1];
    let mut out = Vec::with_capacity(frames * options.num_bins);
    let length = samples.len() as isize;
    let mut buffer = [0f32; FRAME];
    for frame in 0..frames {
        let start = if options.snip_edges {
            (frame * SHIFT) as isize
        } else {
            (frame * SHIFT + SHIFT / 2) as isize - (FRAME / 2) as isize
        };
        for (offset, slot) in buffer.iter_mut().enumerate() {
            let mut index = start + offset as isize;
            while index < 0 || index >= length {
                index = if index < 0 { -index - 1 } else { 2 * length - 1 - index };
            }
            *slot = samples[index as usize] * 32768.0;
        }
        let mean = buffer.iter().map(|v| *v as f64).sum::<f64>() / FRAME as f64;
        buffer.iter_mut().for_each(|v| *v -= mean as f32);
        for i in (1..FRAME).rev() {
            buffer[i] -= 0.97 * buffer[i - 1];
        }
        buffer[0] -= 0.97 * buffer[0];
        input.iter_mut().for_each(|v| *v = 0.0);
        for i in 0..FRAME {
            input[i] = buffer[i] * window[i];
        }
        fft.process(&mut input, &mut spectrum).expect("fixed FFT sizes");
        for (slot, value) in power.iter_mut().zip(spectrum.iter()) {
            *slot = value.re * value.re + value.im * value.im;
        }
        for bank in &banks {
            let energy: f32 = bank.iter().zip(power.iter()).map(|(w, p)| w * p).sum();
            out.push(energy.max(f32::EPSILON).ln());
        }
    }
    (frames, out)
}

/// python_speech_features.mfcc(signal, 16000) with defaults: 13 coefficients from 26 filters, 25 ms windows every
/// 10 ms without a window function, NFFT 512, pre-emphasis 0.97, lifter 22 and the log frame energy as coefficient 0.
/// The signal is in the 16-bit sample range, as Light-ASD read it with scipy.io.wavfile.
pub fn psf_mfcc(signal: &[f32]) -> (usize, Vec<f32>) {
    if signal.is_empty() {
        return (0, Vec::new());
    }
    let mut emphasized = Vec::with_capacity(signal.len());
    emphasized.push(signal[0] as f64);
    for i in 1..signal.len() {
        emphasized.push(signal[i] as f64 - 0.97 * signal[i - 1] as f64);
    }
    let count = if emphasized.len() <= FRAME { 1 } else { 1 + ((emphasized.len() - FRAME) as f64 / SHIFT as f64).ceil() as usize };
    let padded_length = (count - 1) * SHIFT + FRAME;
    emphasized.resize(padded_length.max(emphasized.len()), 0.0);
    const FILTERS: usize = 26;
    let high_mel = 2595.0 * (1.0 + (RATE as f64 / 2.0) / 700.0).log10();
    let bins: Vec<f64> = (0..FILTERS + 2)
        .map(|i| {
            let m = high_mel * i as f64 / (FILTERS + 1) as f64;
            ((NFFT + 1) as f64 * (700.0 * (10f64.powf(m / 2595.0) - 1.0)) / RATE as f64).floor()
        })
        .collect();
    let mut bank = vec![vec![0f64; NFFT / 2 + 1]; FILTERS];
    for j in 0..FILTERS {
        for i in bins[j] as usize..bins[j + 1] as usize {
            bank[j][i] = (i as f64 - bins[j]) / (bins[j + 1] - bins[j]);
        }
        for i in bins[j + 1] as usize..bins[j + 2] as usize {
            bank[j][i] = (bins[j + 2] - i as f64) / (bins[j + 2] - bins[j + 1]);
        }
    }
    let dct: Vec<Vec<f64>> = (0..13)
        .map(|k| {
            (0..FILTERS)
                .map(|n| {
                    let base = (std::f64::consts::PI * k as f64 * (2 * n + 1) as f64 / (2.0 * FILTERS as f64)).cos()
                        * (2.0 / FILTERS as f64).sqrt();
                    if k == 0 { base / 2f64.sqrt() } else { base }
                })
                .collect()
        })
        .collect();
    let lifter: Vec<f64> = (0..13).map(|n| 1.0 + 11.0 * (std::f64::consts::PI * n as f64 / 22.0).sin()).collect();
    let mut planner = RealFftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(NFFT);
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut out = Vec::with_capacity(count * 13);
    let mut logs = [0f64; FILTERS];
    for frame in 0..count {
        input.iter_mut().for_each(|v| *v = 0.0);
        input[..FRAME].copy_from_slice(&emphasized[frame * SHIFT..frame * SHIFT + FRAME]);
        fft.process(&mut input, &mut spectrum).expect("fixed FFT sizes");
        let power: Vec<f64> = spectrum.iter().map(|v| (v.re * v.re + v.im * v.im) / NFFT as f64).collect();
        let mut energy: f64 = power.iter().sum();
        if energy == 0.0 {
            energy = f64::EPSILON;
        }
        for (j, filter) in bank.iter().enumerate() {
            let value: f64 = filter.iter().zip(power.iter()).map(|(w, p)| w * p).sum();
            logs[j] = if value == 0.0 { f64::EPSILON } else { value }.ln();
        }
        for (k, row) in dct.iter().enumerate() {
            let value: f64 = row.iter().zip(logs.iter()).map(|(c, l)| c * l).sum();
            out.push(if k == 0 { energy.ln() } else { value * lifter[k] } as f32);
        }
    }
    (count, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fbank_frame_counts_follow_kaldi() {
        let samples = vec![0.01f32; 16_000];
        let (frames, values) = kaldi_fbank(&samples, &FbankOptions::default());
        assert_eq!(frames, 98);
        assert_eq!(values.len(), 98 * 80);
        let (frames, _) = kaldi_fbank(&samples, &FbankOptions { snip_edges: false, ..FbankOptions::default() });
        assert_eq!(frames, 100);
        assert!(kaldi_fbank(&samples[..399], &FbankOptions::default()).1.is_empty());
    }

    #[test]
    fn mfcc_has_hundred_frames_a_second() {
        let signal: Vec<f32> = (0..32_000).map(|i| ((i as f32) * 0.05).sin() * 3000.0).collect();
        let (frames, values) = psf_mfcc(&signal);
        assert_eq!(frames, 199);
        assert_eq!(values.len(), frames * 13);
        assert!(values.iter().all(|v| v.is_finite()));
    }
}
