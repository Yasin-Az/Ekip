use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use ekip_core::config::{AudioConfig, BannedPeer, HostAccessMode, NetworkConfig, PeerAudioPref, TrustedPeer};
use ekip_core::engine::EkipEngine;
use ekip_core::net::events::{AppEvent, AttachmentKind, KnockDecision, SessionState, UiCommand};
use ekip_core::protocol::auth::{generate_room_key, parse_room_key};
use ekip_core::protocol::crypto::PROTOCOL_VERSION;
use ekip_core::protocol::file_transfer::{
    infer_attachment_kind, sanitize_file_name, validate_image_attachment, MAX_FILE_TRANSFER_BYTES,
    MAX_IMAGE_BYTES,
};
use ekip_core::protocol::room_code::{parse_invite_qr, parse_room_code};
use ekip_core::qr::QrMatrix;
use zeroize::{Zeroize, Zeroizing};

use crate::audio::AndroidAudioBackend;
use crate::secrets::{AndroidSecretStore, SecretStoreBridge};
use crate::types::{
    AndroidAudioConfig, AndroidCueKind, AndroidEngineConfig, AndroidEvent, AndroidHostAccessMode,
    AndroidKnockDecision, AndroidNetworkConfig, EkipAndroidError, ParsedInviteQrData, QrMatrixData,
};

const MAX_WAIT_TIMEOUT_MS: u32 = 60_000;

#[cfg(target_os = "android")]
fn init_android_logging() {
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        if let Ok(layer) = tracing_android::layer("Ekip") {
            let _ = tracing_subscriber::registry().with(layer).try_init();
        }
    });
}

#[cfg(not(target_os = "android"))]
fn init_android_logging() {}

struct EventSignalState {
    seq: u64,
    shutdown: bool,
    pending_custom: VecDeque<AndroidEvent>,
}

struct EventSignal {
    state: Mutex<EventSignalState>,
    cond: Condvar,
}

impl EventSignal {
    fn new() -> Self {
        Self {
            state: Mutex::new(EventSignalState {
                seq: 0,
                shutdown: false,
                pending_custom: VecDeque::new(),
            }),
            cond: Condvar::new(),
        }
    }

    fn notify(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.seq = st.seq.wrapping_add(1);
        self.cond.notify_all();
    }

    fn push_event_and_notify(&self, ev: AndroidEvent) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending_custom.push_back(ev);
        st.seq = st.seq.wrapping_add(1);
        self.cond.notify_all();
    }

    fn mark_shutdown(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.shutdown = true;
        st.seq = st.seq.wrapping_add(1);
        self.cond.notify_all();
    }
}

struct EngineMutableState {
    audio: AudioConfig,
    network: NetworkConfig,
    trusted_peers: Vec<TrustedPeer>,
    banned_peers: Vec<BannedPeer>,
    peer_prefs: HashMap<String, PeerAudioPref>,
    roster_endpoints: HashMap<u16, String>,
    pending_unban_ids: HashSet<String>,
    buffered_events: VecDeque<AndroidEvent>,
}

/// UniFFI facade wrapping [`ekip_core::EkipEngine`] with zero-boxing PCM16-LE audio I/O
/// and blocking event delivery for Kotlin coroutines on `Dispatchers.IO`.
#[derive(uniffi::Object)]
pub struct EkipAndroidEngine {
    engine: Mutex<Option<EkipEngine>>,
    audio_backend: Arc<AndroidAudioBackend>,
    signal: Arc<EventSignal>,
    state: Mutex<EngineMutableState>,
    muted: AtomicBool,
    deafened: AtomicBool,
    next_transfer_id: AtomicU64,
    shutdown_called: AtomicBool,
}

#[uniffi::export]
impl EkipAndroidEngine {
    #[uniffi::constructor]
    pub fn new(
        secret_store: Box<dyn AndroidSecretStore>,
        initial_config: AndroidEngineConfig,
    ) -> Result<Self, EkipAndroidError> {
        Self::create_inner(
            secret_store,
            initial_config,
            #[cfg(test)]
            None,
        )
    }

    /// Gracefully stops any active room session, wakes blocked `wait_for_events` callers,
    /// and signals background audio threads to exit.
    pub fn shutdown(&self) {
        if self.shutdown_called.swap(true, Ordering::AcqRel) {
            return;
        }
        self.signal.mark_shutdown();
        if let Some(eng) = self.engine.lock().unwrap_or_else(|e| e.into_inner()).take() {
            eng.shutdown();
        }
    }

