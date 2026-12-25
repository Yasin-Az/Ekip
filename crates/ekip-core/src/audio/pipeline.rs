use std::collections::VecDeque;

use nnnoiseless::{DenoiseState, FRAME_SIZE as RNNOISE_CHUNK};

use crate::audio::codec::{FRAME_SAMPLES, SAMPLE_RATE_HZ};
use crate::config::{AudioConfig, NoiseSuppressionMode, VoiceMode};

const HANGOVER_FRAMES: u8 = 25; // 25 * 20 ms = 500 ms hangover
const PREROLL_FRAMES: usize = 10; // 10 * 20 ms = 200 ms lookback buffer
const PTT_RELEASE_DELAY_FRAMES: u8 = 10; // 10 * 20 ms = 200 ms PTT release delay

// -18 dBFS target RMS (10^(-18/20)), +20 dB max AGC boost (10^(20/20)), -62 dBFS AGC floor, -1 dBFS limiter ceiling
const AGC_TARGET_RMS: f32 = 0.12589;
const AGC_MAX_BOOST: f32 = 10.0; // +20 dB max boost
const AGC_MIN_GAIN: f32 = 0.35;
const AGC_NOISE_FLOOR_RMS: f32 = 0.0008; // -62 dBFS activation floor
const MIN_MIC_GAIN_DB: f32 = -6.0;
const MAX_MIC_GAIN_DB: f32 = 30.0;
const LIMITER_THRESHOLD: f32 = 0.78; // ~ -2.15 dBFS soft knee start
const LIMITER_CEILING: f32 = 0.89125; // -1 dBFS ceiling

// Per-sample smoothing coefficients at 48 kHz:
// Fast attack (~10 ms time constant) and smooth release (~120 ms) eliminate per-frame gain clicks/pumping.
const GAIN_ATTACK_ALPHA: f32 = 0.00208;
const GAIN_RELEASE_ALPHA: f32 = 0.000174;
const INPUT_GAIN_SLEW_ALPHA: f32 = 0.004;

/// Modular noise suppressor trait.
pub trait NoiseSuppressor: Send {
    /// Processes a 10 ms (480-sample) 48 kHz mono buffer in-place (`[-1.0, 1.0]`).
    /// Returns voice activity probability in `0.0..=1.0`.
    fn process_480(&mut self, frame: &mut [f32; RNNOISE_CHUNK]) -> f32;
}

pub struct RnnoiseSuppressor {
    state: Box<DenoiseState<'static>>,
    wet_mix: f32,
    in_scaled: [f32; RNNOISE_CHUNK],
    out_scaled: [f32; RNNOISE_CHUNK],
    /// Delayed dry buffer aligned to RNNoise's 480-sample STFT synthesis latency to avoid comb filtering.
    prev_dry: [f32; RNNOISE_CHUNK],
}

impl RnnoiseSuppressor {
    pub fn new(wet_mix: f32) -> Self {
        Self {
            state: DenoiseState::new(),
            wet_mix: wet_mix.clamp(0.0, 1.0),
            in_scaled: [0.0; RNNOISE_CHUNK],
            out_scaled: [0.0; RNNOISE_CHUNK],
            prev_dry: [0.0; RNNOISE_CHUNK],
        }
    }
}

impl NoiseSuppressor for RnnoiseSuppressor {
    fn process_480(&mut self, frame: &mut [f32; RNNOISE_CHUNK]) -> f32 {
        // cpal delivers f32 in [-1.0, 1.0]; nnnoiseless expects 16-bit PCM scale [-32768.0, 32767.0].
        for (dst, &src) in self.in_scaled.iter_mut().zip(frame.iter()) {
            *dst = (src * 32768.0).clamp(-32768.0, 32767.0);
        }
        let vad_prob = self.state.process_frame(&mut self.out_scaled, &self.in_scaled);
        let wet = self.wet_mix;
        let dry = 1.0 - wet;

        for i in 0..RNNOISE_CHUNK {
            let cur_dry = frame[i];
            let denoised = (self.out_scaled[i] / 32768.0).clamp(-1.0, 1.0);
            frame[i] = if dry <= 0.001 {
                denoised
            } else {
                // Phase-aligned wet + dry blend preserves natural vocal highs without comb filtering.
                (wet * denoised + dry * self.prev_dry[i]).clamp(-1.0, 1.0)
            };
            self.prev_dry[i] = cur_dry;
        }
        vad_prob
    }
}

pub struct PassthroughSuppressor;

