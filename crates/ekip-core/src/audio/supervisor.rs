use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::audio::codec::{OpusDecoder, OpusEncoder, FRAME_SAMPLES};
use crate::audio::cues::CuePlayer;
use crate::audio::device::AudioDeviceBackend;
use crate::audio::enhance::PeerEnhanceProcessor;
use crate::audio::jitter::PeerJitterBuffer;
use crate::audio::pipeline::{CapturePipeline, CaptureTxPacket};
use crate::audio::resample::{CaptureResampler, PlaybackResampler};
use crate::audio::spatial::{compute_spatial_pans, PeerSpatialProcessor};
use crate::config::{AudioConfig, PeerAudioPref, VoiceMode};
use crate::net::events::{AppEvent, AudioDeviceStatus, CueKind};
use crate::net::AudioBackendSink;
use crate::protocol::messages::{VoiceDatagram, FLAG_DUMMY, FLAG_END_OF_TALKSPURT, FLAG_WHISPER};

// Auto-ducking envelope constants at 48 kHz: ~15 ms attack to 0.55, ~200 ms release back to 1.0
const DUCK_TARGET_GAIN: f32 = 0.55;
const DUCK_ATTACK_ALPHA: f32 = 0.001389;
const DUCK_RELEASE_ALPHA: f32 = 0.0001042;

struct SharedAudioState {
    config: RwLock<AudioConfig>,
    traffic_masking: AtomicBool,
    voice_pad_bucket: AtomicU16,
    config_gen: AtomicU64,
    muted: AtomicBool,
    deafened: AtomicBool,
    ptt_active: AtomicBool,
    whisper_target_peer_id: AtomicU16,
    whisper_hotkey_active: AtomicBool,
    mouse_whisper_target: AtomicU16,
    session_active: AtomicBool,
    session_reset_gen: AtomicU64,
    mic_test_enabled: AtomicBool,
    mic_meter_active: AtomicBool,
    shutdown: Arc<AtomicBool>,
    config_dirty_capture: AtomicBool,
    config_dirty_playback: AtomicBool,
    spatial_dirty: AtomicBool,
    peer_prefs: RwLock<HashMap<String, PeerAudioPref>>,
    peer_id_to_endpoint: RwLock<HashMap<u16, String>>,
    active_peers_sorted: RwLock<Vec<u16>>,
    cue_queue: Mutex<Vec<CueKind>>,
    input_status: Mutex<AudioDeviceStatus>,
    output_status: Mutex<AudioDeviceStatus>,
}

pub struct AudioSupervisor {
    shared: Arc<SharedAudioState>,
    backend: Arc<dyn AudioDeviceBackend>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
}

impl AudioSupervisor {
    pub fn start(
        initial_config: AudioConfig,
        initial_peer_prefs: HashMap<String, PeerAudioPref>,
        backend: Arc<dyn AudioDeviceBackend>,
        voice_out_tx: mpsc::Sender<Bytes>,
        voice_in_rx: mpsc::Receiver<Bytes>,
        app_tx: std_mpsc::Sender<AppEvent>,
        notify_ui: Arc<dyn Fn() + Send + Sync>,
        shutdown: Arc<AtomicBool>,
    ) -> Arc<Self> {
        let shared = Arc::new(SharedAudioState {
            config: RwLock::new(initial_config),
            traffic_masking: AtomicBool::new(false),
            voice_pad_bucket: AtomicU16::new(0),
            config_gen: AtomicU64::new(1),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            ptt_active: AtomicBool::new(false),
            whisper_target_peer_id: AtomicU16::new(0),
            whisper_hotkey_active: AtomicBool::new(false),
            mouse_whisper_target: AtomicU16::new(0),
            session_active: AtomicBool::new(false),
            session_reset_gen: AtomicU64::new(0),
            mic_test_enabled: AtomicBool::new(false),
            mic_meter_active: AtomicBool::new(false),
            shutdown,
            config_dirty_capture: AtomicBool::new(false),
            config_dirty_playback: AtomicBool::new(false),
            spatial_dirty: AtomicBool::new(true),
            peer_prefs: RwLock::new(initial_peer_prefs),
            peer_id_to_endpoint: RwLock::new(HashMap::new()),
            active_peers_sorted: RwLock::new(Vec::new()),
            cue_queue: Mutex::new(Vec::new()),
            input_status: Mutex::new(AudioDeviceStatus::Ok),
            output_status: Mutex::new(AudioDeviceStatus::Ok),
        });

        let loopback_rb = HeapRb::<f32>::new(FRAME_SAMPLES * 10);
        let (loopback_prod, loopback_cons) = loopback_rb.split();

        let sup = Arc::new(Self {
            shared: shared.clone(),
            backend: backend.clone(),
            app_tx: app_tx.clone(),
            notify_ui: notify_ui.clone(),
        });

        // Capture & Encode thread
        {
            let shared = shared.clone();
            let backend = backend.clone();
            let app_tx = app_tx.clone();
            let notify_ui = notify_ui.clone();
            std::thread::Builder::new()
                .name("ekip-audio-capture".into())
                .spawn(move || {
                    run_capture_loop(shared, backend, voice_out_tx, loopback_prod, app_tx, notify_ui);
                })
                .expect("spawn capture thread");
        }

        // Playback & Jitter Mixer thread
        {
            let shared = shared.clone();
            let backend = backend.clone();
            let app_tx = app_tx.clone();
            let notify_ui = notify_ui.clone();
            std::thread::Builder::new()
                .name("ekip-audio-playback".into())
                .spawn(move || {
                    run_playback_loop(shared, backend, voice_in_rx, loopback_cons, app_tx, notify_ui);
                })
                .expect("spawn playback thread");
        }

        sup.on_refresh_devices();
        sup
    }

