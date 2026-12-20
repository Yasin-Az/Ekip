use std::f32::consts::{FRAC_PI_4, SQRT_2};

use crate::audio::codec::FRAME_SAMPLES;
use crate::config::SpatialAudioMode;

const ITD_RING_LEN: usize = 32; // Power-of-two mask (31), holds >0.65ms at 48 kHz
const ITD_MASK: usize = ITD_RING_LEN - 1;
const MAX_ITD_SAMPLES: f32 = 16.0;
/// ~55 ms exponential time constant at 48 kHz -> smooth ~200 ms pan glide.
const PAN_SLEW_ALPHA: f32 = 0.00038;

/// Maximum stereo pan excursion for each spatial audio preset.
#[inline]
pub fn max_pan_for_mode(mode: SpatialAudioMode) -> f32 {
    match mode {
        SpatialAudioMode::Off => 0.0,
        SpatialAudioMode::Natural => 0.35,
        SpatialAudioMode::Wide => 0.60,
    }
}

/// Deterministic seating pan in `[-1.0, +1.0]` for seat `idx` out of `count` remote peers.
#[inline]
pub fn compute_spatial_pan_for_index(idx: usize, count: usize, mode: SpatialAudioMode) -> f32 {
    if mode == SpatialAudioMode::Off || count <= 1 || idx >= count {
        return 0.0;
    }
    let max_p = max_pan_for_mode(mode);
    (-max_p + (idx as f32) * ((2.0 * max_p) / ((count - 1) as f32))).clamp(-1.0, 1.0)
}

/// Computes deterministic `(peer_id, target_pan)` assignments from a sorted slice of remote `peer_id`s.
pub fn compute_spatial_pans(
    sorted_remote_peer_ids: &[u16],
    mode: SpatialAudioMode,
) -> Vec<(u16, f32)> {
    let n = sorted_remote_peer_ids.len();
    sorted_remote_peer_ids
        .iter()
        .enumerate()
        .map(|(i, &pid)| (pid, compute_spatial_pan_for_index(i, n, mode)))
        .collect()
}

/// Subtle badge label for UI cards when spatial audio is active with >= 2 remote peers.
#[inline]
pub fn spatial_position_badge(pan: f32) -> &'static str {
    if pan < -0.08 {
        "L"
    } else if pan > 0.08 {
        "R"
    } else {
        "C"
    }
}

/// Normalized equal-power pan law where `g_l^2 + g_r^2 == 1.0`.
#[inline]
pub fn equal_power_gains(pan: f32) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    let theta = FRAC_PI_4 * (1.0 + p);
    (theta.cos(), theta.sin())
}

/// Equal-power pan gains scaled by `sqrt(2)` so center (`pan == 0.0`) outputs `(1.0, 1.0)`,
/// matching classic mono-to-stereo duplication loudness with zero `-3 dB` drop on toggle.
#[inline]
pub fn center_matched_pan_gains(pan: f32) -> (f32, f32) {
    let (l, r) = equal_power_gains(pan);
    (l * SQRT_2, r * SQRT_2)
}

/// Zero-allocation per-peer stereo spatializer with smooth pan slewing and fractional ITD delay.
pub struct PeerSpatialProcessor {
    current_pan: f32,
    target_pan: f32,
    ring: [f32; ITD_RING_LEN],
    write_idx: usize,
}

impl PeerSpatialProcessor {
    pub fn new(initial_pan: f32) -> Self {
        let p = initial_pan.clamp(-1.0, 1.0);
        Self {
            current_pan: p,
            target_pan: p,
            ring: [0.0; ITD_RING_LEN],
            write_idx: 0,
        }
    }

    pub fn set_target_pan(&mut self, pan: f32) {
        self.target_pan = pan.clamp(-1.0, 1.0);
    }

    #[cfg(test)]
    pub fn current_pan(&self) -> f32 {
        self.current_pan
    }

