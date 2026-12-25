use std::collections::VecDeque;
use std::f32::consts::PI;

use crate::audio::codec::SAMPLE_RATE_HZ;
use crate::net::events::CueKind;

pub struct CuePlayer {
    queue: VecDeque<f32>,
}

impl CuePlayer {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::with_capacity(4800),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn enqueue(&mut self, kind: CueKind) {
        // Keep queue bounded so rapid toggling never builds lag
        if self.queue.len() > SAMPLE_RATE_HZ / 2 {
            self.queue.clear();
        }
        match kind {
            CueKind::MuteOn => {
                self.push_tone(640.0, 55, 0.14);
                self.push_tone(440.0, 75, 0.14);
            }
            CueKind::MuteOff => {
                self.push_tone(440.0, 55, 0.14);
                self.push_tone(660.0, 75, 0.14);
            }
            CueKind::DeafenOn => {
                self.push_tone(520.0, 65, 0.16);
                self.push_tone(330.0, 95, 0.16);
            }
            CueKind::DeafenOff => {
                self.push_tone(330.0, 65, 0.16);
                self.push_tone(560.0, 95, 0.16);
            }
            CueKind::PeerJoin => {
                self.push_tone(587.33, 55, 0.10);
                self.push_tone(880.0, 80, 0.10);
            }
            CueKind::PeerLeave => {
                self.push_tone(659.25, 55, 0.10);
                self.push_tone(440.0, 80, 0.10);
            }
            CueKind::PttPress => {
                self.push_tone(780.0, 24, 0.08);
            }
            CueKind::PttRelease => {
                self.push_tone(520.0, 26, 0.07);
            }
            CueKind::JoinRequest => {
                self.push_tone(659.25, 50, 0.09);
                self.push_tone(880.0, 75, 0.09);
            }
            CueKind::WhisperStart => {
                self.push_tone(620.0, 32, 0.055);
                self.push_tone(830.0, 44, 0.055);
            }
        }
    }

    fn push_tone(&mut self, freq_hz: f32, duration_ms: usize, amp: f32) {
        let n = (SAMPLE_RATE_HZ * duration_ms) / 1000;
        let fade = (n / 5).max(1);
        for i in 0..n {
            let env = if i < fade {
                i as f32 / fade as f32
            } else if i >= n - fade {
                (n - i) as f32 / fade as f32
            } else {
                1.0
            };
            let phase = 2.0 * PI * freq_hz * (i as f32 / SAMPLE_RATE_HZ as f32);
            self.queue.push_back(phase.sin() * amp * env);
        }
    }

    /// Adds queued centered cue samples into stereo `mix_l` and `mix_r` buffers (in-place).
    pub fn mix_into_stereo(&mut self, mix_l: &mut [f32], mix_r: &mut [f32]) {
        if self.queue.is_empty() {
            return;
        }
        for (l, r) in mix_l.iter_mut().zip(mix_r.iter_mut()) {
            if let Some(cue_sample) = self.queue.pop_front() {
                *l += cue_sample;
                *r += cue_sample;
            } else {
                break;
            }
        }
    }
}
