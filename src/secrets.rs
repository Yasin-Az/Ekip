use std::fs;
use std::path::PathBuf;

use iroh::SecretKey;
use keyring::{Entry, Error as KeyringError};
use tracing::warn;
use zeroize::{Zeroize, Zeroizing};

use crate::config::AppConfig;

const SERVICE_NAME: &str = "Ekip";
const IDENTITY_ACCOUNT: &str = "identity_secret_key";
const ROOM_KEY_ACCOUNT: &str = "remembered_room_key";

fn identity_file_path() -> PathBuf {
    AppConfig::config_dir().join("identity.key")
}

fn load_key_file(path: &PathBuf) -> Option<SecretKey> {
    let raw = Zeroizing::new(fs::read_to_string(path).ok()?);
    let mut bytes = Zeroizing::new(decode_hex_32(&raw)?);
    let sk = SecretKey::from_bytes(&bytes);
    bytes.zeroize();
    Some(sk)
}

fn save_key_file(path: &PathBuf, key: &SecretKey) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let hex_key = Zeroizing::new(encode_hex(&key.to_bytes()));
    fs::write(path, &*hex_key)
}

/// Loads persistent Ed25519 SecretKey from OS Credential Manager, falling back to
/// `identity.key` next to `config.toml` so Host Room Code & Peer NodeId never change across restarts.
pub fn load_or_create_identity() -> (SecretKey, Option<String>) {
    let key_file = identity_file_path();

    if let Ok(entry) = Entry::new(SERVICE_NAME, IDENTITY_ACCOUNT) {
        match entry.get_password() {
            Ok(hex_str) => {
                let hex_zero = Zeroizing::new(hex_str);
                if let Some(bytes) = decode_hex_32(&hex_zero) {
                    let bytes_zero = Zeroizing::new(bytes);
                    return (SecretKey::from_bytes(&bytes_zero), None);
                }
                warn!("Corrupt identity key in Credential Manager; checking local key file");
            }
            Err(KeyringError::NoEntry) => {
                // If an identity.key already exists (e.g. from prior keyring fallback), adopt it.
                if let Some(existing) = load_key_file(&key_file) {
                    let hex_key = Zeroizing::new(encode_hex(&existing.to_bytes()));
                    let _ = entry.set_password(&hex_key);
                    return (existing, None);
                }
                let fresh = SecretKey::generate();
                let fresh_hex = Zeroizing::new(encode_hex(&fresh.to_bytes()));
                if entry.set_password(&fresh_hex).is_ok() {
                    return (fresh, None);
                }
                if let Err(err) = save_key_file(&key_file, &fresh) {
                    warn!("Failed to persist identity.key: {}", err);
                    return (
                        fresh,
                        Some("Could not persist identity key; using ephemeral identity for this session.".into()),
                    );
                }
                return (fresh, None);
            }
            Err(err) => {
                warn!("Credential Manager read failed ({}); using local identity.key", err);
            }
        }
    }

    // Fallback: persistent local identity.key next to config.toml
    if let Some(existing) = load_key_file(&key_file) {
        return (existing, None);
    }

    let fresh = SecretKey::generate();
    if let Err(err) = save_key_file(&key_file, &fresh) {
        warn!("Failed to persist identity.key: {}", err);
        return (
            fresh,
            Some("Could not persist identity key; using ephemeral identity for this session.".into()),
        );
    }
    (fresh, None)
}

pub fn load_remembered_room_key() -> (String, Option<String>) {
    let Ok(entry) = Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT) else {
        return (String::new(), None);
    };
    match entry.get_password() {
        Ok(raw) => {
            if crate::protocol::auth::parse_room_key(&raw).is_ok() {
                (raw.trim().to_string(), None)
            } else {
                warn!("Ignoring invalid remembered Room Key in Credential Manager");
                let _ = entry.delete_credential();
                (String::new(), None)
            }
        }
        Err(KeyringError::NoEntry) => (String::new(), None),
        Err(err) => {
            warn!("Failed reading remembered Room Key from Credential Manager: {}", err);
            (
                String::new(),
                Some("Could not read remembered Room Key from Windows Credential Manager.".into()),
            )
        }
    }
}

pub fn save_remembered_room_key(room_key: &str) -> Option<String> {
    let trimmed = room_key.trim();
    if trimmed.is_empty() {
        clear_remembered_room_key();
        return None;
    }
    if crate::protocol::auth::parse_room_key(trimmed).is_err() {
        warn!("Refusing to save invalid Room Key format to Credential Manager");
        return Some("Invalid Room Key format; not saved to Windows Credential Manager.".into());
    }
    match Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT) {
        Ok(entry) => {
            if let Err(err) = entry.set_password(trimmed) {
                warn!("Failed saving Room Key to Credential Manager: {}", err);
                return Some("Could not save Room Key to Windows Credential Manager; kept in RAM only.".into());
            }
            None
        }
        Err(err) => {
            warn!("Credential Manager entry error: {}", err);
            Some("Windows Credential Manager unavailable; Room Key kept in RAM only.".into())
        }
    }
}

pub fn clear_remembered_room_key() {
    if let Ok(entry) = Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT) {
        let _ = entry.delete_credential();
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let s = hex.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}