    /// Spatializes one sample, updating the fractional ITD ring buffer and pan slew.
    #[inline]
    fn step_sample(&mut self, raw: f32) -> (f32, f32) {
        let x = if raw.is_finite() { raw } else { 0.0 };

        let diff = self.target_pan - self.current_pan;
        if diff.abs() < 1e-5 {
            self.current_pan = self.target_pan;
        } else {
            self.current_pan += PAN_SLEW_ALPHA * diff;
        }

        let p = self.current_pan;
        let w = self.write_idx;
        self.ring[w] = x;

        // Subtle Interaural Time Delay on the contralateral ear:
        // pan 0.35 -> 8.4 samples (0.175 ms), pan 0.60 -> 14.4 samples (0.300 ms).
        let delay = (p.abs() * 24.0).clamp(0.0, MAX_ITD_SAMPLES);
        let delayed = if delay <= 1e-4 {
            x
        } else {
            let d_int = delay.floor() as usize;
            let frac = delay - (d_int as f32);
            let idx0 = w.wrapping_sub(d_int) & ITD_MASK;
            let idx1 = w.wrapping_sub(d_int + 1) & ITD_MASK;
            let s0 = self.ring[idx0];
            let s1 = self.ring[idx1];
            s0 + (s1 - s0) * frac
        };

        self.write_idx = (w + 1) & ITD_MASK;

        let (g_l, g_r) = center_matched_pan_gains(p);
        if p < 0.0 {
            (x * g_l, delayed * g_r)
        } else if p > 0.0 {
            (delayed * g_l, x * g_r)
        } else {
            (x * g_l, x * g_r)
        }
    }

    /// Spatializes a 20 ms mono frame and accumulates it directly into stereo mix buffers.
    pub fn process_and_accumulate(
        &mut self,
        mono: &[f32; FRAME_SAMPLES],
        peer_gain: f32,
        duck_curve: Option<&[f32; FRAME_SAMPLES]>,
        mix_l: &mut [f32; FRAME_SAMPLES],
        mix_r: &mut [f32; FRAME_SAMPLES],
    ) {
        if (self.target_pan - self.current_pan).abs() < 1e-5 {
            self.current_pan = self.target_pan;
            let p = self.current_pan;

            if p.abs() <= 1e-5 {
                // Fast-path 1: Centered — skip cos/sin and ITD ring lookups entirely.
                if let Some(duck) = duck_curve {
                    for i in 0..FRAME_SAMPLES {
                        let raw = mono[i];
                        let x = if raw.is_finite() { raw } else { 0.0 };
                        let s = x * peer_gain * duck[i];
                        mix_l[i] += s;
                        mix_r[i] += s;
                    }
                } else {
                    for i in 0..FRAME_SAMPLES {
                        let raw = mono[i];
                        let x = if raw.is_finite() { raw } else { 0.0 };
                        let s = x * peer_gain;
                        mix_l[i] += s;
                        mix_r[i] += s;
                    }
                }
                // Keep the ITD ring buffer in sync with the tail of the frame for click-free future glides.
                let start = FRAME_SAMPLES.saturating_sub(ITD_RING_LEN);
                let mut w = self.write_idx;
                for &raw in &mono[start..] {
                    self.ring[w] = if raw.is_finite() { raw } else { 0.0 };
                    w = (w + 1) & ITD_MASK;
                }
                self.write_idx = w;
                return;
            }

            // Fast-path 2: Steady non-zero pan — compute trig pan gains & ITD offsets ONCE per 20 ms frame.
            let (g_l, g_r) = center_matched_pan_gains(p);
            let delay = (p.abs() * 24.0).clamp(0.0, MAX_ITD_SAMPLES);
            let use_delay = delay > 1e-4;
            let d_int = delay.floor() as usize;
            let frac = delay - (d_int as f32);
            let is_left = p < 0.0;
            let mut w = self.write_idx;

            if let Some(duck) = duck_curve {
                for i in 0..FRAME_SAMPLES {
                    let raw = mono[i];
                    let x = if raw.is_finite() { raw } else { 0.0 };
                    self.ring[w] = x;
                    let delayed = if use_delay {
                        let idx0 = w.wrapping_sub(d_int) & ITD_MASK;
                        let idx1 = w.wrapping_sub(d_int + 1) & ITD_MASK;
                        let s0 = self.ring[idx0];
                        let s1 = self.ring[idx1];
                        s0 + (s1 - s0) * frac
                    } else {
                        x
                    };
                    w = (w + 1) & ITD_MASK;
                    let g = peer_gain * duck[i];
                    if is_left {
                        mix_l[i] += x * g_l * g;
                        mix_r[i] += delayed * g_r * g;
                    } else {
                        mix_l[i] += delayed * g_l * g;
                        mix_r[i] += x * g_r * g;
                    }
                }
            } else {
                let gl_g = g_l * peer_gain;
                let gr_g = g_r * peer_gain;
                for i in 0..FRAME_SAMPLES {
                    let raw = mono[i];
                    let x = if raw.is_finite() { raw } else { 0.0 };
                    self.ring[w] = x;
                    let delayed = if use_delay {
                        let idx0 = w.wrapping_sub(d_int) & ITD_MASK;
                        let idx1 = w.wrapping_sub(d_int + 1) & ITD_MASK;
                        let s0 = self.ring[idx0];
                        let s1 = self.ring[idx1];
                        s0 + (s1 - s0) * frac
                    } else {
                        x
                    };
                    w = (w + 1) & ITD_MASK;
                    if is_left {
                        mix_l[i] += x * gl_g;
                        mix_r[i] += delayed * gr_g;
                    } else {
                        mix_l[i] += delayed * gl_g;
                        mix_r[i] += x * gr_g;
                    }
                }
            }
            self.write_idx = w;
            return;
        }

        if let Some(duck) = duck_curve {
            for i in 0..FRAME_SAMPLES {
                let (l, r) = self.step_sample(mono[i]);
                let g = peer_gain * duck[i];
                mix_l[i] += l * g;
                mix_r[i] += r * g;
            }
        } else {
            for i in 0..FRAME_SAMPLES {
                let (l, r) = self.step_sample(mono[i]);
                mix_l[i] += l * peer_gain;
                mix_r[i] += r * peer_gain;
            }
        }
    }

