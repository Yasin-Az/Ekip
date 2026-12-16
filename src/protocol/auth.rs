use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

const AUTH_DOMAIN_TAG: &[u8] = b"ekip-v2-auth-proof";

const MAX_TRACKED_AUTH_PEERS: usize = 1024;
const AUTH_BLOCK_THRESHOLD: u32 = 5;
const AUTH_BASE_BLOCK_SECS: u64 = 120;
const AUTH_MAX_BACKOFF_SECS: u64 = 600;

const CHAT_WINDOW: Duration = Duration::from_secs(3);
const CHAT_MAX_PER_WINDOW: usize = 5;
const CHAT_SEVERE_FLOOD_STRIKES: u32 = 15;

pub fn generate_salt() -> [u8; 16] {
    let mut salt = [0u8; 16];
    SystemRandom::new()
        .fill(&mut salt)
        .expect("OS CSPRNG unavailable");
    salt
}

pub fn generate_challenge() -> [u8; 32] {
    let mut challenge = [0u8; 32];
    SystemRandom::new()
        .fill(&mut challenge)
        .expect("OS CSPRNG unavailable");
    challenge
}

/// Derives a 32-byte room pre-shared key using Argon2id (m = 19 MiB, t = 2, p = 1)
/// wrapped in `Zeroizing` so the derived key material is wiped on drop.
pub fn derive_room_psk(password: &str, room_salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(19 * 1024, 2, 1, Some(32))
        .map_err(|e| anyhow!("invalid Argon2id params: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut psk = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(password.as_bytes(), room_salt, &mut *psk)
        .map_err(|e| anyhow!("Argon2id key derivation failed: {e}"))?;
    Ok(psk)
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
    pub fn check_allowed(&mut self, peer_key: &str, now: Instant) -> Result<(), u64> {
        // Evict stale entries older than 15 minutes when table grows
        if self.entries.len() >= MAX_TRACKED_AUTH_PEERS {
            self.entries.retain(|_, rec| {
                now.saturating_duration_since(rec.last_attempt) < Duration::from_secs(900)
            });
        }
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

    pub fn failure_count(&self, peer_key: &str) -> u32 {
        self.entries.get(peer_key).map_or(0, |r| r.failures)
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
    fn keyed_blake3_challenge_response_validation() {
        let salt = generate_salt();
        let challenge = generate_challenge();
        let host_id = [0x11u8; 32];
        let client_id = [0x22u8; 32];
        let wrong_client_id = [0x33u8; 32];

        let host_psk = derive_room_psk("hunter2-ekip", &salt).unwrap();
        let client_psk = derive_room_psk("hunter2-ekip", &salt).unwrap();
        let bad_psk = derive_room_psk("wrong-pass", &salt).unwrap();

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
}
