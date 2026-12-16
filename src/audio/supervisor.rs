use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::audio::capture::{list_input_devices, open_capture_stream, CaptureResampler};
use crate::audio::codec::{OpusDecoder, OpusEncoder, FRAME_SAMPLES};
use crate::audio::cues::CuePlayer;
use crate::audio::jitter::PeerJitterBuffer;
use crate::audio::pipeline::{CapturePipeline, CaptureTxPacket};
use crate::audio::playback::{list_output_devices, open_playback_stream, PlaybackResampler};
use crate::config::{AudioConfig, PeerAudioPref, VoiceMode};
use crate::net::events::{AppEvent, AudioDeviceStatus, CueKind};
use crate::net::AudioBackendSink;
use crate::protocol::messages::{VoiceDatagram, FLAG_END_OF_TALKSPURT};

struct SharedAudioState {
    config: RwLock<AudioConfig>,
    config_gen: AtomicU64,
    muted: AtomicBool,
    deafened: AtomicBool,
    ptt_active: AtomicBool,
    mic_test_enabled: AtomicBool,
    mic_meter_active: AtomicBool,
    shutdown: Arc<AtomicBool>,
    config_dirty_capture: AtomicBool,
    config_dirty_playback: AtomicBool,
    peer_prefs: RwLock<HashMap<String, PeerAudioPref>>,
    peer_id_to_endpoint: RwLock<HashMap<u16, String>>,
    cue_queue: Mutex<Vec<CueKind>>,
    input_status: Mutex<AudioDeviceStatus>,
    output_status: Mutex<AudioDeviceStatus>,
}

pub struct AudioSupervisor {
    shared: Arc<SharedAudioState>,
    app_tx: std_mpsc::Sender<AppEvent>,
    egui_ctx: egui::Context,
}

impl AudioSupervisor {
    pub fn start(
        initial_config: AudioConfig,
        initial_peer_prefs: HashMap<String, PeerAudioPref>,
        voice_out_tx: mpsc::Sender<Bytes>,
        voice_in_rx: mpsc::Receiver<Bytes>,
        app_tx: std_mpsc::Sender<AppEvent>,
        egui_ctx: egui::Context,
        shutdown: Arc<AtomicBool>,
    ) -> Arc<Self> {
        let shared = Arc::new(SharedAudioState {
            config: RwLock::new(initial_config),
            config_gen: AtomicU64::new(1),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            ptt_active: AtomicBool::new(false),
            mic_test_enabled: AtomicBool::new(false),
            mic_meter_active: AtomicBool::new(false),
            shutdown,
            config_dirty_capture: AtomicBool::new(false),
            config_dirty_playback: AtomicBool::new(false),
            peer_prefs: RwLock::new(initial_peer_prefs),
            peer_id_to_endpoint: RwLock::new(HashMap::new()),
            cue_queue: Mutex::new(Vec::new()),
            input_status: Mutex::new(AudioDeviceStatus::Ok),
            output_status: Mutex::new(AudioDeviceStatus::Ok),
        });

        let loopback_rb = HeapRb::<f32>::new(FRAME_SAMPLES * 10);
        let (loopback_prod, loopback_cons) = loopback_rb.split();

        let sup = Arc::new(Self {
            shared: shared.clone(),
            app_tx: app_tx.clone(),
            egui_ctx: egui_ctx.clone(),
        });

        // Capture & Encode thread
        {
            let shared = shared.clone();
            let app_tx = app_tx.clone();
            let egui_ctx = egui_ctx.clone();
            std::thread::Builder::new()
                .name("ekip-audio-capture".into())
                .spawn(move || {
                    run_capture_loop(shared, voice_out_tx, loopback_prod, app_tx, egui_ctx);
                })
                .expect("spawn capture thread");
        }

        // Playback & Jitter Mixer thread
        {
            let shared = shared.clone();
            let app_tx = app_tx.clone();
            let egui_ctx = egui_ctx.clone();
            std::thread::Builder::new()
                .name("ekip-audio-playback".into())
                .spawn(move || {
                    run_playback_loop(shared, voice_in_rx, loopback_cons, app_tx, egui_ctx);
                })
                .expect("spawn playback thread");
        }

        sup.on_refresh_devices();
        sup
    }

    fn emit(&self, ev: AppEvent) {
        let _ = self.app_tx.send(ev);
        self.egui_ctx.request_repaint();
    }
}

impl AudioBackendSink for AudioSupervisor {
    fn on_audio_config(&self, cfg: AudioConfig) {
        let prev = self.shared.config.read().unwrap().clone();
        *self.shared.config.write().unwrap() = cfg.clone();
        self.shared.config_gen.fetch_add(1, Ordering::Release);
        if prev.input_device != cfg.input_device {
            self.shared.config_dirty_capture.store(true, Ordering::Release);
        }
        if prev.output_device != cfg.output_device {
            self.shared
                .config_dirty_playback
                .store(true, Ordering::Release);
        }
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
        let inputs = list_input_devices();
        let outputs = list_output_devices();
        self.emit(AppEvent::AudioDevicesEnumerated { inputs, outputs });
    }

