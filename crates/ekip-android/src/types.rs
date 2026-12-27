use std::collections::HashMap;
use std::fmt;

use ekip_core::config::{
    AudioConfig, BannedPeer, BitratePreset, HostAccessMode, NetworkConfig, NoiseSuppressionMode,
    PeerAudioPref, SpatialAudioMode, TrustedPeer, VoiceMode,
};
use ekip_core::net::events::{
    AppEvent, AttachmentInfo, AttachmentKind, AudioDeviceStatus, ChatEntry, CueKind,
    KnockDecision, NetworkMetrics, PathKind, PeerDisplay, SessionState,
};

#[derive(Debug, Clone, uniffi::Error)]
pub enum EkipAndroidError {
    InitFailed { reason: String },
    InvalidInput { reason: String },
    QueueFull { reason: String },
    EngineShutdown,
}

impl fmt::Display for EkipAndroidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EkipAndroidError::InitFailed { reason } => write!(f, "Init failed: {reason}"),
            EkipAndroidError::InvalidInput { reason } => write!(f, "Invalid input: {reason}"),
            EkipAndroidError::QueueFull { reason } => write!(f, "Command queue full: {reason}"),
            EkipAndroidError::EngineShutdown => write!(f, "Engine has been shut down"),
        }
    }
}

impl std::error::Error for EkipAndroidError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidNoiseSuppressionMode {
    Off,
    Light,
    Strong,
}

