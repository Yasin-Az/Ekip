use crate::config::{AudioConfig, BannedPeer, PeerAudioPref, TrustedPeer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Direct,
    Relay,
    Connecting,
}

impl PathKind {
    pub fn label(self) -> &'static str {
        match self {
            PathKind::Direct => "Direct",
            PathKind::Relay => "Relay",
            PathKind::Connecting => "Connecting",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NetworkMetrics {
    pub path_kind: Option<PathKind>,
    pub rtt_ms: Option<u32>,
    pub tx_kbps: f32,
    pub rx_kbps: f32,
    pub voice_pkt_per_sec: u32,
    pub est_loss_pct: f32,
    pub process_cpu_pct: f32,
}

#[derive(Debug, Clone)]
pub struct PeerDisplay {
    pub peer_id: u16,
    pub endpoint_id: String,
    pub username: String,
    pub muted: bool,
    pub deafened: bool,
    pub is_host: bool,
    pub speaking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    File,
}

#[derive(Debug, Clone)]
pub struct AttachmentInfo {
    pub transfer_id: u64,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub kind: AttachmentKind,
}

#[derive(Debug, Clone)]
pub enum ChatEntry {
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
        attachment: AttachmentInfo,
        sent_at_unix_ms: u64,
    },
    System {
        text: String,
        sent_at_unix_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnockDecision {
    Accept,
    AcceptAndTrust,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioDeviceStatus {
    Ok,
    Recovering { reason: String },
    Error { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueKind {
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

/// Commands sent from UI to the backend supervisor/runtime.
#[derive(Debug, Clone)]
pub enum UiCommand {
    StartHost {
        username: String,
        room_key: Option<String>,
        custom_relay_url: Option<String>,
        relay_only: bool,
        muted: bool,
        deafened: bool,
        require_approval: bool,
        trusted_peers: Vec<TrustedPeer>,
        banned_peers: Vec<BannedPeer>,
    },
    JoinRoom {
        username: String,
        room_code: String,
        room_key: Option<String>,
        custom_relay_url: Option<String>,
        relay_only: bool,
        muted: bool,
        deafened: bool,
    },
    Disconnect,
    SendChat {
        text: String,
    },
    UpdateLocalMuteState {
        muted: bool,
        deafened: bool,
    },
    UpdateAudioConfig {
        audio: AudioConfig,
    },
    UpdateTrafficMasking(bool),
    UpdatePeerPref {
        endpoint_id: String,
        pref: PeerAudioPref,
    },
    SetPushToTalkActive {
        active: bool,
    },
    SetWhisperTarget {
        target_peer_id: Option<u16>,
    },
    SetWhisperHotkeyActive {
        active: bool,
    },
    SetMouseWhisperTarget {
        target_peer_id: Option<u16>,
    },
    SetMicTest {
        enabled: bool,
    },
    SetMicMeterActive(bool),
    SendAttachment {
        transfer_id: u64,
        file_name: String,
        mime_type: String,
        kind: AttachmentKind,
        bytes: Vec<u8>,
    },
    PlayCue(CueKind),
    RefreshDevices,
    KickPeer {
        peer_id: u16,
    },
    UpdateAccessLists {
        trusted_peers: Vec<TrustedPeer>,
        banned_peers: Vec<BannedPeer>,
    },
    DeleteMessage {
        msg_id: u64,
    },
    RespondJoinRequest {
        request_id: u64,
        decision: KnockDecision,
    },
    SetRoomLocked {
        locked: bool,
    },
    SetRequireApproval {
        enabled: bool,
    },
    RetryReconnect,
}

/// Events sent from Network / Audio engines to the UI.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum AppEvent {
    SessionChanged(SessionState),
    AuthRejected { reason: String },
    NetworkError { message: String },
    SavedRoomSuccess {
        host_name: String,
        room_code: String,
    },
    AccessListsUpdated {
        trusted_peers: Vec<TrustedPeer>,
        banned_peers: Vec<BannedPeer>,
    },
    RosterReplaced {
        local_peer_id: u16,
        peers: Vec<PeerDisplay>,
    },
    PeerJoined(PeerDisplay),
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
    ChatReceived(ChatEntry),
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
    SafetyCodeUpdated(Option<String>),
    RoomSecurityModeChanged {
        room_key_active: bool,
    },
    RoomLockChanged(bool),
    RequireApprovalChanged(bool),
    HostMigrated {
        new_host_name: String,
        new_room_code: String,
        local_promoted: bool,
    },
    MetricsUpdated(NetworkMetrics),
    AudioDevicesEnumerated {
        inputs: Vec<String>,
        outputs: Vec<String>,
    },
    AudioDeviceStatusChanged {
        input: AudioDeviceStatus,
        output: AudioDeviceStatus,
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
        kind: AttachmentKind,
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
        kind: AttachmentKind,
        bytes: bytes::Bytes,
        sent_at_unix_ms: u64,
    },
    AttachmentFailed {
        transfer_id: u64,
        file_name: String,
        reason: String,
    },
}
