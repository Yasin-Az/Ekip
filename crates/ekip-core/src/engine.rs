use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};

use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use iroh::SecretKey;
use tokio::sync::mpsc;
use tracing::warn;

use crate::audio::device::AudioDeviceBackend;
use crate::audio::supervisor::AudioSupervisor;
use crate::config::{AudioConfig, PeerAudioPref};
use crate::net::events::{AppEvent, UiCommand};
use crate::net::{spawn_network_supervisor, AudioBackendSink};
use crate::secrets::{decode_hex_32, encode_hex_32, SecretStore};

/// UniFFI-friendly command alias accepted by [`EkipEngine::send_command`].
pub type EngineCommand = UiCommand;
/// UniFFI-friendly event alias emitted by [`EkipEngine::try_recv_event`].
pub type EngineEvent = AppEvent;

/// Platform-agnostic, UniFFI-friendly facade owning the Tokio runtime, P2P/Relay network supervisor,
/// and audio DSP supervisor. Contains zero GUI, Win32, `cpal`, or OS-keyring dependencies.
pub struct EkipEngine {
    _runtime: Arc<tokio::runtime::Runtime>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    event_rx: std_mpsc::Receiver<EngineEvent>,
    audio_supervisor: Arc<AudioSupervisor>,
    local_node_id: String,
    startup_warning: Option<String>,
    shutdown_flag: Arc<AtomicBool>,
}

impl EkipEngine {
    pub fn new(
        initial_audio: AudioConfig,
        initial_peer_prefs: HashMap<String, PeerAudioPref>,
        traffic_masking: bool,
        secret_store: Arc<dyn SecretStore>,
        audio_backend: Arc<dyn AudioDeviceBackend>,
        on_notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::new_inner(
            initial_audio,
            initial_peer_prefs,
            traffic_masking,
            secret_store,
            audio_backend,
            on_notify,
            #[cfg(feature = "test-loopback")]
            None,
        )
    }

    #[cfg(feature = "test-loopback")]
    pub fn new_local_loopback(
        initial_audio: AudioConfig,
        initial_peer_prefs: HashMap<String, PeerAudioPref>,
        traffic_masking: bool,
        secret_store: Arc<dyn SecretStore>,
        audio_backend: Arc<dyn AudioDeviceBackend>,
        on_notify: Arc<dyn Fn() + Send + Sync>,
        loopback: crate::net::LoopbackDirectory,
    ) -> Result<Self> {
        Self::new_inner(
            initial_audio,
            initial_peer_prefs,
            traffic_masking,
            secret_store,
            audio_backend,
            on_notify,
            Some(loopback),
        )
    }

    fn new_inner(
        initial_audio: AudioConfig,
        initial_peer_prefs: HashMap<String, PeerAudioPref>,
        traffic_masking: bool,
        secret_store: Arc<dyn SecretStore>,
        audio_backend: Arc<dyn AudioDeviceBackend>,
        on_notify: Arc<dyn Fn() + Send + Sync>,
        #[cfg(feature = "test-loopback")] loopback: Option<crate::net::LoopbackDirectory>,
    ) -> Result<Self> {
        let (secret_key, startup_warning) = load_or_create_identity(secret_store.as_ref());
        let local_node_id = secret_key.public().to_string();

        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("ekip-core-rt")
                .build()
                .context("build ekip-core Tokio runtime")?,
        );

        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>(64);
        let (event_tx, event_rx) = std_mpsc::channel::<EngineEvent>();
        let (voice_out_tx, voice_out_rx) = mpsc::channel::<Bytes>(64);
        let (voice_in_tx, voice_in_rx) = mpsc::channel::<Bytes>(128);

        let audio_supervisor = AudioSupervisor::start(
            initial_audio,
            initial_peer_prefs,
            audio_backend,
            voice_out_tx,
            voice_in_rx,
            event_tx.clone(),
            on_notify.clone(),
            shutdown_flag.clone(),
        );
        audio_supervisor.on_traffic_masking(traffic_masking);

        let _guard = runtime.enter();
        #[cfg(feature = "test-loopback")]
        if let Some(dir) = loopback {
            crate::net::spawn_network_supervisor_loopback(
                secret_key,
                cmd_rx,
                event_tx,
                on_notify,
                voice_out_rx,
                voice_in_tx,
                audio_supervisor.clone(),
                dir,
            );
        } else {
            spawn_network_supervisor(
                secret_key,
                cmd_rx,
                event_tx,
                on_notify,
                voice_out_rx,
                voice_in_tx,
                audio_supervisor.clone(),
            );
        }
        #[cfg(not(feature = "test-loopback"))]
        spawn_network_supervisor(
            secret_key,
            cmd_rx,
            event_tx,
            on_notify,
            voice_out_rx,
            voice_in_tx,
            audio_supervisor.clone(),
        );

