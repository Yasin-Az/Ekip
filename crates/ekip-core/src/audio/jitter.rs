use std::collections::BTreeMap;
use std::time::Instant;

use bytes::Bytes;

use crate::audio::codec::{OpusDecoder, FRAME_SAMPLES};
use crate::protocol::messages::VoiceDatagram;

const MIN_TARGET_FRAMES: usize = 2; // 40 ms
const DEFAULT_TARGET_FRAMES: usize = 3; // 60 ms smooth steady-state target
const MAX_TARGET_FRAMES: usize = 5; // 100 ms under jitter
const MAX_PLC_FRAMES: u8 = 4; // 80 ms cap
const MAX_BUFFERED_PACKETS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitterState {
    Idle,
    Priming,
    Active,
}

#[derive(Debug, Clone)]
struct BufferedPacket {
    opus_data: Bytes,
    end_of_talkspurt: bool,
    is_whisper: bool,
}

/// Per-peer Adaptive Jitter Buffer implementing SPEC.md Section 6:
/// - Starts at ~40 ms (2 frames), adapts up to ~100 ms (5 frames) on jitter/late arrivals.
/// - Clean `Idle` transition on `END_OF_TALKSPURT` without PLC or loss penalty.
/// - Exact FEC decode when `N` is missing and `N+1` is buffered.
/// - 4-frame (80 ms) PLC cap with fade-out on frames 3-4, then forced `Idle`.
pub struct PeerJitterBuffer {
    decoder: OpusDecoder,
    state: JitterState,
    buffer: BTreeMap<u32, BufferedPacket>,
    next_seq: u32,
    consecutive_plc: u8,
    target_depth: usize,
    stable_frames: u32,
    last_arrival: Option<Instant>,
    jitter_ms_ema: f32,
    eot_seq: Option<u32>,
    last_was_whisper: bool,
}

