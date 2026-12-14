use serde::{Deserialize, Serialize};

pub type PeerId = u16;

pub const HOST_PEER_ID: PeerId = 1;
pub const MAX_ROOM_PEERS: usize = 16;
pub const MAX_USERNAME_CHARS: usize = 24;
pub const MAX_CHAT_CHARS: usize = 500;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum LeaveReason {
    Quit,
    Kicked,
    Timeout,
    HostClosed,
    ProtocolError,
}

impl LeaveReason {
    pub fn label(&self) -> &'static str {
        match self {
            LeaveReason::Quit => "left the room",
            LeaveReason::Kicked => "was removed",
            LeaveReason::Timeout => "timed out",
            LeaveReason::HostClosed => "room closed",
            LeaveReason::ProtocolError => "disconnected (protocol error)",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub peer_id: PeerId,       // Temporary session routing ID
    pub endpoint_id: String,   // Stable iroh EndpointId (Ed25519 public key)
    pub username: String,
    pub muted: bool,
    pub deafened: bool,
    pub is_host: bool,
}

pub fn sanitize_username(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_USERNAME_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Player".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn sanitize_chat_text(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(MAX_CHAT_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