impl NoiseSuppressor for PassthroughSuppressor {
    fn process_480(&mut self, _frame: &mut [f32; RNNOISE_CHUNK]) -> f32 {
        1.0
    }
}

/// 2nd-order Butterworth high-pass filter at 80 Hz (48 kHz sample rate).
pub struct HighPass80Hz {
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

impl HighPass80Hz {
    pub fn new() -> Self {
        let fc = 80.0_f64;
        let fs = SAMPLE_RATE_HZ as f64;
        let w0 = 2.0 * std::f64::consts::PI * fc / fs;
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

    pub fn process_in_place(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            let x0 = *s;
            let y0 = self.b0 * x0 + self.b1 * self.x1 + self.b2 * self.x2
                - self.a1 * self.y1
                - self.a2 * self.y2;
            self.x2 = self.x1;
            self.x1 = x0;
            self.y2 = self.y1;
            self.y1 = y0;
            *s = y0;
        }
    }
}

/// Smooth per-sample Auto Gain Control (max +20 dB boost, -18 dBFS target) + -1 dBFS tanh limiter.
pub struct AgcAndLimiter {
    input_gain_smoothed: f32,
    agc_gain: f32,
}

impl AgcAndLimiter {
    pub fn new() -> Self {
        Self {
            input_gain_smoothed: 1.0,
            agc_gain: 1.0,
        }
    }

    pub fn process_in_place(
        &mut self,
        samples: &mut [f32],
        target_input_gain_db: f32,
        agc_enabled: bool,
        speech_present: bool,
    ) {
        let target_input_lin =
            10.0_f32.powf(target_input_gain_db.clamp(MIN_MIC_GAIN_DB, MAX_MIC_GAIN_DB) / 20.0);

        let target_agc_gain = if agc_enabled {
            let rms_after_input = compute_rms_linear(samples) * target_input_lin;
            if rms_after_input > AGC_NOISE_FLOOR_RMS {
                let desired = (AGC_TARGET_RMS / rms_after_input).clamp(AGC_MIN_GAIN, AGC_MAX_BOOST);
                if desired < self.agc_gain || speech_present {
                    desired
                } else {
                    self.agc_gain
                }
            } else {
                self.agc_gain
            }
        } else {
            1.0
        };

        for s in samples.iter_mut() {
            // Smooth per-sample manual input gain slew
            self.input_gain_smoothed +=
                INPUT_GAIN_SLEW_ALPHA * (target_input_lin - self.input_gain_smoothed);

            // Smooth per-sample AGC envelope attack / release (zero step-clicks or pumping)
            let alpha = if target_agc_gain < self.agc_gain {
                GAIN_ATTACK_ALPHA
            } else {
                GAIN_RELEASE_ALPHA
            };
            self.agc_gain += alpha * (target_agc_gain - self.agc_gain);

            *s = soft_limit(*s * self.input_gain_smoothed * self.agc_gain);
        }
    }

    /// Raw boost path: bypasses AGC completely, applies smooth linear gain (up to +30 dB),
    /// and protects output with the -1 dBFS soft tanh limiter.
    pub fn process_raw_boost_in_place(&mut self, samples: &mut [f32], target_input_gain_db: f32) {
        let target_input_lin =
            10.0_f32.powf(target_input_gain_db.clamp(MIN_MIC_GAIN_DB, MAX_MIC_GAIN_DB) / 20.0);
        self.agc_gain = 1.0;

        for s in samples.iter_mut() {
            self.input_gain_smoothed +=
                INPUT_GAIN_SLEW_ALPHA * (target_input_lin - self.input_gain_smoothed);
            *s = soft_limit(*s * self.input_gain_smoothed);
        }
    }
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x.abs() > LIMITER_THRESHOLD {
        let sign = x.signum();
        let excess = (x.abs() - LIMITER_THRESHOLD) / (LIMITER_CEILING - LIMITER_THRESHOLD);
        sign * (LIMITER_THRESHOLD + (LIMITER_CEILING - LIMITER_THRESHOLD) * excess.tanh())
    } else {
        x
    }
}

#[derive(Debug, Clone)]
pub enum CaptureTxPacket {
    /// Active 20ms PCM frame ready for Opus encoding.
    Audio([f32; FRAME_SAMPLES]),
    /// Empty `END_OF_TALKSPURT` marker.
    EndOfTalkspurt,
}

#[cfg(test)]
pub struct CaptureOutput {
    pub packets: Vec<CaptureTxPacket>,
    pub speaking: bool,
    #[allow(dead_code)]
    pub mic_level_db: f32,
}

pub struct CapturePipeline {
    hpf: HighPass80Hz,
    suppressor: Box<dyn NoiseSuppressor>,
    suppressor_mode: NoiseSuppressionMode,
    pre_gain_smoothed: f32,
    was_raw_boost: bool,
    agc: AgcAndLimiter,
    pre_roll: VecDeque<[f32; FRAME_SAMPLES]>,
    hangover_left: u8,
    was_active: bool,
    pending_eot_packets: u8,
}

impl CapturePipeline {
    pub fn new(mode: NoiseSuppressionMode) -> Self {
        Self {
            hpf: HighPass80Hz::new(),
            suppressor: make_suppressor(mode),
            suppressor_mode: mode,
            pre_gain_smoothed: 1.0,
            was_raw_boost: false,
            agc: AgcAndLimiter::new(),
            pre_roll: VecDeque::with_capacity(PREROLL_FRAMES + 1),
            hangover_left: 0,
            was_active: false,
            pending_eot_packets: 0,
        }
    }

