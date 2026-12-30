pub mod audio;
pub mod engine;
pub mod secrets;
pub mod types;

uniffi::setup_scaffolding!();

pub use audio::AndroidAudioBackend;
pub use engine::EkipAndroidEngine;
pub use secrets::AndroidSecretStore;
pub use types::{
    AndroidAttachmentInfo, AndroidAttachmentKind, AndroidAudioConfig, AndroidAudioDeviceStatus,
    AndroidBannedPeer, AndroidBitratePreset, AndroidChatEntry, AndroidCueKind, AndroidEngineConfig,
    AndroidEvent, AndroidHostAccessMode, AndroidKnockDecision, AndroidNetworkConfig,
    AndroidNetworkMetrics, AndroidNoiseSuppressionMode, AndroidPathKind, AndroidPeerAudioPref,
    AndroidPeerDisplay, AndroidSessionState, AndroidSpatialAudioMode, AndroidTrustedPeer,
    AndroidVoiceMode, EkipAndroidError, ParsedInviteQrData, QrMatrixData,
};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    #[derive(Default, Clone)]
    struct MockSecretStore {
        identity: Arc<Mutex<Option<String>>>,
        room_key: Arc<Mutex<Option<String>>>,
    }

    impl AndroidSecretStore for MockSecretStore {
        fn load_identity_key(&self) -> Option<String> {
            self.identity.lock().unwrap().clone()
        }

        fn save_identity_key(&self, hex_key: String) -> bool {
            *self.identity.lock().unwrap() = Some(hex_key);
            true
        }

        fn load_remembered_room_key(&self) -> Option<String> {
            self.room_key.lock().unwrap().clone()
        }

        fn save_remembered_room_key(&self, key: String) -> bool {
            *self.room_key.lock().unwrap() = Some(key);
            true
        }

        fn clear_remembered_room_key(&self) -> bool {
            *self.room_key.lock().unwrap() = None;
            true
        }
    }

    fn default_config() -> AndroidEngineConfig {
        AndroidEngineConfig {
            audio: AndroidAudioConfig {
                noise_suppression: AndroidNoiseSuppressionMode::Light,
                bitrate_preset: AndroidBitratePreset::High,
                voice_mode: AndroidVoiceMode::VoiceActivation,
                mic_gain_db: 0.0,
                quiet_mic_boost: false,
                agc_enabled: true,
                vad_threshold_db: -45.0,
                spatial_mode: AndroidSpatialAudioMode::Off,
                ptt_cues_enabled: true,
                sound_cues_enabled: true,
            },
            network: AndroidNetworkConfig {
                custom_relay_url: None,
                relay_only: false,
                traffic_masking: false,
                quiet_mic_boost: None,
                bitrate_preset: None,
                spatial_mode: None,
            },
            trusted_peers: Vec::new(),
            banned_peers: Vec::new(),
            peer_prefs: HashMap::new(),
        }
    }

    fn wait_until<T>(
        engine: &EkipAndroidEngine,
        timeout: Duration,
        mut matcher: impl FnMut(&AndroidEvent) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let slice_ms = rem.as_millis().clamp(10, 200) as u32;
            let events = engine.wait_for_events(slice_ms);
            for ev in &events {
                if let Some(found) = matcher(ev) {
                    return found;
                }
            }
        }
        panic!("timed out waiting for expected AndroidEvent");
    }

    #[test]
    fn e2e_host_client_room_key_chat_mic_lifecycle_and_pcm_io() {
        let loopback = Arc::new(Mutex::new(HashMap::new()));
        let host_secrets = MockSecretStore::default();
        let client_secrets = MockSecretStore::default();

        let host = EkipAndroidEngine::new_local_loopback(
            Box::new(host_secrets.clone()),
            default_config(),
            loopback.clone(),
        )
        .expect("start host engine");
        let client = EkipAndroidEngine::new_local_loopback(
            Box::new(client_secrets.clone()),
            default_config(),
            loopback,
        )
        .expect("start client engine");

        assert_eq!(host.protocol_version(), 7);
        assert_eq!(host.core_version(), "2.0.2");
        assert!(host_secrets.identity.lock().unwrap().is_some());
        assert_ne!(host.local_node_id(), client.local_node_id());

        // On-demand mic privacy: capture MUST stay closed before entering a room.
        assert!(!host.is_mic_capture_needed());
        assert!(!client.is_mic_capture_needed());

        // Safe PCM I/O before entering a room (including malformed odd byte length).
        host.push_capture_pcm16_le(vec![0x01, 0x02, 0x03]);
        assert_eq!(host.pull_playback_pcm16_le(48).len(), 48 * 4);

        let room_key = host.generate_room_key().expect("generate room key");
        assert!(room_key.starts_with("ekipk1:"));

        // Invalid input validation must not panic.
        assert!(host
            .host_room(
                "AndroidHost".into(),
                AndroidHostAccessMode::RoomKey,
                Some("bad-key".into()),
                false
            )
            .is_err());

        host.host_room(
            "AndroidHost".into(),
            AndroidHostAccessMode::RoomKey,
            Some(room_key.clone()),
            false,
        )
        .expect("host room");

        let room_code = wait_until(&host, Duration::from_secs(5), |ev| match ev {
            AndroidEvent::SessionChanged {
                state: AndroidSessionState::Hosting { room_code },
            } => Some(room_code.clone()),
            _ => None,
        });

        // QR encoding via ekip-core::qr works cleanly on the generated EkipID.
        let qr = host.render_qr_matrix(room_code.clone()).expect("QR matrix");
        assert!(qr.size >= 21);
        assert_eq!(qr.modules.len(), (qr.size as usize) * (qr.size as usize));
        assert_eq!(qr.modules[(3 * qr.size + 3) as usize], 1); // finder center dark

        // Join room from client using Protocol v7 Room Key.
        client
            .join_room(room_code, "AndroidClient".into(), Some(room_key))
            .expect("join room");

        let mut client_mic_opened = client.is_mic_capture_needed();
        wait_until(&client, Duration::from_secs(8), |ev| {
            if matches!(ev, AndroidEvent::MicCaptureNeededChanged { needed: true }) {
                client_mic_opened = true;
            }
            matches!(
                ev,
                AndroidEvent::SessionChanged {
                    state: AndroidSessionState::Connected
                }
            )
            .then_some(())
        });

        // Wait until both host and client have opened mic capture on-demand.
        let mic_deadline = Instant::now() + Duration::from_secs(2);
        while (!host.is_mic_capture_needed() || !client.is_mic_capture_needed())
            && Instant::now() < mic_deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.is_mic_capture_needed(), "host mic capture should open in-room");
        assert!(
            client.is_mic_capture_needed(),
            "client mic capture should open in-room"
        );
        let _ = client_mic_opened;

        // Exercise live PCM16-LE capture & playback framing (including odd byte length).
        let mut sine_pcm = Vec::with_capacity(960 * 2 + 1);
        for i in 0..960usize {
            let v = (0.25 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin()
                * 32767.0) as i16;
            sine_pcm.extend_from_slice(&v.to_le_bytes());
        }
        sine_pcm.push(0xFF); // odd trailing byte must be ignored safely
        client.push_capture_pcm16_le(sine_pcm);
        let playback = host.pull_playback_pcm16_le(960);
        assert_eq!(playback.len(), 960 * 4);

        // Bidirectional encrypted chat exchange.
        host.send_chat("hello-from-host".into()).expect("host chat");
        wait_until(&client, Duration::from_secs(4), |ev| match ev {
            AndroidEvent::ChatReceived {
                entry: AndroidChatEntry::User { text, .. },
            } if text == "hello-from-host" => Some(()),
            _ => None,
        });

        client
            .send_chat("hello-from-android".into())
            .expect("client chat");
        wait_until(&host, Duration::from_secs(4), |ev| match ev {
            AndroidEvent::ChatReceived {
                entry: AndroidChatEntry::User { text, .. },
            } if text == "hello-from-android" => Some(()),
            _ => None,
        });

        // Update audio/network privacy toggles while connected without error.
        client
            .update_network_config(AndroidNetworkConfig {
                custom_relay_url: None,
                relay_only: false,
                traffic_masking: true,
                quiet_mic_boost: Some(false),
                bitrate_preset: Some(AndroidBitratePreset::Studio),
                spatial_mode: Some(AndroidSpatialAudioMode::Natural),
            })
            .expect("update network config");

        // Disconnect and verify on-demand mic capture closes cleanly.
        client.disconnect();
        host.disconnect();

        let close_deadline = Instant::now() + Duration::from_secs(3);
        while (host.is_mic_capture_needed() || client.is_mic_capture_needed())
            && Instant::now() < close_deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !host.is_mic_capture_needed(),
            "host mic capture must close after disconnect"
        );
        assert!(
            !client.is_mic_capture_needed(),
            "client mic capture must close after disconnect"
        );

        // Verify MicCaptureNeededChanged(false) was emitted on client.
        let mut saw_mic_off = false;
        let off_deadline = Instant::now() + Duration::from_secs(2);
        while !saw_mic_off && Instant::now() < off_deadline {
            for ev in client.wait_for_events(100) {
                if matches!(ev, AndroidEvent::MicCaptureNeededChanged { needed: false }) {
                    saw_mic_off = true;
                }
            }
        }
        assert!(
            saw_mic_off,
            "expected MicCaptureNeededChanged(false) after disconnect"
        );

        client.shutdown();
        host.shutdown();
    }
}