    /// Public EndpointId string for this device's persistent Ed25519 identity.
    pub fn local_node_id(&self) -> String {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|e| e.local_node_id().to_string())
            .unwrap_or_default()
    }

    /// Optional non-fatal startup warning (e.g., keystore fallback notice).
    pub fn startup_warning(&self) -> Option<String> {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|e| e.startup_warning().map(ToString::to_string))
    }

    /// Starts hosting a room using either Host Approval or a 256-bit Room Key (`ekipk1:...`).
    pub fn host_room(
        &self,
        display_name: String,
        access_mode: AndroidHostAccessMode,
        room_key_opt: Option<String>,
        require_approval: bool,
    ) -> Result<(), EkipAndroidError> {
        let mut raw_key = room_key_opt.map(Zeroizing::new);
        let core_mode: HostAccessMode = access_mode.into();

        let (eff_require_approval, validated_key) = match core_mode {
            HostAccessMode::Approval => {
                if let Some(k) = raw_key.as_mut() {
                    k.zeroize();
                }
                (true, None)
            }
            HostAccessMode::RoomKey => {
                let Some(k) = raw_key.as_ref() else {
                    return Err(EkipAndroidError::InvalidInput {
                        reason: "Room Key mode requires a valid ekipk1:... key".into(),
                    });
                };
                let trimmed = k.trim();
                if trimmed.is_empty() {
                    return Err(EkipAndroidError::InvalidInput {
                        reason: "Room Key cannot be empty".into(),
                    });
                }
                parse_room_key(trimmed).map_err(|e| EkipAndroidError::InvalidInput {
                    reason: format!("{e}"),
                })?;
                (require_approval, Some(Zeroizing::new(trimmed.to_string())))
            }
        };
        drop(raw_key);

        let (network, trusted_peers, banned_peers) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.network.clone(),
                st.trusted_peers.clone(),
                st.banned_peers.clone(),
            )
        };
        let muted = self.muted.load(Ordering::Acquire);
        let deafened = self.deafened.load(Ordering::Acquire);
        let key_owned = validated_key.as_ref().map(|z| z.as_str().to_string());
        drop(validated_key);

        self.send_cmd(UiCommand::StartHost {
            username: display_name,
            room_key: key_owned,
            custom_relay_url: network.custom_relay_url,
            relay_only: network.relay_only,
            muted,
            deafened,
            require_approval: eff_require_approval,
            trusted_peers,
            banned_peers,
        })
    }

    /// Joins an existing room by `ekip1:...` ID (or raw EndpointId) and optional 256-bit Room Key.
    pub fn join_room(
        &self,
        ekip_id: String,
        display_name: String,
        room_key_opt: Option<String>,
    ) -> Result<(), EkipAndroidError> {
        let trimmed_id = ekip_id.trim();
        parse_room_code(trimmed_id).map_err(|e| EkipAndroidError::InvalidInput {
            reason: format!("Invalid EkipID: {e}"),
        })?;

        let raw_key = room_key_opt.map(Zeroizing::new);
        let validated_key = match raw_key.as_ref() {
            Some(k) if !k.trim().is_empty() => {
                let trimmed = k.trim();
                parse_room_key(trimmed).map_err(|e| EkipAndroidError::InvalidInput {
                    reason: format!("{e}"),
                })?;
                Some(Zeroizing::new(trimmed.to_string()))
            }
            _ => None,
        };
        drop(raw_key);

        let network = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.network.clone()
        };
        let muted = self.muted.load(Ordering::Acquire);
        let deafened = self.deafened.load(Ordering::Acquire);
        let key_owned = validated_key.as_ref().map(|z| z.as_str().to_string());
        drop(validated_key);

        self.send_cmd(UiCommand::JoinRoom {
            username: display_name,
            room_code: trimmed_id.to_string(),
            room_key: key_owned,
            custom_relay_url: network.custom_relay_url,
            relay_only: network.relay_only,
            muted,
            deafened,
        })
    }

    /// Leaves the current room and returns to Disconnected (closing microphone capture on-demand).
    pub fn disconnect(&self) {
        let _ = self.send_cmd(UiCommand::Disconnect);
    }

    /// Generates a fresh 256-bit out-of-band Room Key formatted as `ekipk1:<43-char-b64url>`.
    pub fn generate_room_key(&self) -> Result<String, EkipAndroidError> {
        let mut generated = generate_room_key().map_err(|e| EkipAndroidError::InitFailed {
            reason: format!("Failed to generate room key: {e}"),
        })?;
        let out = generated.as_str().to_string();
        generated.zeroize();
        Ok(out)
    }

    /// Sends an E2EE text chat message to the active room.
    pub fn send_chat(&self, text: String) -> Result<(), EkipAndroidError> {
        if text.trim().is_empty() {
            return Err(EkipAndroidError::InvalidInput {
                reason: "Chat message cannot be empty".into(),
            });
        }
        self.send_cmd(UiCommand::SendChat { text })
    }

    /// Validates and sends an image (<= 8 MB) or file attachment (<= 50 MB), returning its transfer ID.
    pub fn send_attachment(
        &self,
        filename: String,
        mut bytes: Vec<u8>,
    ) -> Result<u64, EkipAndroidError> {
        let clean_name = sanitize_file_name(&filename);
        let (kind, mime_type) = infer_attachment_kind(&clean_name, None);
        if bytes.is_empty() {
            return Err(EkipAndroidError::InvalidInput {
                reason: format!("Cannot send empty file '{clean_name}'"),
            });
        }
        let max_bytes = match kind {
            AttachmentKind::Image => MAX_IMAGE_BYTES,
            AttachmentKind::File => MAX_FILE_TRANSFER_BYTES,
        };
        if (bytes.len() as u64) > max_bytes {
            bytes.zeroize();
            return Err(EkipAndroidError::InvalidInput {
                reason: format!(
                    "File '{clean_name}' exceeds maximum size of {} bytes",
                    max_bytes
                ),
            });
        }
        if matches!(kind, AttachmentKind::Image) {
            if let Err(err) = validate_image_attachment(&bytes) {
                bytes.zeroize();
                return Err(EkipAndroidError::InvalidInput {
                    reason: format!("{err}"),
                });
            }
        }
        let transfer_id = self.next_transfer_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.send_cmd(UiCommand::SendAttachment {
            transfer_id,
            file_name: clean_name,
            mime_type,
            kind,
            bytes,
        })?;
        Ok(transfer_id)
    }

    /// Requests deletion of a chat message by ID.
    pub fn delete_message(&self, msg_id: u64) -> Result<(), EkipAndroidError> {
        self.send_cmd(UiCommand::DeleteMessage { msg_id })
    }

    /// Sets local microphone mute state and syncs it to the active room.
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
        let deafened = self.deafened.load(Ordering::Acquire);
        let _ = self.send_cmd(UiCommand::UpdateLocalMuteState { muted, deafened });
    }

    /// Sets local deafen state and syncs it to the active room.
    pub fn set_deafened(&self, deafened: bool) {
        self.deafened.store(deafened, Ordering::Release);
        let muted = self.muted.load(Ordering::Acquire);
        let _ = self.send_cmd(UiCommand::UpdateLocalMuteState { muted, deafened });
    }

    /// Arms or clears the peer ID targeted for private whisper transmissions.
    pub fn set_whisper_target(&self, target_peer_id: Option<u16>) {
        let _ = self.send_cmd(UiCommand::SetWhisperTarget { target_peer_id });
    }

    /// Activates or releases Push-to-Whisper transmission.
    pub fn set_whisper_active(&self, active: bool) {
        let _ = self.send_cmd(UiCommand::SetWhisperHotkeyActive { active });
    }

    /// Activates or releases Push-to-Talk transmission.
    pub fn set_push_to_talk_active(&self, active: bool) {
        let _ = self.send_cmd(UiCommand::SetPushToTalkActive { active });
    }

    /// Sets per-peer local playback gain in `0..=200` percent (`100` = unity gain).
    pub fn set_peer_volume(&self, peer_id: u16, volume_percent: u16) {
        self.update_peer_pref(peer_id, |pref| {
            pref.volume_pct = volume_percent.min(200);
        });
    }

    /// Sets local per-peer mute (only affects playback on this device).
    pub fn set_peer_muted(&self, peer_id: u16, muted: bool) {
        self.update_peer_pref(peer_id, |pref| {
            pref.local_muted = muted;
        });
    }

    /// Enables or disables listener-side RX voice enhancement for a specific peer.
    pub fn set_peer_rx_enhance(&self, peer_id: u16, enhanced: bool) {
        self.update_peer_pref(peer_id, |pref| {
            pref.enhanced = enhanced;
        });
    }

    /// Toggles local Opus encode-decode microphone loopback test.
    pub fn set_mic_test(&self, enabled: bool) {
        let _ = self.send_cmd(UiCommand::SetMicTest { enabled });
    }

    /// Toggles the live microphone level meter (opens `AudioRecord` while active).
    pub fn set_mic_meter_active(&self, active: bool) {
        let _ = self.send_cmd(UiCommand::SetMicMeterActive(active));
    }

    /// Applies updated audio/DSP configuration immediately.
    pub fn update_audio_config(&self, config: AndroidAudioConfig) -> Result<(), EkipAndroidError> {
        let core_audio: AudioConfig = config.into();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.audio = core_audio.clone();
        }
        self.send_cmd(UiCommand::UpdateAudioConfig { audio: core_audio })
    }

    /// Applies updated network privacy settings (plus optional quick audio overrides such as
    /// `quiet_mic_boost`, `bitrate_preset`, and `spatial_mode`).
    pub fn update_network_config(
        &self,
        config: AndroidNetworkConfig,
    ) -> Result<(), EkipAndroidError> {
        let core_net = config.to_core_network();
        let updated_audio = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.network = core_net.clone();
            let mut audio_dirty = false;
            if let Some(boost) = config.quiet_mic_boost {
                st.audio.quiet_mic_boost = boost;
                audio_dirty = true;
            }
            if let Some(preset) = config.bitrate_preset {
                st.audio.bitrate = preset.into();
                audio_dirty = true;
            }
            if let Some(spatial) = config.spatial_mode {
                st.audio.spatial_audio = spatial.into();
                audio_dirty = true;
            }
            audio_dirty.then(|| st.audio.clone())
        };
        if let Some(audio) = updated_audio {
            self.send_cmd(UiCommand::UpdateAudioConfig { audio })?;
        }
        self.send_cmd(UiCommand::UpdateTrafficMasking(core_net.traffic_masking))
    }

    /// Plays a synthesized audio cue locally.
    pub fn play_cue(&self, cue: AndroidCueKind) {
        let _ = self.send_cmd(UiCommand::PlayCue(cue.into()));
    }

    /// Manually retries reconnecting after reconnect backoff paused.
    pub fn retry_reconnect(&self) {
        let _ = self.send_cmd(UiCommand::RetryReconnect);
    }

    /// Responds to a pending knock request (`request_id` from `AndroidEvent::JoinRequestReceived`).
    pub fn decide_knock(
        &self,
        request_id: u64,
        decision: AndroidKnockDecision,
    ) -> Result<(), EkipAndroidError> {
        let core_decision: KnockDecision = decision.into();
        self.send_cmd(UiCommand::RespondJoinRequest {
            request_id,
            decision: core_decision,
        })
    }

    /// Host-only: removes a peer from the room and triggers immediate session key rotation.
    ///
    /// When `ban == false`, the peer is excluded from the persistent ban list via a follow-up
    /// `UpdateAccessLists` command (while still blocked from immediate same-session rejoin
    /// by `ekip-core`'s in-session kick guard).
    pub fn kick_peer(&self, peer_id: u16, ban: bool) -> Result<(), EkipAndroidError> {
        self.drain_events_to_buffer();
        let (target_endpoint, trusted_snapshot, banned_without_target) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let ep = st.roster_endpoints.get(&peer_id).cloned();
            if !ban {
                if let Some(ref endpoint_id) = ep {
                    st.pending_unban_ids.insert(endpoint_id.clone());
                    st.banned_peers.retain(|b| &b.node_id != endpoint_id);
                }
            }
            (ep, st.trusted_peers.clone(), st.banned_peers.clone())
        };

        self.send_cmd(UiCommand::KickPeer { peer_id })?;

        if !ban && target_endpoint.is_some() {
            self.send_cmd(UiCommand::UpdateAccessLists {
                trusted_peers: trusted_snapshot,
                banned_peers: banned_without_target,
            })?;
        }
        Ok(())
    }

    /// Host-only: locks or unlocks the room against new joins.
    pub fn set_room_locked(&self, locked: bool) -> Result<(), EkipAndroidError> {
        self.send_cmd(UiCommand::SetRoomLocked { locked })
    }

    /// Host-only: toggles whether new peers must be approved before joining.
    pub fn set_require_approval(&self, enabled: bool) -> Result<(), EkipAndroidError> {
        self.send_cmd(UiCommand::SetRequireApproval { enabled })
    }

    /// Host-only: removes an EndpointId from the trusted auto-rejoin list.
    pub fn revoke_trusted(&self, endpoint_id: String) -> Result<(), EkipAndroidError> {
        let (trusted_peers, banned_peers) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.trusted_peers.retain(|t| t.node_id != endpoint_id);
            (st.trusted_peers.clone(), st.banned_peers.clone())
        };
        self.send_cmd(UiCommand::UpdateAccessLists {
            trusted_peers,
            banned_peers,
        })
    }

    /// Host-only: removes an EndpointId from the persistent ban list.
    pub fn unban_peer(&self, endpoint_id: String) -> Result<(), EkipAndroidError> {
        let (trusted_peers, banned_peers) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pending_unban_ids.remove(&endpoint_id);
            st.banned_peers.retain(|b| b.node_id != endpoint_id);
            (st.trusted_peers.clone(), st.banned_peers.clone())
        };
        self.send_cmd(UiCommand::UpdateAccessLists {
            trusted_peers,
            banned_peers,
        })
    }

    /// Pushes byte-packed mono 48 kHz little-endian PCM16 microphone audio from Kotlin `AudioRecord`.
    /// Safely ignores odd trailing bytes without panicking.
    pub fn push_capture_pcm16_le(&self, pcm_bytes: Vec<u8>) {
        let _ = self.audio_backend.push_capture_pcm16_le(&pcm_bytes);
    }

    /// Pulls `stereo_frames` interleaved stereo 48 kHz little-endian PCM16 frames for Kotlin `AudioTrack`.
    /// Underruns are padded with silence (zeros).
    pub fn pull_playback_pcm16_le(&self, stereo_frames: u32) -> Vec<u8> {
        self.audio_backend.pull_playback_pcm16_le(stereo_frames)
    }

    /// Returns `true` only when `ekip-core` actively needs microphone capture.
    pub fn is_mic_capture_needed(&self) -> bool {
        self.audio_backend.is_mic_capture_needed()
    }

    /// Encodes a string into a pure-Rust ISO/IEC 18004 QR matrix (Level M, row-major `0`/`1` bytes).
    pub fn render_qr_matrix(&self, data: String) -> Option<QrMatrixData> {
        let qr = QrMatrix::encode_m(data.as_bytes()).ok()?;
        let size = qr.width();
        let mut modules = Vec::with_capacity(size.saturating_mul(size));
        for y in 0..size {
            for x in 0..size {
                modules.push(u8::from(qr.is_dark(x, y)));
            }
        }
        Some(QrMatrixData {
            size: size as u32,
            modules,
        })
    }

    /// Parses an Ekip QR code (`ekip1:...`, `ekipk1:...`, or `ekip1:...#ekipk1:...`).
    pub fn parse_invite_qr(&self, raw: String) -> Result<ParsedInviteQrData, EkipAndroidError> {
        let mut parsed = parse_invite_qr(&raw).map_err(|e| EkipAndroidError::InvalidInput {
            reason: format!("{e}"),
        })?;
        let room_key = parsed.room_key.take().map(|mut k| {
            let out = k.as_str().to_string();
            k.zeroize();
            out
        });
        Ok(ParsedInviteQrData {
            room_code: parsed.room_code,
            room_key,
        })
    }

    /// Returns the wire protocol version (`PROTOCOL_VERSION == 7`).
    pub fn protocol_version(&self) -> u16 {
        PROTOCOL_VERSION
    }

    /// Returns the `ekip-core` / workspace version string.
    pub fn core_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Non-blocking drain of all currently queued events.
    pub fn poll_events(&self) -> Vec<AndroidEvent> {
        self.drain_events_to_buffer();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.buffered_events.drain(..).collect()
    }

    /// Blocks until at least one event arrives, `shutdown()` is called, or `timeout_ms` elapses.
    /// Designed for Kotlin coroutines on `Dispatchers.IO` with zero busy-polling CPU burn.
    pub fn wait_for_events(&self, timeout_ms: u32) -> Vec<AndroidEvent> {
        let capped_ms = timeout_ms.min(MAX_WAIT_TIMEOUT_MS);
        let deadline = std::time::Instant::now() + Duration::from_millis(u64::from(capped_ms));

        loop {
            let seen_seq = {
                let sig = self.signal.state.lock().unwrap_or_else(|e| e.into_inner());
                sig.seq
            };

            self.drain_events_to_buffer();
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if !st.buffered_events.is_empty() {
                    return st.buffered_events.drain(..).collect();
                }
            }

            if capped_ms == 0 || self.shutdown_called.load(Ordering::Acquire) {
                return Vec::new();
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Vec::new();
            }

            // Capture timeout status and IMMEDIATELY drop the `sig` MutexGuard before
            // calling `drain_events_to_buffer()`, which acquires `self.signal.state`.
            let timed_out = {
                let sig = self.signal.state.lock().unwrap_or_else(|e| e.into_inner());
                if sig.seq != seen_seq || sig.shutdown || !sig.pending_custom.is_empty() {
                    false
                } else {
                    let (_guard, status) = self
                        .signal
                        .cond
                        .wait_timeout_while(sig, remaining, |s| {
                            s.seq == seen_seq && !s.shutdown && s.pending_custom.is_empty()
                        })
                        .unwrap_or_else(|e| e.into_inner());
                    status.timed_out()
                }
            };

            self.drain_events_to_buffer();
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if !st.buffered_events.is_empty() {
                    return st.buffered_events.drain(..).collect();
                }
            }
            if timed_out || self.shutdown_called.load(Ordering::Acquire) {
                return Vec::new();
            }
        }
    }
}