    fn emit(&self, ev: AppEvent) {
        let _ = self.app_tx.send(ev);
        (self.notify_ui)();
    }

    fn emit_local_whisper_state(&self) {
        let hotkey_down = self.shared.whisper_hotkey_active.load(Ordering::Acquire);
        let mouse = self.shared.mouse_whisper_target.load(Ordering::Acquire);
        let armed = self.shared.whisper_target_peer_id.load(Ordering::Acquire);
        let active_target_peer_id = if mouse > 0 {
            Some(mouse)
        } else if hotkey_down && armed > 0 {
            Some(armed)
        } else {
            None
        };
        self.emit(AppEvent::LocalWhisperState {
            active_target_peer_id,
            hotkey_down,
        });
    }
}

impl AudioBackendSink for AudioSupervisor {
    fn on_audio_config(&self, cfg: AudioConfig) {
        let prev = self.shared.config.read().unwrap().clone();
        *self.shared.config.write().unwrap() = cfg.clone();
        let masking = self.shared.traffic_masking.load(Ordering::Acquire);
        self.shared.voice_pad_bucket.store(
            if masking {
                cfg.bitrate.traffic_masking_bucket() as u16
            } else {
                0
            },
            Ordering::Release,
        );
        self.shared.config_gen.fetch_add(1, Ordering::Release);
        if prev.input_device != cfg.input_device {
            self.shared.config_dirty_capture.store(true, Ordering::Release);
        }
        if prev.output_device != cfg.output_device {
            self.shared
                .config_dirty_playback
                .store(true, Ordering::Release);
        }
        if prev.spatial_audio != cfg.spatial_audio {
            self.shared.spatial_dirty.store(true, Ordering::Release);
        }
    }

    fn on_traffic_masking(&self, enabled: bool) {
        self.shared.traffic_masking.store(enabled, Ordering::Release);
        let preset = self.shared.config.read().unwrap().bitrate;
        self.shared.voice_pad_bucket.store(
            if enabled {
                preset.traffic_masking_bucket() as u16
            } else {
                0
            },
            Ordering::Release,
        );
        self.shared.config_gen.fetch_add(1, Ordering::Release);
    }

    fn voice_pad_bucket(&self) -> usize {
        self.shared.voice_pad_bucket.load(Ordering::Acquire) as usize
    }

    fn on_local_mute_state(&self, muted: bool, deafened: bool) {
        self.shared.muted.store(muted, Ordering::Release);
        self.shared.deafened.store(deafened, Ordering::Release);
    }

    fn on_peer_pref(&self, endpoint_id: String, pref: PeerAudioPref) {
        self.shared
            .peer_prefs
            .write()
            .unwrap()
            .insert(endpoint_id, pref);
    }

    fn on_ptt_active(&self, active: bool) {
        let prev = self.shared.ptt_active.swap(active, Ordering::AcqRel);
        if prev != active {
            let cfg = self.shared.config.read().unwrap();
            if cfg.voice_mode == VoiceMode::PushToTalk
                && cfg.sound_cues_enabled
                && cfg.ptt_cues_enabled
                && !self.shared.muted.load(Ordering::Acquire)
                && !self.shared.deafened.load(Ordering::Acquire)
            {
                let cue = if active {
                    CueKind::PttPress
                } else {
                    CueKind::PttRelease
                };
                if let Ok(mut q) = self.shared.cue_queue.lock() {
                    q.push(cue);
                }
            }
        }
    }

    fn on_whisper_target(&self, target_peer_id: Option<u16>) {
        let next = target_peer_id.unwrap_or(0);
        let prev = self
            .shared
            .whisper_target_peer_id
            .swap(next, Ordering::AcqRel);
        if prev != next {
            self.emit_local_whisper_state();
        }
    }

    fn on_whisper_hotkey_active(&self, active: bool) {
        let prev = self
            .shared
            .whisper_hotkey_active
            .swap(active, Ordering::AcqRel);
        if prev != active {
            self.emit_local_whisper_state();
        }
    }

    fn on_mouse_whisper_target(&self, target_peer_id: Option<u16>) {
        let next = target_peer_id.unwrap_or(0);
        let prev = self
            .shared
            .mouse_whisper_target
            .swap(next, Ordering::AcqRel);
        if prev != next {
            self.emit_local_whisper_state();
        }
    }

