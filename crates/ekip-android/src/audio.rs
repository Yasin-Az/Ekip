use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use ekip_core::audio::codec::SAMPLE_RATE_HZ;
use ekip_core::audio::device::{AudioDeviceBackend, CaptureStreamHandle, PlaybackStreamHandle};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

/// Mono capture ring capacity: 1 second at 48 kHz.
pub(crate) const CAPTURE_RING_SAMPLES: usize = SAMPLE_RATE_HZ;
/// Interleaved stereo playback ring capacity: 1 second at 48 kHz (L, R).
pub(crate) const PLAYBACK_RING_SAMPLES: usize = SAMPLE_RATE_HZ * 2;
/// Hard cap on a single playback pull (1 second stereo) to guard against invalid FFI sizes.
pub(crate) const MAX_PLAYBACK_PULL_FRAMES: usize = SAMPLE_RATE_HZ;

const INPUT_DEVICE_NAME: &str = "Android Microphone";
const OUTPUT_DEVICE_NAME: &str = "Android Audio Output";

struct CaptureSlotGuard {
    gen: u64,
    slot: Arc<Mutex<Option<(u64, HeapProd<f32>)>>>,
    mic_needed: Arc<AtomicBool>,
    on_mic_state: Arc<dyn Fn(bool) + Send + Sync>,
}

impl Drop for CaptureSlotGuard {
    fn drop(&mut self) {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(g, _)| *g == self.gen) {
            *guard = None;
            drop(guard);
            if self.mic_needed.swap(false, Ordering::AcqRel) {
                (self.on_mic_state)(false);
            }
        }
    }
}

struct PlaybackSlotGuard {
    gen: u64,
    slot: Arc<Mutex<Option<(u64, HeapCons<f32>)>>>,
}

impl Drop for PlaybackSlotGuard {
    fn drop(&mut self) {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(g, _)| *g == self.gen) {
            *guard = None;
        }
    }
}

/// Zero-boxing, lock-free ring-buffer [`AudioDeviceBackend`] for Android `AudioRecord`/`AudioTrack`.
///
/// Audio flows as byte-packed little-endian PCM16 at 48 kHz (mono capture, stereo interleaved playback),
/// mapping directly to Kotlin `ByteArray` without per-sample boxing.
pub struct AndroidAudioBackend {
    capture_prod: Arc<Mutex<Option<(u64, HeapProd<f32>)>>>,
    playback_cons: Arc<Mutex<Option<(u64, HeapCons<f32>)>>>,
    capture_gen: AtomicU64,
    playback_gen: AtomicU64,
    mic_capture_needed: Arc<AtomicBool>,
    on_mic_state: Arc<dyn Fn(bool) + Send + Sync>,
}

impl AndroidAudioBackend {
    pub fn new(on_mic_state: Arc<dyn Fn(bool) + Send + Sync>) -> Self {
        Self {
            capture_prod: Arc::new(Mutex::new(None)),
            playback_cons: Arc::new(Mutex::new(None)),
            capture_gen: AtomicU64::new(0),
            playback_gen: AtomicU64::new(0),
            mic_capture_needed: Arc::new(AtomicBool::new(false)),
            on_mic_state,
        }
    }

    /// Returns `true` only when `ekip-core` actively needs microphone capture
    /// (inside a room, during mic test, or while the settings mic meter is open).
    pub fn is_mic_capture_needed(&self) -> bool {
        self.mic_capture_needed.load(Ordering::Acquire)
    }

    /// Converts byte-packed mono little-endian PCM16 samples into normalized `f32` (`[-1.0, 1.0]`)
    /// and pushes them into the active capture ring buffer. Odd trailing bytes are safely ignored.
    ///
    /// Returns the number of samples pushed (0 if capture is currently closed).
    pub fn push_capture_pcm16_le(&self, pcm_bytes: &[u8]) -> usize {
        let mut guard = self.capture_prod.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, prod)) = guard.as_mut() else {
            return 0;
        };
        push_pcm16_le_to_producer(pcm_bytes, prod)
    }

    /// Pulls `stereo_frames` interleaved stereo (L, R) frames from `ekip-core`'s playback buffer,
    /// clamps safely to `[-1.0, 1.0]`, and encodes as little-endian PCM16 bytes (`frames * 4` bytes).
    /// Underruns (or closed playback) are filled with silence (zeros).
    pub fn pull_playback_pcm16_le(&self, stereo_frames: u32) -> Vec<u8> {
        let mut guard = self.playback_cons.lock().unwrap_or_else(|e| e.into_inner());
        let cons_opt = guard.as_mut().map(|(_, cons)| cons);
        pull_pcm16_le_from_consumer(stereo_frames as usize, cons_opt)
    }
}

impl AudioDeviceBackend for AndroidAudioBackend {
    fn list_input_devices(&self) -> Vec<String> {
        vec![INPUT_DEVICE_NAME.to_string()]
    }

    fn list_output_devices(&self) -> Vec<String> {
        vec![OUTPUT_DEVICE_NAME.to_string()]
    }

