use std::sync::Arc;

use anyhow::{anyhow, Result};
use ekip_core::secrets::SecretStore;
use zeroize::{Zeroize, Zeroizing};

/// Kotlin-implemented persistent secret store backed by Android Keystore / EncryptedSharedPreferences.
///
/// Returned strings are immediately wrapped in `Zeroizing<String>` on the Rust side.
#[uniffi::export(callback_interface)]
pub trait AndroidSecretStore: Send + Sync {
    fn load_identity_key(&self) -> Option<String>;
    fn save_identity_key(&self, hex_key: String) -> bool;
    fn load_remembered_room_key(&self) -> Option<String>;
    fn save_remembered_room_key(&self, key: String) -> bool;
    fn clear_remembered_room_key(&self) -> bool;
}

/// Adapts [`AndroidSecretStore`] into [`ekip_core::secrets::SecretStore`].
pub(crate) struct SecretStoreBridge {
    inner: Arc<dyn AndroidSecretStore>,
}

impl SecretStoreBridge {
    pub(crate) fn new(inner: Box<dyn AndroidSecretStore>) -> Self {
        Self {
            inner: Arc::from(inner),
        }
    }
}

impl SecretStore for SecretStoreBridge {
    fn load_identity_key(&self) -> Result<Option<Zeroizing<String>>> {
        Ok(self.inner.load_identity_key().map(|mut raw| {
            let trimmed = Zeroizing::new(raw.trim().to_string());
            raw.zeroize();
            trimmed
        }))
    }

    fn save_identity_key(&self, hex_key: &str) -> Result<()> {
        let mut owned = Zeroizing::new(hex_key.trim().to_string());
        let ok = self.inner.save_identity_key(owned.as_str().to_string());
        owned.zeroize();
        if ok {
            Ok(())
        } else {
            Err(anyhow!("AndroidSecretStore failed to persist identity key"))
        }
    }

    fn load_remembered_room_key(&self) -> Result<Option<Zeroizing<String>>> {
        Ok(self.inner.load_remembered_room_key().map(|mut raw| {
            let trimmed = Zeroizing::new(raw.trim().to_string());
            raw.zeroize();
            trimmed
        }))
    }

    fn save_remembered_room_key(&self, key: &str) -> Result<()> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return self.clear_remembered_room_key();
        }
        ekip_core::protocol::auth::parse_room_key(trimmed)?;
        let mut owned = Zeroizing::new(trimmed.to_string());
        let ok = self
            .inner
            .save_remembered_room_key(owned.as_str().to_string());
        owned.zeroize();
        if ok {
            Ok(())
        } else {
            Err(anyhow!("AndroidSecretStore failed to persist room key"))
        }
    }

    fn clear_remembered_room_key(&self) -> Result<()> {
        if self.inner.clear_remembered_room_key() {
            Ok(())
        } else {
            Err(anyhow!("AndroidSecretStore failed to clear room key"))
        }
    }
}
