use std::str::FromStr;

use anyhow::{bail, Context, Result};
use iroh::{EndpointAddr, EndpointId, RelayUrl};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedInviteQr {
    pub room_code: Option<String>,
    pub room_key: Option<Zeroizing<String>>,
}

/// Formats an invite QR payload. By default (`room_key == None`) encodes ONLY `ekip1:...`.
/// When the user explicitly opts in, formats `ekip1:<endpoint_and_optional_relay>#ekipk1:<key>`.
pub fn format_invite_qr(room_code: &str, room_key: Option<&str>) -> String {
    let clean_code = room_code.trim();
    match room_key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => format!("{clean_code}#{key}"),
        None => clean_code.to_string(),
    }
}

/// Parses an Ekip QR code payload safely:
/// 1. Pure `ekip1:...` -> fills `room_code` only.
/// 2. Pure `ekipk1:...` -> fills `room_key` only.
/// 3. Combined `ekip1:...#ekipk1:...` -> fills both.
pub fn parse_invite_qr(raw: &str) -> Result<ParsedInviteQr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("QR payload is empty");
    }

    if let Some((code_part, key_part)) = trimmed.split_once('#') {
        let code = code_part.trim();
        let key = key_part.trim();
        if code.is_empty() || key.is_empty() {
            bail!("Malformed combined invite QR payload");
        }
        parse_room_code(code).context("Invalid EkipID in combined QR")?;
        let _ = crate::protocol::auth::parse_room_key(key)
            .context("Invalid Room Key in combined QR")?;
        return Ok(ParsedInviteQr {
            room_code: Some(code.to_string()),
            room_key: Some(Zeroizing::new(key.to_string())),
        });
    }

    if trimmed.starts_with(crate::protocol::auth::ROOM_KEY_PREFIX) {
        let _ = crate::protocol::auth::parse_room_key(trimmed)
            .context("Invalid Room Key in QR")?;
        return Ok(ParsedInviteQr {
            room_code: None,
            room_key: Some(Zeroizing::new(trimmed.to_string())),
        });
    }

    parse_room_code(trimmed).context("Invalid EkipID in QR")?;
    Ok(ParsedInviteQr {
        room_code: Some(trimmed.to_string()),
        room_key: None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRoomCode {
    pub endpoint_id: EndpointId,
    pub relay_url: Option<RelayUrl>,
}

impl ParsedRoomCode {
    pub fn to_endpoint_addr(&self) -> EndpointAddr {
        let mut addr = EndpointAddr::new(self.endpoint_id);
        if let Some(relay) = &self.relay_url {
            addr = addr.with_relay_url(relay.clone());
        }
        addr
    }
}

pub fn format_room_code(endpoint_id: EndpointId, relay_url: Option<&RelayUrl>) -> String {
    match relay_url {
        Some(url) => format!("ekip1:{endpoint_id}@{url}"),
        None => format!("ekip1:{endpoint_id}"),
    }
}

/// Parses `ekip1:<endpoint_id>`, `ekip1:<endpoint_id>@<relay_url>`, or a raw `<endpoint_id>`.
pub fn parse_room_code(raw: &str) -> Result<ParsedRoomCode> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Room code cannot be empty");
    }

    let body = if let Some(rest) = trimmed.strip_prefix("ekip1:") {
        rest
    } else if trimmed.contains(':') && !trimmed.starts_with("http") {
        // Reject unknown version prefixes such as `ekip2:...`
        bail!("Unsupported room code prefix (expected ekip1:)");
    } else {
        trimmed
    };

    let (id_part, relay_part) = match body.split_once('@') {
        Some((id, relay)) => (id.trim(), Some(relay.trim())),
        None => (body.trim(), None),
    };

    if id_part.is_empty() {
        bail!("Missing endpoint ID in room code");
    }

    let endpoint_id =
        EndpointId::from_str(id_part).context("Invalid EndpointId in room code")?;

    let relay_url = match relay_part {
        Some("") => bail!("Empty relay URL after '@' in room code"),
        Some(url_str) => {
            let parsed = RelayUrl::from_str(url_str).context("Invalid relay URL in room code")?;
            Some(parsed)
        }
        None => None,
    };

    Ok(ParsedRoomCode {
        endpoint_id,
        relay_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    #[test]
    fn parses_standard_and_relay_and_raw_room_codes() {
        let sk = SecretKey::generate();
        let id = sk.public();

        let standard = format_room_code(id, None);
        assert!(standard.starts_with("ekip1:"));
        let parsed_std = parse_room_code(&standard).unwrap();
        assert_eq!(parsed_std.endpoint_id, id);
        assert!(parsed_std.relay_url.is_none());

        let relay: RelayUrl = "https://relay.example.com/".parse().unwrap();
        let with_relay = format_room_code(id, Some(&relay));
        let parsed_relay = parse_room_code(&with_relay).unwrap();
        assert_eq!(parsed_relay.endpoint_id, id);
        assert_eq!(parsed_relay.relay_url, Some(relay.clone()));
        let addr = parsed_relay.to_endpoint_addr();
        assert_eq!(addr.id, id);
        assert_eq!(addr.relay_urls().next(), Some(&relay));

        // Raw endpoint ID fallback
        let parsed_raw = parse_room_code(&id.to_string()).unwrap();
        assert_eq!(parsed_raw.endpoint_id, id);
        assert!(parsed_raw.relay_url.is_none());
    }

    #[test]
    fn rejects_invalid_room_codes() {
        assert!(parse_room_code("").is_err());
        assert!(parse_room_code("ekip2:abcd").is_err());
        assert!(parse_room_code("ekip1:not_a_valid_key").is_err());
        let sk = SecretKey::generate();
        let trailing_at = format!("ekip1:{}@", sk.public());
        assert!(parse_room_code(&trailing_at).is_err());
    }

    #[test]
    fn parses_invite_qr_ekipid_key_and_combined() {
        let sk = SecretKey::generate();
        let code = format_room_code(sk.public(), None);
        let key = crate::protocol::auth::generate_room_key().unwrap();

        // 1. Pure ekip1:...
        let p1 = parse_invite_qr(&code).unwrap();
        assert_eq!(p1.room_code.as_deref(), Some(code.as_str()));
        assert!(p1.room_key.is_none());

        // 2. Pure ekipk1:...
        let p2 = parse_invite_qr(&key).unwrap();
        assert!(p2.room_code.is_none());
        assert_eq!(p2.room_key.as_deref().map(|s| s.as_str()), Some(key.as_str()));

        // 3. Combined ekip1:...#ekipk1:...
        let combined = format_invite_qr(&code, Some(&key));
        assert_eq!(combined, format!("{code}#{}", key.as_str()));
        let p3 = parse_invite_qr(&combined).unwrap();
        assert_eq!(p3.room_code.as_deref(), Some(code.as_str()));
        assert_eq!(p3.room_key.as_deref().map(|s| s.as_str()), Some(key.as_str()));

        // Malformed inputs rejected safely
        assert!(parse_invite_qr("").is_err());
        assert!(parse_invite_qr("https://example.com").is_err());
        assert!(parse_invite_qr(&format!("{code}#badkey")).is_err());
        assert!(parse_invite_qr(&format!("{code}#")).is_err());
        assert!(parse_invite_qr(&format!("#{}", key.as_str())).is_err());
    }
}
