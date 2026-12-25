use std::f64::consts::PI;

use nnnoiseless::{DenoiseState, FRAME_SIZE as RNNOISE_CHUNK};

use crate::audio::codec::{FRAME_SAMPLES, SAMPLE_RATE_HZ};
use crate::audio::pipeline::compute_rms_linear;

const RX_RNNOISE_WET_MIX: f32 = 0.80;

// Gentle RX auto-leveler targets (-20 dBFS RMS, +9 dB max boost, -1 dBFS soft ceiling)
const RX_TARGET_RMS: f32 = 0.10; // 10^(-20/20)
const RX_MAX_BOOST: f32 = 2.81838; // 10^(9/20) = +9 dB
const RX_MIN_GAIN: f32 = 0.35;
const RX_LIMITER_THRESHOLD: f32 = 0.78;
const RX_LIMITER_CEILING: f32 = 0.89125; // -1 dBFS
const RX_ATTACK_ALPHA: f32 = 0.002083; // ~10 ms at 48 kHz
const RX_RELEASE_ALPHA: f32 = 0.000116; // ~180 ms at 48 kHz

#[derive(Debug, Clone)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    fn highpass_90hz() -> Self {
        let fc = 90.0_f64;
        let fs = SAMPLE_RATE_HZ as f64;
        let w0 = 2.0 * PI * fc / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0_f64).sqrt();

        let a0 = 1.0 + alpha;
        let b0 = ((1.0 + cos_w0) * 0.5) / a0;
        let b1 = (-(1.0 + cos_w0)) / a0;
        let b2 = ((1.0 + cos_w0) * 0.5) / a0;
        let a1 = (-2.0 * cos_w0) / a0;
        let a2 = (1.0 - alpha) / a0;

        Self {
            b0: b0 as f32,
            b1: b1 as f32,
            b2: b2 as f32,
            a1: a1 as f32,
            a2: a2 as f32,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    /// RBJ Audio EQ Cookbook peaking EQ filter.
    fn peaking_eq(freq_hz: f64, q: f64, gain_db: f64) -> Self {
        let fs = SAMPLE_RATE_HZ as f64;
        let a_lin = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq_hz / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let a0 = 1.0 + alpha / a_lin;
        let b0 = (1.0 + alpha * a_lin) / a0;
        let b1 = (-2.0 * cos_w0) / a0;
        let b2 = (1.0 - alpha * a_lin) / a0;
        let a1 = (-2.0 * cos_w0) / a0;
        let a2 = (1.0 - alpha / a_lin) / a0;

        Self {
            b0: b0 as f32,
            b1: b1 as f32,
            b2: b2 as f32,
            a1: a1 as f32,
            a2: a2 as f32,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    #[inline]
    fn process_sample(&mut self, x0: f32) -> f32 {
        let y0 = self.b0 * x0 + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x0;
        self.y2 = self.y1;
        self.y1 = y0;
        y0
    }

    fn process_in_place(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            *s = self.process_sample(x);
        }
    }
}

/// Listener-side per-peer RX voice enhancement processor:
/// 1) Persistent RNNoise denoising (80% wet blend with phase-aligned dry signal)
/// 2) 2nd-order Butterworth HPF @ 90 Hz + +3.5 dB Presence Peaking EQ @ 3 kHz (Q=1.0)
/// 3) Smooth per-sample RX Auto-Leveler (+9 dB max, -20 dBFS target) + -1 dBFS soft limiter.
pub struct PeerEnhanceProcessor {
    denoise: Box<DenoiseState<'static>>,
    in_scaled: [f32; RNNOISE_CHUNK],
    out_scaled: [f32; RNNOISE_CHUNK],
    prev_dry: [f32; RNNOISE_CHUNK],
    hpf_90hz: Biquad,
    presence_eq: Biquad,
    level_gain: f32,
}

impl PeerEnhanceProcessor {
    pub fn new() -> Self {
        Self {
            denoise: DenoiseState::new(),
            in_scaled: [0.0; RNNOISE_CHUNK],
            out_scaled: [0.0; RNNOISE_CHUNK],
            prev_dry: [0.0; RNNOISE_CHUNK],
            hpf_90hz: Biquad::highpass_90hz(),
            presence_eq: Biquad::peaking_eq(3000.0, 1.0, 3.5),
            level_gain: 1.0,
        }
    }

    fn denoise_480(&mut self, chunk: &mut [f32; RNNOISE_CHUNK]) {
        for (dst, &src) in self.in_scaled.iter_mut().zip(chunk.iter()) {
            let clean = if src.is_finite() { src } else { 0.0 };
            *dst = (clean * 32768.0).clamp(-32768.0, 32767.0);
        }
        let _ = self.denoise.process_frame(&mut self.out_scaled, &self.in_scaled);
        let wet = RX_RNNOISE_WET_MIX;
        let dry = 1.0 - wet;

        for i in 0..RNNOISE_CHUNK {
            let cur_dry = if chunk[i].is_finite() { chunk[i] } else { 0.0 };
            let denoised = (self.out_scaled[i] / 32768.0).clamp(-1.0, 1.0);
            chunk[i] = (wet * denoised + dry * self.prev_dry[i]).clamp(-1.0, 1.0);
            self.prev_dry[i] = cur_dry;
        }
    }

    /// Processes a decoded 20 ms mono frame (`960` samples at 48 kHz) in-place with zero allocations.
    pub fn process_20ms(&mut self, frame: &mut [f32; FRAME_SAMPLES]) {
        // 1. RX RNNoise (two 10 ms 480-sample chunks)
        let (left, right) = frame.split_at_mut(RNNOISE_CHUNK);
        let c0: &mut [f32; RNNOISE_CHUNK] = left.try_into().unwrap();
        let c1: &mut [f32; RNNOISE_CHUNK] = right.try_into().unwrap();
        self.denoise_480(c0);
        self.denoise_480(c1);

        // 2. Voice Clarity EQ: 90 Hz Butterworth HPF + +3.5 dB Presence Boost @ 3 kHz
        self.hpf_90hz.process_in_place(frame);
        self.presence_eq.process_in_place(frame);

        // 3. Gentle RX Auto-Leveler & Soft Limiter (-1 dBFS)
        let rms = compute_rms_linear(frame);
        let target_gain = if rms > 0.002 {
            (RX_TARGET_RMS / rms).clamp(RX_MIN_GAIN, RX_MAX_BOOST)
        } else {
            self.level_gain
        };

        for s in frame.iter_mut() {
            let alpha = if target_gain < self.level_gain {
                RX_ATTACK_ALPHA
            } else {
                RX_RELEASE_ALPHA
            };
            self.level_gain += alpha * (target_gain - self.level_gain);

            let x = if s.is_finite() { *s * self.level_gain } else { 0.0 };
            let limited = if x.abs() > RX_LIMITER_THRESHOLD {
                let sign = x.signum();
                let excess =
                    (x.abs() - RX_LIMITER_THRESHOLD) / (RX_LIMITER_CEILING - RX_LIMITER_THRESHOLD);
                sign * (RX_LIMITER_THRESHOLD + (RX_LIMITER_CEILING - RX_LIMITER_THRESHOLD) * excess.tanh())
            } else {
                x
            };
            *s = limited.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_stays_near_zero_and_no_nan() {
        let mut proc = PeerEnhanceProcessor::new();
        let mut frame = [0.0_f32; FRAME_SAMPLES];
        for _ in 0..10 {
            proc.process_20ms(&mut frame);
            assert!(frame.iter().all(|x| x.is_finite() && x.abs() < 1e-4));
        }
    }

    #[test]
    fn hpf_attenuates_40hz_and_eq_boosts_3khz_and_bounds_loud_peaks() {
        let mut proc_low = PeerEnhanceProcessor::new();
        let mut low = [0.0_f32; FRAME_SAMPLES];
        let mut low_rms_out = 0.0_f32;
        for block in 0..8 {
            for (i, s) in low.iter_mut().enumerate() {
                let sample_idx = block * FRAME_SAMPLES + i;
                *s = 0.25 * (2.0 * std::f32::consts::PI * 40.0 * sample_idx as f32 / 48000.0).sin();
            }
            proc_low.process_20ms(&mut low);
            low_rms_out = compute_rms_linear(&low);
        }
        assert!(
            low_rms_out < 0.08,
            "90Hz HPF + RNNoise should strongly attenuate 40Hz rumble (rms={low_rms_out})"
        );

        // Standalone Clarity EQ check: 3 kHz gets +3.5 dB presence boost relative to unity
        let mut eq = Biquad::peaking_eq(3000.0, 1.0, 3.5);
        let mut tone_3k = [0.0_f32; FRAME_SAMPLES];
        for block in 0..6 {
            for (i, s) in tone_3k.iter_mut().enumerate() {
                let sample_idx = block * FRAME_SAMPLES + i;
                *s = 0.10 * (2.0 * std::f32::consts::PI * 3000.0 * sample_idx as f32 / 48000.0).sin();
            }
            eq.process_in_place(&mut tone_3k);
        }
        let eq_rms = compute_rms_linear(&tone_3k);
        let in_rms = 0.10 / std::f32::consts::SQRT_2;
        assert!(
            eq_rms > in_rms * 1.35,
            "3kHz presence EQ should boost ~+3.5dB (in={in_rms}, out={eq_rms})"
        );

        // Over-driven signal stays strictly within [-1.0, 1.0] with zero NaN/inf
        let mut hot = [0.98_f32; FRAME_SAMPLES];
        for (i, s) in hot.iter_mut().enumerate() {
            *s *= (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
        }
        proc_low.process_20ms(&mut hot);
        assert!(hot.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    }
}