        Ok(Self {
            _runtime: runtime,
            cmd_tx,
            event_rx,
            audio_supervisor,
            local_node_id,
            startup_warning,
            shutdown_flag,
        })
    }

    /// Public EndpointId string for the local persistent Ed25519 identity.
    pub fn local_node_id(&self) -> &str {
        &self.local_node_id
    }

    /// Optional non-fatal startup warning (e.g. keyring fallback notice).
    pub fn startup_warning(&self) -> Option<&str> {
        self.startup_warning.as_deref()
    }

    /// Lightweight command sender clone for external threads (e.g. tray or global hotkeys).
    pub fn command_sender(&self) -> mpsc::Sender<EngineCommand> {
        self.cmd_tx.clone()
    }

    /// Returns a handle to the engine's Tokio runtime so frontends can schedule background
    /// async tasks (such as the GitHub update checker) without an ambient runtime on the UI thread.
    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self._runtime.handle().clone()
    }

    /// Shared shutdown signal for cooperating frontend threads (audio/hotkeys/tray).
    pub fn shutdown_flag(&self) -> Arc<AtomicBool> {
        self.shutdown_flag.clone()
    }

    /// Non-blocking enqueue of an [`EngineCommand`] into the core runtime.
    pub fn send_command(&self, cmd: EngineCommand) -> Result<()> {
        self.cmd_tx
            .try_send(cmd)
            .map_err(|err| anyhow!("failed to enqueue command: {err}"))
    }

    /// Non-blocking poll for the next [`EngineEvent`] emitted by networking or audio.
    pub fn try_recv_event(&self) -> Option<EngineEvent> {
        self.event_rx.try_recv().ok()
    }

    /// Gracefully stops any active room session and signals background audio threads to exit.
    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::SeqCst);
        self.audio_supervisor.on_session_disconnected();
        let _ = self.cmd_tx.try_send(EngineCommand::Disconnect);
    }
}

impl Drop for EkipEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn load_or_create_identity(store: &dyn SecretStore) -> (SecretKey, Option<String>) {
    match store.load_identity_key() {
        Ok(Some(hex)) => {
            if let Some(bytes) = decode_hex_32(&hex) {
                return (SecretKey::from_bytes(&bytes), None);
            }
            warn!("Corrupt identity key returned by SecretStore; generating fresh identity");
        }
        Ok(None) => {}
        Err(err) => {
            warn!("SecretStore load_identity_key failed: {err:#}");
        }
    }

