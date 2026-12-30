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
const DPAPI_MAGIC_PREFIX: &[u8] = b"EKIP-DPAPI-V1\n";

fn identity_file_path() -> PathBuf {
    AppConfig::config_dir().join("identity.key")
}

#[cfg(windows)]
fn dpapi_protect(plaintext: &[u8]) -> std::io::Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let len_u32 = u32::try_from(plaintext.len())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "DPAPI input too large"))?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: len_u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let protected = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as _);
    }
    Ok(protected)
}

#[cfg(windows)]
fn dpapi_unprotect(ciphertext: &[u8]) -> std::io::Result<Zeroizing<Vec<u8>>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use zeroize::Zeroize;

    let len_u32 = u32::try_from(ciphertext.len())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "DPAPI input too large"))?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: len_u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize) };
    let plaintext = Zeroizing::new(slice.to_vec());
    slice.zeroize();
    unsafe {
        LocalFree(out_blob.pbData as _);
    }
    Ok(plaintext)
}

fn load_key_file_with_format(path: &PathBuf) -> Option<(Zeroizing<String>, bool)> {
    let raw_bytes = fs::read(path).ok()?;
    if let Some(dpapi_blob) = raw_bytes.strip_prefix(DPAPI_MAGIC_PREFIX) {
        #[cfg(windows)]
        {
            let plain_bytes = dpapi_unprotect(dpapi_blob).ok()?;
            let s = Zeroizing::new(String::from_utf8(plain_bytes.to_vec()).ok()?);
            let _ = decode_hex_32(&s)?;
            return Some((Zeroizing::new(s.trim().to_string()), false));
        }
        #[cfg(not(windows))]
        {
            let _ = dpapi_blob;
            return None;
        }
    }

    // Backward-compatible read of legacy plaintext hex `identity.key`.
    let raw = Zeroizing::new(String::from_utf8(raw_bytes).ok()?);
    let _ = decode_hex_32(&raw)?;
    Some((Zeroizing::new(raw.trim().to_string()), true))
}

fn load_and_migrate_key_file(path: &PathBuf) -> Option<Zeroizing<String>> {
    let (key, was_plaintext) = load_key_file_with_format(path)?;
    #[cfg(windows)]
    if was_plaintext {
        if let Err(err) = save_key_file(path, &key) {
            warn!("Failed upgrading legacy plaintext identity.key to DPAPI: {err}");
        }
    }
    #[cfg(not(windows))]
    let _ = was_plaintext;
    Some(key)
}

fn save_key_file(path: &PathBuf, hex_key: &str) -> std::io::Result<()> {
    use std::io::Write;
    let trimmed = Zeroizing::new(hex_key.trim().to_string());
    #[cfg(windows)]
    let file_bytes: Zeroizing<Vec<u8>> = {
        let protected = dpapi_protect(trimmed.as_bytes())?;
        let mut out = Vec::with_capacity(DPAPI_MAGIC_PREFIX.len() + protected.len());
        out.extend_from_slice(DPAPI_MAGIC_PREFIX);
        out.extend_from_slice(&protected);
        Zeroizing::new(out)
    };
    #[cfg(not(windows))]
    let file_bytes: Zeroizing<Vec<u8>> = Zeroizing::new(trimmed.as_bytes().to_vec());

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
        f.write_all(&file_bytes)?;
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
/// Manager (DPAPI via `keyring`) with a DPAPI-protected `identity.key` fallback next to `config.toml`.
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
                        // Clean up any leftover fallback key file once Credential Manager has a valid copy.
                        if key_file.exists() {
                            securely_remove_key_file(&key_file);
                        }
                        return Ok(Some(Zeroizing::new(hex_zero.trim().to_string())));
                    }
                    warn!("Corrupt identity key in Credential Manager; checking local key file");
                }
                Err(KeyringError::NoEntry) => {
                    // Adopt existing identity.key from prior fallback (DPAPI or legacy plaintext).
                    if let Some((existing, was_plaintext)) = load_key_file_with_format(&key_file) {
                        if entry.set_password(&existing).is_ok() {
                            if let Ok(readback) = entry.get_password() {
                                let rb_zero = Zeroizing::new(readback);
                                if rb_zero.trim() == existing.as_str() {
                                    securely_remove_key_file(&key_file);
                                    return Ok(Some(existing));
                                }
                            }
                        }
                        #[cfg(windows)]
                        if was_plaintext {
                            if let Err(err) = save_key_file(&key_file, &existing) {
                                warn!("Failed upgrading legacy plaintext identity.key to DPAPI: {err}");
                            }
                        }
                        #[cfg(not(windows))]
                        let _ = was_plaintext;
                        return Ok(Some(existing));
                    }
                    return Ok(None);
                }
                Err(err) => {
                    warn!("Credential Manager read failed ({}); checking local identity.key", err);
                }
            }
        }

        Ok(load_and_migrate_key_file(&key_file))
    }

    fn save_identity_key(&self, hex_key: &str) -> Result<()> {
        let trimmed = hex_key.trim();
        if let Ok(entry) = Entry::new(SERVICE_NAME, IDENTITY_ACCOUNT) {
            if entry.set_password(trimmed).is_ok() {
                return Ok(());
            }
        }
        warn!(
            "Windows Credential Manager unavailable; saving identity key using DPAPI-protected identity.key"
        );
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_and_legacy_plaintext_migration() {
        let sample_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let protected = dpapi_protect(sample_hex.as_bytes()).expect("dpapi_protect");
        assert!(!protected.windows(sample_hex.len()).any(|w| w == sample_hex.as_bytes()));
        let unprotected = dpapi_unprotect(&protected).expect("dpapi_unprotect");
        assert_eq!(unprotected.as_slice(), sample_hex.as_bytes());

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("ekip_dpapi_test_{}_{}", std::process::id(), nanos));
        fs::create_dir_all(&dir).unwrap();
        let key_path = dir.join("identity.key");

        // Write legacy plaintext hex file and verify migration converts it to DPAPI format.
        fs::write(&key_path, sample_hex).unwrap();
        let loaded = load_and_migrate_key_file(&key_path).expect("migrate legacy plaintext");
        assert_eq!(loaded.as_str(), sample_hex);

        let disk_after = fs::read(&key_path).unwrap();
        assert!(disk_after.starts_with(DPAPI_MAGIC_PREFIX));
        assert!(!disk_after.windows(sample_hex.len()).any(|w| w == sample_hex.as_bytes()));

        // Reading again loads directly from DPAPI without altering the format.
        let (reloaded, was_plaintext) = load_key_file_with_format(&key_path).expect("reload dpapi");
        assert_eq!(reloaded.as_str(), sample_hex);
        assert!(!was_plaintext);

        let _ = fs::remove_dir_all(&dir);
    }
}
