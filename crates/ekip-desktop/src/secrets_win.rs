use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use ekip_core::secrets::{decode_hex_32, SecretStore};
use keyring::{Entry, Error as KeyringError};
use tracing::warn;
use zeroize::Zeroizing;

use crate::config_store::AppConfig;

const SERVICE_NAME: &str = "Ekip";
const IDENTITY_ACCOUNT: &str = "identity_secret_key";
const ROOM_KEY_ACCOUNT: &str = "remembered_room_key";

fn identity_file_path() -> PathBuf {
    AppConfig::config_dir().join("identity.key")
}

fn load_key_file(path: &PathBuf) -> Option<Zeroizing<String>> {
    let raw = Zeroizing::new(fs::read_to_string(path).ok()?);
    let _ = decode_hex_32(&raw)?;
    Some(Zeroizing::new(raw.trim().to_string()))
}

fn save_key_file(path: &PathBuf, hex_key: &str) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    fs::create_dir_all(parent)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!("identity.{}.{}.tmp", std::process::id(), nanos));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(hex_key.trim().as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

fn securely_remove_key_file(path: &PathBuf) {
    use std::io::{Seek, SeekFrom, Write};
    if !path.exists() {
        return;
    }
    if let Ok(meta) = fs::metadata(path) {
        let len = meta.len().min(4096) as usize;
        if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; len.max(64)];
            let _ = f.seek(SeekFrom::Start(0));
            let _ = f.write_all(&zeros);
            let _ = f.sync_all();
        }
    }
    let _ = fs::remove_file(path);
}

/// Windows implementation of [`ekip_core::secrets::SecretStore`] backed by Windows Credential
/// Manager (DPAPI via `keyring`) with persistent `identity.key` fallback next to `config.toml`.
/// Preserves exact `v1.8.0` service (`"Ekip"`) and account names for seamless upgrades.
#[derive(Default, Clone)]
pub struct WinSecretStore;

impl WinSecretStore {
    pub fn new() -> Self {
        Self
    }
}

impl SecretStore for WinSecretStore {
    fn load_identity_key(&self) -> Result<Option<Zeroizing<String>>> {
        let key_file = identity_file_path();

        if let Ok(entry) = Entry::new(SERVICE_NAME, IDENTITY_ACCOUNT) {
            match entry.get_password() {
                Ok(hex_str) => {
                    let hex_zero = Zeroizing::new(hex_str);
                    if decode_hex_32(&hex_zero).is_some() {
                        // Clean up any leftover plaintext fallback key file once Credential Manager has a valid copy.
                        if key_file.exists() {
                            securely_remove_key_file(&key_file);
                        }
                        return Ok(Some(Zeroizing::new(hex_zero.trim().to_string())));
                    }
                    warn!("Corrupt identity key in Credential Manager; checking local key file");
                }
                Err(KeyringError::NoEntry) => {
                    // Adopt existing identity.key from prior keyring fallback if present.
                    if let Some(existing) = load_key_file(&key_file) {
                        if entry.set_password(&existing).is_ok() {
                            if let Ok(readback) = entry.get_password() {
                                let rb_zero = Zeroizing::new(readback);
                                if rb_zero.trim() == existing.as_str() {
                                    securely_remove_key_file(&key_file);
                                }
                            }
                        }
                        return Ok(Some(existing));
                    }
                    return Ok(None);
                }
                Err(err) => {
                    warn!("Credential Manager read failed ({}); checking local identity.key", err);
                }
            }
        }

        Ok(load_key_file(&key_file))
    }

    fn save_identity_key(&self, hex_key: &str) -> Result<()> {
        let trimmed = hex_key.trim();
        if let Ok(entry) = Entry::new(SERVICE_NAME, IDENTITY_ACCOUNT) {
            if entry.set_password(trimmed).is_ok() {
                return Ok(());
            }
        }
        save_key_file(&identity_file_path(), trimmed)?;
        Ok(())
    }

    fn load_remembered_room_key(&self) -> Result<Option<Zeroizing<String>>> {
        let Ok(entry) = Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT) else {
            return Ok(None);
        };
        match entry.get_password() {
            Ok(raw) => {
                if ekip_core::protocol::auth::parse_room_key(&raw).is_ok() {
                    Ok(Some(Zeroizing::new(raw.trim().to_string())))
                } else {
                    warn!("Ignoring invalid remembered Room Key in Credential Manager");
                    let _ = entry.delete_credential();
                    Ok(None)
                }
            }
            Err(KeyringError::NoEntry) => Ok(None),
            Err(err) => Err(anyhow::anyhow!(
                "Could not read remembered Room Key from Windows Credential Manager: {err}"
            )),
        }
    }

    fn save_remembered_room_key(&self, room_key: &str) -> Result<()> {
        let trimmed = room_key.trim();
        if trimmed.is_empty() {
            return self.clear_remembered_room_key();
        }
        ekip_core::protocol::auth::parse_room_key(trimmed)?;
        let entry = Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT)
            .map_err(|e| anyhow::anyhow!("Windows Credential Manager unavailable: {e}"))?;
        entry
            .set_password(trimmed)
            .map_err(|e| anyhow::anyhow!("Could not save Room Key to Credential Manager: {e}"))?;
        Ok(())
    }

    fn clear_remembered_room_key(&self) -> Result<()> {
        if let Ok(entry) = Entry::new(SERVICE_NAME, ROOM_KEY_ACCOUNT) {
            let _ = entry.delete_credential();
        }
        Ok(())
    }
}

pub fn load_remembered_room_key() -> (Zeroizing<String>, Option<String>) {
    let store = WinSecretStore::new();
    match store.load_remembered_room_key() {
        Ok(Some(k)) => (k, None),
        Ok(None) => (Zeroizing::new(String::new()), None),
        Err(err) => (Zeroizing::new(String::new()), Some(err.to_string())),
    }
}

pub fn save_remembered_room_key(room_key: &str) -> Option<String> {
    let store = WinSecretStore::new();
    store
        .save_remembered_room_key(room_key)
        .err()
        .map(|e| format!("{e}; kept in RAM only."))
}

pub fn clear_remembered_room_key() {
    let _ = WinSecretStore::new().clear_remembered_room_key();
}