impl PeerJitterBuffer {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            decoder: OpusDecoder::new()?,
            state: JitterState::Idle,
            buffer: BTreeMap::new(),
            next_seq: 0,
            consecutive_plc: 0,
            target_depth: MIN_TARGET_FRAMES,
            stable_frames: 0,
            last_arrival: None,
            jitter_ms_ema: 0.0,
            eot_seq: None,
            last_was_whisper: false,
        })
    }

    #[cfg(test)]
    pub fn state(&self) -> JitterState {
        self.state
    }

    #[cfg(test)]
    pub fn target_depth(&self) -> usize {
        self.target_depth
    }

    pub fn push(&mut self, dg: VoiceDatagram) {
        self.push_at(dg, Instant::now());
    }

    pub fn push_at(&mut self, dg: VoiceDatagram, now: Instant) {
        if dg.is_dummy() || (dg.opus_data.is_empty() && !dg.is_end_of_talkspurt()) {
            return;
        }
        // Estimate inter-arrival jitter (RFC 3550 style simplified EMA around 20 ms)
        if let Some(prev) = self.last_arrival {
            let delta_ms = (now - prev).as_secs_f32() * 1000.0;
            if delta_ms < 150.0 {
                let deviation = (delta_ms - 20.0).abs();
                self.jitter_ms_ema = self.jitter_ms_ema * 0.875 + deviation * 0.125;
                self.adapt_depth();
            }
        }
        self.last_arrival = Some(now);

        if dg.is_end_of_talkspurt() {
            match self.state {
                JitterState::Idle => {
                    // Duplicate/late EOT while already Idle: ignore cleanly
                    return;
                }
                JitterState::Priming | JitterState::Active => {
                    // Record EOT boundary; if we already passed it or buffer is empty, go Idle immediately
                    if dg.audio_seq <= self.next_seq && self.buffer.is_empty() {
                        self.enter_idle();
                    } else {
                        let pkt_whisper = dg.is_whisper();
                        self.eot_seq = Some(
                            self.eot_seq
                                .map_or(dg.audio_seq, |prev| prev.min(dg.audio_seq)),
                        );
                        self.buffer.insert(
                            dg.audio_seq,
                            BufferedPacket {
                                opus_data: dg.opus_data,
                                end_of_talkspurt: true,
                                is_whisper: pkt_whisper,
                            },
                        );
                    }
                    return;
                }
            }
        }

        // Active voice datagram
        let pkt_whisper = dg.is_whisper();
        match self.state {
            JitterState::Idle => {
                self.buffer.clear();
                self.eot_seq = None;
                self.consecutive_plc = 0;
                self.last_was_whisper = pkt_whisper;
                self.next_seq = dg.audio_seq;
                self.state = JitterState::Priming;
                self.buffer.insert(
                    dg.audio_seq,
                    BufferedPacket {
                        opus_data: dg.opus_data,
                        end_of_talkspurt: false,
                        is_whisper: pkt_whisper,
                    },
                );
                if self.buffer.len() >= self.target_depth {
                    self.state = JitterState::Active;
                }
            }
            JitterState::Priming => {
                if dg.audio_seq < self.next_seq {
                    self.next_seq = dg.audio_seq;
                }
                self.insert_bounded(dg);
                if self.buffer.len() >= self.target_depth {
                    self.state = JitterState::Active;
                }
            }
            JitterState::Active => {
                if dg.audio_seq < self.next_seq {
                    // Late packet arrived after playout cursor passed it -> increase jitter target
                    self.target_depth = (self.target_depth + 1).min(MAX_TARGET_FRAMES);
                    self.stable_frames = 0;
                    return;
                }
                self.insert_bounded(dg);
            }
        }
    }

    fn insert_bounded(&mut self, dg: VoiceDatagram) {
        let is_whisper = dg.is_whisper();
        self.buffer.insert(
            dg.audio_seq,
            BufferedPacket {
                opus_data: dg.opus_data,
                end_of_talkspurt: false,
                is_whisper,
            },
        );
        while self.buffer.len() > MAX_BUFFERED_PACKETS {
            if let Some((&oldest_seq, _)) = self.buffer.iter().next() {
                self.buffer.remove(&oldest_seq);
                if oldest_seq >= self.next_seq {
                    self.next_seq = oldest_seq.wrapping_add(1);
                }
            } else {
                break;
            }
        }
    }

    fn adapt_depth(&mut self) {
        if self.jitter_ms_ema > 28.0 {
            self.target_depth = 5;
            self.stable_frames = 0;
        } else if self.jitter_ms_ema > 18.0 {
            self.target_depth = self.target_depth.max(4);
            self.stable_frames = 0;
        } else if self.jitter_ms_ema > 10.0 {
            self.target_depth = self.target_depth.max(3);
            self.stable_frames = 0;
        }
    }

    fn enter_idle(&mut self) {
        self.state = JitterState::Idle;
        self.buffer.clear();
        self.consecutive_plc = 0;
        self.eot_seq = None;
        self.last_was_whisper = false;
    }

    /// Ticks one 20 ms playout frame. Returns `true` if active audio was decoded into `out_960`,
    /// or `false` if output is silence (`Idle` or `Priming`).
    #[cfg(test)]
    pub fn pop_20ms(&mut self, out_960: &mut [f32; FRAME_SAMPLES]) -> bool {
        self.pop_20ms_with_meta(out_960).0
    }

    /// Ticks one 20 ms playout frame, returning `(active, is_whisper)`.
    pub fn pop_20ms_with_meta(&mut self, out_960: &mut [f32; FRAME_SAMPLES]) -> (bool, bool) {
        match self.state {
            JitterState::Idle => {
                out_960.fill(0.0);
                (false, false)
            }
            JitterState::Priming => {
                // If EOT already arrived while priming and no audio packets remain, go Idle
                if let Some(eot) = self.eot_seq {
                    if self.buffer.keys().all(|&s| s >= eot) {
                        self.enter_idle();
                        out_960.fill(0.0);
                        return (false, false);
                    }
                }
                if self.buffer.len() >= self.target_depth {
                    self.state = JitterState::Active;
                    return self.pop_active(out_960);
                }
                out_960.fill(0.0);
                (false, false)
            }
            JitterState::Active => self.pop_active(out_960),
        }
    }

    fn pop_active(&mut self, out_960: &mut [f32; FRAME_SAMPLES]) -> (bool, bool) {
        let n = self.next_seq;

        // Check if we reached END_OF_TALKSPURT
        if let Some(eot) = self.eot_seq {
            if n >= eot {
                self.enter_idle();
                out_960.fill(0.0);
                return (false, false);
            }
        }

        // 1. Packet N is present
        if let Some(pkt) = self.buffer.remove(&n) {
            if pkt.end_of_talkspurt || pkt.opus_data.is_empty() {
                self.enter_idle();
                out_960.fill(0.0);
                return (false, false);
            }
            self.consecutive_plc = 0;
            self.last_was_whisper = pkt.is_whisper;
            self.next_seq = n.wrapping_add(1);
            self.stable_frames = self.stable_frames.saturating_add(1);
            if self.stable_frames >= 150 && self.target_depth > MIN_TARGET_FRAMES {
                // Slowly decay target depth back toward 40-60 ms when stable (~3s)
                self.target_depth -= 1;
                self.stable_frames = 0;
            }
            // Gentle clock-drift catch-up: only advance past surplus packets if queue grows well above target (40-60ms + headroom)
            if self.buffer.len() > DEFAULT_TARGET_FRAMES + 4 {
                if let Some((&oldest_seq, oldest_pkt)) = self.buffer.iter().next() {
                    if !oldest_pkt.end_of_talkspurt && oldest_seq == self.next_seq {
                        self.buffer.remove(&oldest_seq);
                        self.next_seq = oldest_seq.wrapping_add(1);
                    }
                }
            }
            if self
                .decoder
                .decode_frame(Some(&pkt.opus_data), out_960, false)
                .is_err()
            {
                out_960.fill(0.0);
            }
            return (true, pkt.is_whisper);
        }

        // 2. Packet N is missing, AND packet N + 1 is already buffered (non-empty) -> FEC!
        let n_plus_1 = n.wrapping_add(1);
        if let Some(next_pkt) = self.buffer.get(&n_plus_1) {
            if next_pkt.end_of_talkspurt {
                // N+1 was EOT and N was dropped -> end talkspurt cleanly
                self.enter_idle();
                out_960.fill(0.0);
                return (false, false);
            }
            if !next_pkt.opus_data.is_empty() {
                // Keep packet N+1 in buffer for the next tick!
                let payload = next_pkt.opus_data.clone();
                let is_w = next_pkt.is_whisper;
                self.consecutive_plc = 0;
                self.last_was_whisper = is_w;
                self.next_seq = n_plus_1;
                self.stable_frames = 0;
                if self
                    .decoder
                    .decode_frame(Some(&payload), out_960, true)
                    .is_err()
                {
                    out_960.fill(0.0);
                }
                return (true, is_w);
            }
        }

        // 3. Packet N is missing AND N+1 is NOT buffered -> PLC up to 4 frames (80 ms cap)
        if self.consecutive_plc < MAX_PLC_FRAMES {
            self.consecutive_plc += 1;
            self.next_seq = n_plus_1;
            self.stable_frames = 0;
            let was_w = self.last_was_whisper;
            if self.decoder.decode_frame(None, out_960, false).is_err() {
                out_960.fill(0.0);
            } else if self.consecutive_plc == 3 {
                for s in out_960.iter_mut() {
                    *s *= 0.6;
                }
            } else if self.consecutive_plc == 4 {
                for s in out_960.iter_mut() {
                    *s *= 0.25;
                }
            }
            if self.consecutive_plc == MAX_PLC_FRAMES {
                // Reached 80ms cap on this frame: force Idle for subsequent ticks without penalizing depth
                self.state = JitterState::Idle;
                self.buffer.clear();
                self.consecutive_plc = 0;
                self.eot_seq = None;
                self.last_was_whisper = false;
            }
            return (true, was_w);
        }

        self.enter_idle();
        out_960.fill(0.0);
        (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::codec::OpusEncoder;
    use crate::config::BitratePreset;
    use crate::protocol::messages::FLAG_END_OF_TALKSPURT;

    fn make_opus_pkt(enc: &OpusEncoder, freq: f32) -> Bytes {
        let mut pcm = [0.0f32; FRAME_SAMPLES];
        for (i, s) in pcm.iter_mut().enumerate() {
            *s = 0.25 * (2.0 * std::f32::consts::PI * freq * i as f32 / 48000.0).sin();
        }
        let mut buf = [0u8; 400];
        let n = enc.encode_frame(&pcm, &mut buf).unwrap();
        Bytes::copy_from_slice(&buf[..n])
    }

    #[test]
    fn jitter_buffer_ordering_fec_eot_and_4_frame_plc_cap() {
        let enc = OpusEncoder::new(BitratePreset::High).unwrap();
        let mut jb = PeerJitterBuffer::new().unwrap();
        assert_eq!(jb.state(), JitterState::Idle);
        assert_eq!(jb.target_depth(), 2);

        let p10 = make_opus_pkt(&enc, 300.0);
        let p11 = make_opus_pkt(&enc, 300.0);
        let p13 = make_opus_pkt(&enc, 300.0);

        // Push out of order: 11 then 10 (priming reaches depth 2 -> Active)
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 11,
            flags: 0,
            opus_data: p11.clone(),
        });
        assert_eq!(jb.state(), JitterState::Priming);
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 10,
            flags: 0,
            opus_data: p10.clone(),
        });
        assert_eq!(jb.state(), JitterState::Active);

        // Also push 13 (12 is missing!)
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 13,
            flags: 0,
            opus_data: p13.clone(),
        });

        let mut out = [0.0f32; FRAME_SAMPLES];
        assert!(jb.pop_20ms(&mut out)); // decodes 10
        assert!(jb.pop_20ms(&mut out)); // decodes 11
        assert!(jb.pop_20ms(&mut out)); // 12 missing, 13 buffered -> FEC! (keeps 13)
        assert!(jb.pop_20ms(&mut out)); // decodes 13 normally!

        // Now buffer is empty: next 4 pops trigger PLC (frames 1..=4), then Idle on frame 5
        assert!(jb.pop_20ms(&mut out)); // PLC 1
        assert!(jb.pop_20ms(&mut out)); // PLC 2
        assert!(jb.pop_20ms(&mut out)); // PLC 3 (fade)
        assert!(jb.pop_20ms(&mut out)); // PLC 4 (fade + transitions to Idle)
        assert_eq!(jb.state(), JitterState::Idle);
        assert!(!jb.pop_20ms(&mut out)); // Idle -> silence

        // Now test END_OF_TALKSPURT transition
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 20,
            flags: 0,
            opus_data: p10,
        });
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 21,
            flags: 0,
            opus_data: p11,
        });
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 22,
            flags: FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::new(),
        });

        assert!(jb.pop_20ms(&mut out)); // 20
        assert!(jb.pop_20ms(&mut out)); // 21
        assert!(!jb.pop_20ms(&mut out)); // 22 is EOT -> immediate Idle, no PLC!
        assert_eq!(jb.state(), JitterState::Idle);
    }

    #[test]
    fn jitter_buffer_fec_recovers_dropped_packet_before_playing_next_and_ignores_dummy() {
        use crate::protocol::messages::FLAG_DUMMY;

        let enc = OpusEncoder::new(BitratePreset::High).unwrap();
        let mut jb = PeerJitterBuffer::new().unwrap();

        let p0 = make_opus_pkt(&enc, 320.0);
        let p1 = make_opus_pkt(&enc, 380.0);
        let p2 = make_opus_pkt(&enc, 440.0);
        let p3 = make_opus_pkt(&enc, 500.0);

        // Dummy packets MUST be ignored cleanly without altering Idle state
        jb.push(VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 1,
            flags: FLAG_DUMMY,
            opus_data: Bytes::new(),
        });
        assert_eq!(jb.state(), JitterState::Idle);

        // Prime with 0 and 1 (depth 2 -> Active), then push 3 while dropping 2
        for (seq, data) in [(10, p0), (11, p1), (13, p3)] {
            jb.push(VoiceDatagram {
                sender_id: 2,
                target_peer_id: 0,
                audio_seq: seq,
                flags: 0,
                opus_data: data,
            });
        }
        assert_eq!(jb.state(), JitterState::Active);

        let mut out = [0.0f32; FRAME_SAMPLES];
        assert!(jb.pop_20ms(&mut out)); // 10
        assert!(jb.pop_20ms(&mut out)); // 11

        // Frame 12 missing, frame 13 buffered -> FEC decode from 13!
        let mut fec_out = [0.0f32; FRAME_SAMPLES];
        assert!(jb.pop_20ms(&mut fec_out));
        let fec_rms = (fec_out.iter().map(|s| s * s).sum::<f32>() / FRAME_SAMPLES as f32).sqrt();
        assert!(fec_rms > 1e-4, "expected non-silent FEC recovery, got rms={fec_rms}");

        // Next tick MUST still decode packet 13 normally
        let mut n1_out = [0.0f32; FRAME_SAMPLES];
        assert!(jb.pop_20ms(&mut n1_out));
        let n1_rms = (n1_out.iter().map(|s| s * s).sum::<f32>() / FRAME_SAMPLES as f32).sqrt();
        assert!(n1_rms > 1e-3, "expected normal frame 13 after FEC, got rms={n1_rms}");
        let _ = p2;
    }
}
