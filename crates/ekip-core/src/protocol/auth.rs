use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use zeroize::Zeroizing;

use crate::protocol::crypto::random_bytes_32;

const AUTH_DOMAIN_TAG: &[u8] = b"ekip-v5-auth-proof";
const HOST_PSK_CONFIRM_DOMAIN_TAG: &[u8] = b"ekip-v7-host-psk-confirm";
pub const ROOM_KEY_PREFIX: &str = "ekipk1:";
pub const ROOM_KEY_B64_LEN: usize = 43; // 32 bytes in unpadded URL-safe Base64

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

const MAX_TRACKED_AUTH_PEERS: usize = 1024;
const AUTH_BLOCK_THRESHOLD: u32 = 5;
const AUTH_BASE_BLOCK_SECS: u64 = 120;
const AUTH_MAX_BACKOFF_SECS: u64 = 600;

const CHAT_WINDOW: Duration = Duration::from_secs(3);
const CHAT_MAX_PER_WINDOW: usize = 5;
const CHAT_SEVERE_FLOOD_STRIKES: u32 = 15;

pub fn generate_challenge() -> Result<[u8; 32]> {
    Ok(*random_bytes_32()?)
}

/// Generates a fresh uniform 256-bit out-of-band Room Key formatted as `ekipk1:<43-char-b64url>`.
pub fn generate_room_key() -> Result<Zeroizing<String>> {
    let mut raw = random_bytes_32()?;
    // Guard against the astronomically improbable all-zero draw.
    while raw.iter().all(|&b| b == 0) {
        raw = random_bytes_32()?;
    }
    let mut out = Zeroizing::new(String::with_capacity(ROOM_KEY_PREFIX.len() + ROOM_KEY_B64_LEN));
    out.push_str(ROOM_KEY_PREFIX);
    encode_b64url_32(&raw, &mut out);
    Ok(out)
}

/// Strictly parses and validates a 256-bit `ekipk1:<43-char-b64url>` Room Key.
/// Rejects empty strings, wrong prefixes, wrong lengths, invalid or non-canonical Base64url,
/// and all-zero keys so weak user strings can never be accepted.
pub fn parse_room_key(raw: &str) -> Result<Zeroizing<[u8; 32]>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Room Key cannot be empty");
    }
    let Some(b64) = trimmed.strip_prefix(ROOM_KEY_PREFIX) else {
        bail!("Invalid Room Key format (expected ekipk1:...)");
    };
    if b64.len() != ROOM_KEY_B64_LEN {
        bail!(
            "Invalid Room Key length (expected {} Base64url chars after {ROOM_KEY_PREFIX})",
            ROOM_KEY_B64_LEN
        );
    }
    let decoded = decode_b64url_32(b64.as_bytes())?;
    if decoded.iter().all(|&b| b == 0) {
        bail!("Invalid Room Key (all-zero key rejected)");
    }
    Ok(decoded)
}

fn encode_b64url_32(bytes: &[u8; 32], out: &mut String) {
    let mut i = 0;
    while i < 30 {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | (bytes[i + 2] as u32);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[(n & 0x3F) as usize] as char);
        i += 3;
    }
    // Final 2 bytes (16 bits -> 3 chars, 2 trailing zero bits)
    let n = ((bytes[30] as u32) << 8) | (bytes[31] as u32);
    out.push(B64URL_ALPHABET[((n >> 10) & 0x3F) as usize] as char);
    out.push(B64URL_ALPHABET[((n >> 4) & 0x3F) as usize] as char);
    out.push(B64URL_ALPHABET[((n << 2) & 0x3F) as usize] as char);
}

fn decode_b64url_val(b: u8) -> Result<u32> {
    let v = match b {
        b'A'..=b'Z' => (b - b'A') as u32,
        b'a'..=b'z' => (b - b'a' + 26) as u32,
        b'0'..=b'9' => (b - b'0' + 52) as u32,
        b'-' => 62,
        b'_' => 63,
        _ => bail!("Invalid Room Key character (expected URL-safe Base64)"),
    };
    Ok(v)
}