impl EkipAndroidEngine {
    /// Creates an engine wired to an in-process localhost loopback directory for deterministic tests.
    #[cfg(test)]
    pub fn new_local_loopback(
        secret_store: Box<dyn AndroidSecretStore>,
        initial_config: AndroidEngineConfig,
        loopback: ekip_core::net::LoopbackDirectory,
    ) -> Result<Self, EkipAndroidError> {
        Self::create_inner(secret_store, initial_config, Some(loopback))
    }

    fn create_inner(
        secret_store: Box<dyn AndroidSecretStore>,
        initial_config: AndroidEngineConfig,
        #[cfg(test)] loopback: Option<ekip_core::net::LoopbackDirectory>,
    ) -> Result<Self, EkipAndroidError> {
        init_android_logging();

        let core_audio: AudioConfig = initial_config.audio.into();
        let core_net = initial_config.network.to_core_network();
        let core_trusted: Vec<TrustedPeer> = initial_config
            .trusted_peers
            .into_iter()
            .map(Into::into)
            .collect();
        let core_banned: Vec<BannedPeer> = initial_config
            .banned_peers
            .into_iter()
            .map(Into::into)
            .collect();
        let core_peer_prefs: HashMap<String, PeerAudioPref> = initial_config
            .peer_prefs
            .into_iter()
            .map(|(k, v)| (k, v.into()))
            .collect();

        let signal = Arc::new(EventSignal::new());
        let notify_signal = signal.clone();
        let on_notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            notify_signal.notify();
        });

        let mic_signal = signal.clone();
        let on_mic_state: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |needed| {
            mic_signal.push_event_and_notify(AndroidEvent::MicCaptureNeededChanged { needed });
        });

        let audio_backend = Arc::new(AndroidAudioBackend::new(on_mic_state));
        let secret_bridge = Arc::new(SecretStoreBridge::new(secret_store));

        #[cfg(test)]
        let engine_res = if let Some(dir) = loopback {
            EkipEngine::new_local_loopback(
                core_audio.clone(),
                core_peer_prefs.clone(),
                core_net.traffic_masking,
                secret_bridge,
                audio_backend.clone(),
                on_notify,
                dir,
            )
        } else {
            EkipEngine::new(
                core_audio.clone(),
                core_peer_prefs.clone(),
                core_net.traffic_masking,
                secret_bridge,
                audio_backend.clone(),
                on_notify,
            )
        };

        #[cfg(not(test))]
        let engine_res = EkipEngine::new(
            core_audio.clone(),
            core_peer_prefs.clone(),
            core_net.traffic_masking,
            secret_bridge,
            audio_backend.clone(),
            on_notify,
        );

        let engine = engine_res.map_err(|e| EkipAndroidError::InitFailed {
            reason: format!("{e:#}"),
        })?;

        Ok(Self {
            engine: Mutex::new(Some(engine)),
            audio_backend,
            signal,
            state: Mutex::new(EngineMutableState {
                audio: core_audio,
                network: core_net,
                trusted_peers: core_trusted,
                banned_peers: core_banned,
                peer_prefs: core_peer_prefs,
                roster_endpoints: HashMap::new(),
                pending_unban_ids: HashSet::new(),
                buffered_events: VecDeque::new(),
            }),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            next_transfer_id: AtomicU64::new(0),
            shutdown_called: AtomicBool::new(false),
        })
    }

    fn send_cmd(&self, cmd: UiCommand) -> Result<(), EkipAndroidError> {
        let guard = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        let Some(eng) = guard.as_ref() else {
            return Err(EkipAndroidError::EngineShutdown);
        };
        eng.send_command(cmd)
            .map_err(|e| EkipAndroidError::QueueFull {
                reason: format!("{e}"),
            })
    }

    fn update_peer_pref(&self, peer_id: u16, mutate: impl FnOnce(&mut PeerAudioPref)) {
        self.drain_events_to_buffer();
        let cmd_opt = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.roster_endpoints.get(&peer_id).cloned().map(|endpoint_id| {
                let entry = st.peer_prefs.entry(endpoint_id.clone()).or_default();
                mutate(entry);
                let pref = entry.clone();
                UiCommand::UpdatePeerPref { endpoint_id, pref }
            })
        };
        if let Some(cmd) = cmd_opt {
            let _ = self.send_cmd(cmd);
        }
    }

    fn drain_events_to_buffer(&self) {
        let mut drained_core: Vec<AppEvent> = Vec::new();
        {
            let guard = self.engine.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(eng) = guard.as_ref() {
                while let Some(ev) = eng.try_recv_event() {
                    drained_core.push(ev);
                }
            }
        }

        let drained_custom: Vec<AndroidEvent> = {
            let mut sig = self.signal.state.lock().unwrap_or_else(|e| e.into_inner());
            sig.pending_custom.drain(..).collect()
        };

        if drained_core.is_empty() && drained_custom.is_empty() {
            return;
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for ev in drained_core {
            let translated = sync_cache_and_translate(&mut st, ev);
            st.buffered_events.push_back(translated);
        }
        for ev in drained_custom {
            st.buffered_events.push_back(ev);
        }
    }
}