    pub fn set_noise_suppression(&mut self, mode: NoiseSuppressionMode) {
        if self.suppressor_mode != mode {
            self.suppressor = make_suppressor(mode);
            self.suppressor_mode = mode;
        }
    }

    /// Clears pre-roll and gate hangover state when switching between room broadcast and private whisper.
    pub fn flush_silence_state(&mut self) {
        self.pre_roll.clear();
        self.hangover_left = 0;
        self.was_active = false;
        self.pending_eot_packets = 0;
    }

    #[cfg(test)]
    pub fn process_20ms(
        &mut self,
        frame: &[f32; FRAME_SAMPLES],
        muted: bool,
        deafened: bool,
        cfg: &AudioConfig,
        ptt_active: bool,
    ) -> CaptureOutput {
        let mut packets = Vec::new();
        let (speaking, mic_level_db) = self.process_20ms_into(
            frame,
            muted,
            deafened,
            cfg,
            ptt_active,
            false,
            &mut packets,
        );
        CaptureOutput {
            packets,
            speaking,
            mic_level_db,
        }
    }

    pub fn process_20ms_into(
        &mut self,
        frame: &[f32; FRAME_SAMPLES],
        muted: bool,
        deafened: bool,
        cfg: &AudioConfig,
        ptt_active: bool,
        whisper_hold: bool,
        packets: &mut Vec<CaptureTxPacket>,
    ) -> (bool, f32) {
        self.set_noise_suppression(cfg.noise_suppression);
        packets.clear();

        if muted || deafened {
            self.pre_roll.clear();
            if self.was_active {
                self.was_active = false;
                self.hangover_left = 0;
                self.pending_eot_packets = 2;
            }
            if self.pending_eot_packets > 0 {
                self.pending_eot_packets -= 1;
                packets.push(CaptureTxPacket::EndOfTalkspurt);
            }
            return (false, -65.0);
        }

        let mut buf = *frame;

        // 1. 80 Hz High-Pass Filter removes sub-bass thumps & DC offset
        self.hpf.process_in_place(&mut buf);

        let (vad_prob, agc_gain_db, speech_hint_pre_applied) = if cfg.quiet_mic_boost {
            // Raw Boost mode: transfer any prior pre-gain smoothly so toggling never clicks,
            // bypass RNNoise & AGC completely, and apply up to +30 dB linear gain + soft limiter.
            if !self.was_raw_boost {
                self.agc.input_gain_smoothed = self.pre_gain_smoothed;
                self.pre_gain_smoothed = 1.0;
                self.was_raw_boost = true;
            }
            self.agc.process_raw_boost_in_place(&mut buf, cfg.mic_gain_db);
            (1.0, 0.0, true)
        } else {
            if self.was_raw_boost {
                self.pre_gain_smoothed = if cfg.mic_gain_db > 0.0 {
                    self.agc.input_gain_smoothed
                } else {
                    1.0
                };
                self.agc.input_gain_smoothed = if cfg.mic_gain_db > 0.0 {
                    1.0
                } else {
                    self.agc.input_gain_smoothed
                };
                self.was_raw_boost = false;
            }

            // Apply positive manual pre-gain BEFORE RNNoise so quiet speech is not misclassified as noise.
            let has_pos_pre_gain = cfg.mic_gain_db > 0.0;
            if has_pos_pre_gain || (self.pre_gain_smoothed - 1.0).abs() > 1e-4 {
                let target_pre_lin = if has_pos_pre_gain {
                    10.0_f32.powf(cfg.mic_gain_db.clamp(0.0, MAX_MIC_GAIN_DB) / 20.0)
                } else {
                    1.0
                };
                for s in buf.iter_mut() {
                    self.pre_gain_smoothed +=
                        INPUT_GAIN_SLEW_ALPHA * (target_pre_lin - self.pre_gain_smoothed);
                    *s = (*s * self.pre_gain_smoothed).clamp(-1.0, 1.0);
                }
            } else {
                self.pre_gain_smoothed = 1.0;
            }

            // 2. Persistent Noise Suppression in-place (two 10 ms 480-sample chunks)
            let (left, right) = buf.split_at_mut(RNNOISE_CHUNK);
            let c0: &mut [f32; RNNOISE_CHUNK] = left.try_into().unwrap();
            let c1: &mut [f32; RNNOISE_CHUNK] = right.try_into().unwrap();
            let vad0 = self.suppressor.process_480(c0);
            let vad1 = self.suppressor.process_480(c1);
            let vad_prob = vad0.max(vad1);

            // Avoid double-applying positive manual gain inside AgcAndLimiter.
            let remaining_gain_db = if has_pos_pre_gain {
                0.0
            } else {
                cfg.mic_gain_db
            };
            (vad_prob, remaining_gain_db, has_pos_pre_gain)
        };

        // 3. Apply remaining Mic Input Gain + Per-Sample AGC (+20 dB max, -18 dBFS target) + Soft Limiter (-1 dBFS)
        if !cfg.quiet_mic_boost {
            let speech_hint = if whisper_hold {
                true
            } else {
                match cfg.voice_mode {
                    VoiceMode::AlwaysOpen => true,
                    VoiceMode::PushToTalk => ptt_active || self.hangover_left > 0,
                    VoiceMode::VoiceActivation => {
                        let est_db = if speech_hint_pre_applied {
                            compute_rms_db(&buf)
                        } else {
                            compute_rms_db(&buf) + agc_gain_db
                        };
                        vad_prob > 0.25 || est_db >= cfg.vad_threshold_db
                    }
                }
            };
            self.agc.process_in_place(
                &mut buf,
                agc_gain_db,
                cfg.agc_enabled,
                speech_hint,
            );
        }

        // 4. Measure RMS dBFS after processing for VAD & live Settings meter
        let rms_db = compute_rms_db(&buf);

        // 5. Voice Gate (Raw Boost forces AlwaysOpen; otherwise Whisper hold, VAD, PTT, or AlwaysOpen)
        let gate_open_now = if cfg.quiet_mic_boost || whisper_hold {
            true
        } else {
            match cfg.voice_mode {
                VoiceMode::AlwaysOpen => true,
                VoiceMode::PushToTalk => ptt_active,
                VoiceMode::VoiceActivation => {
                    let rnnoise_ok = match self.suppressor_mode {
                        NoiseSuppressionMode::Light | NoiseSuppressionMode::Strong => vad_prob > 0.30,
                        NoiseSuppressionMode::Off => true,
                    };
                    rms_db >= cfg.vad_threshold_db && rnnoise_ok
                }
            }
        };

        let just_triggered = !self.was_active && gate_open_now;

        let transmit_audio = if gate_open_now {
            self.hangover_left = if cfg.quiet_mic_boost || whisper_hold {
                0
            } else {
                match cfg.voice_mode {
                    VoiceMode::VoiceActivation => HANGOVER_FRAMES,
                    VoiceMode::PushToTalk => PTT_RELEASE_DELAY_FRAMES,
                    VoiceMode::AlwaysOpen => 0,
                }
            };
            self.was_active = true;
            self.pending_eot_packets = 0;
            true
        } else if self.hangover_left > 0 {
            self.hangover_left -= 1;
            true
        } else {
            if self.was_active {
                self.was_active = false;
                self.pending_eot_packets = 2;
            }
            false
        };

        if transmit_audio {
            if just_triggered {
                // Flush the 200ms pre-roll lookback buffer so sentence/word starts are never cut off
                while let Some(prev) = self.pre_roll.pop_front() {
                    packets.push(CaptureTxPacket::Audio(prev));
                }
            }
            packets.push(CaptureTxPacket::Audio(buf));
            (true, rms_db)
        } else {
            if self.pre_roll.len() >= PREROLL_FRAMES {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(buf);

            if self.pending_eot_packets > 0 {
                self.pending_eot_packets -= 1;
                packets.push(CaptureTxPacket::EndOfTalkspurt);
            }
            (false, rms_db)
        }
    }
}

fn make_suppressor(mode: NoiseSuppressionMode) -> Box<dyn NoiseSuppressor> {
    match mode {
        NoiseSuppressionMode::Off => Box::new(PassthroughSuppressor),
        NoiseSuppressionMode::Light => Box::new(RnnoiseSuppressor::new(0.60)),
        NoiseSuppressionMode::Strong => Box::new(RnnoiseSuppressor::new(1.0)),
    }
}

pub fn compute_rms_linear(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

pub fn compute_rms_db(samples: &[f32]) -> f32 {
    let rms = compute_rms_linear(samples) as f64;
    if rms <= 1e-6 {
        -65.0
    } else {
        (20.0 * rms.log10() as f32).clamp(-65.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rnnoise_scaling_and_preroll_flush_and_eot() {
        let mut pipe = CapturePipeline::new(NoiseSuppressionMode::Off);
        let mut cfg = AudioConfig::default();
        cfg.noise_suppression = NoiseSuppressionMode::Off;
        cfg.mic_gain_db = 0.0;
        cfg.agc_enabled = false;
        cfg.vad_threshold_db = -45.0;

        // Feed 4 quiet frames into the 200ms pre-roll buffer
        let mut quiet = [0.0f32; FRAME_SAMPLES];
        for (i, s) in quiet.iter_mut().enumerate() {
            *s = 0.0005 * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 48000.0).sin();
        }
        for _ in 0..4 {
            let out = pipe.process_20ms(&quiet, false, false, &cfg, false);
            assert!(out.packets.is_empty());
            assert!(!out.speaking);
        }

        // Now a speech frame crosses VAD threshold -> must flush all 4 pre-roll frames + current frame = 5 frames!
        let mut loud = [0.0f32; FRAME_SAMPLES];
        for (i, s) in loud.iter_mut().enumerate() {
            let env = if i > FRAME_SAMPLES - 64 {
                (FRAME_SAMPLES - i) as f32 / 64.0
            } else {
                1.0
            };
            *s = 0.03 * env * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 48000.0).sin();
        }
        let trig = pipe.process_20ms(&loud, false, false, &cfg, false);
        assert!(trig.speaking);
        assert_eq!(trig.packets.len(), 5);

        // Next 25 silent frames stay open for 500ms hangover
        let silent = [0.0f32; FRAME_SAMPLES];
        for _ in 0..HANGOVER_FRAMES {
            let out = pipe.process_20ms(&silent, false, false, &cfg, false);
            assert!(out.speaking);
            assert_eq!(out.packets.len(), 1);
            assert!(matches!(out.packets[0], CaptureTxPacket::Audio(_)));
        }

        // Next 2 frames emit END_OF_TALKSPURT, then silence
        let e1 = pipe.process_20ms(&silent, false, false, &cfg, false);
        let e2 = pipe.process_20ms(&silent, false, false, &cfg, false);
        let e3 = pipe.process_20ms(&silent, false, false, &cfg, false);
        assert!(matches!(
            e1.packets.as_slice(),
            [CaptureTxPacket::EndOfTalkspurt]
        ));
        assert!(matches!(
            e2.packets.as_slice(),
            [CaptureTxPacket::EndOfTalkspurt]
        ));
        assert!(e3.packets.is_empty());
    }

    #[test]
    fn light_and_strong_rnnoise_32768_scaling_and_smooth_agc() {
        for mode in [NoiseSuppressionMode::Light, NoiseSuppressionMode::Strong] {
            let mut pipe = CapturePipeline::new(mode);
            let mut cfg = AudioConfig::default();
            cfg.noise_suppression = mode;
            cfg.voice_mode = VoiceMode::AlwaysOpen;
            cfg.mic_gain_db = 0.0;
            cfg.agc_enabled = true;

            let mut speech = [0.0f32; FRAME_SAMPLES];
            for (i, s) in speech.iter_mut().enumerate() {
                *s = 0.04 * (2.0 * std::f32::consts::PI * 260.0 * i as f32 / 48000.0).sin();
            }
            // Feed 2 frames so RNNoise's 480-sample window settles cleanly
            let _ = pipe.process_20ms(&speech, false, false, &cfg, false);
            let out = pipe.process_20ms(&speech, false, false, &cfg, false);
            assert!(out.speaking);
            assert_eq!(out.packets.len(), 1);
            if let CaptureTxPacket::Audio(pcm) = out.packets[0] {
                let rms = compute_rms_linear(&pcm);
                assert!(rms > 0.03, "mode {mode:?} crushed speech rms={rms}");
                assert!(pcm.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            } else {
                panic!("expected Audio frame");
            }
        }
    }

    #[test]
    fn ptt_has_200ms_release_delay_before_end_of_talkspurt() {
        let mut pipe = CapturePipeline::new(NoiseSuppressionMode::Off);
        let mut cfg = AudioConfig::default();
        cfg.noise_suppression = NoiseSuppressionMode::Off;
        cfg.voice_mode = VoiceMode::PushToTalk;

        let frame = [0.02f32; FRAME_SAMPLES];
        let active = pipe.process_20ms(&frame, false, false, &cfg, true);
        assert!(active.speaking);
        assert_eq!(active.packets.len(), 1);

        // Release PTT: should hold open for 10 frames (200ms), then send EOT
        for _ in 0..PTT_RELEASE_DELAY_FRAMES {
            let tail = pipe.process_20ms(&frame, false, false, &cfg, false);
            assert!(tail.speaking);
            assert!(matches!(
                tail.packets.as_slice(),
                [CaptureTxPacket::Audio(_)]
            ));
        }
        let e1 = pipe.process_20ms(&frame, false, false, &cfg, false);
        assert!(!e1.speaking);
        assert!(matches!(
            e1.packets.as_slice(),
            [CaptureTxPacket::EndOfTalkspurt]
        ));
    }

    #[test]
    fn quiet_mic_boost_bypasses_rnnoise_and_vad_and_limits_safely() {
        // Set Strong RNNoise + strict VAD (-20 dBFS) + VoiceActivation: Raw Boost must override all three.
        let mut pipe = CapturePipeline::new(NoiseSuppressionMode::Strong);
        let mut cfg = AudioConfig::default();
        cfg.quiet_mic_boost = true;
        cfg.noise_suppression = NoiseSuppressionMode::Strong;
        cfg.voice_mode = VoiceMode::VoiceActivation;
        cfg.vad_threshold_db = -20.0;
        cfg.agc_enabled = true;
        cfg.mic_gain_db = 30.0; // ~31.62x linear gain

        // -52 dBFS quiet speech sine wave (RMS ≈ 0.00251 -> peak ≈ 0.00355)
        let amp = 0.00251 * std::f32::consts::SQRT_2;
        let mut quiet_speech = [0.0_f32; FRAME_SAMPLES];
        for (i, s) in quiet_speech.iter_mut().enumerate() {
            *s = amp * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 48_000.0).sin();
        }
        let in_rms = compute_rms_linear(&quiet_speech);

        // Run 3 frames so smoothed gain reaches full +30 dB
        let mut last_out = None;
        for _ in 0..3 {
            let out = pipe.process_20ms(&quiet_speech, false, false, &cfg, false);
            assert!(out.speaking, "quiet_mic_boost must force AlwaysOpen");
            assert_eq!(out.packets.len(), 1);
            last_out = Some(out);
        }
        let out = last_out.unwrap();
        let CaptureTxPacket::Audio(pcm) = out.packets[0] else {
            panic!("expected Audio packet");
        };
        let out_rms = compute_rms_linear(&pcm);
        assert!(
            out_rms > in_rms * 25.0,
            "expected ~+30 dB boost: in_rms={in_rms:.5}, out_rms={out_rms:.5}"
        );
        assert!(out.mic_level_db > -25.0, "mic meter db={}", out.mic_level_db);
        assert!(pcm.iter().all(|x| x.is_finite() && x.abs() <= LIMITER_CEILING + 1e-4));

        // Feed a hot loud spike -> must stay strictly bounded by -1 dBFS soft limiter (no NaN/Inf/clipping)
        let mut spike = [0.0_f32; FRAME_SAMPLES];
        for (i, s) in spike.iter_mut().enumerate() {
            *s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin();
        }
        let spike_out = pipe.process_20ms(&spike, false, false, &cfg, false);
        assert!(spike_out.speaking);
        if let CaptureTxPacket::Audio(pcm) = spike_out.packets[0] {
            assert!(pcm.iter().all(|x| x.is_finite() && x.abs() <= LIMITER_CEILING + 1e-4));
        } else {
            panic!("expected Audio packet");
        }
    }
}
