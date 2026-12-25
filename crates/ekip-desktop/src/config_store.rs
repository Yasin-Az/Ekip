use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use tracing::warn;

pub use ekip_core::config::{
    AudioConfig, BannedPeer, BitratePreset, HostAccessMode, NetworkConfig, NoiseSuppressionMode,
    PeerAudioPref, SavedRoom, SpatialAudioMode, TrustedPeer, VoiceMode,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HotkeysConfig {
    pub toggle_mute: String,
    pub toggle_deafen: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            toggle_mute: "Ctrl+Shift+M".to_string(),
            toggle_deafen: "Ctrl+Shift+D".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    NordicFrost,
    MidnightViolet,
    PureBlack,
    Daylight,
}

impl<'de> Deserialize<'de> for ThemeId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer).unwrap_or_default();
        Ok(match raw.trim() {
            "nordic_frost" => ThemeId::NordicFrost,
            "midnight_violet" => ThemeId::MidnightViolet,
            "pure_black" => ThemeId::PureBlack,
            "daylight" => ThemeId::Daylight,
            // Graceful fallback for removed themes or unknown future identifiers
            _ => ThemeId::NordicFrost,
        })
    }
}

impl ThemeId {
    pub const ALL: [ThemeId; 4] = [
        ThemeId::NordicFrost,
        ThemeId::MidnightViolet,
        ThemeId::PureBlack,
        ThemeId::Daylight,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => ThemeId::MidnightViolet,
            2 => ThemeId::PureBlack,
            3 => ThemeId::Daylight,
            _ => ThemeId::NordicFrost,
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            ThemeId::NordicFrost => 0,
            ThemeId::MidnightViolet => 1,
            ThemeId::PureBlack => 2,
            ThemeId::Daylight => 3,
        }
    }
}