fn decode_b64url_32(chars: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    if chars.len() != ROOM_KEY_B64_LEN {
        bail!("Invalid Room Key length");
    }
    let mut out = Zeroizing::new([0u8; 32]);
    let mut ci = 0;
    let mut bi = 0;
    while bi < 30 {
        let a = decode_b64url_val(chars[ci])?;
        let b = decode_b64url_val(chars[ci + 1])?;
        let c = decode_b64url_val(chars[ci + 2])?;
        let d = decode_b64url_val(chars[ci + 3])?;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out[bi] = ((n >> 16) & 0xFF) as u8;
        out[bi + 1] = ((n >> 8) & 0xFF) as u8;
        out[bi + 2] = (n & 0xFF) as u8;
        ci += 4;
        bi += 3;
    }
    let a = decode_b64url_val(chars[40])?;
    let b = decode_b64url_val(chars[41])?;
    let c = decode_b64url_val(chars[42])?;
    // Enforce canonical unpadded encoding (2 trailing bits must be zero)
    if (c & 0x03) != 0 {
        bail!("Invalid Room Key (non-canonical trailing bits)");
    }
    let n = (a << 10) | (b << 4) | (c >> 2);
    out[30] = ((n >> 8) & 0xFF) as u8;
    out[31] = (n & 0xFF) as u8;
    Ok(out)
}

/// Computes Keyed BLAKE3 challenge-response MAC bound to both EndpointIds.
pub fn compute_auth_proof(
    room_psk: &[u8; 32],
    challenge: &[u8; 32],
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(room_psk);
    hasher.update(AUTH_DOMAIN_TAG);
    hasher.update(challenge);
    hasher.update(host_endpoint_id);
    hasher.update(client_endpoint_id);
    *hasher.finalize().as_bytes()
}

/// Verifies `received_proof` using constant-time `blake3::Hash` equality.
pub fn verify_auth_proof(
    room_psk: &[u8; 32],
    challenge: &[u8; 32],
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
    received_proof: &[u8; 32],
) -> bool {
    let expected = compute_auth_proof(room_psk, challenge, host_endpoint_id, client_endpoint_id);
    blake3::Hash::from_bytes(expected) == blake3::Hash::from_bytes(*received_proof)
}

/// Computes the Host-to-Client key-confirmation MAC included in `JoinAccept` when Room Key
/// mode is enabled, proving the host actually possesses the 256-bit `room_psk`.
pub fn compute_host_psk_proof(
    room_psk: &[u8; 32],
    session_salt: &[u8; 16],
    epoch: u16,
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
    room_master_key: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(room_psk);
    hasher.update(HOST_PSK_CONFIRM_DOMAIN_TAG);
    hasher.update(session_salt);
    hasher.update(&epoch.to_be_bytes());
    hasher.update(host_endpoint_id);
    hasher.update(client_endpoint_id);
    hasher.update(room_master_key);
    *hasher.finalize().as_bytes()
}

/// Verifies `received_proof` from `JoinAccept` in constant time via `blake3::Hash`.
pub fn verify_host_psk_proof(
    room_psk: &[u8; 32],
    session_salt: &[u8; 16],
    epoch: u16,
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
    room_master_key: &[u8; 32],
    received_proof: &[u8; 32],
) -> bool {
    let expected = compute_host_psk_proof(
        room_psk,
        session_salt,
        epoch,
        host_endpoint_id,
        client_endpoint_id,
        room_master_key,
    );
    blake3::Hash::from_bytes(expected) == blake3::Hash::from_bytes(*received_proof)
}

#[derive(Debug, Clone)]
struct AuthAttemptRecord {
    failures: u32,
    blocked_until: Option<Instant>,
    last_attempt: Instant,
}

/// Per-peer exponential backoff and temporary lock after repeated failed join/password tries.
#[derive(Debug, Default)]
pub struct AuthRateLimiter {
    entries: HashMap<String, AuthAttemptRecord>,
}