    /// Renders a slice of mono samples into separate L and R buffers (used for testing).
    #[cfg(test)]
    pub fn process_stereo_block(&mut self, mono: &[f32], out_l: &mut [f32], out_r: &mut [f32]) {
        let len = mono.len().min(out_l.len()).min(out_r.len());
        for i in 0..len {
            let (l, r) = self.step_sample(mono[i]);
            out_l[i] = l;
            out_r[i] = r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_seating_positions_for_n1_through_6() {
        // N = 1 -> strictly centered even in Wide mode
        let p1 = compute_spatial_pans(&[2], SpatialAudioMode::Wide);
        assert_eq!(p1, vec![(2, 0.0)]);

        // N = 2 in Wide -> [-0.60, +0.60]
        let p2 = compute_spatial_pans(&[1, 3], SpatialAudioMode::Wide);
        assert_eq!(p2.len(), 2);
        assert!((p2[0].1 - (-0.60)).abs() < 1e-5);
        assert!((p2[1].1 - 0.60).abs() < 1e-5);

        // Check ~90% / 10% power distribution at edges in Wide mode
        let (gl_left, gr_left) = equal_power_gains(p2[0].1);
        assert!((gl_left * gl_left - 0.9045).abs() < 0.01);
        assert!((gr_left * gr_left - 0.0955).abs() < 0.01);

        // N = 3 -> [-0.60, 0.0, +0.60]
        let p3 = compute_spatial_pans(&[1, 2, 3], SpatialAudioMode::Wide);
        assert!((p3[0].1 - (-0.60)).abs() < 1e-5);
        assert!(p3[1].1.abs() < 1e-5);
        assert!((p3[2].1 - 0.60).abs() < 1e-5);

        // N = 4 -> [-0.60, -0.20, +0.20, +0.60]
        let p4 = compute_spatial_pans(&[1, 2, 3, 4], SpatialAudioMode::Wide);
        assert!((p4[0].1 - (-0.60)).abs() < 1e-5);
        assert!((p4[1].1 - (-0.20)).abs() < 1e-5);
        assert!((p4[2].1 - 0.20).abs() < 1e-5);
        assert!((p4[3].1 - 0.60).abs() < 1e-5);

        // N = 5 and N = 6 symmetric span in Natural
        for n in [5usize, 6] {
            let ids: Vec<u16> = (1..=n as u16).collect();
            let pn = compute_spatial_pans(&ids, SpatialAudioMode::Natural);
            assert_eq!(pn.len(), n);
            assert!((pn[0].1 + pn[n - 1].1).abs() < 1e-5);
            assert!((pn[0].1 - (-0.35)).abs() < 1e-5);
            assert!((pn[n - 1].1 - 0.35).abs() < 1e-5);
        }

        // Mode Off always centers regardless of N
        let p_off = compute_spatial_pans(&[1, 2, 3, 4], SpatialAudioMode::Off);
        assert!(p_off.iter().all(|&(_, p)| p == 0.0));
    }

    #[test]
    fn equal_power_conservation_and_center_loudness_match() {
        for step in -20..=20 {
            let pan = (step as f32) / 20.0;
            let (gl, gr) = equal_power_gains(pan);
            let pwr = gl * gl + gr * gr;
            assert!(
                (pwr - 1.0).abs() < 1e-5,
                "equal power violated at pan={pan}: {pwr}"
            );

            let (cl, cr) = center_matched_pan_gains(pan);
            assert!((cl * cl + cr * cr - 2.0).abs() < 1e-5);
        }
        let (c0_l, c0_r) = center_matched_pan_gains(0.0);
        assert!((c0_l - 1.0).abs() < 1e-5);
        assert!((c0_r - 1.0).abs() < 1e-5);
    }

    #[test]
    fn itd_delay_and_smooth_pan_slew_stay_finite_and_converge() {
        let mut proc = PeerSpatialProcessor::new(-0.60);
        proc.set_target_pan(0.60);

        let mut mono = [0.0f32; FRAME_SAMPLES];
        for (i, s) in mono.iter_mut().enumerate() {
            *s = 0.25 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
        }
        let mut out_l = [0.0f32; FRAME_SAMPLES];
        let mut out_r = [0.0f32; FRAME_SAMPLES];

        // 15 frames = 300 ms -> pan should glide smoothly and converge near +0.60
        for _ in 0..15 {
            proc.process_stereo_block(&mono, &mut out_l, &mut out_r);
            assert!(out_l.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            assert!(out_r.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
        }
        assert!(
            (proc.current_pan() - 0.60).abs() < 0.02,
            "pan did not converge smoothly: {}",
            proc.current_pan()
        );
    }

    #[test]
    fn fast_paths_match_per_sample_reference_within_1e5() {
        let mut mono = [0.0f32; FRAME_SAMPLES];
        for (i, s) in mono.iter_mut().enumerate() {
            *s = 0.35 * (2.0 * std::f32::consts::PI * 520.0 * i as f32 / 48_000.0).sin();
        }
        let mut duck = [1.0f32; FRAME_SAMPLES];
        for (i, d) in duck.iter_mut().enumerate() {
            *d = 0.55 + 0.45 * (i as f32 / FRAME_SAMPLES as f32);
        }

        for pan in [0.0_f32, -0.35, 0.35, -0.60, 0.60] {
            for use_duck in [false, true] {
                let mut ref_proc = PeerSpatialProcessor::new(pan);
                let mut fast_proc = PeerSpatialProcessor::new(pan);

                let mut ref_l = [0.0f32; FRAME_SAMPLES];
                let mut ref_r = [0.0f32; FRAME_SAMPLES];
                ref_proc.process_stereo_block(&mono, &mut ref_l, &mut ref_r);

                let mut fast_l = [0.0f32; FRAME_SAMPLES];
                let mut fast_r = [0.0f32; FRAME_SAMPLES];
                let gain = 1.25_f32;
                fast_proc.process_and_accumulate(
                    &mono,
                    gain,
                    use_duck.then_some(&duck),
                    &mut fast_l,
                    &mut fast_r,
                );

                for i in 0..FRAME_SAMPLES {
                    let mult = if use_duck { gain * duck[i] } else { gain };
                    let el = ref_l[i] * mult;
                    let er = ref_r[i] * mult;
                    assert!(
                        (fast_l[i] - el).abs() < 1e-5 && (fast_r[i] - er).abs() < 1e-5,
                        "mismatch at pan={pan} duck={use_duck} i={i}: got ({}, {}), want ({el}, {er})",
                        fast_l[i],
                        fast_r[i]
                    );
                }

                // Verify ring buffer stayed synced after fast path by checking a subsequent pan glide
                ref_proc.set_target_pan(0.45);
                fast_proc.set_target_pan(0.45);
                ref_proc.process_stereo_block(&mono, &mut ref_l, &mut ref_r);
                fast_l.fill(0.0);
                fast_r.fill(0.0);
                fast_proc.process_and_accumulate(&mono, 1.0, None, &mut fast_l, &mut fast_r);
                for i in 0..FRAME_SAMPLES {
                    assert!(
                        (fast_l[i] - ref_l[i]).abs() < 1e-5 && (fast_r[i] - ref_r[i]).abs() < 1e-5,
                        "ring sync mismatch after pan={pan} duck={use_duck} i={i}"
                    );
                }
            }
        }
    }
}