/// Non-secret user preferences stored in `config.toml`.
/// Private keys and remembered Room Keys are NEVER stored here.
/// Combines desktop-only UI/hotkey preferences directly with `ekip-core` domain structs
/// to guarantee 100% backwards compatibility with `v1.8.0` `config.toml` files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub username: String,
    pub last_room_code: String,
    #[serde(default, alias = "remember_password")]
    pub remember_room_key: bool,
    #[serde(default)]
    pub host_access_mode: HostAccessMode,
    pub audio: AudioConfig,
    pub hotkeys: HotkeysConfig,
    pub network: NetworkConfig,
    /// Persisted per-peer playback volume & local mute keyed by stable `endpoint_id`.
    pub peer_prefs: HashMap<String, PeerAudioPref>,
    /// Host-side trusted peers (can rejoin without approval in Host Approval mode).
    pub trusted_peers: Vec<TrustedPeer>,
    /// Host-side banned peers (rejected immediately on connect).
    pub banned_peers: Vec<BannedPeer>,
    /// Client-side 1-click saved rooms (never stores Room Keys).
    pub saved_rooms: Vec<SavedRoom>,
    /// Clicking the window close (X) button hides Ekip to the Windows System Tray.
    pub minimize_to_tray: bool,
    /// Active UI color theme persisted across restarts.
    pub theme: ThemeId,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            username: String::new(),
            last_room_code: String::new(),
            remember_room_key: false,
            host_access_mode: HostAccessMode::default(),
            audio: AudioConfig::default(),
            hotkeys: HotkeysConfig::default(),
            network: NetworkConfig::default(),
            peer_prefs: HashMap::new(),
            trusted_peers: Vec::new(),
            banned_peers: Vec::new(),
            saved_rooms: Vec::new(),
            minimize_to_tray: true,
            theme: ThemeId::default(),
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        if let Some(proj) = ProjectDirs::from("app", "ekip", "Ekip") {
            proj.config_dir().to_path_buf()
        } else {
            PathBuf::from(".")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &PathBuf) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut cfg: Self = match toml::from_str(&raw) {
            Ok(c) => c,
            Err(err) => {
                warn!("Invalid config.toml ({err}); using defaults");
                return Self::default();
            }
        };
        cfg.audio.clamp_in_place();
        for pref in cfg.peer_prefs.values_mut() {
            pref.volume_pct = pref.volume_pct.min(200);
        }
        cfg
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &PathBuf) -> Result<()> {
        use std::io::Write;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        fs::create_dir_all(parent).context("create config dir")?;

        let body = toml::to_string_pretty(self).context("serialize config.toml")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_path = parent.join(format!("config.{}.{}.tmp", std::process::id(), nanos));

        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err).context("atomically write config.toml");
        }
        Ok(())
    }

    pub fn set_peer_pref(&mut self, endpoint_id: String, pref: PeerAudioPref) {
        self.peer_prefs.insert(endpoint_id, pref);
    }

    pub fn upsert_saved_room(&mut self, room_name: String, room_code: String, last_joined: u64) {
        let clean_code = room_code.trim().to_string();
        if clean_code.is_empty() {
            return;
        }
        let t = room_name.trim();
        let clean_name = if t.eq_ignore_ascii_case("Ekip Squad") {
            String::new()
        } else {
            t.chars().take(32).collect()
        };
        self.saved_rooms.retain(|r| r.room_code != clean_code);
        self.saved_rooms.insert(
            0,
            SavedRoom {
                room_name: clean_name,
                room_code: clean_code,
                last_joined,
            },
        );
        self.saved_rooms.truncate(12);
    }

    pub fn remove_saved_room(&mut self, room_code: &str) {
        self.saved_rooms.retain(|r| r.room_code != room_code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v180_config_toml_deserializes_with_all_fields_preserved() {
        let v180_toml = r#"
username = "YasinTest"
last_room_code = "ekip1:abcdef123456"
room_name = "OldRoom"
last_room_name = "LegacySquad"
remember_room_key = true
host_access_mode = "RoomKey"
minimize_to_tray = true
theme = "midnight_violet"

[audio]
noise_suppression = "Off"
bitrate = "Studio"
voice_mode = "PushToTalk"
mic_gain_db = 18.0
quiet_mic_boost = true
agc_enabled = false
vad_threshold_db = -42.0
ptt_key = "Mouse4"
whisper_key = "Left Alt"
spatial_audio = "Wide"
ptt_cues_enabled = true
sound_cues_enabled = true

[hotkeys]
toggle_mute = "Ctrl+Shift+M"
toggle_deafen = "Ctrl+Shift+D"

[network]
custom_relay_url = "https://relay.example.com"
relay_only = true
traffic_masking = true

[peer_prefs."node_abc"]
volume_pct = 150
local_muted = true
enhanced = true

[[trusted_peers]]
node_id = "peer_trusted_1"
display_name = "Alice"
added_at = 1700000000

[[banned_peers]]
node_id = "peer_banned_1"
display_name = "Mallory"

[[saved_rooms]]
room_name = "Alice"
room_code = "ekip1:abcdef123456"
last_joined = 1700000100
"#;
        let temp_dir = std::env::temp_dir().join(format!(
            "ekip_v180_cfg_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = temp_dir.join("config.toml");
        fs::create_dir_all(&temp_dir).unwrap();
        fs::write(&path, v180_toml).unwrap();

        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded.username, "YasinTest");
        assert!(loaded.remember_room_key);
        assert_eq!(loaded.host_access_mode, HostAccessMode::RoomKey);
        assert_eq!(loaded.theme, ThemeId::MidnightViolet);
        assert!(loaded.audio.quiet_mic_boost);
        assert_eq!(loaded.audio.mic_gain_db, 18.0);
        assert_eq!(loaded.audio.spatial_audio, SpatialAudioMode::Wide);
        assert_eq!(loaded.audio.bitrate, BitratePreset::Studio);
        assert_eq!(loaded.audio.ptt_key, "Mouse4");
        assert!(loaded.network.relay_only);
        assert!(loaded.network.traffic_masking);
        assert_eq!(
            loaded.network.custom_relay_url.as_deref(),
            Some("https://relay.example.com")
        );
        assert_eq!(loaded.trusted_peers.len(), 1);
        assert_eq!(loaded.trusted_peers[0].node_id, "peer_trusted_1");
        assert_eq!(loaded.banned_peers.len(), 1);
        assert_eq!(loaded.banned_peers[0].node_id, "peer_banned_1");
        assert_eq!(loaded.saved_rooms.len(), 1);
        let pref = loaded.peer_prefs.get("node_abc").unwrap();
        assert_eq!(pref.volume_pct, 150);
        assert!(pref.local_muted);
        assert!(pref.enhanced);

        // Roundtrip save & reload preserves everything identically
        let rt_path = temp_dir.join("roundtrip.toml");
        loaded.save_to(&rt_path).unwrap();
        let reloaded = AppConfig::load_from(&rt_path);
        assert_eq!(reloaded, loaded);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn all_four_themes_persist_across_config_restarts() {
        let temp_dir = std::env::temp_dir().join(format!(
            "ekip_theme_cfg_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = temp_dir.join("config.toml");
        for theme in ThemeId::ALL {
            let mut cfg = AppConfig::default();
            cfg.theme = theme;
            cfg.save_to(&path).unwrap();
            assert_eq!(AppConfig::load_from(&path).theme, theme);
        }
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
