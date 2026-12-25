use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use zeroize::Zeroizing;

/// Platform-agnostic persistent secret store (identity Ed25519 key & optional 256-bit Room Key).
///
/// Desktop implements this with Windows Credential Manager (DPAPI) + `identity.key` fallback;
/// Android can implement this with Android Keystore / EncryptedSharedPreferences; tests use
/// [`InMemorySecretStore`].
pub trait SecretStore: Send + Sync {
    fn load_identity_key(&self) -> Result<Option<Zeroizing<String>>>;
    fn save_identity_key(&self, hex_key: &str) -> Result<()>;
    fn load_remembered_room_key(&self) -> Result<Option<Zeroizing<String>>>;
    fn save_remembered_room_key(&self, key: &str) -> Result<()>;
    fn clear_remembered_room_key(&self) -> Result<()>;
}

/// Pure in-memory [`SecretStore`] for deterministic headless tests and ephemeral sessions.
#[derive(Default, Clone)]
pub struct InMemorySecretStore {
    inner: Arc<Mutex<InMemorySecrets>>,
}

#[derive(Default)]
struct InMemorySecrets {
    identity_hex: Option<Zeroizing<String>>,
    remembered_room_key: Option<Zeroizing<String>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn load_identity_key(&self) -> Result<Option<Zeroizing<String>>> {
        Ok(self.inner.lock().unwrap().identity_hex.clone())
    }

    fn save_identity_key(&self, hex_key: &str) -> Result<()> {
        self.inner.lock().unwrap().identity_hex = Some(Zeroizing::new(hex_key.trim().to_string()));
        Ok(())
    }

    fn load_remembered_room_key(&self) -> Result<Option<Zeroizing<String>>> {
        Ok(self.inner.lock().unwrap().remembered_room_key.clone())
    }

    fn save_remembered_room_key(&self, key: &str) -> Result<()> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return self.clear_remembered_room_key();
        }
        crate::protocol::auth::parse_room_key(trimmed)?;
        self.inner.lock().unwrap().remembered_room_key = Some(Zeroizing::new(trimmed.to_string()));
        Ok(())
    }

    fn clear_remembered_room_key(&self) -> Result<()> {
        self.inner.lock().unwrap().remembered_room_key = None;
        Ok(())
    }
}

/// Encodes a 32-byte key into lowercase hexadecimal inside a zeroizing buffer.
pub fn encode_hex_32(bytes: &[u8; 32]) -> Zeroizing<String> {
    let mut s = Zeroizing::new(String::with_capacity(64));
    for b in bytes {
        let _ = write!(&mut *s, "{:02x}", b);
    }
    s
}

/// Decodes a 64-character hexadecimal string into a 32-byte key buffer.
pub fn decode_hex_32(hex: &str) -> Option<Zeroizing<[u8; 32]>> {
    let s = hex.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_secret_store_roundtrip_and_validation() {
        let store = InMemorySecretStore::new();
        assert!(store.load_identity_key().unwrap().is_none());
        let raw = [0x42u8; 32];
        let hex = encode_hex_32(&raw);
        store.save_identity_key(&hex).unwrap();
        let loaded = store.load_identity_key().unwrap().unwrap();
        assert_eq!(*decode_hex_32(&loaded).unwrap(), raw);

        // Rejects malformed room keys
        assert!(store.save_remembered_room_key("not-a-valid-key").is_err());

        let rk = crate::protocol::auth::generate_room_key().unwrap();
        store.save_remembered_room_key(&rk).unwrap();
        assert_eq!(
            store.load_remembered_room_key().unwrap().unwrap().as_str(),
            rk.as_str()
        );
        store.clear_remembered_room_key().unwrap();
        assert!(store.load_remembered_room_key().unwrap().is_none());
    }
}