    fn open_capture(&self, _preferred_name: Option<&str>) -> Result<CaptureStreamHandle> {
        let rb = HeapRb::<f32>::new(CAPTURE_RING_SAMPLES);
        let (prod, cons) = rb.split();
        let gen = self.capture_gen.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut guard = self.capture_prod.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some((gen, prod));
        }
        if !self.mic_capture_needed.swap(true, Ordering::AcqRel) {
            (self.on_mic_state)(true);
        }
        Ok(CaptureStreamHandle {
            sample_rate: SAMPLE_RATE_HZ as u32,
            consumer: cons,
            error_flag: Arc::new(AtomicBool::new(false)),
            _keep_alive: Box::new(CaptureSlotGuard {
                gen,
                slot: self.capture_prod.clone(),
                mic_needed: self.mic_capture_needed.clone(),
                on_mic_state: self.on_mic_state.clone(),
            }),
        })
    }

    fn open_playback(&self, _preferred_name: Option<&str>) -> Result<PlaybackStreamHandle> {
        let rb = HeapRb::<f32>::new(PLAYBACK_RING_SAMPLES);
        let (prod, cons) = rb.split();
        let gen = self.playback_gen.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut guard = self.playback_cons.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some((gen, cons));
        }
        Ok(PlaybackStreamHandle {
            sample_rate: SAMPLE_RATE_HZ as u32,
            producer: prod,
            error_flag: Arc::new(AtomicBool::new(false)),
            _keep_alive: Box::new(PlaybackSlotGuard {
                gen,
                slot: self.playback_cons.clone(),
            }),
        })
    }
}

/// Converts little-endian PCM16 bytes to normalized `f32` (`[-1.0, 1.0]`) and pushes into `prod`.
/// Any lone trailing odd byte is ignored without panicking.
pub(crate) fn push_pcm16_le_to_producer(pcm_bytes: &[u8], prod: &mut HeapProd<f32>) -> usize {
    let mut pushed = 0usize;
    for chunk in pcm_bytes.chunks_exact(2) {
        let sample_i16 = i16::from_le_bytes([chunk[0], chunk[1]]);
        let sample_f32 = ((sample_i16 as f32) / 32768.0).clamp(-1.0, 1.0);
        if prod.try_push(sample_f32).is_err() {
            break;
        }
        pushed += 1;
    }
    pushed
}

/// Pops interleaved stereo `f32` samples from `cons_opt`, sanitizes non-finite values, clamps to
/// `[-1.0, 1.0]`, and encodes as little-endian PCM16 bytes. Missing samples remain zero (silence).
pub(crate) fn pull_pcm16_le_from_consumer(
    stereo_frames: usize,
    mut cons_opt: Option<&mut HeapCons<f32>>,
) -> Vec<u8> {
    let capped_frames = stereo_frames.min(MAX_PLAYBACK_PULL_FRAMES);
    let sample_count = capped_frames.saturating_mul(2);
    let mut out = vec![0u8; sample_count.saturating_mul(2)];

    let Some(cons) = cons_opt.as_mut() else {
        return out;
    };

    for i in 0..sample_count {
        let Some(raw) = cons.try_pop() else {
            break;
        };
        let sanitized = if raw.is_finite() {
            raw.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let s_i16 = (sanitized * 32767.0).round() as i16;
        let bytes = s_i16.to_le_bytes();
        let off = i * 2;
        out[off] = bytes[0];
        out[off + 1] = bytes[1];
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_le_roundtrip_clamping_underrun_and_odd_length() {
        let rb = HeapRb::<f32>::new(64);
        let (mut prod, mut cons) = rb.split();

        // Pack 4 mono samples + 1 trailing odd byte (must NOT panic)
        let samples_in: [i16; 4] = [i16::MIN, -16384, 0, i16::MAX];
        let mut raw = Vec::with_capacity(9);
        for s in samples_in {
            raw.extend_from_slice(&s.to_le_bytes());
        }
        raw.push(0xAA); // odd trailing byte

        let pushed = push_pcm16_le_to_producer(&raw, &mut prod);
        assert_eq!(pushed, 4);

        let mut popped = [0.0f32; 4];
        assert_eq!(cons.pop_slice(&mut popped), 4);
        assert!((popped[0] - (-1.0)).abs() < 1e-6);
        assert!((popped[1] - (-0.5)).abs() < 1e-6);
        assert_eq!(popped[2], 0.0);
        assert!((popped[3] - (32767.0 / 32768.0)).abs() < 1e-6);

        // Playback conversion: verify clamping, NaN/Inf sanitization, and silence underrun
        let rb_pb = HeapRb::<f32>::new(64);
        let (mut pb_prod, mut pb_cons) = rb_pb.split();
        pb_prod.push_slice(&[
            2.5,           // clamp to +1.0 -> +32767
            -3.0,          // clamp to -1.0 -> -32767
            f32::NAN,      // sanitize -> 0
            f32::INFINITY, // sanitize -> 0
            0.5,           // +16384
            -0.5,          // -16384
        ]);
        // Request 5 stereo frames (10 samples = 20 bytes); last 2 frames are underrun silence
        let bytes = pull_pcm16_le_from_consumer(5, Some(&mut pb_cons));
        assert_eq!(bytes.len(), 20);
        let out: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(out[0], i16::MAX);
        assert_eq!(out[1], -i16::MAX);
        assert_eq!(out[2], 0);
        assert_eq!(out[3], 0);
        assert!((out[4] - 16384).abs() <= 1);
        assert!((out[5] + 16384).abs() <= 1);
        assert_eq!(&out[6..], &[0, 0, 0, 0]);

        // Empty input & closed playback consumer safely return empty / silence
        assert_eq!(push_pcm16_le_to_producer(&[], &mut prod), 0);
        assert_eq!(push_pcm16_le_to_producer(&[0x7F], &mut prod), 0);
        let silent = pull_pcm16_le_from_consumer(4, None);
        assert_eq!(silent, vec![0u8; 16]);
    }
}
