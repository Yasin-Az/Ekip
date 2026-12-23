use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NoiseSuppressionMode {
    Off,
    #[default]
    #[serde(alias = "Standard")]
    Light,
    Strong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BitratePreset {
    #[serde(alias = "Kbps32")]
    Balanced,
    #[default]
    #[serde(alias = "Kbps48")]
    High,
    #[serde(alias = "Kbps64")]
    Studio,
}

impl BitratePreset {
    pub fn bps(self) -> i32 {
        match self {
            BitratePreset::Balanced => 48_000,
            BitratePreset::High => 64_000,
            BitratePreset::Studio => 96_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BitratePreset::Balanced => "Balanced (48 kbps · Voice)",
            BitratePreset::High => "High (64 kbps · Voice, Default)",
            BitratePreset::Studio => "Studio (96 kbps · Fullband)",
        }
    }

    /// Fixed inner plaintext bucket size (in bytes) for constant-rate Traffic Masking.
    pub fn traffic_masking_bucket(self) -> usize {
        match self {
            BitratePreset::Balanced => 112,
            BitratePreset::High => 200,
            BitratePreset::Studio => 280,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VoiceMode {
    #[default]
    VoiceActivation,
    PushToTalk,
    AlwaysOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SpatialAudioMode {
    #[default]
    Off,
    Natural,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HostAccessMode {
    #[default]
    Approval,
    RoomKey,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PeerAudioPref {
    /// Gain percentage in 0..=200 (100 = unity gain).
    pub volume_pct: u16,
    /// Local mute only affects playback on this machine.
    pub local_muted: bool,
    /// Listener-side RX voice enhancement (RNNoise + Clarity EQ + Auto-Level).
    pub enhanced: bool,
}

impl Default for PeerAudioPref {
    fn default() -> Self {
        Self {
            volume_pct: 100,
            local_muted: false,
            enhanced: false,
        }
    }
}

fn default_whisper_key() -> String {
    "Left Alt".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioConfig {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub noise_suppression: NoiseSuppressionMode,
    pub bitrate: BitratePreset,
    pub voice_mode: VoiceMode,
    /// Mic input gain in dB (-6.0 ..= 30.0, default 0.0 dB).
    pub mic_gain_db: f32,
    /// Raw boost mode for very quiet microphones: keeps 80 Hz HPF + soft limiter,
    /// bypasses RNNoise, AGC, and VAD gate (forces Always Open), allows up to +30 dB.
    #[serde(default)]
    pub quiet_mic_boost: bool,
    /// Lightweight Auto Gain Control targeting -18 dBFS speech RMS.
    pub agc_enabled: bool,
    /// VAD RMS threshold in dBFS (-65.0 ..= -15.0, default -45.0).
    pub vad_threshold_db: f32,
    /// Push-to-talk key name (e.g. "V", "Left Alt", "Mouse4", "Mouse5", "CapsLock", "Backtick").
    pub ptt_key: String,
    /// Push-to-whisper key name (default: "Left Alt", distinct from default PTT "V").
    #[serde(default = "default_whisper_key")]
    pub whisper_key: String,
    /// Multi-dimensional 3D stereo seating positioning.
    #[serde(default)]
    pub spatial_audio: SpatialAudioMode,
    /// Play subtle soft press/release cues when Push-to-Talk activates or releases.
    pub ptt_cues_enabled: bool,
    pub sound_cues_enabled: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            noise_suppression: NoiseSuppressionMode::Light,
            bitrate: BitratePreset::High,
            voice_mode: VoiceMode::VoiceActivation,
            mic_gain_db: 0.0,
            quiet_mic_boost: false,
            agc_enabled: true,
            vad_threshold_db: -45.0,
            ptt_key: "V".to_string(),
            whisper_key: default_whisper_key(),
            spatial_audio: SpatialAudioMode::Off,
            ptt_cues_enabled: true,
            sound_cues_enabled: true,
        }
    }
}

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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct NetworkConfig {
    /// Blank/None means use iroh's default relays.
    pub custom_relay_url: Option<String>,
    /// Route all connections exclusively through the relay server so direct IPs are never exposed.
    #[serde(default)]
    pub relay_only: bool,
    /// Send fixed-size padded voice packets continuously at 50 Hz (including dummy packets when silent/muted).
    #[serde(default)]
    pub traffic_masking: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedPeer {
    pub node_id: String,
    pub display_name: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BannedPeer {
    pub node_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedRoom {
    pub room_name: String,
    pub room_code: String,
    pub last_joined: u64,
}

impl SavedRoom {
    /// Returns the host's username for display, or a short `ekip1:...` fallback
    /// for legacy entries that stored `"Ekip Squad"` or have no host name yet.
    pub fn display_label(&self) -> String {
        let trimmed = self.room_name.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("Ekip Squad") {
            return trimmed.to_string();
        }
        short_ekip_id(&self.room_code)
    }
}

pub fn short_ekip_id(room_code: &str) -> String {
    let trimmed = room_code.trim();
    let prefix: String = trimmed.chars().take(11).collect();
    if trimmed.chars().count() > 11 {
        format!("{prefix}…")
    } else {
        prefix
    }
}

/// Non-secret user preferences stored in `config.toml`.
/// Private keys and remembered Room Keys are NEVER stored here.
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
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &PathBuf) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match toml::from_str::<AppConfig>(&raw) {
                Ok(mut cfg) => {
                    cfg.audio.mic_gain_db = cfg.audio.mic_gain_db.clamp(-6.0, 30.0);
                    cfg.audio.vad_threshold_db = cfg.audio.vad_threshold_db.clamp(-65.0, -15.0);
                    for pref in cfg.peer_prefs.values_mut() {
                        pref.volume_pct = pref.volume_pct.min(200);
                    }
                    cfg
                }
                Err(err) => {
                    warn!("Failed to parse config at {:?}: {}; using defaults", path, err);
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &PathBuf) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create config directory {:?}", parent))?;
            }
        }
        let encoded = toml::to_string_pretty(self).context("serialize config to TOML")?;
        let tmp_path = path.with_extension("toml.tmp");
        fs::write(&tmp_path, encoded)
            .with_context(|| format!("write temp config {:?}", tmp_path))?;
        fs::rename(&tmp_path, path)
            .or_else(|_| {
                fs::copy(&tmp_path, path)?;
                let _ = fs::remove_file(&tmp_path);
                Ok::<(), std::io::Error>(())
            })
            .with_context(|| format!("save config {:?}", path))?;
        Ok(())
    }

    pub fn set_peer_pref(&mut self, endpoint_id: String, pref: PeerAudioPref) {
        self.peer_prefs.insert(
            endpoint_id,
            PeerAudioPref {
                volume_pct: pref.volume_pct.min(200),
                local_muted: pref.local_muted,
                enhanced: pref.enhanced,
            },
        );
    }

    pub fn upsert_saved_room(&mut self, room_name: String, room_code: String, last_joined: u64) {
        let code_trimmed = room_code.trim().to_string();
        if code_trimmed.is_empty() {
            return;
        }
        let clean_name = {
            let t = room_name.trim();
            if t.eq_ignore_ascii_case("Ekip Squad") {
                String::new()
            } else {
                t.to_string()
            }
        };
        self.saved_rooms.retain(|r| r.room_code != code_trimmed);
        self.saved_rooms.insert(
            0,
            SavedRoom {
                room_name: clean_name,
                room_code: code_trimmed,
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
    fn config_roundtrip_preserves_peer_prefs_and_settings() {
        let temp_dir = std::env::temp_dir().join(format!(
            "ekip_cfg_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = temp_dir.join("config.toml");

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.username, "");
        cfg.username = "TestUser".into();
        cfg.last_room_code = "ekip1:testroom".into();
        cfg.audio.bitrate = BitratePreset::Studio;
        cfg.audio.noise_suppression = NoiseSuppressionMode::Strong;
        cfg.audio.mic_gain_db = 14.0;
        cfg.audio.agc_enabled = false;
        cfg.audio.voice_mode = VoiceMode::AlwaysOpen;
        cfg.audio.whisper_key = "Mouse5".into();
        cfg.audio.spatial_audio = SpatialAudioMode::Wide;
        cfg.audio.ptt_cues_enabled = false;
        cfg.minimize_to_tray = false;
        cfg.theme = ThemeId::MidnightViolet;
        cfg.set_peer_pref(
            "peer_ep_1".into(),
            PeerAudioPref {
                volume_pct: 145,
                local_muted: true,
                enhanced: true,
            },
        );
        cfg.trusted_peers.push(TrustedPeer {
            node_id: "node_abc".into(),
            display_name: "TestPeer".into(),
            added_at: 12345,
        });
        cfg.banned_peers.push(BannedPeer {
            node_id: "node_bad".into(),
            display_name: "Troll".into(),
        });
        cfg.upsert_saved_room("Squad".into(), "ekip1:xyz".into(), 999);

        cfg.save_to(&path).expect("save config");
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn saved_room_never_stores_generic_label_and_falls_back_cleanly() {
        let legacy = SavedRoom {
            room_name: "Ekip Squad".into(),
            room_code: "ekip1:88cadf99887766".into(),
            last_joined: 1,
        };
        assert_eq!(legacy.display_label(), "ekip1:88cad…");

        let mut cfg = AppConfig::default();
        cfg.upsert_saved_room("Ekip Squad".into(), "ekip1:88cadf99887766".into(), 10);
        assert_eq!(cfg.saved_rooms[0].room_name, "");
        assert_eq!(cfg.saved_rooms[0].display_label(), "ekip1:88cad…");

        cfg.upsert_saved_room("TestHost".into(), "ekip1:88cadf99887766".into(), 20);
        assert_eq!(cfg.saved_rooms.len(), 1);
        assert_eq!(cfg.saved_rooms[0].room_name, "TestHost");
        assert_eq!(cfg.saved_rooms[0].display_label(), "TestHost");
    }

    #[test]
    fn all_four_themes_persist_across_config_restarts() {
        let temp_dir = std::env::temp_dir().join(format!(
            "ekip_theme_test_{}_{}",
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
            cfg.save_to(&path).expect("save theme config");
            let loaded = AppConfig::load_from(&path);
            assert_eq!(loaded.theme, theme);
        }

        // Verify removed theme names fall back gracefully without wiping config fields
        for legacy in ["emerald_slate", "obsidian_amber"] {
            let toml_text = format!("username = \"Persisted\"\ntheme = \"{legacy}\"\n");
            fs::write(&path, toml_text).expect("write legacy config");
            let loaded = AppConfig::load_from(&path);
            assert_eq!(loaded.username, "Persisted");
            assert_eq!(loaded.theme, ThemeId::NordicFrost);
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn legacy_v151_config_missing_new_fields_deserializes_with_safe_defaults() {
        let legacy_toml = r#"
username = "LegacyUser"
last_room_code = "ekip1:abc"
room_name = "OldRoom"
last_room_name = "LegacySquad"
remember_password = false
minimize_to_tray = true
theme = "nordic_frost"

[audio]
noise_suppression = "Light"
bitrate = "High"
voice_mode = "VoiceActivation"
mic_gain_db = 3.0
agc_enabled = true
vad_threshold_db = -45.0
ptt_key = "V"
ptt_cues_enabled = true
sound_cues_enabled = true

[peer_prefs."node_old"]
volume_pct = 135
local_muted = false
"#;
        let temp_dir = std::env::temp_dir().join(format!(
            "ekip_legacy_cfg_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = temp_dir.join("config.toml");
        fs::create_dir_all(&temp_dir).unwrap();
        fs::write(&path, legacy_toml).unwrap();

        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded.username, "LegacyUser");
        assert!(!loaded.remember_room_key);
        assert_eq!(loaded.host_access_mode, HostAccessMode::Approval);
        assert!(!loaded.network.relay_only);
        assert!(!loaded.network.traffic_masking);
        assert_eq!(loaded.audio.whisper_key, "Left Alt");
        assert_eq!(loaded.audio.spatial_audio, SpatialAudioMode::Off);
        let pref = loaded.peer_prefs.get("node_old").expect("peer pref kept");
        assert_eq!(pref.volume_pct, 135);
        assert!(!pref.local_muted);
        assert!(!pref.enhanced);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
