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
    pub peer_id: PeerId,     // Temporary session routing ID
    pub endpoint_id: String, // Stable iroh EndpointId (Ed25519 public key)
    pub username: String,
    pub muted: bool,
    pub deafened: bool,
    pub is_host: bool,
}

/// Returns `true` for control characters, Unicode bidirectional override/isolate
/// spoofing characters, invisible formatting/tag characters (preserving `\u{200C}`
/// Persian ZWNJ so normal Persian/RTL text renders cleanly).
pub fn is_dangerous_control_or_bidi(c: char, allow_newline: bool) -> bool {
    if allow_newline && c == '\n' {
        return false;
    }
    if c.is_control() {
        return true;
    }
    matches!(
        c,
        // Bidi embeddings, overrides, pop, isolates (Trojan Source / RTLO spoofing)
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            // Directional marks & Arabic letter mark
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
            // Zero-width space, ZWJ, invisible formatters, BOM, soft hyphen, tag block
            | '\u{200B}'
            | '\u{200D}'
            | '\u{2060}'..='\u{2064}'
            | '\u{FEFF}'
            | '\u{00AD}'
            | '\u{034F}'
            | '\u{180E}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

pub fn sanitize_username(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !is_dangerous_control_or_bidi(*c, false))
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
        .filter(|c| !is_dangerous_control_or_bidi(*c, true))
        .take(MAX_CHAT_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_bidi_overrides_and_invisible_spoofers_while_keeping_persian() {
        // RTLO extension/text spoofing + invisible zero-width + tag characters stripped
        let malicious_user = "Ali\u{202E}Admin\u{202C}\u{200B}\u{FEFF}";
        assert_eq!(sanitize_username(malicious_user), "AliAdmin");

        // Persian with ZWNJ (U+200C) and mixed English stays intact
        let persian = "سلام بچه‌ها! می‌خوام\nHello Ekip";
        let sanitized = sanitize_chat_text(persian).unwrap();
        assert_eq!(sanitized, persian);

        // Dangerous bidi isolates & Unicode tags in chat are stripped
        let bidi_chat = "\u{2067}test\u{2069}\u{E0001} سلام\u{202E}!";
        let clean_chat = sanitize_chat_text(bidi_chat).unwrap();
        assert_eq!(clean_chat, "test سلام!");
    }
}