    let fresh = SecretKey::generate();
    let hex = encode_hex_32(&fresh.to_bytes());
    let warning = match store.save_identity_key(&hex) {
        Ok(()) => None,
        Err(err) => {
            warn!("SecretStore save_identity_key failed: {err:#}");
            Some("Could not persist identity key; using ephemeral identity for this session.".into())
        }
    };
    (fresh, warning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::device::NullAudioBackend;
    use crate::net::events::{ChatEntry, SessionState};
    use crate::protocol::auth::generate_room_key;
    use crate::secrets::InMemorySecretStore;
    use std::time::{Duration, Instant};

    #[test]
    fn headless_engine_room_key_chat_and_voice_flow() {
        let host_audio = Arc::new(NullAudioBackend::new());
        let cli_audio = Arc::new(NullAudioBackend::new());
        let host_secrets = Arc::new(InMemorySecretStore::new());
        let cli_secrets = Arc::new(InMemorySecretStore::new());

        let host_engine = EkipEngine::new(
            AudioConfig::default(),
            HashMap::new(),
            false,
            host_secrets.clone(),
            host_audio.clone(),
            Arc::new(|| {}),
        )
        .unwrap();
        let cli_engine = EkipEngine::new(
            AudioConfig::default(),
            HashMap::new(),
            false,
            cli_secrets.clone(),
            cli_audio.clone(),
            Arc::new(|| {}),
        )
        .unwrap();

        // Persistence via SecretStore works cleanly
        assert!(host_secrets.load_identity_key().unwrap().is_some());
        assert_ne!(host_engine.local_node_id(), cli_engine.local_node_id());

        // On-demand mic capture stays CLOSED before entering a room
        assert!(!host_audio.input_capture_open.load(Ordering::Acquire));
        assert!(!cli_audio.input_capture_open.load(Ordering::Acquire));

        let room_key = (*generate_room_key().unwrap()).clone();
        // Verify pure-core Host + Client voice/chat via EkipEngine command/event interface
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            use crate::net::client::{run_client_session, ClientAction, ClientLaunchParams};
            use crate::net::host::{run_host_session, HostAction, HostLaunchParams};
            use crate::protocol::messages::VoiceDatagram;
            use crate::protocol::room_code::format_room_code;
            use tokio_util::sync::CancellationToken;

            let host_sk = SecretKey::from_bytes(
                &decode_hex_32(&host_secrets.load_identity_key().unwrap().unwrap()).unwrap(),
            );
            let cli_sk = SecretKey::from_bytes(
                &decode_hex_32(&cli_secrets.load_identity_key().unwrap().unwrap()).unwrap(),
            );
            let host_id = host_sk.public();
            let (h_ev_tx, mut h_ev_rx) = mpsc::unbounded_channel();
            let (h_act_tx, h_act_rx) = mpsc::channel(16);
            let (h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(16);
            let (h_vin_tx, mut h_vin_rx) = mpsc::channel::<Bytes>(16);
            let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
            let h_cancel = CancellationToken::new();

            tokio::spawn(run_host_session(
                HostLaunchParams {
                    username: "HeadlessHost".into(),
                    room_key: Some(room_key.clone()),
                    custom_relay_url: None,
                    relay_only: false,
                    initial_muted: false,
                    initial_deafened: false,
                    secret_key: host_sk,
                    local_only: true,
                    ready_addr_tx: Some(addr_tx),
                    require_approval: false,
                    trusted_peers: Vec::new(),
                    banned_peers: Vec::new(),
                    migration_seed: None,
                    existing_endpoint: None,
                    voice_pad_sink: None,
                },
                h_act_rx,
                h_vout_rx,
                h_vin_tx,
                move |ev| {
                    let _ = h_ev_tx.send(ev);
                },
                h_cancel.clone(),
            ));

            let host_addr = tokio::time::timeout(Duration::from_secs(5), addr_rx)
                .await
                .unwrap()
                .unwrap();
            let room_code = format_room_code(host_id, None);

            let (c_ev_tx, mut c_ev_rx) = mpsc::unbounded_channel();
            let (c_act_tx, c_act_rx) = mpsc::channel(16);
            let (_c_vout_tx, c_vout_rx) = mpsc::channel::<Bytes>(16);
            let (c_vin_tx, mut c_vin_rx) = mpsc::channel::<Bytes>(16);
            let c_cancel = CancellationToken::new();

            tokio::spawn(run_client_session(
                ClientLaunchParams {
                    username: "HeadlessClient".into(),
                    room_code,
                    room_key: Some(room_key),
                    custom_relay_url: None,
                    relay_only: false,
                    initial_muted: false,
                    initial_deafened: false,
                    secret_key: cli_sk,
                    local_only: true,
                    explicit_addr: Some(host_addr),
                    voice_pad_sink: None,
                },
                c_act_rx,
                c_vout_rx,
                c_vin_tx,
                move |ev| {
                    let _ = c_ev_tx.send(ev);
                },
                c_cancel.clone(),
            ));

            // Wait for client connected
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut connected = false;
            while Instant::now() < deadline {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(50), c_ev_rx.recv()).await
                {
                    if matches!(ev, AppEvent::SessionChanged(SessionState::Connected)) {
                        connected = true;
                        break;
                    }
                }
            }
            assert!(connected, "headless client failed to connect with Room Key");

            // Bidirectional encrypted chat
            h_act_tx
                .send(HostAction::SendChat("headless-hello".into()))
                .await
                .unwrap();
            let got_cli_chat = tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(ev) = c_ev_rx.recv().await {
                    if let AppEvent::ChatReceived(ChatEntry::User { text, .. }) = ev {
                        if text == "headless-hello" {
                            return true;
                        }
                    }
                }
                false
            })
            .await
            .unwrap();
            assert!(got_cli_chat);

            c_act_tx
                .send(ClientAction::SendChat("headless-reply".into()))
                .await
                .unwrap();
            let got_host_chat = tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(ev) = h_ev_rx.recv().await {
                    if let AppEvent::ChatReceived(ChatEntry::User { text, .. }) = ev {
                        if text == "headless-reply" {
                            return true;
                        }
                    }
                }
                false
            })
            .await
            .unwrap();
            assert!(got_host_chat);

            // Encrypted voice frame Host -> Client
            let mut scratch = bytes::BytesMut::new();
            let dg = VoiceDatagram::encode_parts_into(0, 0, 1, 0, b"fake-opus-20ms", &mut scratch)
                .unwrap();
            h_vout_tx.send(dg).await.unwrap();
            let rx_raw = tokio::time::timeout(Duration::from_secs(3), c_vin_rx.recv())
                .await
                .unwrap()
                .unwrap();
            let rx_dg = VoiceDatagram::decode_bytes(rx_raw).unwrap();
            assert_eq!(&rx_dg.opus_data[..], b"fake-opus-20ms");

            // Suppress unused warning on h_vin_rx
            let _ = &mut h_vin_rx;
            c_cancel.cancel();
            h_cancel.cancel();
        });

        // Clean shutdown
        host_engine.shutdown();
        cli_engine.shutdown();
        assert!(host_engine.shutdown_flag().load(Ordering::SeqCst));
    }
}