impl AuthRateLimiter {
    fn enforce_cap(&mut self, now: Instant) {
        if self.entries.len() < MAX_TRACKED_AUTH_PEERS {
            return;
        }
        self.entries.retain(|_, rec| {
            now.saturating_duration_since(rec.last_attempt) < Duration::from_secs(900)
        });
        while self.entries.len() >= MAX_TRACKED_AUTH_PEERS {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, rec)| rec.last_attempt)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
    }

    pub fn check_allowed(&mut self, peer_key: &str, now: Instant) -> Result<(), u64> {
        if let Some(rec) = self.entries.get(peer_key) {
            if let Some(until) = rec.blocked_until {
                if now < until {
                    let rem = until.saturating_duration_since(now).as_secs().max(1);
                    return Err(rem);
                }
            }
        }
        Ok(())
    }

    pub fn record_failure(&mut self, peer_key: &str, now: Instant) -> Duration {
        if !self.entries.contains_key(peer_key) {
            self.enforce_cap(now);
        }
        let rec = self
            .entries
            .entry(peer_key.to_string())
            .or_insert_with(|| AuthAttemptRecord {
                failures: 0,
                blocked_until: None,
                last_attempt: now,
            });

        // Decay old failures after 15 minutes of inactivity
        if now.saturating_duration_since(rec.last_attempt) > Duration::from_secs(900) {
            rec.failures = 0;
            rec.blocked_until = None;
        }

        rec.failures = rec.failures.saturating_add(1);
        rec.last_attempt = now;

        let cooldown_secs = if rec.failures < AUTH_BLOCK_THRESHOLD {
            match rec.failures {
                1 => 0,
                2 => 2,
                3 => 6,
                4 => 15,
                _ => 30,
            }
        } else {
            let exp = (rec.failures - AUTH_BLOCK_THRESHOLD).min(4);
            (AUTH_BASE_BLOCK_SECS.saturating_mul(1u64 << exp)).min(AUTH_MAX_BACKOFF_SECS)
        };

        let cooldown = Duration::from_secs(cooldown_secs);
        rec.blocked_until = (cooldown_secs > 0).then_some(now + cooldown);
        cooldown
    }

    pub fn record_success(&mut self, peer_key: &str) {
        self.entries.remove(peer_key);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Global token-bucket rate limiter protecting pre-auth connection acceptance and knock queues
/// against bursts from freshly generated Ed25519 identities.
#[derive(Debug)]
pub struct PreAuthTokenBucket {
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl PreAuthTokenBucket {
    pub fn new(capacity: u32, refill_per_sec: f64) -> Self {
        let cap = capacity.max(1) as f64;
        Self {
            tokens: cap,
            capacity: cap,
            refill_per_sec: refill_per_sec.max(0.1),
            last_refill: Instant::now(),
        }
    }

    pub fn try_acquire(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        if elapsed > 0.0 {
            self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
            self.last_refill = now;
        }
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRateDecision {
    Allow,
    DropSpam,
    DisconnectFlooder,
}

/// Sliding-window incoming chat spam limiter per connected peer.
#[derive(Debug, Default)]
pub struct ChatRateLimiter {
    timestamps: VecDeque<Instant>,
    dropped_strikes: u32,
}

impl ChatRateLimiter {
    pub fn check_and_record(&mut self, now: Instant) -> ChatRateDecision {
        while let Some(&front) = self.timestamps.front() {
            if now.saturating_duration_since(front) >= CHAT_WINDOW {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
        if self.timestamps.len() >= CHAT_MAX_PER_WINDOW {
            self.dropped_strikes = self.dropped_strikes.saturating_add(1);
            if self.dropped_strikes >= CHAT_SEVERE_FLOOD_STRIKES {
                ChatRateDecision::DisconnectFlooder
            } else {
                ChatRateDecision::DropSpam
            }
        } else {
            self.timestamps.push_back(now);
            self.dropped_strikes = self.dropped_strikes.saturating_sub(1);
            ChatRateDecision::Allow
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_key_codec_roundtrip_and_strict_validation() {
        let key_str = generate_room_key().unwrap();
        assert!(key_str.starts_with(ROOM_KEY_PREFIX));
        assert_eq!(key_str.len(), ROOM_KEY_PREFIX.len() + ROOM_KEY_B64_LEN);
        let parsed = parse_room_key(&key_str).unwrap();
        assert!(!parsed.iter().all(|&b| b == 0));

        // Whitespace trimmed cleanly
        let padded = format!("  {} \n", &*key_str);
        assert_eq!(*parse_room_key(&padded).unwrap(), *parsed);

        // Second generated key is distinct
        let key_str2 = generate_room_key().unwrap();
        assert_ne!(&*key_str, &*key_str2);

        // Reject weak/malformed/wrong-prefix/all-zero keys
        assert!(parse_room_key("").is_err());
        assert!(parse_room_key("   ").is_err());
        assert!(parse_room_key("hunter2").is_err());
        assert!(parse_room_key("ekip1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
        assert!(parse_room_key("ekipk1:short").is_err());
        assert!(parse_room_key("ekipk1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
        assert!(parse_room_key("ekipk1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA+").is_err());
        assert!(parse_room_key("ekipk1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").is_err());
        // Non-canonical trailing bits on last char ('B' has low bit 1 set)
        assert!(parse_room_key("ekipk1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB").is_err());
    }

    #[test]
    fn keyed_blake3_challenge_response_validation() {
        let challenge = generate_challenge().unwrap();
        let host_id = [0x11u8; 32];
        let client_id = [0x22u8; 32];
        let wrong_client_id = [0x33u8; 32];

        let host_key_str = generate_room_key().unwrap();
        let host_psk = parse_room_key(&host_key_str).unwrap();
        let client_psk = parse_room_key(&host_key_str).unwrap();
        let bad_psk = parse_room_key(&generate_room_key().unwrap()).unwrap();

        let valid_proof = compute_auth_proof(&client_psk, &challenge, &host_id, &client_id);
        assert!(verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &client_id,
            &valid_proof
        ));

        // Wrong password fails
        let bad_proof = compute_auth_proof(&bad_psk, &challenge, &host_id, &client_id);
        assert!(!verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &client_id,
            &bad_proof
        ));

        // Wrong endpoint_id (reflection / MitM binding check) fails
        assert!(!verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &wrong_client_id,
            &valid_proof
        ));
    }

    #[test]
    fn auth_rate_limiter_exponential_backoff_and_5_try_temp_block() {
        let mut limiter = AuthRateLimiter::default();
        let start = Instant::now();
        let peer = "peer_abc";

        assert!(limiter.check_allowed(peer, start).is_ok());

        // Failures 1..=4 escalate cooldowns cleanly
        let d1 = limiter.record_failure(peer, start);
        assert_eq!(d1, Duration::from_secs(0));
        let d2 = limiter.record_failure(peer, start + Duration::from_secs(1));
        assert_eq!(d2, Duration::from_secs(2));
        let d3 = limiter.record_failure(peer, start + Duration::from_secs(4));
        assert_eq!(d3, Duration::from_secs(6));
        let d4 = limiter.record_failure(peer, start + Duration::from_secs(12));
        assert_eq!(d4, Duration::from_secs(15));

        // 5th failed try triggers temporary block (120s+)
        let d5 = limiter.record_failure(peer, start + Duration::from_secs(30));
        assert!(d5 >= Duration::from_secs(120));
        let rem = limiter
            .check_allowed(peer, start + Duration::from_secs(35))
            .unwrap_err();
        assert!(rem >= 100);

        // Success clears failures
        limiter.record_success(peer);
        assert!(limiter
            .check_allowed(peer, start + Duration::from_secs(35))
            .is_ok());
    }

    #[test]
    fn chat_rate_limiter_drops_spam_and_flags_flooders() {
        let mut chat_rl = ChatRateLimiter::default();
        let t0 = Instant::now();
        for _ in 0..5 {
            assert_eq!(chat_rl.check_and_record(t0), ChatRateDecision::Allow);
        }
        assert_eq!(chat_rl.check_and_record(t0), ChatRateDecision::DropSpam);
        for _ in 0..14 {
            let _ = chat_rl.check_and_record(t0);
        }
        assert_eq!(
            chat_rl.check_and_record(t0),
            ChatRateDecision::DisconnectFlooder
        );

        // Window expiration permits messages again
        assert_eq!(
            chat_rl.check_and_record(t0 + Duration::from_secs(4)),
            ChatRateDecision::Allow
        );
    }

    #[test]
    fn host_psk_proof_confirmation_and_rate_limiter_hard_cap_and_bucket() {
        let psk = *parse_room_key(&generate_room_key().unwrap()).unwrap();
        let wrong_psk = *parse_room_key(&generate_room_key().unwrap()).unwrap();
        let salt = [0x12u8; 16];
        let host_id = [0xAAu8; 32];
        let cli_id = [0xBBu8; 32];
        let mk = [0xCCu8; 32];

        let proof = compute_host_psk_proof(&psk, &salt, 1, &host_id, &cli_id, &mk);
        assert!(verify_host_psk_proof(&psk, &salt, 1, &host_id, &cli_id, &mk, &proof));
        assert!(!verify_host_psk_proof(&wrong_psk, &salt, 1, &host_id, &cli_id, &mk, &proof));
        assert!(!verify_host_psk_proof(&psk, &salt, 2, &host_id, &cli_id, &mk, &proof));
        assert!(!verify_host_psk_proof(&psk, &salt, 1, &host_id, &host_id, &mk, &proof));

        // Hard cap holds even when all failures happen inside the same second (< 900s)
        let mut limiter = AuthRateLimiter::default();
        let t0 = Instant::now();
        for i in 0..(MAX_TRACKED_AUTH_PEERS + 50) {
            limiter.record_failure(&format!("peer_{i}"), t0 + Duration::from_millis(i as u64));
        }
        assert!(limiter.len() <= MAX_TRACKED_AUTH_PEERS);

        let mut bucket = PreAuthTokenBucket::new(3, 1.0);
        let tb = Instant::now();
        assert!(bucket.try_acquire(tb));
        assert!(bucket.try_acquire(tb));
        assert!(bucket.try_acquire(tb));
        assert!(!bucket.try_acquire(tb));
        assert!(bucket.try_acquire(tb + Duration::from_secs(1)));
    }
}