impl Drop for EkipAndroidEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn sync_cache_and_translate(st: &mut EngineMutableState, ev: AppEvent) -> AndroidEvent {
    match &ev {
        AppEvent::RosterReplaced { peers, .. } => {
            st.roster_endpoints.clear();
            for p in peers {
                st.roster_endpoints.insert(p.peer_id, p.endpoint_id.clone());
            }
        }
        AppEvent::PeerJoined(p) => {
            st.roster_endpoints.insert(p.peer_id, p.endpoint_id.clone());
        }
        AppEvent::PeerLeft { peer_id, .. } => {
            st.roster_endpoints.remove(peer_id);
        }
        AppEvent::SessionChanged(SessionState::Disconnected) => {
            st.roster_endpoints.clear();
            st.pending_unban_ids.clear();
        }
        AppEvent::AccessListsUpdated {
            trusted_peers,
            banned_peers,
        } => {
            let filtered_banned: Vec<BannedPeer> = banned_peers
                .iter()
                .filter(|b| !st.pending_unban_ids.contains(&b.node_id))
                .cloned()
                .collect();
            let mut trusted_merged = trusted_peers.clone();
            // Clear pending unban entries once the host snapshot no longer lists them.
            st.pending_unban_ids
                .retain(|id| banned_peers.iter().any(|b| &b.node_id == id));
            // Keep trusted entries intact for peers kicked without persistent ban.
            for prev_t in &st.trusted_peers {
                if st.pending_unban_ids.contains(&prev_t.node_id)
                    && !trusted_merged.iter().any(|t| t.node_id == prev_t.node_id)
                {
                    trusted_merged.push(prev_t.clone());
                }
            }
            st.trusted_peers = trusted_merged.clone();
            st.banned_peers = filtered_banned.clone();
            return AndroidEvent::AccessListsUpdated {
                trusted_peers: trusted_merged.into_iter().map(Into::into).collect(),
                banned_peers: filtered_banned.into_iter().map(Into::into).collect(),
            };
        }
        _ => {}
    }
    ev.into()
}