    fn on_mic_test(&self, enabled: bool) {
        self.shared.mic_test_enabled.store(enabled, Ordering::Release);
    }

    fn on_mic_meter_active(&self, active: bool) {
        self.shared.mic_meter_active.store(active, Ordering::Release);
    }

    fn on_play_cue(&self, cue: CueKind) {
        if let Ok(mut q) = self.shared.cue_queue.lock() {
            q.push(cue);
        }
    }

    fn on_refresh_devices(&self) {
        let inputs = self.backend.list_input_devices();
        let outputs = self.backend.list_output_devices();
        self.emit(AppEvent::AudioDevicesEnumerated { inputs, outputs });
    }

    fn on_session_roster(&self, local_peer_id: u16, peers: &[(u16, String)]) {
        self.shared.session_active.store(true, Ordering::Release);
        {
            let mut map = self.shared.peer_id_to_endpoint.write().unwrap();
            map.clear();
            for (pid, ep_id) in peers {
                map.insert(*pid, ep_id.clone());
            }
        }
        let mut sorted_remote: Vec<u16> = peers
            .iter()
            .filter_map(|(pid, _)| (*pid != 0 && *pid != local_peer_id).then_some(*pid))
            .collect();
        sorted_remote.sort_unstable();
        sorted_remote.dedup();
        {
            let mut guard = self.shared.active_peers_sorted.write().unwrap();
            *guard = sorted_remote.clone();
        }
        self.shared.spatial_dirty.store(true, Ordering::Release);

        let cur_target = self.shared.whisper_target_peer_id.load(Ordering::Acquire);
        let mut changed = false;
        if cur_target != 0 && !sorted_remote.contains(&cur_target) {
            self.shared.whisper_target_peer_id.store(0, Ordering::Release);
            changed = true;
        }
        let cur_mouse = self.shared.mouse_whisper_target.load(Ordering::Acquire);
        if cur_mouse != 0 && !sorted_remote.contains(&cur_mouse) {
            self.shared.mouse_whisper_target.store(0, Ordering::Release);
            changed = true;
        }
        if changed {
            self.emit_local_whisper_state();
        }
    }

    fn on_peer_joined(&self, peer_id: u16, endpoint_id: String) {
        if peer_id == 0 {
            return;
        }
        self.shared
            .peer_id_to_endpoint
            .write()
            .unwrap()
            .insert(peer_id, endpoint_id);
        {
            let mut guard = self.shared.active_peers_sorted.write().unwrap();
            if !guard.contains(&peer_id) {
                guard.push(peer_id);
                guard.sort_unstable();
            }
        }
        self.shared.spatial_dirty.store(true, Ordering::Release);
    }

    fn on_peer_left(&self, peer_id: u16) {
        self.shared
            .peer_id_to_endpoint
            .write()
            .unwrap()
            .remove(&peer_id);
        {
            let mut guard = self.shared.active_peers_sorted.write().unwrap();
            guard.retain(|&id| id != peer_id);
        }
        self.shared.spatial_dirty.store(true, Ordering::Release);

        let mut changed = false;
        if self.shared.whisper_target_peer_id.load(Ordering::Acquire) == peer_id {
            self.shared.whisper_target_peer_id.store(0, Ordering::Release);
            changed = true;
        }
        if self.shared.mouse_whisper_target.load(Ordering::Acquire) == peer_id {
            self.shared.mouse_whisper_target.store(0, Ordering::Release);
            changed = true;
        }
        if changed {
            self.emit_local_whisper_state();
        }
    }

    fn on_session_disconnected(&self) {
        self.shared.session_active.store(false, Ordering::Release);
        self.shared.session_reset_gen.fetch_add(1, Ordering::AcqRel);
        self.shared.peer_id_to_endpoint.write().unwrap().clear();
        self.shared.active_peers_sorted.write().unwrap().clear();
        self.shared.spatial_dirty.store(true, Ordering::Release);
        let prev_t = self.shared.whisper_target_peer_id.swap(0, Ordering::AcqRel);
        let prev_m = self.shared.mouse_whisper_target.swap(0, Ordering::AcqRel);
        let prev_h = self.shared.whisper_hotkey_active.swap(false, Ordering::AcqRel);
        if prev_t != 0 || prev_m != 0 || prev_h {
            self.emit_local_whisper_state();
        }
    }
}

fn emit_device_statuses(
    shared: &SharedAudioState,
    app_tx: &std_mpsc::Sender<AppEvent>,
    notify_ui: &Arc<dyn Fn() + Send + Sync>,
) {
    let input = shared.input_status.lock().unwrap().clone();
    let output = shared.output_status.lock().unwrap().clone();
    let _ = app_tx.send(AppEvent::AudioDeviceStatusChanged { input, output });
    (notify_ui)();
}

/// Advances the monotonic per-session voice sequence number without ever wrapping under a key epoch.
/// Stops at `u32::MAX` (returning `None`) to prevent theoretical AEAD voice nonce reuse.
#[inline]
fn next_audio_seq(seq: &mut u32) -> Option<u32> {
    let cur = *seq;
    let next = cur.checked_add(1)?;
    *seq = next;
    Some(cur)
}

