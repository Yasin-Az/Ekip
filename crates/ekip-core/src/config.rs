use serde::{Deserialize, Serialize};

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
            BitratePreset::Balanced => 136,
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

impl AudioConfig {
    /// Clamps numeric fields into safe runtime ranges after loading from disk.
    /// Replaces non-finite floats (NaN / Inf) with safe defaults before clamping.
    pub fn clamp_in_place(&mut self) {
        if !self.mic_gain_db.is_finite() {
            self.mic_gain_db = 0.0;
        }
        if !self.vad_threshold_db.is_finite() {
            self.vad_threshold_db = -45.0;
        }
        self.mic_gain_db = self.mic_gain_db.clamp(-6.0, 30.0);
        self.vad_threshold_db = self.vad_threshold_db.clamp(-65.0, -15.0);
        if self.ptt_key.trim().is_empty() {
            self.ptt_key = "V".to_string();
        }
        if self.whisper_key.trim().is_empty() {
            self.whisper_key = default_whisper_key();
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TrustedPeer {
    pub node_id: String,
    pub display_name: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BannedPeer {
    pub node_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_in_place_resets_nan_and_inf_and_balanced_bucket_fits_cbr() {
        let mut cfg = AudioConfig::default();
        cfg.mic_gain_db = f32::NAN;
        cfg.vad_threshold_db = f32::INFINITY;
        cfg.clamp_in_place();
        assert_eq!(cfg.mic_gain_db, 0.0);
        assert_eq!(cfg.vad_threshold_db, -45.0);

        cfg.mic_gain_db = -99.0;
        cfg.vad_threshold_db = 10.0;
        cfg.clamp_in_place();
        assert_eq!(cfg.mic_gain_db, -6.0);
        assert_eq!(cfg.vad_threshold_db, -15.0);

        // 48 kbps * 20 ms / 8 = 120 B + 3 B inner header = 123 B; bucket MUST exceed 123 B
        assert!(BitratePreset::Balanced.traffic_masking_bucket() >= 136);
    }
}
