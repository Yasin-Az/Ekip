use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use anyhow::{Context, Result};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl};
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
    pub join_order: u64, // Monotonic Host-assigned order (Host = 0, peers = 1, 2, ...)
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<String>,
}

/// Deterministically ranks remaining non-host room members for Host Migration (lowest `join_order` first).
pub fn select_migration_candidates(
    roster: &[PeerInfo],
    exclude_endpoint_ids: &[String],
) -> Vec<PeerInfo> {
    let mut candidates: Vec<PeerInfo> = roster
        .iter()
        .filter(|p| !p.is_host && !exclude_endpoint_ids.iter().any(|ex| ex == &p.endpoint_id))
        .cloned()
        .collect();
    candidates.sort_by(|a, b| {
        a.join_order
            .cmp(&b.join_order)
            .then_with(|| a.endpoint_id.cmp(&b.endpoint_id))
    });
    candidates
}

/// Reconstructs a dialable `iroh::EndpointAddr` from synced `PeerInfo` routing hints.
pub fn peer_info_to_endpoint_addr(peer: &PeerInfo) -> Result<EndpointAddr> {
    let id = EndpointId::from_str(&peer.endpoint_id).context("parse peer EndpointId")?;
    let mut addr = EndpointAddr::new(id);
    if let Some(relay) = peer.relay_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(url) = RelayUrl::from_str(relay) {
            addr = addr.with_relay_url(url);
        }
    }
    for raw_sock in peer.direct_addrs.iter().take(12) {
        if let Ok(sock) = SocketAddr::from_str(raw_sock.trim()) {
            addr = addr.with_ip_addr(sock);
        }
    }
    Ok(addr)
}

/// Collects reachable relay URL and concrete socket hints for the local `iroh::Endpoint`.
pub fn collect_local_endpoint_hints(ep: &Endpoint) -> (Option<String>, Vec<String>) {
    let ep_addr = ep.addr();
    let relay_url = ep_addr.relay_urls().next().map(ToString::to_string);
    let mut addrs: Vec<String> = Vec::new();
    let mut push_sock = |sock: SocketAddr| {
        let resolved = match sock.ip() {
            IpAddr::V4(v4) if v4.is_unspecified() => {
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), sock.port())
            }
            IpAddr::V6(v6) if v6.is_unspecified() => {
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), sock.port())
            }
            _ => sock,
        };
        let s = resolved.to_string();
        if !addrs.contains(&s) && addrs.len() < 12 {
            addrs.push(s);
        }
    };
    for sock in ep_addr.ip_addrs() {
        push_sock(*sock);
    }
    for sock in ep.bound_sockets() {
        push_sock(sock);
    }
    (relay_url, addrs)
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

    #[test]
    fn migration_candidates_sorted_deterministically_by_join_order() {
        let mk = |id: &str, order: u64, is_host: bool| PeerInfo {
            peer_id: (order + 1) as u16,
            endpoint_id: id.to_string(),
            username: format!("User{order}"),
            muted: false,
            deafened: false,
            is_host,
            join_order: order,
            relay_url: None,
            direct_addrs: vec![],
        };
        let roster = vec![
            mk("host", 0, true),
            mk("peer_c", 3, false),
            mk("peer_a", 1, false),
            mk("peer_b", 2, false),
        ];
        let cands = select_migration_candidates(&roster, &["host".into()]);
        assert_eq!(cands.iter().map(|p| p.endpoint_id.as_str()).collect::<Vec<_>>(), vec!["peer_a", "peer_b", "peer_c"]);

        let failover = select_migration_candidates(&roster, &["host".into(), "peer_a".into()]);
        assert_eq!(failover.iter().map(|p| p.endpoint_id.as_str()).collect::<Vec<_>>(), vec!["peer_b", "peer_c"]);
    }
}
