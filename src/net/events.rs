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
        sender_id: u16,
        sender_name: String,
        text: String,
        sent_at_unix_ms: u64,
    },
    Attachment {
        sender_id: u16,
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
    Connecting,
    Authenticating,
    Hosting { room_code: String, room_name: String },
    Connected { room_name: String },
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
}

/// Commands sent from UI to the backend supervisor/runtime.
#[derive(Debug, Clone)]
pub enum UiCommand {
    StartHost {
        username: String,
        room_name: String,
        password: String,
        custom_relay_url: Option<String>,
        muted: bool,
        deafened: bool,
        trusted_peers: Vec<TrustedPeer>,
        banned_peers: Vec<BannedPeer>,
    },
    JoinRoom {
        username: String,
        room_code: String,
        password: Option<String>,
        custom_relay_url: Option<String>,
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
    UpdatePeerPref {
        endpoint_id: String,
        pref: PeerAudioPref,
    },
    SetPushToTalkActive {
        active: bool,
    },
    SetMicTest {
        enabled: bool,
    },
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
}

/// Events sent from Network / Audio engines to the UI.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum AppEvent {
    SessionChanged(SessionState),
    AuthRejected { reason: String },
    NetworkError { message: String },
    SavedRoomSuccess {
        room_name: String,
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
    LocalSpeaking {
        speaking: bool,
        mic_level_db: f32,
    },
    ChatReceived(ChatEntry),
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
        sender_name: String,
        file_name: String,
        mime_type: String,
        kind: AttachmentKind,
        bytes: Vec<u8>,
        sent_at_unix_ms: u64,
    },
    AttachmentFailed {
        transfer_id: u64,
        file_name: String,
        reason: String,
    },
}