#[inline]
fn alloc_audio_seq(seq: &mut u32, warned: &mut bool) -> Option<u32> {
    match next_audio_seq(seq) {
        Some(s) => Some(s),
        None => {
            if !*warned {
                *warned = true;
                warn!("Audio sequence number reached u32::MAX; pausing TX until session reconnect/rekey");
            }
            None
        }
    }
}

fn run_capture_loop(
    shared: Arc<SharedAudioState>,
    backend: Arc<dyn AudioDeviceBackend>,
    voice_out_tx: mpsc::Sender<Bytes>,
    mut loopback_prod: HeapProd<f32>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let mut cached_cfg = shared.config.read().unwrap().clone();
    let mut current_masking = shared.traffic_masking.load(Ordering::Acquire);
    let mut last_cfg_gen = shared.config_gen.load(Ordering::Acquire);
    let mut pipeline = CapturePipeline::new(cached_cfg.noise_suppression);
    let mut current_bitrate = cached_cfg.bitrate;
    let mut encoder = match OpusEncoder::new_with_mode(current_bitrate, current_masking) {
        Ok(e) => e,
        Err(err) => {
            warn!("Failed to initialize Opus encoder: {:#}", err);
            *shared.input_status.lock().unwrap() = AudioDeviceStatus::Error {
                reason: "Opus encoder init failed".into(),
            };
            emit_device_statuses(&shared, &app_tx, &notify_ui);
            return;
        }
    };

    let mut mic_test_decoder = OpusDecoder::new().ok();
    let mut decoded_loopback = [0.0_f32; FRAME_SAMPLES];
    let mut audio_seq: u32 = 1;
    let mut last_session_reset_gen = shared.session_reset_gen.load(Ordering::Acquire);
    let mut seq_exhausted_warned = false;
    let mut last_speaking = false;
    let mut last_tx_target: u16 = 0;
    let mut was_mic_test = false;
    let mut last_meter_emit = Instant::now();
    let mut backoff = Duration::from_millis(500);
    let mut pcm_960 = [0.0_f32; FRAME_SAMPLES];
    let mut opus_out = [0u8; 1024];
    let mut capture_packets: Vec<CaptureTxPacket> = Vec::with_capacity(12);
    let mut voice_scratch = BytesMut::with_capacity(1024);
    let mut fallback_to_default = false;
    let mut next_mask_tick = Instant::now();
    let mut sent_voice_this_tick = false;

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        // Keep microphone completely closed on the Login screen unless inside a room or testing in Settings.
        let capture_needed = shared.session_active.load(Ordering::Acquire)
            || shared.mic_meter_active.load(Ordering::Acquire)
            || shared.mic_test_enabled.load(Ordering::Acquire);
        if !capture_needed {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        let dev_pref = if fallback_to_default {
            None
        } else {
            shared.config.read().unwrap().input_device.clone()
        };
        shared.config_dirty_capture.store(false, Ordering::Release);

        let stream_res = backend.open_capture(dev_pref.as_deref());
        let mut handle = match stream_res {
            Ok(h) => {
                backoff = Duration::from_millis(500);
                fallback_to_default = false;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Ok;
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                info!("Audio capture started ({} Hz)", h.sample_rate);
                h
            }
            Err(err) => {
                fallback_to_default = true;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: format!("{err}"),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                std::thread::sleep(backoff);
                backoff = Duration::from_secs(2);
                continue;
            }
        };

        let mut resampler = match CaptureResampler::new(handle.sample_rate) {
            Ok(r) => r,
            Err(err) => {
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Error {
                    reason: format!("Resampler error: {err}"),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                std::thread::sleep(backoff);
                continue;
            }
        };

        loop {
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            let capture_needed = shared.session_active.load(Ordering::Acquire)
                || shared.mic_meter_active.load(Ordering::Acquire)
                || shared.mic_test_enabled.load(Ordering::Acquire);
            if !capture_needed {
                info!("Pausing audio capture stream (idle outside room & settings)");
                pipeline.flush_silence_state();
                last_tx_target = 0;
                was_mic_test = false;
                backoff = Duration::from_millis(500);
                if last_speaking {
                    last_speaking = false;
                    let _ = app_tx.send(AppEvent::LocalSpeaking {
                        speaking: false,
                        mic_level_db: -65.0,
                    });
                    (notify_ui)();
                }
                break;
            }
            if handle.error_flag.load(Ordering::Acquire) {
                warn!("Capture stream disconnected; recovering...");
                fallback_to_default = true;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: "Mic disconnected — falling back to System Default".into(),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                let _ = app_tx.send(AppEvent::NonBlockingWarning {
                    message: "Input device disconnected; switching to System Default...".into(),
                });
                let inputs = backend.list_input_devices();
                let outputs = backend.list_output_devices();
                let _ = app_tx.send(AppEvent::AudioDevicesEnumerated { inputs, outputs });
                std::thread::sleep(backoff);
                backoff = Duration::from_secs(2);
                break;
            }

            if shared.config_dirty_capture.load(Ordering::Acquire) {
                info!("Restarting capture stream for new input device");
                fallback_to_default = false;
                break;
            }

            let gen_now = shared.config_gen.load(Ordering::Acquire);
            if gen_now != last_cfg_gen {
                cached_cfg = shared.config.read().unwrap().clone();
                let next_masking = shared.traffic_masking.load(Ordering::Acquire);
                last_cfg_gen = gen_now;
                pipeline.set_noise_suppression(cached_cfg.noise_suppression);
                if cached_cfg.bitrate != current_bitrate {
                    current_bitrate = cached_cfg.bitrate;
                    let _ = encoder.apply_preset(current_bitrate);
                }
                if next_masking != current_masking {
                    current_masking = next_masking;
                    let _ = encoder.set_traffic_masking(current_masking);
                    next_mask_tick = Instant::now();
                }
            }

            let reset_gen = shared.session_reset_gen.load(Ordering::Acquire);
            if reset_gen != last_session_reset_gen {
                last_session_reset_gen = reset_gen;
                audio_seq = 1;
                seq_exhausted_warned = false;
            }

            let mic_test = shared.mic_test_enabled.load(Ordering::Acquire);
            if mic_test && !was_mic_test {
                if last_tx_target > 0 {
                    for _ in 0..2 {
                        if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                            if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                0,
                                last_tx_target,
                                seq,
                                FLAG_END_OF_TALKSPURT | FLAG_WHISPER,
                                &[],
                                &mut voice_scratch,
                            ) {
                                if voice_out_tx.try_send(encoded).is_ok() {
                                    sent_voice_this_tick = true;
                                }
                            }
                        }
                    }
                    last_tx_target = 0;
                    pipeline.flush_silence_state();
                } else if last_speaking {
                    // Cleanly end remote talkspurt before entering local mic loopback test.
                    if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                        if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                            0,
                            0,
                            seq,
                            FLAG_END_OF_TALKSPURT,
                            &[],
                            &mut voice_scratch,
                        ) {
                            if voice_out_tx.try_send(encoded).is_ok() {
                                sent_voice_this_tick = true;
                            }
                        }
                    }
                    pipeline.flush_silence_state();
                }
            }
            was_mic_test = mic_test;

            let mut processed_any = false;
            while resampler.pull_frame(&mut handle.consumer, &mut pcm_960) {
                processed_any = true;
                let muted = shared.muted.load(Ordering::Acquire);
                let deafened = shared.deafened.load(Ordering::Acquire);
                let ptt = shared.ptt_active.load(Ordering::Acquire);
                let mouse_target = shared.mouse_whisper_target.load(Ordering::Acquire);
                let hk_target = if shared.whisper_hotkey_active.load(Ordering::Acquire) {
                    shared.whisper_target_peer_id.load(Ordering::Acquire)
                } else {
                    0
                };
                let raw_whisper_target = if mouse_target > 0 {
                    mouse_target
                } else {
                    hk_target
                };
                let effective_whisper_target = if muted || deafened || mic_test {
                    0
                } else {
                    raw_whisper_target
                };

                // Enforce strict talkspurt boundaries when entering/exiting/switching Whisper
                // so private whispers NEVER leak into room broadcast (`target = 0`).
                if effective_whisper_target != last_tx_target {
                    if last_tx_target > 0 {
                        for _ in 0..2 {
                            if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                                if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                    0,
                                    last_tx_target,
                                    seq,
                                    FLAG_END_OF_TALKSPURT | FLAG_WHISPER,
                                    &[],
                                    &mut voice_scratch,
                                ) {
                                    if voice_out_tx.try_send(encoded).is_ok() {
                                        sent_voice_this_tick = true;
                                    }
                                }
                            }
                        }
                        pipeline.flush_silence_state();
                    } else if last_speaking && !mic_test {
                        if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                            if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                0,
                                0,
                                seq,
                                FLAG_END_OF_TALKSPURT,
                                &[],
                                &mut voice_scratch,
                            ) {
                                if voice_out_tx.try_send(encoded).is_ok() {
                                    sent_voice_this_tick = true;
                                }
                            }
                        }
                        pipeline.flush_silence_state();
                    }
                    last_tx_target = effective_whisper_target;
                }

                let whisper_hold = effective_whisper_target > 0;
                let (speaking, mic_db) = pipeline.process_20ms_into(
                    &pcm_960,
                    muted,
                    deafened,
                    &cached_cfg,
                    ptt,
                    whisper_hold,
                    &mut capture_packets,
                );

                let tx_target = effective_whisper_target;
                let base_flags = if whisper_hold { FLAG_WHISPER } else { 0 };

                for pkt in capture_packets.drain(..) {
                    match pkt {
                        CaptureTxPacket::Audio(frame) => {
                            if let Ok(len) = encoder.encode_frame(&frame, &mut opus_out) {
                                if mic_test {
                                    // Route loopback through actual Opus encode -> decode so Mic Test matches remote voice fidelity
                                    if let Some(dec) = &mut mic_test_decoder {
                                        if dec
                                            .decode_frame(
                                                Some(&opus_out[..len]),
                                                &mut decoded_loopback,
                                                false,
                                            )
                                            .is_ok()
                                        {
                                            let _ = loopback_prod.push_slice(&decoded_loopback);
                                        }
                                    }
                                } else if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                                    if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                        0,
                                        tx_target,
                                        seq,
                                        base_flags,
                                        &opus_out[..len],
                                        &mut voice_scratch,
                                    ) {
                                        if voice_out_tx.try_send(encoded).is_ok() {
                                            sent_voice_this_tick = true;
                                        }
                                    }
                                }
                            }
                        }
                        CaptureTxPacket::EndOfTalkspurt => {
                            if !mic_test {
                                if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                                    if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                        0,
                                        tx_target,
                                        seq,
                                        base_flags | FLAG_END_OF_TALKSPURT,
                                        &[],
                                        &mut voice_scratch,
                                    ) {
                                        if voice_out_tx.try_send(encoded).is_ok() {
                                            sent_voice_this_tick = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let meter_active = shared.mic_meter_active.load(Ordering::Relaxed);
                let effective_speaking = speaking && !mic_test;
                if effective_speaking != last_speaking
                    || ((speaking || meter_active) && last_meter_emit.elapsed() >= Duration::from_millis(55))
                {
                    last_speaking = effective_speaking;
                    last_meter_emit = Instant::now();
                    let _ = app_tx.send(AppEvent::LocalSpeaking {
                        speaking: effective_speaking,
                        mic_level_db: mic_db,
                    });
                    (notify_ui)();
                }
            }

            // Constant-rate Traffic Masking (50 Hz / 20 ms): emit a dummy cover frame on any
            // silent/muted tick while connected in a room so speech boundaries are hidden on the wire.
            if current_masking && shared.session_active.load(Ordering::Acquire) && !mic_test {
                let now = Instant::now();
                if now >= next_mask_tick {
                    if !sent_voice_this_tick {
                        if let Some(seq) = alloc_audio_seq(&mut audio_seq, &mut seq_exhausted_warned) {
                            if let Ok(dummy) = VoiceDatagram::encode_parts_into(
                                0,
                                0,
                                seq,
                                FLAG_DUMMY,
                                &[],
                                &mut voice_scratch,
                            ) {
                                let _ = voice_out_tx.try_send(dummy);
                            }
                        }
                    }
                    sent_voice_this_tick = false;
                    next_mask_tick += Duration::from_millis(20);
                    if next_mask_tick < now {
                        next_mask_tick = now + Duration::from_millis(20);
                    }
                }
            } else {
                sent_voice_this_tick = false;
            }

            if !processed_any {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_audio_seq_stops_at_u32_max_without_wrapping() {
        let mut seq = u32::MAX - 2;
        assert_eq!(next_audio_seq(&mut seq), Some(u32::MAX - 2));
        assert_eq!(seq, u32::MAX - 1);
        assert_eq!(next_audio_seq(&mut seq), Some(u32::MAX - 1));
        assert_eq!(seq, u32::MAX);
        assert_eq!(next_audio_seq(&mut seq), None);
        assert_eq!(seq, u32::MAX);
        assert_eq!(next_audio_seq(&mut seq), None);
        assert_eq!(seq, u32::MAX);
    }
}

struct PeerPlaybackEntry {
    jb: PeerJitterBuffer,
    was_speaking: bool,
    was_whispering: bool,
    spatial: PeerSpatialProcessor,
    enhancer: Option<PeerEnhanceProcessor>,
    scratch_mono: [f32; FRAME_SAMPLES],
    active_this_tick: bool,
    whisper_this_tick: bool,
    idle_since_departed_ticks: u16,
}

fn run_playback_loop(
    shared: Arc<SharedAudioState>,
    backend: Arc<dyn AudioDeviceBackend>,
    mut voice_in_rx: mpsc::Receiver<Bytes>,
    mut loopback_cons: HeapCons<f32>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let mut peers: HashMap<u16, PeerPlaybackEntry> = HashMap::new();
    let mut cues = CuePlayer::new();
    let mut backoff = Duration::from_millis(500);
    let mut loopback_buf = [0.0_f32; FRAME_SAMPLES];
    let mut mix_l = [0.0_f32; FRAME_SAMPLES];
    let mut mix_r = [0.0_f32; FRAME_SAMPLES];
    let mut mix_dirty = false;
    let mut duck_curve = [1.0_f32; FRAME_SAMPLES];
    let mut duck_gain: f32 = 1.0;
    let mut spatial_targets: HashMap<u16, f32> = HashMap::with_capacity(16);
    let mut sorted_peers_cache: Vec<u16> = Vec::with_capacity(16);
    let mut spatial_mode = shared.config.read().unwrap().spatial_audio;
    let mut sound_cues_enabled = shared.config.read().unwrap().sound_cues_enabled;
    let mut last_cfg_gen = shared.config_gen.load(Ordering::Acquire);
    let mut fallback_to_default = false;

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        let dev_pref = if fallback_to_default {
            None
        } else {
            shared.config.read().unwrap().output_device.clone()
        };
        shared.config_dirty_playback.store(false, Ordering::Release);

        let mut handle = match backend.open_playback(dev_pref.as_deref()) {
            Ok(h) => {
                backoff = Duration::from_millis(500);
                fallback_to_default = false;
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Ok;
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                info!("Audio playback started ({} Hz)", h.sample_rate);
                h
            }
            Err(err) => {
                fallback_to_default = true;
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: format!("{err}"),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                std::thread::sleep(backoff);
                backoff = Duration::from_secs(2);
                continue;
            }
        };

        let mut resampler = match PlaybackResampler::new(handle.sample_rate) {
            Ok(r) => r,
            Err(err) => {
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Error {
                    reason: format!("Playback resampler error: {err}"),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                std::thread::sleep(backoff);
                continue;
            }
        };

        let mut next_tick = Instant::now();

        loop {
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            if handle.error_flag.load(Ordering::Acquire) {
                warn!("Playback stream disconnected; recovering...");
                fallback_to_default = true;
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: "Speaker disconnected — falling back to System Default".into(),
                };
                emit_device_statuses(&shared, &app_tx, &notify_ui);
                let _ = app_tx.send(AppEvent::NonBlockingWarning {
                    message: "Output device disconnected; switching to System Default...".into(),
                });
                let inputs = backend.list_input_devices();
                let outputs = backend.list_output_devices();
                let _ = app_tx.send(AppEvent::AudioDevicesEnumerated { inputs, outputs });
                std::thread::sleep(backoff);
                backoff = Duration::from_secs(2);
                break;
            }

            if shared.config_dirty_playback.load(Ordering::Acquire) {
                info!("Restarting playback stream for new output device");
                fallback_to_default = false;
                break;
            }

            // Sync spatial layout and audio config lazily only when changed
            let gen_now = shared.config_gen.load(Ordering::Acquire);
            if gen_now != last_cfg_gen {
                let cfg = shared.config.read().unwrap();
                spatial_mode = cfg.spatial_audio;
                sound_cues_enabled = cfg.sound_cues_enabled;
                last_cfg_gen = gen_now;
                shared.spatial_dirty.store(true, Ordering::Release);
            }
            if shared.spatial_dirty.swap(false, Ordering::AcqRel) {
                sorted_peers_cache.clear();
                sorted_peers_cache.extend(shared.active_peers_sorted.read().unwrap().iter().copied());
                spatial_targets.clear();
                for (pid, pan) in compute_spatial_pans(&sorted_peers_cache, spatial_mode) {
                    spatial_targets.insert(pid, pan);
                    if let Some(entry) = peers.get_mut(&pid) {
                        entry.spatial.set_target_pan(pan);
                    }
                }
            }

            // Drain incoming voice datagrams (zero-copy payload slice)
            while let Ok(raw) = voice_in_rx.try_recv() {
                if let Ok(dg) = VoiceDatagram::decode_bytes(raw) {
                    if dg.is_dummy() || (dg.opus_data.is_empty() && !dg.is_end_of_talkspurt()) {
                        continue;
                    }
                    let sid = dg.sender_id;
                    if let Some(entry) = peers.get_mut(&sid) {
                        entry.jb.push(dg);
                    } else if let Ok(mut jb) = PeerJitterBuffer::new() {
                        jb.push(dg);
                        let init_pan = spatial_targets.get(&sid).copied().unwrap_or(0.0);
                        peers.insert(
                            sid,
                            PeerPlaybackEntry {
                                jb,
                                was_speaking: false,
                                was_whispering: false,
                                spatial: PeerSpatialProcessor::new(init_pan),
                                enhancer: None,
                                scratch_mono: [0.0; FRAME_SAMPLES],
                                active_this_tick: false,
                                whisper_this_tick: false,
                                idle_since_departed_ticks: 0,
                            },
                        );
                    }
                }
            }

            // Drain sound cues
            if let Ok(mut q) = shared.cue_queue.lock() {
                for cue in q.drain(..) {
                    cues.enqueue(cue);
                }
            }

            if mix_dirty {
                mix_l.fill(0.0);
                mix_r.fill(0.0);
                mix_dirty = false;
            }
            let deafened = shared.deafened.load(Ordering::Acquire);

            // Pass 1: Tick jitter buffers, update speaking/whisper UI badges & cue, detect active whisper
            let mut any_active_peer = false;
            let mut any_whispering = false;
            for (&pid, entry) in peers.iter_mut() {
                let (active, is_whisper) = entry.jb.pop_20ms_with_meta(&mut entry.scratch_mono);
                entry.active_this_tick = active;
                entry.whisper_this_tick = active && is_whisper;
                if active {
                    any_active_peer = true;
                }

                if active != entry.was_speaking {
                    entry.was_speaking = active;
                    let _ = app_tx.send(AppEvent::PeerSpeaking {
                        peer_id: pid,
                        speaking: active,
                    });
                    (notify_ui)();
                }

                let eff_whisper = active && is_whisper;
                if eff_whisper != entry.was_whispering {
                    entry.was_whispering = eff_whisper;
                    let _ = app_tx.send(AppEvent::PeerWhispering {
                        peer_id: pid,
                        whispering: eff_whisper,
                    });
                    if eff_whisper && sound_cues_enabled && !deafened {
                        cues.enqueue(CueKind::WhisperStart);
                    }
                    (notify_ui)();
                }

                if entry.whisper_this_tick {
                    any_whispering = true;
                }
                if sorted_peers_cache.contains(&pid) {
                    entry.idle_since_departed_ticks = 0;
                } else if !active {
                    entry.idle_since_departed_ticks =
                        entry.idle_since_departed_ticks.saturating_add(1);
                }
            }

            // Prune departed & idle peer buffers cleanly
            if peers.values().any(|e| e.idle_since_departed_ticks > 25) {
                peers.retain(|pid, e| {
                    sorted_peers_cache.contains(pid) || e.idle_since_departed_ticks <= 25
                });
            }

            // Compute smooth per-sample ducking curve for non-whispering peers (~15ms attack, ~200ms release)
            let target_duck = if any_whispering { DUCK_TARGET_GAIN } else { 1.0 };
            let duck_active_this_tick = any_whispering || (1.0 - duck_gain).abs() > 1e-3;
            if duck_active_this_tick {
                let alpha = if target_duck < duck_gain {
                    DUCK_ATTACK_ALPHA
                } else {
                    DUCK_RELEASE_ALPHA
                };
                for d in duck_curve.iter_mut() {
                    duck_gain += alpha * (target_duck - duck_gain);
                    *d = duck_gain;
                }
                if !any_whispering && (1.0 - duck_gain).abs() <= 1e-3 {
                    duck_gain = 1.0;
                }
            } else {
                duck_gain = 1.0;
            }

            // Pass 2: Apply lazy RX Enhance, per-peer volume/mute, spatial panning, and auto-ducking.
            // Skip lock acquisitions completely on silent ticks.
            let mut has_audio = false;
            if !deafened && any_active_peer {
                let id_map = shared.peer_id_to_endpoint.read().unwrap();
                let prefs_map = shared.peer_prefs.read().unwrap();

                for (&pid, entry) in peers.iter_mut() {
                    if !entry.active_this_tick {
                        continue;
                    }
                    let (gain, enhanced) = id_map
                        .get(&pid)
                        .and_then(|ep| prefs_map.get(ep))
                        .map(|pref| {
                            let g = if pref.local_muted {
                                0.0_f32
                            } else {
                                (pref.volume_pct as f32) / 100.0
                            };
                            (g, pref.enhanced)
                        })
                        .unwrap_or((1.0_f32, false));

                    if !enhanced {
                        entry.enhancer = None;
                    }

                    if gain <= 0.0001 {
                        continue;
                    }

                    if enhanced {
                        let enh = entry.enhancer.get_or_insert_with(PeerEnhanceProcessor::new);
                        enh.process_20ms(&mut entry.scratch_mono);
                    }

                    let duck = if duck_active_this_tick && !entry.whisper_this_tick {
                        Some(&duck_curve)
                    } else {
                        None
                    };
                    entry.spatial.process_and_accumulate(
                        &entry.scratch_mono,
                        gain,
                        duck,
                        &mut mix_l,
                        &mut mix_r,
                    );
                    has_audio = true;
                }
            }

            // Drain loopback mic test samples every tick so buffer never backs up (centered L/R)
            let mic_test = shared.mic_test_enabled.load(Ordering::Acquire);
            let popped = loopback_cons.pop_slice(&mut loopback_buf);
            if mic_test && popped > 0 && !deafened {
                for i in 0..popped {
                    mix_l[i] += loopback_buf[i];
                    mix_r[i] += loopback_buf[i];
                }
                has_audio = true;
            }

            // Mix synthesized sound cues centered (plays even when muted/deafened)
            if !cues.is_empty() {
                cues.mix_into_stereo(&mut mix_l, &mut mix_r);
                has_audio = true;
            }

            // Skip soft-limiter pass completely on silent ticks.
            if has_audio {
                for s in mix_l.iter_mut().chain(mix_r.iter_mut()) {
                    if s.abs() > 0.9 {
                        *s = s.tanh();
                    }
                }
                mix_dirty = true;
            }

            resampler.push_stereo_frame(&mix_l, &mix_r, &mut handle.producer);

            // Smooth hardware-clock drift compensation keeps ~40-60ms buffered without zero-fill clicks
            let frame_samples_out = resampler.nominal_frame_samples();
            let occupied = handle.producer.occupied_len();
            let cadence_ms = if occupied < frame_samples_out {
                18
            } else if occupied > frame_samples_out * 4 {
                22
            } else {
                20
            };

            next_tick += Duration::from_millis(cadence_ms);
            let now = Instant::now();
            if next_tick > now {
                std::thread::sleep(next_tick - now);
            } else if now - next_tick > Duration::from_millis(100) {
                next_tick = now;
            }
        }
    }
}