impl From<AndroidNoiseSuppressionMode> for NoiseSuppressionMode {
    fn from(v: AndroidNoiseSuppressionMode) -> Self {
        match v {
            AndroidNoiseSuppressionMode::Off => Self::Off,
            AndroidNoiseSuppressionMode::Light => Self::Light,
            AndroidNoiseSuppressionMode::Strong => Self::Strong,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidBitratePreset {
    Balanced,
    High,
    Studio,
}

impl From<AndroidBitratePreset> for BitratePreset {
    fn from(v: AndroidBitratePreset) -> Self {
        match v {
            AndroidBitratePreset::Balanced => Self::Balanced,
            AndroidBitratePreset::High => Self::High,
            AndroidBitratePreset::Studio => Self::Studio,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidVoiceMode {
    VoiceActivation,
    PushToTalk,
    AlwaysOpen,
}

impl From<AndroidVoiceMode> for VoiceMode {
    fn from(v: AndroidVoiceMode) -> Self {
        match v {
            AndroidVoiceMode::VoiceActivation => Self::VoiceActivation,
            AndroidVoiceMode::PushToTalk => Self::PushToTalk,
            AndroidVoiceMode::AlwaysOpen => Self::AlwaysOpen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidSpatialAudioMode {
    Off,
    Natural,
    Wide,
}

impl From<AndroidSpatialAudioMode> for SpatialAudioMode {
    fn from(v: AndroidSpatialAudioMode) -> Self {
        match v {
            AndroidSpatialAudioMode::Off => Self::Off,
            AndroidSpatialAudioMode::Natural => Self::Natural,
            AndroidSpatialAudioMode::Wide => Self::Wide,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidHostAccessMode {
    Approval,
    RoomKey,
}

impl From<AndroidHostAccessMode> for HostAccessMode {
    fn from(v: AndroidHostAccessMode) -> Self {
        match v {
            AndroidHostAccessMode::Approval => Self::Approval,
            AndroidHostAccessMode::RoomKey => Self::RoomKey,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidKnockDecision {
    Accept,
    AcceptAndTrust,
    Reject,
}

impl From<AndroidKnockDecision> for KnockDecision {
    fn from(v: AndroidKnockDecision) -> Self {
        match v {
            AndroidKnockDecision::Accept => Self::Accept,
            AndroidKnockDecision::AcceptAndTrust => Self::AcceptAndTrust,
            AndroidKnockDecision::Reject => Self::Reject,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidCueKind {
    MuteOn,
    MuteOff,
    DeafenOn,
    DeafenOff,
    PeerJoin,
    PeerLeave,
    PttPress,
    PttRelease,
    JoinRequest,
    WhisperStart,
}

impl From<AndroidCueKind> for CueKind {
    fn from(v: AndroidCueKind) -> Self {
        match v {
            AndroidCueKind::MuteOn => Self::MuteOn,
            AndroidCueKind::MuteOff => Self::MuteOff,
            AndroidCueKind::DeafenOn => Self::DeafenOn,
            AndroidCueKind::DeafenOff => Self::DeafenOff,
            AndroidCueKind::PeerJoin => Self::PeerJoin,
            AndroidCueKind::PeerLeave => Self::PeerLeave,
            AndroidCueKind::PttPress => Self::PttPress,
            AndroidCueKind::PttRelease => Self::PttRelease,
            AndroidCueKind::JoinRequest => Self::JoinRequest,
            AndroidCueKind::WhisperStart => Self::WhisperStart,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidPathKind {
    Direct,
    Relay,
    Connecting,
}

impl From<PathKind> for AndroidPathKind {
    fn from(v: PathKind) -> Self {
        match v {
            PathKind::Direct => Self::Direct,
            PathKind::Relay => Self::Relay,
            PathKind::Connecting => Self::Connecting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidAttachmentKind {
    Image,
    File,
}

impl From<AttachmentKind> for AndroidAttachmentKind {
    fn from(v: AttachmentKind) -> Self {
        match v {
            AttachmentKind::Image => Self::Image,
            AttachmentKind::File => Self::File,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidAudioConfig {
    pub noise_suppression: AndroidNoiseSuppressionMode,
    pub bitrate_preset: AndroidBitratePreset,
    pub voice_mode: AndroidVoiceMode,
    pub mic_gain_db: f32,
    pub quiet_mic_boost: bool,
    pub agc_enabled: bool,
    pub vad_threshold_db: f32,
    pub spatial_mode: AndroidSpatialAudioMode,
    pub ptt_cues_enabled: bool,
    pub sound_cues_enabled: bool,
}

impl From<AndroidAudioConfig> for AudioConfig {
    fn from(v: AndroidAudioConfig) -> Self {
        let mut cfg = Self {
            input_device: None,
            output_device: None,
            noise_suppression: v.noise_suppression.into(),
            bitrate: v.bitrate_preset.into(),
            voice_mode: v.voice_mode.into(),
            mic_gain_db: v.mic_gain_db,
            quiet_mic_boost: v.quiet_mic_boost,
            agc_enabled: v.agc_enabled,
            vad_threshold_db: v.vad_threshold_db,
            ptt_key: "PTT".to_string(),
            whisper_key: "Whisper".to_string(),
            spatial_audio: v.spatial_mode.into(),
            ptt_cues_enabled: v.ptt_cues_enabled,
            sound_cues_enabled: v.sound_cues_enabled,
        };
        cfg.clamp_in_place();
        cfg
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidNetworkConfig {
    pub custom_relay_url: Option<String>,
    pub relay_only: bool,
    pub traffic_masking: bool,
    pub quiet_mic_boost: Option<bool>,
    pub bitrate_preset: Option<AndroidBitratePreset>,
    pub spatial_mode: Option<AndroidSpatialAudioMode>,
}

impl AndroidNetworkConfig {
    pub(crate) fn to_core_network(&self) -> NetworkConfig {
        let custom_relay_url = self
            .custom_relay_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        NetworkConfig {
            custom_relay_url,
            relay_only: self.relay_only,
            traffic_masking: self.traffic_masking,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidTrustedPeer {
    pub node_id: String,
    pub display_name: String,
    pub added_at: u64,
}

impl From<AndroidTrustedPeer> for TrustedPeer {
    fn from(v: AndroidTrustedPeer) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
            added_at: v.added_at,
        }
    }
}

impl From<TrustedPeer> for AndroidTrustedPeer {
    fn from(v: TrustedPeer) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
            added_at: v.added_at,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidBannedPeer {
    pub node_id: String,
    pub display_name: String,
}

impl From<AndroidBannedPeer> for BannedPeer {
    fn from(v: AndroidBannedPeer) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
        }
    }
}

impl From<BannedPeer> for AndroidBannedPeer {
    fn from(v: BannedPeer) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidPeerAudioPref {
    pub volume_pct: u16,
    pub local_muted: bool,
    pub enhanced: bool,
}

impl From<AndroidPeerAudioPref> for PeerAudioPref {
    fn from(v: AndroidPeerAudioPref) -> Self {
        Self {
            volume_pct: v.volume_pct.min(200),
            local_muted: v.local_muted,
            enhanced: v.enhanced,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidEngineConfig {
    pub audio: AndroidAudioConfig,
    pub network: AndroidNetworkConfig,
    pub trusted_peers: Vec<AndroidTrustedPeer>,
    pub banned_peers: Vec<AndroidBannedPeer>,
    pub peer_prefs: HashMap<String, AndroidPeerAudioPref>,
}

/// QR matrix encoded as row-major `size * size` bytes (`1` = dark module, `0` = light module).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QrMatrixData {
    pub size: u32,
    pub modules: Vec<u8>,
}

/// Parsed Ekip invite QR payload (`ekip1:...`, `ekipk1:...`, or `ekip1:...#ekipk1:...`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ParsedInviteQrData {
    pub room_code: Option<String>,
    pub room_key: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidNetworkMetrics {
    pub path_kind: Option<AndroidPathKind>,
    pub rtt_ms: Option<u32>,
    pub tx_kbps: f32,
    pub rx_kbps: f32,
    pub voice_pkt_per_sec: u32,
    pub est_loss_pct: f32,
    pub process_cpu_pct: f32,
}

impl From<NetworkMetrics> for AndroidNetworkMetrics {
    fn from(v: NetworkMetrics) -> Self {
        Self {
            path_kind: v.path_kind.map(Into::into),
            rtt_ms: v.rtt_ms,
            tx_kbps: v.tx_kbps,
            rx_kbps: v.rx_kbps,
            voice_pkt_per_sec: v.voice_pkt_per_sec,
            est_loss_pct: v.est_loss_pct,
            process_cpu_pct: v.process_cpu_pct,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidPeerDisplay {
    pub peer_id: u16,
    pub endpoint_id: String,
    pub username: String,
    pub muted: bool,
    pub deafened: bool,
    pub is_host: bool,
    pub speaking: bool,
}

impl From<PeerDisplay> for AndroidPeerDisplay {
    fn from(v: PeerDisplay) -> Self {
        Self {
            peer_id: v.peer_id,
            endpoint_id: v.endpoint_id,
            username: v.username,
            muted: v.muted,
            deafened: v.deafened,
            is_host: v.is_host,
            speaking: v.speaking,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AndroidAttachmentInfo {
    pub transfer_id: u64,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub kind: AndroidAttachmentKind,
}

impl From<AttachmentInfo> for AndroidAttachmentInfo {
    fn from(v: AttachmentInfo) -> Self {
        Self {
            transfer_id: v.transfer_id,
            file_name: v.file_name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            kind: v.kind.into(),
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum AndroidChatEntry {
    User {
        msg_id: u64,
        sender_id: u16,
        sender_node_id: String,
        sender_name: String,
        text: String,
        sent_at_unix_ms: u64,
    },
    Attachment {
        msg_id: u64,
        sender_id: u16,
        sender_node_id: String,
        sender_name: String,
        caption: Option<String>,
        attachment: AndroidAttachmentInfo,
        sent_at_unix_ms: u64,
    },
    System {
        text: String,
        sent_at_unix_ms: u64,
    },
}

impl From<ChatEntry> for AndroidChatEntry {
    fn from(v: ChatEntry) -> Self {
        match v {
            ChatEntry::User {
                msg_id,
                sender_id,
                sender_node_id,
                sender_name,
                text,
                sent_at_unix_ms,
            } => Self::User {
                msg_id,
                sender_id,
                sender_node_id,
                sender_name,
                text,
                sent_at_unix_ms,
            },
            ChatEntry::Attachment {
                msg_id,
                sender_id,
                sender_node_id,
                sender_name,
                caption,
                attachment,
                sent_at_unix_ms,
            } => Self::Attachment {
                msg_id,
                sender_id,
                sender_node_id,
                sender_name,
                caption,
                attachment: attachment.into(),
                sent_at_unix_ms,
            },
            ChatEntry::System {
                text,
                sent_at_unix_ms,
            } => Self::System {
                text,
                sent_at_unix_ms,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidSessionState {
    Disconnected,
    WaitingForHost { attempt: u32 },
    ReconnectPaused { last_attempt: u32, reason: String },
    Migrating { target_name: String },
    Connecting,
    Authenticating,
    WaitingForApproval,
    Hosting { room_code: String },
    Connected,
}

impl From<SessionState> for AndroidSessionState {
    fn from(v: SessionState) -> Self {
        match v {
            SessionState::Disconnected => Self::Disconnected,
            SessionState::WaitingForHost { attempt } => Self::WaitingForHost { attempt },
            SessionState::ReconnectPaused {
                last_attempt,
                reason,
            } => Self::ReconnectPaused {
                last_attempt,
                reason,
            },
            SessionState::Migrating { target_name } => Self::Migrating { target_name },
            SessionState::Connecting => Self::Connecting,
            SessionState::Authenticating => Self::Authenticating,
            SessionState::WaitingForApproval => Self::WaitingForApproval,
            SessionState::Hosting { room_code } => Self::Hosting { room_code },
            SessionState::Connected => Self::Connected,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AndroidAudioDeviceStatus {
    Ok,
    Recovering { reason: String },
    Error { reason: String },
}

impl From<AudioDeviceStatus> for AndroidAudioDeviceStatus {
    fn from(v: AudioDeviceStatus) -> Self {
        match v {
            AudioDeviceStatus::Ok => Self::Ok,
            AudioDeviceStatus::Recovering { reason } => Self::Recovering { reason },
            AudioDeviceStatus::Error { reason } => Self::Error { reason },
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum AndroidEvent {
    SessionChanged {
        state: AndroidSessionState,
    },
    AuthRejected {
        reason: String,
    },
    NetworkError {
        message: String,
    },
    SavedRoomSuccess {
        host_name: String,
        room_code: String,
    },
    AccessListsUpdated {
        trusted_peers: Vec<AndroidTrustedPeer>,
        banned_peers: Vec<AndroidBannedPeer>,
    },
    RosterReplaced {
        local_peer_id: u16,
        peers: Vec<AndroidPeerDisplay>,
    },
    PeerJoined {
        peer: AndroidPeerDisplay,
    },
    PeerLeft {
        peer_id: u16,
        username: String,
        reason: String,
    },
    PeerStateUpdated {
        peer_id: u16,
        muted: bool,
        deafened: bool,
    },
    PeerSpeaking {
        peer_id: u16,
        speaking: bool,
    },
    PeerWhispering {
        peer_id: u16,
        whispering: bool,
    },
    LocalWhisperState {
        active_target_peer_id: Option<u16>,
        hotkey_down: bool,
    },
    LocalSpeaking {
        speaking: bool,
        mic_level_db: f32,
    },
    ChatReceived {
        entry: AndroidChatEntry,
    },
    MessageDeleted {
        msg_id: u64,
    },
    JoinRequestReceived {
        request_id: u64,
        node_id: String,
        username: String,
    },
    JoinRequestCleared {
        request_id: u64,
    },
    SafetyCodeUpdated {
        code: Option<String>,
    },
    RoomSecurityModeChanged {
        room_key_active: bool,
    },
    RoomLockChanged {
        locked: bool,
    },
    RequireApprovalChanged {
        enabled: bool,
    },
    HostMigrated {
        new_host_name: String,
        new_room_code: String,
        local_promoted: bool,
    },
    MetricsUpdated {
        metrics: AndroidNetworkMetrics,
    },
    AudioDevicesEnumerated {
        inputs: Vec<String>,
        outputs: Vec<String>,
    },
    AudioDeviceStatusChanged {
        input: AndroidAudioDeviceStatus,
        output: AndroidAudioDeviceStatus,
    },
    NonBlockingWarning {
        message: String,
    },
    AttachmentProgress {
        transfer_id: u64,
        sender_id: u16,
        sender_node_id: String,
        sender_name: String,
        file_name: String,
        mime_type: String,
        kind: AndroidAttachmentKind,
        total_bytes: u64,
        bytes_transferred: u64,
        sent_at_unix_ms: u64,
    },
    AttachmentCompleted {
        transfer_id: u64,
        sender_id: u16,
        sender_node_id: String,
        sender_name: String,
        file_name: String,
        mime_type: String,
        kind: AndroidAttachmentKind,
        bytes: Vec<u8>,
        sent_at_unix_ms: u64,
    },
    AttachmentFailed {
        transfer_id: u64,
        file_name: String,
        reason: String,
    },
    /// Emitted strictly on `false <-> true` transitions so Kotlin opens/closes `AudioRecord` on-demand.
    MicCaptureNeededChanged {
        needed: bool,
    },
}

impl From<AppEvent> for AndroidEvent {
    fn from(v: AppEvent) -> Self {
        match v {
            AppEvent::SessionChanged(state) => Self::SessionChanged {
                state: state.into(),
            },
            AppEvent::AuthRejected { reason } => Self::AuthRejected { reason },
            AppEvent::NetworkError { message } => Self::NetworkError { message },
            AppEvent::SavedRoomSuccess {
                host_name,
                room_code,
            } => Self::SavedRoomSuccess {
                host_name,
                room_code,
            },
            AppEvent::AccessListsUpdated {
                trusted_peers,
                banned_peers,
            } => Self::AccessListsUpdated {
                trusted_peers: trusted_peers.into_iter().map(Into::into).collect(),
                banned_peers: banned_peers.into_iter().map(Into::into).collect(),
            },
            AppEvent::RosterReplaced {
                local_peer_id,
                peers,
            } => Self::RosterReplaced {
                local_peer_id,
                peers: peers.into_iter().map(Into::into).collect(),
            },
            AppEvent::PeerJoined(peer) => Self::PeerJoined { peer: peer.into() },
            AppEvent::PeerLeft {
                peer_id,
                username,
                reason,
            } => Self::PeerLeft {
                peer_id,
                username,
                reason,
            },
            AppEvent::PeerStateUpdated {
                peer_id,
                muted,
                deafened,
            } => Self::PeerStateUpdated {
                peer_id,
                muted,
                deafened,
            },
            AppEvent::PeerSpeaking { peer_id, speaking } => {
                Self::PeerSpeaking { peer_id, speaking }
            }
            AppEvent::PeerWhispering {
                peer_id,
                whispering,
            } => Self::PeerWhispering {
                peer_id,
                whispering,
            },
            AppEvent::LocalWhisperState {
                active_target_peer_id,
                hotkey_down,
            } => Self::LocalWhisperState {
                active_target_peer_id,
                hotkey_down,
            },
            AppEvent::LocalSpeaking {
                speaking,
                mic_level_db,
            } => Self::LocalSpeaking {
                speaking,
                mic_level_db,
            },
            AppEvent::ChatReceived(entry) => Self::ChatReceived {
                entry: entry.into(),
            },
            AppEvent::MessageDeleted { msg_id } => Self::MessageDeleted { msg_id },
            AppEvent::JoinRequestReceived {
                request_id,
                node_id,
                username,
            } => Self::JoinRequestReceived {
                request_id,
                node_id,
                username,
            },
            AppEvent::JoinRequestCleared { request_id } => {
                Self::JoinRequestCleared { request_id }
            }
            AppEvent::SafetyCodeUpdated(code) => Self::SafetyCodeUpdated { code },
            AppEvent::RoomSecurityModeChanged { room_key_active } => {
                Self::RoomSecurityModeChanged { room_key_active }
            }
            AppEvent::RoomLockChanged(locked) => Self::RoomLockChanged { locked },
            AppEvent::RequireApprovalChanged(enabled) => {
                Self::RequireApprovalChanged { enabled }
            }
            AppEvent::HostMigrated {
                new_host_name,
                new_room_code,
                local_promoted,
            } => Self::HostMigrated {
                new_host_name,
                new_room_code,
                local_promoted,
            },
            AppEvent::MetricsUpdated(metrics) => Self::MetricsUpdated {
                metrics: metrics.into(),
            },
            AppEvent::AudioDevicesEnumerated { inputs, outputs } => {
                Self::AudioDevicesEnumerated { inputs, outputs }
            }
            AppEvent::AudioDeviceStatusChanged { input, output } => {
                Self::AudioDeviceStatusChanged {
                    input: input.into(),
                    output: output.into(),
                }
            }
            AppEvent::NonBlockingWarning { message } => Self::NonBlockingWarning { message },
            AppEvent::AttachmentProgress {
                transfer_id,
                sender_id,
                sender_node_id,
                sender_name,
                file_name,
                mime_type,
                kind,
                total_bytes,
                bytes_transferred,
                sent_at_unix_ms,
            } => Self::AttachmentProgress {
                transfer_id,
                sender_id,
                sender_node_id,
                sender_name,
                file_name,
                mime_type,
                kind: kind.into(),
                total_bytes,
                bytes_transferred,
                sent_at_unix_ms,
            },
            AppEvent::AttachmentCompleted {
                transfer_id,
                sender_id,
                sender_node_id,
                sender_name,
                file_name,
                mime_type,
                kind,
                bytes,
                sent_at_unix_ms,
            } => Self::AttachmentCompleted {
                transfer_id,
                sender_id,
                sender_node_id,
                sender_name,
                file_name,
                mime_type,
                kind: kind.into(),
                bytes: bytes.to_vec(),
                sent_at_unix_ms,
            },
            AppEvent::AttachmentFailed {
                transfer_id,
                file_name,
                reason,
            } => Self::AttachmentFailed {
                transfer_id,
                file_name,
                reason,
            },
        }
    }
}