    fn on_session_peers(&self, peers: &[(u16, String)]) {
        let mut map = self.shared.peer_id_to_endpoint.write().unwrap();
        for (pid, ep_id) in peers {
            map.insert(*pid, ep_id.clone());
        }
    }
}

fn emit_device_statuses(
    shared: &SharedAudioState,
    app_tx: &std_mpsc::Sender<AppEvent>,
    egui_ctx: &egui::Context,
) {
    let input = shared.input_status.lock().unwrap().clone();
    let output = shared.output_status.lock().unwrap().clone();
    let _ = app_tx.send(AppEvent::AudioDeviceStatusChanged { input, output });
    egui_ctx.request_repaint();
}

fn run_capture_loop(
    shared: Arc<SharedAudioState>,
    voice_out_tx: mpsc::Sender<Bytes>,
    mut loopback_prod: HeapProd<f32>,
    app_tx: std_mpsc::Sender<AppEvent>,
    egui_ctx: egui::Context,
) {
    let mut cached_cfg = shared.config.read().unwrap().clone();
    let mut last_cfg_gen = shared.config_gen.load(Ordering::Acquire);
    let mut pipeline = CapturePipeline::new(cached_cfg.noise_suppression);
    let mut current_bitrate = cached_cfg.bitrate;
    let mut encoder = match OpusEncoder::new(current_bitrate) {
        Ok(e) => e,
        Err(err) => {
            warn!("Failed to initialize Opus encoder: {:#}", err);
            *shared.input_status.lock().unwrap() = AudioDeviceStatus::Error {
                reason: "Opus encoder init failed".into(),
            };
            emit_device_statuses(&shared, &app_tx, &egui_ctx);
            return;
        }
    };

    let mut mic_test_decoder = OpusDecoder::new().ok();
    let mut decoded_loopback = [0.0_f32; FRAME_SAMPLES];
    let mut audio_seq: u32 = 1;
    let mut last_speaking = false;
    let mut was_mic_test = false;
    let mut last_meter_emit = Instant::now();
    let mut backoff = Duration::from_millis(500);
    let mut pcm_960 = [0.0_f32; FRAME_SAMPLES];
    let mut opus_out = [0u8; 1024];
    let mut capture_packets: Vec<CaptureTxPacket> = Vec::with_capacity(12);
    let mut voice_scratch = BytesMut::with_capacity(1024);
    let mut fallback_to_default = false;

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        let dev_pref = if fallback_to_default {
            None
        } else {
            shared.config.read().unwrap().input_device.clone()
        };
        shared.config_dirty_capture.store(false, Ordering::Release);

        let stream_res = open_capture_stream(dev_pref.as_deref());
        let mut handle = match stream_res {
            Ok(h) => {
                backoff = Duration::from_millis(500);
                fallback_to_default = false;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Ok;
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
                info!("Audio capture started ({} Hz)", h.sample_rate);
                h
            }
            Err(err) => {
                fallback_to_default = true;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: format!("{err}"),
                };
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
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
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
                std::thread::sleep(backoff);
                continue;
            }
        };

        loop {
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            if handle.error_flag.load(Ordering::Acquire) {
                warn!("Capture stream disconnected; recovering...");
                fallback_to_default = true;
                *shared.input_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: "Mic disconnected — falling back to System Default".into(),
                };
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
                let _ = app_tx.send(AppEvent::NonBlockingWarning {
                    message: "Input device disconnected; switching to System Default...".into(),
                });
                let inputs = list_input_devices();
                let outputs = list_output_devices();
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
                last_cfg_gen = gen_now;
                pipeline.set_noise_suppression(cached_cfg.noise_suppression);
                if cached_cfg.bitrate != current_bitrate {
                    current_bitrate = cached_cfg.bitrate;
                    let _ = encoder.apply_preset(current_bitrate);
                }
            }

            let mic_test = shared.mic_test_enabled.load(Ordering::Acquire);
            if mic_test && !was_mic_test && last_speaking {
                // Cleanly end remote talkspurt before entering local mic loopback test.
                audio_seq = audio_seq.wrapping_add(1);
                if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                    0,
                    audio_seq.wrapping_sub(1),
                    FLAG_END_OF_TALKSPURT,
                    &[],
                    &mut voice_scratch,
                ) {
                    let _ = voice_out_tx.try_send(encoded);
                }
            }
            was_mic_test = mic_test;

            let mut processed_any = false;
            while resampler.pull_frame(&mut handle.consumer, &mut pcm_960) {
                processed_any = true;
                let muted = shared.muted.load(Ordering::Acquire);
                let deafened = shared.deafened.load(Ordering::Acquire);
                let ptt = shared.ptt_active.load(Ordering::Acquire);

                let (speaking, mic_db) = pipeline.process_20ms_into(
                    &pcm_960,
                    muted,
                    deafened,
                    &cached_cfg,
                    ptt,
                    &mut capture_packets,
                );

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
                                } else {
                                    let seq = audio_seq;
                                    audio_seq = audio_seq.wrapping_add(1);
                                    if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                        0,
                                        seq,
                                        0,
                                        &opus_out[..len],
                                        &mut voice_scratch,
                                    ) {
                                        let _ = voice_out_tx.try_send(encoded);
                                    }
                                }
                            }
                        }
                        CaptureTxPacket::EndOfTalkspurt => {
                            if !mic_test {
                                let seq = audio_seq;
                                audio_seq = audio_seq.wrapping_add(1);
                                if let Ok(encoded) = VoiceDatagram::encode_parts_into(
                                    0,
                                    seq,
                                    FLAG_END_OF_TALKSPURT,
                                    &[],
                                    &mut voice_scratch,
                                ) {
                                    let _ = voice_out_tx.try_send(encoded);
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
                    egui_ctx.request_repaint();
                }
            }

            if !processed_any {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn run_playback_loop(
    shared: Arc<SharedAudioState>,
    mut voice_in_rx: mpsc::Receiver<Bytes>,
    mut loopback_cons: HeapCons<f32>,
    app_tx: std_mpsc::Sender<AppEvent>,
    egui_ctx: egui::Context,
) {
    let mut peers: HashMap<u16, (PeerJitterBuffer, bool)> = HashMap::new();
    let mut cues = CuePlayer::new();
    let mut backoff = Duration::from_millis(500);
    let mut peer_buf = [0.0_f32; FRAME_SAMPLES];
    let mut loopback_buf = [0.0_f32; FRAME_SAMPLES];
    let mut mix_buf = [0.0_f32; FRAME_SAMPLES];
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

        let mut handle = match open_playback_stream(dev_pref.as_deref()) {
            Ok(h) => {
                backoff = Duration::from_millis(500);
                fallback_to_default = false;
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Ok;
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
                info!("Audio playback started ({} Hz)", h.sample_rate);
                h
            }
            Err(err) => {
                fallback_to_default = true;
                *shared.output_status.lock().unwrap() = AudioDeviceStatus::Recovering {
                    reason: format!("{err}"),
                };
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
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
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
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
                emit_device_statuses(&shared, &app_tx, &egui_ctx);
                let _ = app_tx.send(AppEvent::NonBlockingWarning {
                    message: "Output device disconnected; switching to System Default...".into(),
                });
                let inputs = list_input_devices();
                let outputs = list_output_devices();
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

            // Drain incoming voice datagrams
            while let Ok(raw) = voice_in_rx.try_recv() {
                if let Ok(dg) = VoiceDatagram::decode(&raw) {
                    let sid = dg.sender_id;
                    if let Some((jb, _)) = peers.get_mut(&sid) {
                        jb.push(dg);
                    } else if let Ok(mut jb) = PeerJitterBuffer::new() {
                        jb.push(dg);
                        peers.insert(sid, (jb, false));
                    }
                }
            }

            // Drain sound cues
            if let Ok(mut q) = shared.cue_queue.lock() {
                for cue in q.drain(..) {
                    cues.enqueue(cue);
                }
            }

            mix_buf.fill(0.0);
            let deafened = shared.deafened.load(Ordering::Acquire);

            for (&pid, (jb, was_speaking)) in peers.iter_mut() {
                let active = jb.pop_20ms(&mut peer_buf);
                if active != *was_speaking {
                    *was_speaking = active;
                    let _ = app_tx.send(AppEvent::PeerSpeaking {
                        peer_id: pid,
                        speaking: active,
                    });
                    egui_ctx.request_repaint();
                }

                if active && !deafened {
                    let gain = {
                        let id_map = shared.peer_id_to_endpoint.read().unwrap();
                        id_map.get(&pid).and_then(|ep| {
                            shared.peer_prefs.read().unwrap().get(ep).map(|pref| {
                                if pref.local_muted {
                                    0.0_f32
                                } else {
                                    (pref.volume_pct as f32) / 100.0
                                }
                            })
                        })
                    }
                    .unwrap_or(1.0_f32);

                    if gain > 0.0001 {
                        for (m, &s) in mix_buf.iter_mut().zip(peer_buf.iter()) {
                            *m += s * gain;
                        }
                    }
                }
            }

            // Drain loopback mic test samples every tick so buffer never backs up
            let mic_test = shared.mic_test_enabled.load(Ordering::Acquire);
            loopback_buf.fill(0.0);
            let popped = loopback_cons.pop_slice(&mut loopback_buf);
            if mic_test && popped > 0 && !deafened {
                for (m, &s) in mix_buf.iter_mut().zip(loopback_buf[..popped].iter()) {
                    *m += s;
                }
            }

            // Mix synthesized sound cues (plays even when muted/deafened)
            cues.mix_into(&mut mix_buf);

            // Soft safety limiter on mixed output
            for s in mix_buf.iter_mut() {
                if s.abs() > 0.9 {
                    *s = s.tanh();
                }
            }

            resampler.push_frame(&mix_buf, &mut handle.producer);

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
