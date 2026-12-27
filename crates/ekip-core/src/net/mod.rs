pub mod client;
pub mod endpoint;
pub mod events;
pub mod host;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::Instant;

use bytes::Bytes;
use iroh::SecretKey;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::{AudioConfig, PeerAudioPref};
use crate::net::client::{
    run_client_session, ClientAction, ClientLaunchParams, ClientMigrationPlan, ClientSessionOutcome,
};
use crate::net::events::{AppEvent, SessionState, UiCommand};
use crate::net::host::{run_host_session, HostAction, HostLaunchParams};

pub struct ProcessCpuSampler {
    last_wall: Instant,
    last_proc_100ns: u64,
    num_cpus: f32,
}

impl ProcessCpuSampler {
    pub fn new() -> Self {
        let num_cpus = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(1.0)
            .max(1.0);
        Self {
            last_wall: Instant::now(),
            last_proc_100ns: current_process_cpu_100ns(),
            num_cpus,
        }
    }

    pub fn sample_pct(&mut self) -> f32 {
        let now = Instant::now();
        let wall_100ns = (now - self.last_wall).as_secs_f64() * 10_000_000.0;
        let cur = current_process_cpu_100ns();
        let delta = cur.saturating_sub(self.last_proc_100ns) as f64;
        self.last_wall = now;
        self.last_proc_100ns = cur;
        if wall_100ns <= 1.0 {
            return 0.0;
        }
        ((delta / (wall_100ns * self.num_cpus as f64)) * 100.0).clamp(0.0, 100.0) as f32
    }
}

#[cfg(windows)]
fn current_process_cpu_100ns() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            h_process: isize,
            lp_creation: *mut FileTime,
            lp_exit: *mut FileTime,
            lp_kernel: *mut FileTime,
            lp_user: *mut FileTime,
        ) -> i32;
    }
    let mut c = FileTime::default();
    let mut e = FileTime::default();
    let mut k = FileTime::default();
    let mut u = FileTime::default();
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) == 0 {
            return 0;
        }
    }
    let kt = ((k.high as u64) << 32) | (k.low as u64);
    let ut = ((u.high as u64) << 32) | (u.low as u64);
    kt.saturating_add(ut)
}

#[cfg(not(windows))]
fn current_process_cpu_100ns() -> u64 {
    0
}

/// Optional handle to the audio engine (populated in Milestone 3).
pub trait AudioBackendSink: Send + Sync {
    fn on_audio_config(&self, _cfg: AudioConfig) {}
    fn on_traffic_masking(&self, _enabled: bool) {}
    fn voice_pad_bucket(&self) -> usize { 0 }
    fn on_local_mute_state(&self, _muted: bool, _deafened: bool) {}
    fn on_peer_pref(&self, _endpoint_id: String, _pref: PeerAudioPref) {}
    fn on_ptt_active(&self, _active: bool) {}
    fn on_whisper_target(&self, _target_peer_id: Option<u16>) {}
    fn on_whisper_hotkey_active(&self, _active: bool) {}
    fn on_mouse_whisper_target(&self, _target_peer_id: Option<u16>) {}
    fn on_mic_test(&self, _enabled: bool) {}
    fn on_mic_meter_active(&self, _active: bool) {}
    fn on_play_cue(&self, _cue: crate::net::events::CueKind) {}
    fn on_refresh_devices(&self) {}
    fn on_session_roster(&self, _local_peer_id: u16, _peers: &[(u16, String)]) {}
    fn on_peer_joined(&self, _peer_id: u16, _endpoint_id: String) {}
    fn on_peer_left(&self, _peer_id: u16) {}
    fn on_session_disconnected(&self) {}
}

enum ActiveSession {
    None,
    Host {
        cancel: CancellationToken,
        action_tx: mpsc::Sender<HostAction>,
        handle: tokio::task::JoinHandle<()>,
    },
    Client {
        cancel: CancellationToken,
        action_tx: mpsc::Sender<ClientAction>,
        handle: tokio::task::JoinHandle<()>,
    },
}

#[cfg(feature = "test-loopback")]
pub type LoopbackDirectory =
    Arc<std::sync::Mutex<std::collections::HashMap<String, iroh::EndpointAddr>>>;

/// Spawns the network supervisor loop on the active Tokio runtime.
pub fn spawn_network_supervisor(
    secret_key: SecretKey,
    ui_rx: mpsc::Receiver<UiCommand>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
    voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    audio_sink: std::sync::Arc<dyn AudioBackendSink>,
) {
    spawn_network_supervisor_inner(
        secret_key,
        ui_rx,
        app_tx,
        notify_ui,
        voice_out_rx,
        voice_in_tx,
        audio_sink,
        #[cfg(feature = "test-loopback")]
        None,
    );
}

#[cfg(feature = "test-loopback")]
pub fn spawn_network_supervisor_loopback(
    secret_key: SecretKey,
    ui_rx: mpsc::Receiver<UiCommand>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
    voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    audio_sink: std::sync::Arc<dyn AudioBackendSink>,
    loopback: LoopbackDirectory,
) {
    spawn_network_supervisor_inner(
        secret_key,
        ui_rx,
        app_tx,
        notify_ui,
        voice_out_rx,
        voice_in_tx,
        audio_sink,
        Some(loopback),
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_network_supervisor_inner(
    secret_key: SecretKey,
    mut ui_rx: mpsc::Receiver<UiCommand>,
    app_tx: std_mpsc::Sender<AppEvent>,
    notify_ui: Arc<dyn Fn() + Send + Sync>,
    mut voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    audio_sink: std::sync::Arc<dyn AudioBackendSink>,
    #[cfg(feature = "test-loopback")] loopback: Option<LoopbackDirectory>,
) {
    let emit = move |ev: AppEvent| {
        let _ = app_tx.send(ev);
        (notify_ui)();
    };

    // Route outgoing encoded voice frames to whichever session is active.
    let active_voice_target: std::sync::Arc<tokio::sync::RwLock<Option<mpsc::Sender<Bytes>>>> =
        std::sync::Arc::new(tokio::sync::RwLock::new(None));

    {
        let active_voice_target = active_voice_target.clone();
        tokio::spawn(async move {
            while let Some(frame) = voice_out_rx.recv().await {
                if let Some(tx) = active_voice_target.read().await.as_ref() {
                    let _ = tx.try_send(frame);
                }
            }
        });
    }

    tokio::spawn(async move {
        let mut active = ActiveSession::None;
        let current_gen = Arc::new(AtomicU64::new(0));
        let (promote_tx, mut promote_rx) = mpsc::channel::<(u64, ClientMigrationPlan)>(8);

        loop {
            tokio::select! {
                Some((from_gen, plan)) = promote_rx.recv() => {
                    if current_gen.load(Ordering::Acquire) != from_gen {
                        continue;
                    }
                    let my_gen = current_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    let params = HostLaunchParams {
                        username: plan.username,
                        room_key: None,
                        custom_relay_url: plan.custom_relay_url,
                        relay_only: plan.relay_only,
                        initial_muted: plan.initial_muted,
                        initial_deafened: plan.initial_deafened,
                        secret_key: secret_key.clone(),
                        local_only: plan.local_only,
                        ready_addr_tx: None,
                        require_approval: plan.migration_seed.require_approval,
                        trusted_peers: Vec::new(),
                        banned_peers: Vec::new(),
                        migration_seed: Some(plan.migration_seed),
                        existing_endpoint: plan.existing_endpoint,
                        voice_pad_sink: Some(audio_sink.clone()),
                    };
                    spawn_host_into_active(
                        &mut active,
                        my_gen,
                        params,
                        &active_voice_target,
                        &current_gen,
                        &voice_in_tx,
                        &audio_sink,
                        &emit,
                    )
                    .await;
                }
                maybe_cmd = ui_rx.recv() => {
                    let Some(cmd) = maybe_cmd else { break; };
            match cmd {
                UiCommand::StartHost {
                    username,
                    room_key,
                    custom_relay_url,
                    relay_only,
                    muted,
                    deafened,
                    require_approval,
                    trusted_peers,
                    banned_peers,
                } => {
                    let my_gen = current_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    #[cfg(feature = "test-loopback")]
                    let (local_only, ready_addr_tx) = if let Some(dir) = loopback.clone() {
                        let (tx, rx) = tokio::sync::oneshot::channel::<iroh::EndpointAddr>();
                        let dir_ref = dir;
                        tokio::spawn(async move {
                            if let Ok(addr) = rx.await {
                                if let Ok(mut map) = dir_ref.lock() {
                                    map.insert(addr.id.to_string(), addr);
                                }
                            }
                        });
                        (true, Some(tx))
                    } else {
                        (false, None)
                    };
                    #[cfg(not(feature = "test-loopback"))]
                    let (local_only, ready_addr_tx) = (false, None);
                    let params = HostLaunchParams {
                        username,
                        room_key,
                        custom_relay_url,
                        relay_only,
                        initial_muted: muted,
                        initial_deafened: deafened,
                        secret_key: secret_key.clone(),
                        local_only,
                        ready_addr_tx,
                        require_approval,
                        trusted_peers,
                        banned_peers,
                        migration_seed: None,
                        existing_endpoint: None,
                        voice_pad_sink: Some(audio_sink.clone()),
                    };
                    spawn_host_into_active(
                        &mut active,
                        my_gen,
                        params,
                        &active_voice_target,
                        &current_gen,
                        &voice_in_tx,
                        &audio_sink,
                        &emit,
                    )
                    .await;
                }
                UiCommand::JoinRoom {
                    username,
                    room_code,
                    room_key,
                    custom_relay_url,
                    relay_only,
                    muted,
                    deafened,
                } => {
                    let my_gen = current_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    stop_active(&mut active, &active_voice_target).await;

                    let cancel = CancellationToken::new();
                    let (action_tx, action_rx) = mpsc::channel::<ClientAction>(64);
                    let (v_tx, v_rx) = mpsc::channel::<Bytes>(64);
                    *active_voice_target.write().await = Some(v_tx);

                    audio_sink.on_local_mute_state(muted, deafened);

                    let emit_clone = emit.clone();
                    let sink_clone = audio_sink.clone();
                    let sk = secret_key.clone();
                    let cancel_clone = cancel.clone();
                    let vin_tx = voice_in_tx.clone();
                    let gen_ref = current_gen.clone();
                    let prom_tx = promote_tx.clone();
                    #[cfg(feature = "test-loopback")]
                    let lb_opt = loopback.clone();

                    let handle = tokio::spawn(async move {
                        #[cfg(feature = "test-loopback")]
                        let (local_only, explicit_addr) = if let Some(dir) = lb_opt {
                            let target_id = crate::protocol::room_code::parse_room_code(&room_code)
                                .ok()
                                .map(|p| p.endpoint_id.to_string());
                            let mut found = None;
                            if let Some(id_str) = target_id {
                                let deadline =
                                    std::time::Instant::now() + std::time::Duration::from_secs(3);
                                loop {
                                    if cancel_clone.is_cancelled() {
                                        break;
                                    }
                                    if let Ok(map) = dir.lock() {
                                        if let Some(addr) = map.get(&id_str) {
                                            found = Some(addr.clone());
                                            break;
                                        }
                                    }
                                    if std::time::Instant::now() >= deadline {
                                        break;
                                    }
                                    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                                }
                            }
                            (true, found)
                        } else {
                            (false, None)
                        };
                        #[cfg(not(feature = "test-loopback"))]
                        let (local_only, explicit_addr) = (false, None);
                        let outcome = run_client_session(
                            ClientLaunchParams {
                                username,
                                room_code,
                                room_key,
                                custom_relay_url,
                                relay_only,
                                initial_muted: muted,
                                initial_deafened: deafened,
                                secret_key: sk,
                                local_only,
                                explicit_addr,
                                voice_pad_sink: Some(sink_clone.clone()),
                            },
                            action_rx,
                            v_rx,
                            vin_tx,
                            move |ev| {
                                if gen_ref.load(Ordering::Acquire) != my_gen {
                                    return;
                                }
                                forward_roster_to_audio(&ev, sink_clone.as_ref());
                                emit_clone(ev);
                            },
                            cancel_clone,
                        )
                        .await;
                        if let ClientSessionOutcome::PromoteToHost(plan) = outcome {
                            let _ = prom_tx.send((my_gen, plan)).await;
                        }
                    });

                    active = ActiveSession::Client {
                        cancel,
                        action_tx,
                        handle,
                    };
                }
                UiCommand::Disconnect => {
                    current_gen.fetch_add(1, Ordering::SeqCst);
                    #[cfg(feature = "test-loopback")]
                    if let Some(dir) = &loopback {
                        if let Ok(mut map) = dir.lock() {
                            map.remove(&secret_key.public().to_string());
                        }
                    }
                    audio_sink.on_session_disconnected();
                    stop_active(&mut active, &active_voice_target).await;
                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                }
                UiCommand::SendChat { text } => match &active {
                    ActiveSession::Host { action_tx, .. } => {
                        let _ = action_tx.try_send(HostAction::SendChat(text));
                    }
                    ActiveSession::Client { action_tx, .. } => {
                        let _ = action_tx.try_send(ClientAction::SendChat(text));
                    }
                    ActiveSession::None => {}
                },
                UiCommand::UpdateLocalMuteState { muted, deafened } => {
                    audio_sink.on_local_mute_state(muted, deafened);
                    match &active {
                        ActiveSession::Host { action_tx, .. } => {
                            let _ = action_tx
                                .try_send(HostAction::UpdateLocalMuteState { muted, deafened });
                        }
                        ActiveSession::Client { action_tx, .. } => {
                            let _ = action_tx
                                .try_send(ClientAction::UpdateLocalMuteState { muted, deafened });
                        }
                        ActiveSession::None => {}
                    }
                }
                UiCommand::UpdateAudioConfig { audio } => {
                    audio_sink.on_audio_config(audio);
                }
                UiCommand::UpdateTrafficMasking(enabled) => {
                    audio_sink.on_traffic_masking(enabled);
                }
                UiCommand::UpdatePeerPref { endpoint_id, pref } => {
                    audio_sink.on_peer_pref(endpoint_id, pref);
                }
                UiCommand::SetPushToTalkActive { active: ptt } => {
                    audio_sink.on_ptt_active(ptt);
                }
                UiCommand::SetWhisperTarget { target_peer_id } => {
                    audio_sink.on_whisper_target(target_peer_id);
                }
                UiCommand::SetWhisperHotkeyActive { active: w_act } => {
                    audio_sink.on_whisper_hotkey_active(w_act);
                }
                UiCommand::SetMouseWhisperTarget { target_peer_id } => {
                    audio_sink.on_mouse_whisper_target(target_peer_id);
                }
                UiCommand::SetMicTest { enabled } => {
                    audio_sink.on_mic_test(enabled);
                }
                UiCommand::SetMicMeterActive(active) => {
                    audio_sink.on_mic_meter_active(active);
                }
                UiCommand::SendAttachment {
                    transfer_id,
                    file_name,
                    mime_type,
                    kind,
                    bytes,
                } => match &active {
                    ActiveSession::Host { action_tx, .. } => {
                        let _ = action_tx.try_send(HostAction::SendAttachment {
                            transfer_id,
                            file_name,
                            mime_type,
                            kind,
                            bytes,
                        });
                    }
                    ActiveSession::Client { action_tx, .. } => {
                        let _ = action_tx.try_send(ClientAction::SendAttachment {
                            transfer_id,
                            file_name,
                            mime_type,
                            kind,
                            bytes,
                        });
                    }
                    ActiveSession::None => {}
                },
                UiCommand::PlayCue(cue) => {
                    audio_sink.on_play_cue(cue);
                }
                UiCommand::RefreshDevices => {
                    audio_sink.on_refresh_devices();
                }
                UiCommand::KickPeer { peer_id } => {
                    if let ActiveSession::Host { action_tx, .. } = &active {
                        let _ = action_tx.try_send(HostAction::KickPeer(peer_id));
                    }
                }
                UiCommand::UpdateAccessLists {
                    trusted_peers,
                    banned_peers,
                } => {
                    if let ActiveSession::Host { action_tx, .. } = &active {
                        let _ = action_tx.try_send(HostAction::UpdateAccessLists {
                            trusted: trusted_peers,
                            banned: banned_peers,
                        });
                    }
                }
                UiCommand::DeleteMessage { msg_id } => match &active {
                    ActiveSession::Host { action_tx, .. } => {
                        let _ = action_tx.try_send(HostAction::DeleteMessage { msg_id });
                    }
                    ActiveSession::Client { action_tx, .. } => {
                        let _ = action_tx.try_send(ClientAction::DeleteMessage { msg_id });
                    }
                    ActiveSession::None => {}
                },
                UiCommand::RespondJoinRequest {
                    request_id,
                    decision,
                } => {
                    if let ActiveSession::Host { action_tx, .. } = &active {
                        let _ = action_tx.try_send(HostAction::RespondJoinRequest {
                            request_id,
                            decision,
                        });
                    }
                }
                UiCommand::SetRoomLocked { locked } => {
                    if let ActiveSession::Host { action_tx, .. } = &active {
                        let _ = action_tx.try_send(HostAction::SetRoomLocked(locked));
                    }
                }
                UiCommand::SetRequireApproval { enabled } => {
                    if let ActiveSession::Host { action_tx, .. } = &active {
                        let _ = action_tx.try_send(HostAction::SetRequireApproval(enabled));
                    }
                }
                UiCommand::RetryReconnect => {
                    if let ActiveSession::Client { action_tx, .. } = &active {
                        let _ = action_tx.try_send(ClientAction::RetryConnect);
                    }
                }
            }
                }
            }
        }
    });
}

fn forward_roster_to_audio(ev: &AppEvent, sink: &dyn AudioBackendSink) {
    match ev {
        AppEvent::RosterReplaced {
            local_peer_id,
            peers,
        } => {
            let list: Vec<(u16, String)> = peers
                .iter()
                .map(|p| (p.peer_id, p.endpoint_id.clone()))
                .collect();
            sink.on_session_roster(*local_peer_id, &list);
        }
        AppEvent::PeerJoined(p) => {
            sink.on_peer_joined(p.peer_id, p.endpoint_id.clone());
        }
        AppEvent::PeerLeft { peer_id, .. } => {
            sink.on_peer_left(*peer_id);
        }
        AppEvent::SessionChanged(SessionState::Disconnected) => {
            sink.on_session_disconnected();
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn spawn_host_into_active<F>(
    active: &mut ActiveSession,
    my_gen: u64,
    params: HostLaunchParams,
    active_voice_target: &Arc<tokio::sync::RwLock<Option<mpsc::Sender<Bytes>>>>,
    current_gen: &Arc<AtomicU64>,
    voice_in_tx: &mpsc::Sender<Bytes>,
    audio_sink: &Arc<dyn AudioBackendSink>,
    emit: &F,
) where
    F: Fn(AppEvent) + Send + Sync + Clone + 'static,
{
    let emit_clone = emit.clone();
    let sink_clone = audio_sink.clone();
    let vin_tx = voice_in_tx.clone();
    let gen_ref = current_gen.clone();
    let muted = params.initial_muted;
    let deafened = params.initial_deafened;

    stop_active(active, active_voice_target).await;

    let cancel = CancellationToken::new();
    let (action_tx, action_rx) = mpsc::channel::<HostAction>(64);
    let (v_tx, v_rx) = mpsc::channel::<Bytes>(64);
    *active_voice_target.write().await = Some(v_tx);

    sink_clone.on_local_mute_state(muted, deafened);

    let cancel_clone = cancel.clone();
    let handle = tokio::spawn(async move {
        run_host_session(
            params,
            action_rx,
            v_rx,
            vin_tx,
            move |ev| {
                if gen_ref.load(Ordering::Acquire) != my_gen {
                    return;
                }
                forward_roster_to_audio(&ev, sink_clone.as_ref());
                emit_clone(ev);
            },
            cancel_clone,
        )
        .await;
    });

    *active = ActiveSession::Host {
        cancel,
        action_tx,
        handle,
    };
}

async fn stop_active(
    active: &mut ActiveSession,
    voice_target: &tokio::sync::RwLock<Option<mpsc::Sender<Bytes>>>,
) {
    *voice_target.write().await = None;
    match std::mem::replace(active, ActiveSession::None) {
        ActiveSession::None => {}
        ActiveSession::Host { cancel, mut handle, .. }
        | ActiveSession::Client { cancel, mut handle, .. } => {
            cancel.cancel();
            tokio::select! {
                _ = &mut handle => {}
                _ = tokio::time::sleep(std::time::Duration::from_millis(450)) => {
                    handle.abort();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::messages::{VoiceDatagram, FLAG_END_OF_TALKSPURT};

    #[tokio::test]
    async fn host_and_two_clients_auth_chat_mute_and_sfu_forwarding() {
        use std::time::Duration;
        let room_key = crate::protocol::auth::generate_room_key().unwrap().to_string();
        let wrong_key = crate::protocol::auth::generate_room_key().unwrap().to_string();
        let host_sk = SecretKey::generate();
        let c1_sk = SecretKey::generate();
        let c2_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_host_vout_tx, host_vout_rx) = mpsc::channel::<Bytes>(32);
        let (host_vin_tx, mut host_vin_rx) = mpsc::channel::<Bytes>(32);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        let h_cancel = host_cancel.clone();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "HostPlayer".into(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            host_vout_rx,
            host_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            h_cancel,
        ));

        let host_addr = tokio::time::timeout(Duration::from_secs(5), addr_rx)
            .await
            .expect("host bind timeout")
            .expect("host addr");

        // 1. Test wrong Room Key rejection first
        let (bad_ev_tx, mut bad_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_bad_act_tx, bad_act_rx) = mpsc::channel(8);
        let (_bad_vout_tx, bad_vout_rx) = mpsc::channel(8);
        let (bad_vin_tx, _bad_vin_rx) = mpsc::channel(8);
        let bad_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Intruder".into(),
                room_code: String::new(),
                room_key: Some(wrong_key),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: SecretKey::generate(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            bad_act_rx,
            bad_vout_rx,
            bad_vin_tx,
            move |ev| {
                let _ = bad_ev_tx.send(ev);
            },
            bad_cancel.clone(),
        ));

        let rejected = tokio::time::timeout(Duration::from_secs(12), async {
            while let Some(ev) = bad_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("channel closed without AuthRejected");
        })
        .await
        .expect("auth rejection timeout");
        assert!(rejected.contains("Invalid Room Key"));

        // 2. Connect Client 1 (not deafened) and Client 2 (initially deafened)
        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (c1_act_tx, c1_act_rx) = mpsc::channel(32);
        let (c1_vout_tx, c1_vout_rx) = mpsc::channel(32);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel(32);
        let c1_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            c1_cancel.clone(),
        ));

        let c1_roster = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if let AppEvent::RosterReplaced { peers, .. } = ev {
                    return peers;
                }
            }
            panic!("c1 no roster");
        })
        .await
        .expect("c1 join timeout");
        assert!(c1_roster.iter().any(|p| p.endpoint_id == c1_sk.public().to_string()));

        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (c2_act_tx, c2_act_rx) = mpsc::channel(32);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel(32);
        let (c2_vin_tx, mut c2_vin_rx) = mpsc::channel(32);
        let c2_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: true,
                initial_deafened: true,
                secret_key: c2_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));

        let c2_roster = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::RosterReplaced { peers, .. } = ev {
                    return peers;
                }
            }
            panic!("c2 no roster");
        })
        .await
        .expect("c2 join timeout");
        assert_eq!(c2_roster.len(), 3);
        let c2_peer_id = c2_roster
            .iter()
            .find(|p| p.endpoint_id == c2_sk.public().to_string())
            .unwrap()
            .peer_id;

        // 3. Test Chat broadcast from Client 1 -> Host & Client 2
        c1_act_tx
            .send(ClientAction::SendChat("Hello Ekip!".into()))
            .await
            .unwrap();
        let got_chat_c2 = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::ChatReceived(crate::net::events::ChatEntry::User { text, .. }) =
                    ev
                {
                    return text;
                }
            }
            panic!("c2 no chat");
        })
        .await
        .expect("chat broadcast timeout");
        assert_eq!(got_chat_c2, "Hello Ekip!");

        // 4. Voice forwarding: Client 1 sends datagram -> Host receives stamped sender_id, Client 2 (deafened) does NOT!
        let dg = VoiceDatagram {
            sender_id: 0,
            target_peer_id: 0,
            audio_seq: 99,
            flags: FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::from_static(b"opus"),
        }
        .encode()
        .unwrap();
        c1_vout_tx.send(dg.clone()).await.unwrap();

        let host_got = tokio::time::timeout(Duration::from_secs(3), host_vin_rx.recv())
            .await
            .expect("host voice timeout")
            .expect("host voice bytes");
        let parsed = VoiceDatagram::decode(&host_got).unwrap();
        assert!(parsed.sender_id >= 2);
        assert_eq!(parsed.audio_seq, 99);

        // Client 2 is deafened so must receive 0 voice datagrams
        assert!(
            tokio::time::timeout(Duration::from_millis(250), c2_vin_rx.recv())
                .await
                .is_err()
        );

        // 5. Undeafen Client 2, verify state sync and voice forwarding now reaches Client 2
        c2_act_tx
            .send(ClientAction::UpdateLocalMuteState {
                muted: false,
                deafened: false,
            })
            .await
            .unwrap();

        let state_synced = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::PeerStateUpdated {
                    muted: false,
                    deafened: false,
                    ..
                } = ev
                {
                    return true;
                }
            }
            false
        })
        .await
        .expect("state sync timeout");
        assert!(state_synced);

        let dg2 = VoiceDatagram {
            sender_id: 0,
            target_peer_id: 0,
            audio_seq: 100,
            flags: 0,
            opus_data: Bytes::from_static(b"opus2"),
        }
        .encode()
        .unwrap();
        c1_vout_tx.send(dg2).await.unwrap();

        let c2_got = tokio::time::timeout(Duration::from_secs(3), c2_vin_rx.recv())
            .await
            .expect("c2 voice timeout")
            .expect("c2 voice bytes");
        let parsed2 = VoiceDatagram::decode(&c2_got).unwrap();
        assert_eq!(parsed2.audio_seq, 100);

        // 6. Room Key mode ALWAYS requires the 256-bit Room Key even for previously trusted peers
        c1_cancel.cancel();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (c1_nokey_tx, mut c1_nokey_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c1_nk_act_tx, c1_nk_act_rx) = mpsc::channel(16);
        let (_c1_nk_vout_tx, c1_nk_vout_rx) = mpsc::channel(16);
        let (c1_nk_vin_tx, _c1_nk_vin_rx) = mpsc::channel(16);
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_nk_act_rx,
            c1_nk_vout_rx,
            c1_nk_vin_tx,
            move |ev| {
                let _ = c1_nokey_tx.send(ev);
            },
            CancellationToken::new(),
        ));
        let nk_reject = tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = c1_nokey_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("trusted peer without Room Key must be rejected");
        })
        .await
        .expect("missing key rejection timeout");
        assert!(nk_reject.contains("256-bit Room Key"));

        // Reconnect with the valid 256-bit Room Key succeeds cleanly
        let (c1_re_ev_tx, mut c1_re_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c1_re_act_tx, c1_re_act_rx) = mpsc::channel(16);
        let (_c1_re_vout_tx, c1_re_vout_rx) = mpsc::channel(16);
        let (c1_re_vin_tx, _c1_re_vin_rx) = mpsc::channel(16);
        let c1_re_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_re_act_rx,
            c1_re_vout_rx,
            c1_re_vin_tx,
            move |ev| {
                let _ = c1_re_ev_tx.send(ev);
            },
            c1_re_cancel.clone(),
        ));

        let rejoined = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = c1_re_ev_rx.recv().await {
                if let AppEvent::RosterReplaced { .. } = ev {
                    return true;
                }
            }
            false
        })
        .await
        .expect("room key rejoin timeout");
        assert!(rejoined);

        // 7. Test Host Kick/Ban: Host kicks Client 2 -> Client 2 gets removed & cannot rejoin even with Room Key!
        host_act_tx.send(HostAction::KickPeer(c2_peer_id)).await.unwrap();
        let kicked_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("c2 did not receive kick rejection");
        })
        .await
        .expect("kick timeout");
        assert_eq!(kicked_reason, "You were removed by the host");

        // Verify banned Client 2 is immediately rejected even with the valid Room Key
        let (ban_ev_tx, mut ban_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_ban_act_tx, ban_act_rx) = mpsc::channel(8);
        let (_ban_vout_tx, ban_vout_rx) = mpsc::channel(8);
        let (ban_vin_tx, _ban_vin_rx) = mpsc::channel(8);
        let ban_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: Some(room_key),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c2_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            ban_act_rx,
            ban_vout_rx,
            ban_vin_tx,
            move |ev| {
                let _ = ban_ev_tx.send(ev);
            },
            ban_cancel.clone(),
        ));

        let ban_reject = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = ban_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("banned c2 was not rejected");
        })
        .await
        .expect("ban reject timeout");
        assert_eq!(ban_reject, "You were removed by the host");

        c1_re_cancel.cancel();
        c2_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn dedicated_uni_quic_file_transfer_and_size_limit() {
        use std::time::Duration;
        use crate::net::events::AttachmentKind;

        let host_sk = SecretKey::generate();
        let c1_sk = SecretKey::generate();
        let c2_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (c1_act_tx, c1_act_rx) = mpsc::channel(32);
        let (_c1_vout_tx, c1_vout_rx) = mpsc::channel(8);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel(8);
        let c1_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            c1_cancel.clone(),
        ));

        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c2_act_tx, c2_act_rx) = mpsc::channel(32);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel(8);
        let (c2_vin_tx, _c2_vin_rx) = mpsc::channel(8);
        let c2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c2_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));

        for rx in [&mut c1_ev_rx, &mut c2_ev_rx] {
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(ev) = rx.recv().await {
                    if matches!(ev, AppEvent::RosterReplaced { .. }) {
                        return;
                    }
                }
            })
            .await
            .expect("client roster join timeout");
        }

        // Alice sends a valid PNG header image + 128 KB file payload via dedicated uni stream -> Host + Bob receive them
        let png_bytes: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
            0x00, 0x00, 0x00, 0x04, // width = 4
            0x00, 0x00, 0x00, 0x04, // height = 4
            0x08, 0x06, 0x00, 0x00, 0x00,
            0xA9, 0xF1, 0x9E, 0x7E,
        ];
        c1_act_tx
            .send(ClientAction::SendAttachment {
                transfer_id: 777,
                file_name: "shot.png".into(),
                mime_type: "image/png".into(),
                kind: AttachmentKind::Image,
                bytes: png_bytes.clone(),
            })
            .await
            .unwrap();

        let host_img = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::AttachmentCompleted { transfer_id, bytes, file_name, .. } = ev {
                    if transfer_id == 777 {
                        return (file_name, bytes);
                    }
                }
            }
            panic!("host missed image attachment");
        })
        .await
        .unwrap();
        assert_eq!(host_img.0, "shot.png");
        assert_eq!(host_img.1, png_bytes);

        // Respect per-peer 1s upload cooldown before sending a second attachment from Alice
        tokio::time::sleep(Duration::from_millis(1100)).await;

        let payload = vec![0xABu8; 128 * 1024];
        c1_act_tx
            .send(ClientAction::SendAttachment {
                transfer_id: 778,
                file_name: "blob.bin".into(),
                mime_type: "application/octet-stream".into(),
                kind: AttachmentKind::File,
                bytes: payload.clone(),
            })
            .await
            .unwrap();

        let host_got = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::AttachmentCompleted { transfer_id, bytes, file_name, .. } = ev {
                    if transfer_id == 778 {
                        return (file_name, bytes);
                    }
                }
            }
            panic!("host missed attachment");
        })
        .await
        .unwrap();
        assert_eq!(host_got.0, "blob.bin");
        assert_eq!(host_got.1, payload);

        let bob_got = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::AttachmentCompleted { transfer_id, bytes, sender_name, .. } = ev {
                    if transfer_id == 778 {
                        return (sender_name, bytes);
                    }
                }
            }
            panic!("bob missed relayed attachment");
        })
        .await
        .unwrap();
        assert_eq!(bob_got.0, "Alice");
        assert_eq!(bob_got.1, payload);

        // Host rejects oversized > 50 MB attachment locally without OOM
        host_act_tx
            .send(HostAction::SendAttachment {
                transfer_id: 888,
                file_name: "huge.bin".into(),
                mime_type: "application/octet-stream".into(),
                kind: AttachmentKind::File,
                bytes: vec![0u8; (crate::protocol::file_transfer::MAX_FILE_TRANSFER_BYTES + 1) as usize],
            })
            .await
            .unwrap();

        let rejected = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::AttachmentFailed { transfer_id, .. } = ev {
                    if transfer_id == 888 {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(rejected);

        c1_cancel.cancel();
        c2_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn delete_chat_message_authorization_and_broadcast() {
        use std::time::Duration;
        use crate::net::events::{AttachmentKind, ChatEntry};

        let host_sk = SecretKey::generate();
        let c1_sk = SecretKey::generate();
        let c2_sk = SecretKey::generate();
        let alice_node_id = c1_sk.public().to_string();
        let bob_node_id = c2_sk.public().to_string();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (c1_act_tx, c1_act_rx) = mpsc::channel(32);
        let (_c1_vout_tx, c1_vout_rx) = mpsc::channel(8);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel(8);
        let c1_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            c1_cancel.clone(),
        ));

        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (c2_act_tx, c2_act_rx) = mpsc::channel(32);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel(8);
        let (c2_vin_tx, _c2_vin_rx) = mpsc::channel(8);
        let c2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c2_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));

        for rx in [&mut c1_ev_rx, &mut c2_ev_rx] {
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(ev) = rx.recv().await {
                    if matches!(ev, AppEvent::RosterReplaced { .. }) {
                        return;
                    }
                }
            })
            .await
            .expect("client roster join timeout");
        }

        // Alice sends a text message; verify msg_id + verified sender_node_id on Bob
        c1_act_tx
            .send(ClientAction::SendChat("Alice msg".into()))
            .await
            .unwrap();
        let alice_msg_id = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::ChatReceived(ChatEntry::User {
                    msg_id,
                    sender_node_id,
                    text,
                    ..
                }) = ev
                {
                    if text == "Alice msg" {
                        assert_eq!(sender_node_id, alice_node_id);
                        return msg_id;
                    }
                }
            }
            panic!("missing alice msg");
        })
        .await
        .unwrap();

        // Bob is NOT owner and NOT host -> delete must be ignored
        c2_act_tx
            .send(ClientAction::DeleteMessage { msg_id: alice_msg_id })
            .await
            .unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(250), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if matches!(ev, AppEvent::MessageDeleted { .. }) {
                    return true;
                }
            }
            false
        })
        .await
        .is_err());

        // Alice deletes her own message -> Host & Bob receive MessageDeleted
        c1_act_tx
            .send(ClientAction::DeleteMessage { msg_id: alice_msg_id })
            .await
            .unwrap();
        for rx in [&mut host_ev_rx, &mut c1_ev_rx, &mut c2_ev_rx] {
            let deleted = tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(ev) = rx.recv().await {
                    if let AppEvent::MessageDeleted { msg_id } = ev {
                        if msg_id == alice_msg_id {
                            return true;
                        }
                    }
                }
                false
            })
            .await
            .unwrap();
            assert!(deleted);
        }

        // Bob sends an attachment -> Host can delete it too
        let bob_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
            0x00, 0x00, 0x00, 0x02, // width = 2
            0x00, 0x00, 0x00, 0x02, // height = 2
            0x08, 0x06, 0x00, 0x00, 0x00,
            0x72, 0xB6, 0x0D, 0x24,
        ];
        c2_act_tx
            .send(ClientAction::SendAttachment {
                transfer_id: 9001,
                file_name: "pic.png".into(),
                mime_type: "image/png".into(),
                kind: AttachmentKind::Image,
                bytes: bob_png,
            })
            .await
            .unwrap();
        let got_att_owner = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if let AppEvent::AttachmentCompleted {
                    transfer_id,
                    sender_node_id,
                    ..
                } = ev
                {
                    if transfer_id == 9001 {
                        return sender_node_id;
                    }
                }
            }
            panic!("missing bob attachment");
        })
        .await
        .unwrap();
        assert_eq!(got_att_owner, bob_node_id);

        host_act_tx
            .send(HostAction::DeleteMessage { msg_id: 9001 })
            .await
            .unwrap();
        let bob_deleted = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::MessageDeleted { msg_id: 9001 } = ev {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(bob_deleted);

        c1_cancel.cancel();
        c2_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn passwordless_room_knock_accept_reject_and_trust() {
        use std::time::Duration;
        use crate::net::events::KnockDecision;

        let host_sk = SecretKey::generate();
        let dave_sk = SecretKey::generate();
        let eve_sk = SecretKey::generate();
        let frank_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None, // Passwordless room!
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: host_sk,
                local_only: true,
                ready_addr_tx: Some(addr_tx),
                require_approval: true,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: None,
                existing_endpoint: None,
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        // 1. Dave knocks -> waits for approval -> rejected
        let (dave_ev_tx, mut dave_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_dave_act_tx, dave_act_rx) = mpsc::channel(8);
        let (_dave_vout_tx, dave_vout_rx) = mpsc::channel(8);
        let (dave_vin_tx, _dave_vin_rx) = mpsc::channel(8);
        let dave_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Dave".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: dave_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            dave_act_rx,
            dave_vout_rx,
            dave_vin_tx,
            move |ev| {
                let _ = dave_ev_tx.send(ev);
            },
            dave_cancel.clone(),
        ));

        let dave_req_id = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::JoinRequestReceived {
                    request_id,
                    username,
                    ..
                } = ev
                {
                    if username == "Dave" {
                        return request_id;
                    }
                }
            }
            panic!("host missed Dave knock");
        })
        .await
        .unwrap();

        let dave_waiting = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = dave_ev_rx.recv().await {
                if matches!(ev, AppEvent::SessionChanged(SessionState::WaitingForApproval)) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(dave_waiting);

        // Host chat before approval must NOT reach Dave
        host_act_tx
            .send(HostAction::SendChat("Host private before accept".into()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;

        host_act_tx
            .send(HostAction::RespondJoinRequest {
                request_id: dave_req_id,
                decision: KnockDecision::Reject,
            })
            .await
            .unwrap();

        let dave_declined = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = dave_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
                if matches!(ev, AppEvent::ChatReceived(_)) {
                    panic!("rejected pending peer received chat!");
                }
            }
            panic!("dave missed decline");
        })
        .await
        .unwrap();
        assert_eq!(dave_declined, "Join request declined");

        // 2. Eve knocks -> Accept & Trust -> disconnects -> rejoins directly without knock!
        let (eve_ev_tx, mut eve_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_eve_act_tx, eve_act_rx) = mpsc::channel(8);
        let (_eve_vout_tx, eve_vout_rx) = mpsc::channel(8);
        let (eve_vin_tx, _eve_vin_rx) = mpsc::channel(8);
        let eve_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Eve".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: eve_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            eve_act_rx,
            eve_vout_rx,
            eve_vin_tx,
            move |ev| {
                let _ = eve_ev_tx.send(ev);
            },
            eve_cancel.clone(),
        ));

        let eve_req_id = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::JoinRequestReceived {
                    request_id,
                    username,
                    ..
                } = ev
                {
                    if username == "Eve" {
                        return request_id;
                    }
                }
            }
            panic!("host missed Eve knock");
        })
        .await
        .unwrap();

        host_act_tx
            .send(HostAction::RespondJoinRequest {
                request_id: eve_req_id,
                decision: KnockDecision::AcceptAndTrust,
            })
            .await
            .unwrap();

        let eve_joined = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = eve_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(eve_joined);

        eve_cancel.cancel();
        tokio::time::sleep(Duration::from_millis(120)).await;

        let (eve2_ev_tx, mut eve2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_eve2_act_tx, eve2_act_rx) = mpsc::channel(8);
        let (_eve2_vout_tx, eve2_vout_rx) = mpsc::channel(8);
        let (eve2_vin_tx, _eve2_vin_rx) = mpsc::channel(8);
        let eve2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Eve".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: eve_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            eve2_act_rx,
            eve2_vout_rx,
            eve2_vin_tx,
            move |ev| {
                let _ = eve2_ev_tx.send(ev);
            },
            eve2_cancel.clone(),
        ));

        let eve_auto_rejoined = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = eve2_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(eve_auto_rejoined);

        // 3. Frank knocks -> Accept once (no trust) -> enters room
        let (frank_ev_tx, mut frank_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_frank_act_tx, frank_act_rx) = mpsc::channel(8);
        let (_frank_vout_tx, frank_vout_rx) = mpsc::channel(8);
        let (frank_vin_tx, _frank_vin_rx) = mpsc::channel(8);
        let frank_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Frank".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: frank_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            frank_act_rx,
            frank_vout_rx,
            frank_vin_tx,
            move |ev| {
                let _ = frank_ev_tx.send(ev);
            },
            frank_cancel.clone(),
        ));

        let frank_req_id = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::JoinRequestReceived {
                    request_id,
                    username,
                    ..
                } = ev
                {
                    if username == "Frank" {
                        return request_id;
                    }
                }
            }
            panic!("host missed Frank knock");
        })
        .await
        .unwrap();

        host_act_tx
            .send(HostAction::RespondJoinRequest {
                request_id: frank_req_id,
                decision: KnockDecision::Accept,
            })
            .await
            .unwrap();

        let frank_joined = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = frank_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(frank_joined);

        dave_cancel.cancel();
        eve2_cancel.cancel();
        frank_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn host_send_chat_with_zero_and_multiple_peers_never_blocks() {
        use std::time::Duration;
        use crate::net::events::ChatEntry;

        let host_sk = SecretKey::generate();
        let host_node_id = host_sk.public().to_string();
        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = tokio::time::timeout(Duration::from_secs(5), addr_rx)
            .await
            .unwrap()
            .unwrap();

        // 1. Host sends English & Persian messages with 0 connected peers
        for msg_text in ["hello solo", "سلام چخبر"] {
            host_act_tx
                .try_send(HostAction::SendChat(msg_text.into()))
                .unwrap();
            let got = tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(ev) = host_ev_rx.recv().await {
                    if let AppEvent::ChatReceived(ChatEntry::User {
                        sender_node_id,
                        text,
                        ..
                    }) = ev
                    {
                        if text == msg_text {
                            return sender_node_id;
                        }
                    }
                }
                panic!("missing solo host chat");
            })
            .await
            .unwrap();
            assert_eq!(got, host_node_id);
        }

        // 2. Connect a peer and verify Host Send reaches both Host and Peer cleanly
        let c1_sk = SecretKey::generate();
        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c1_act_tx, c1_act_rx) = mpsc::channel(16);
        let (_c1_vout_tx, c1_vout_rx) = mpsc::channel(8);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel(8);
        let c1_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "PeerOne".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            c1_cancel.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .unwrap();

        host_act_tx
            .try_send(HostAction::SendChat("hello peer".into()))
            .unwrap();
        let peer_got = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if let AppEvent::ChatReceived(crate::net::events::ChatEntry::User { text, .. }) = ev {
                    if text == "hello peer" {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(peer_got);

        c1_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn security_lock_room_safety_code_and_kick_rekey() {
        use std::time::Duration;

        let host_sk = SecretKey::generate();
        let c1_sk = SecretKey::generate();
        let c2_sk = SecretKey::generate();
        let c3_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        let rk_sec = crate::protocol::auth::generate_room_key().unwrap().to_string();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: Some(rk_sec.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();
        let host_safety_1 = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::SafetyCodeUpdated(Some(code)) = ev {
                    return code;
                }
            }
            panic!("host missing safety code");
        })
        .await
        .unwrap();

        // Connect Client 1 and verify matching safety code
        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c1_act_tx, c1_act_rx) = mpsc::channel(16);
        let (_c1_vout_tx, c1_vout_rx) = mpsc::channel(8);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel(8);
        let c1_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: Some(rk_sec.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c1_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            c1_cancel.clone(),
        ));

        let mut c1_safety_1 = None;
        let mut c1_joined = false;
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                match ev {
                    AppEvent::SafetyCodeUpdated(Some(code)) => c1_safety_1 = Some(code),
                    AppEvent::RosterReplaced { .. } => c1_joined = true,
                    _ => {}
                }
                if c1_safety_1.is_some() && c1_joined {
                    return;
                }
            }
        })
        .await
        .expect("c1 join timeout");
        assert_eq!(c1_safety_1.as_deref(), Some(host_safety_1.as_str()));

        // Host locks the room -> Client 1 sees RoomLockChanged(true), Client 2 is rejected with "Room is locked"
        host_act_tx
            .send(HostAction::SetRoomLocked(true))
            .await
            .unwrap();
        let lock_synced = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if let AppEvent::RoomLockChanged(true) = ev {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(lock_synced);

        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c2_act_tx, c2_act_rx) = mpsc::channel(8);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel(8);
        let (c2_vin_tx, _c2_vin_rx) = mpsc::channel(8);
        let c2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: Some(rk_sec.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c2_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));

        let locked_reason = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("c2 should be rejected while room locked");
        })
        .await
        .unwrap();
        assert_eq!(locked_reason, "Room is locked");
        c2_cancel.cancel();

        // Host unlocks room, Client 3 joins -> Host kicks Client 3 -> remaining Alice & Host rotate Safety Code!
        host_act_tx
            .send(HostAction::SetRoomLocked(false))
            .await
            .unwrap();

        let (c3_ev_tx, mut c3_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c3_act_tx, c3_act_rx) = mpsc::channel(8);
        let (_c3_vout_tx, c3_vout_rx) = mpsc::channel(8);
        let (c3_vin_tx, _c3_vin_rx) = mpsc::channel(8);
        let c3_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Eve".into(),
                room_code: String::new(),
                room_key: Some(rk_sec),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: c3_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c3_act_rx,
            c3_vout_rx,
            c3_vin_tx,
            move |ev| {
                let _ = c3_ev_tx.send(ev);
            },
            c3_cancel.clone(),
        ));

        let c3_id = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = c3_ev_rx.recv().await {
                if let AppEvent::RosterReplaced { local_peer_id, .. } = ev {
                    return local_peer_id;
                }
            }
            panic!("c3 join failed after unlock");
        })
        .await
        .unwrap();

        host_act_tx.send(HostAction::KickPeer(c3_id)).await.unwrap();
        let host_safety_2 = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::SafetyCodeUpdated(Some(code)) = ev {
                    if code != host_safety_1 {
                        return code;
                    }
                }
            }
            panic!("host did not rotate safety code on kick");
        })
        .await
        .unwrap();

        let c1_safety_2 = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if let AppEvent::SafetyCodeUpdated(Some(code)) = ev {
                    if code != host_safety_1 {
                        return code;
                    }
                }
            }
            panic!("c1 did not rotate safety code on kick");
        })
        .await
        .unwrap();
        assert_eq!(host_safety_2, c1_safety_2);

        c3_cancel.cancel();
        c1_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn require_approval_enforced_even_with_stale_trusted_peer_and_toggleable() {
        use std::time::Duration;
        use crate::config::TrustedPeer;
        use crate::net::events::KnockDecision;

        let host_sk = SecretKey::generate();
        let alice_sk = SecretKey::generate();
        let bob_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        // Alice was in Host's trusted_peers from an older room session,
        // yet Require Approval is ON for this brand-new passwordless room!
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: host_sk,
                local_only: true,
                ready_addr_tx: Some(addr_tx),
                require_approval: true,
                trusted_peers: vec![TrustedPeer {
                    node_id: alice_sk.public().to_string(),
                    display_name: "Alice".into(),
                    added_at: 1,
                }],
                banned_peers: Vec::new(),
                migration_seed: None,
                existing_endpoint: None,
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        let (alice_ev_tx, mut alice_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_alice_act_tx, alice_act_rx) = mpsc::channel(8);
        let (_alice_vout_tx, alice_vout_rx) = mpsc::channel(8);
        let (alice_vin_tx, _alice_vin_rx) = mpsc::channel(8);
        let alice_cancel = CancellationToken::new();

        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: alice_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            alice_act_rx,
            alice_vout_rx,
            alice_vin_tx,
            move |ev| {
                let _ = alice_ev_tx.send(ev);
            },
            alice_cancel.clone(),
        ));

        // 1. Alice MUST wait in WaitingForApproval and Host sees JoinRequestReceived
        let req_id = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::JoinRequestReceived { request_id, username, .. } = ev {
                    if username == "Alice" {
                        return request_id;
                    }
                }
            }
            panic!("host did not require approval for Alice");
        })
        .await
        .unwrap();

        let alice_waiting = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::SessionChanged(SessionState::WaitingForApproval)) {
                    return true;
                }
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    panic!("Alice bypassed approval!");
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(alice_waiting);

        host_act_tx
            .send(HostAction::RespondJoinRequest {
                request_id: req_id,
                decision: KnockDecision::Accept,
            })
            .await
            .unwrap();

        let alice_entered = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(alice_entered);

        // 2. Host toggles Require Approval OFF -> Bob enters immediately without knocking!
        host_act_tx
            .send(HostAction::SetRequireApproval(false))
            .await
            .unwrap();
        let sync_off = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::RequireApprovalChanged(false)) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(sync_off);

        let (bob_ev_tx, mut bob_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_bob_act_tx, bob_act_rx) = mpsc::channel(8);
        let (_bob_vout_tx, bob_vout_rx) = mpsc::channel(8);
        let (bob_vin_tx, _bob_vin_rx) = mpsc::channel(8);
        let bob_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: bob_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            bob_act_rx,
            bob_vout_rx,
            bob_vin_tx,
            move |ev| {
                let _ = bob_ev_tx.send(ev);
            },
            bob_cancel.clone(),
        ));

        let bob_entered = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return true;
                }
                if matches!(ev, AppEvent::SessionChanged(SessionState::WaitingForApproval)) {
                    panic!("Bob should not knock when require_approval=false");
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(bob_entered);

        alice_cancel.cancel();
        bob_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn host_migration_clean_leave_promotes_oldest_member_in_three_peer_room() {
        use std::time::Duration;

        let host_sk = SecretKey::generate();
        let alice_sk = SecretKey::generate();
        let bob_sk = SecretKey::generate();

        let (host_ev_tx, _host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "HostZero".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        // Alice joins FIRST (join_order = 1 -> oldest candidate)
        let (alice_ev_tx, mut alice_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_alice_act_tx, alice_act_rx) = mpsc::channel(32);
        let (_a_vout_tx, a_vout_rx) = mpsc::channel(8);
        let (a_vin_tx, _a_vin_rx) = mpsc::channel(8);
        let alice_cancel = CancellationToken::new();
        let alice_sk_host = alice_sk.clone();
        let alice_task = tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: alice_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            alice_act_rx,
            a_vout_rx,
            a_vin_tx,
            move |ev| {
                let _ = alice_ev_tx.send(ev);
            },
            alice_cancel.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("alice join");

        // Bob joins SECOND (join_order = 2)
        let (bob_ev_tx, mut bob_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (bob_act_tx, bob_act_rx) = mpsc::channel(32);
        let (_b_vout_tx, b_vout_rx) = mpsc::channel(8);
        let (b_vin_tx, _b_vin_rx) = mpsc::channel(8);
        let bob_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: bob_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            bob_act_rx,
            b_vout_rx,
            b_vin_tx,
            move |ev| {
                let _ = bob_ev_tx.send(ev);
            },
            bob_cancel.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("bob join");

        // Wait briefly so Bob's `PeerJoined` & MigrationStateUpdated settle on Alice & Bob
        tokio::time::sleep(Duration::from_millis(80)).await;

        // Host cleanly leaves -> emits HostMigrating!
        host_cancel.cancel();

        // Alice deterministically resolves to PromoteToHost(plan)
        let outcome = tokio::time::timeout(Duration::from_secs(5), alice_task)
            .await
            .expect("alice migration timeout")
            .unwrap();
        let ClientSessionOutcome::PromoteToHost(plan) = outcome else {
            panic!("expected Alice to promote to Host");
        };
        assert_eq!(plan.username, "Alice");

        // Launch Alice's new Host session (just as spawn_network_supervisor does!)
        let (alice_h_ev_tx, mut alice_h_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_alice_h_act_tx, alice_h_act_rx) = mpsc::channel(32);
        let (_ah_vout_tx, ah_vout_rx) = mpsc::channel::<Bytes>(8);
        let (ah_vin_tx, _ah_vin_rx) = mpsc::channel::<Bytes>(8);
        let alice_h_cancel = CancellationToken::new();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: plan.username,
                room_key: None,
                custom_relay_url: plan.custom_relay_url,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: plan.initial_muted,
                initial_deafened: plan.initial_deafened,
                secret_key: alice_sk_host,
                local_only: true,
                ready_addr_tx: None,
                require_approval: plan.migration_seed.require_approval,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: Some(plan.migration_seed),
                existing_endpoint: plan.existing_endpoint,
            },
            alice_h_act_rx,
            ah_vout_rx,
            ah_vin_tx,
            move |ev| {
                let _ = alice_h_ev_tx.send(ev);
            },
            alice_h_cancel.clone(),
        ));

        let alice_new_code = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = alice_h_ev_rx.recv().await {
                if let AppEvent::HostMigrated {
                    new_host_name,
                    new_room_code,
                    local_promoted: true,
                } = ev
                {
                    assert_eq!(new_host_name, "Alice");
                    return new_room_code;
                }
            }
            panic!("alice did not emit HostMigrated");
        })
        .await
        .unwrap();

        // Bob automatically reconnects to Alice's new Host & sees matching EkipID!
        let bob_migrated_code = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if let AppEvent::HostMigrated {
                    new_host_name,
                    new_room_code,
                    local_promoted: false,
                } = ev
                {
                    assert_eq!(new_host_name, "Alice");
                    return new_room_code;
                }
            }
            panic!("bob did not emit HostMigrated");
        })
        .await
        .unwrap();
        assert_eq!(bob_migrated_code, alice_new_code);

        // Bob sends chat after migration -> Alice (new Host) receives it cleanly!
        bob_act_tx
            .send(ClientAction::SendChat("Still here after migration!".into()))
            .await
            .unwrap();
        let got_after = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(ev) = alice_h_ev_rx.recv().await {
                if let AppEvent::ChatReceived(crate::net::events::ChatEntry::User { text, .. }) = ev {
                    if text == "Still here after migration!" {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(got_after);

        bob_cancel.cancel();
        alice_h_cancel.cancel();
    }

    #[tokio::test]
    async fn host_migration_preserves_lock_and_kicked_blocklist_and_blocks_bypass() {
        use std::time::Duration;
        let host_sk = SecretKey::generate();
        let alice_sk = SecretKey::generate();
        let alice_sk_host = alice_sk.clone();
        let bob_sk = SecretKey::generate();
        let charlie_sk = SecretKey::generate();
        let charlie_sk_rejoin = charlie_sk.clone();
        let outsider_sk = SecretKey::generate();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        let rk_mig = crate::protocol::auth::generate_room_key().unwrap().to_string();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "OrigHost".into(),
                room_key: Some(rk_mig.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            h_vout_rx,
            h_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = addr_rx.await.unwrap();

        // 1. Alice joins first (oldest candidate)
        let (alice_ev_tx, mut alice_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_a_act_tx, a_act_rx) = mpsc::channel(32);
        let (_a_vout_tx, a_vout_rx) = mpsc::channel(8);
        let (a_vin_tx, _a_vin_rx) = mpsc::channel(8);
        let alice_cancel = CancellationToken::new();
        let alice_task = tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: Some(rk_mig.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: alice_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            a_act_rx,
            a_vout_rx,
            a_vin_tx,
            move |ev| {
                let _ = alice_ev_tx.send(ev);
            },
            alice_cancel,
        ));

        tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("alice join");

        // 2. Charlie joins second (will be kicked before migration!)
        let (charlie_ev_tx, mut charlie_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c_act_tx, c_act_rx) = mpsc::channel(32);
        let (_c_vout_tx, c_vout_rx) = mpsc::channel(8);
        let (c_vin_tx, _c_vin_rx) = mpsc::channel(8);
        let charlie_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Charlie".into(),
                room_code: String::new(),
                room_key: Some(rk_mig.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: charlie_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            c_act_rx,
            c_vout_rx,
            c_vin_tx,
            move |ev| {
                let _ = charlie_ev_tx.send(ev);
            },
            charlie_cancel,
        ));

        let charlie_peer_id = tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::PeerJoined(p) = ev {
                    if p.username == "Charlie" {
                        return p.peer_id;
                    }
                }
            }
            panic!("charlie join missing on host");
        })
        .await
        .unwrap();

        // 3. Bob joins third (remains admitted!)
        let (bob_ev_tx, mut bob_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_b_act_tx, b_act_rx) = mpsc::channel(32);
        let (_b_vout_tx, b_vout_rx) = mpsc::channel(8);
        let (b_vin_tx, _b_vin_rx) = mpsc::channel(8);
        let bob_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: Some(rk_mig.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: bob_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            b_act_rx,
            b_vout_rx,
            b_vin_tx,
            move |ev| {
                let _ = bob_ev_tx.send(ev);
            },
            bob_cancel.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("bob join");

        // 4. Host kicks Charlie and locks the room, then cleanly leaves!
        host_act_tx
            .send(HostAction::KickPeer(charlie_peer_id))
            .await
            .unwrap();
        let charlie_kicked = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(ev) = charlie_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("charlie should receive kick rejection");
        })
        .await
        .unwrap();
        assert!(charlie_kicked.contains("removed"));

        host_act_tx.send(HostAction::SetRoomLocked(true)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        host_cancel.cancel();

        let ClientSessionOutcome::PromoteToHost(plan) =
            tokio::time::timeout(Duration::from_secs(5), alice_task)
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("expected Alice promotion");
        };
        assert!(plan.migration_seed.room_locked);

        let (ah_ev_tx, _ah_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_ah_act_tx, ah_act_rx) = mpsc::channel(32);
        let (_ah_vout_tx, ah_vout_rx) = mpsc::channel::<Bytes>(8);
        let (ah_vin_tx, _ah_vin_rx) = mpsc::channel::<Bytes>(8);
        let (ah_addr_tx, ah_addr_rx) = tokio::sync::oneshot::channel();
        let ah_cancel = CancellationToken::new();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: plan.username,
                room_key: None,
                custom_relay_url: plan.custom_relay_url,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: plan.initial_muted,
                initial_deafened: plan.initial_deafened,
                secret_key: alice_sk_host,
                local_only: true,
                ready_addr_tx: Some(ah_addr_tx),
                require_approval: plan.migration_seed.require_approval,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: Some(plan.migration_seed),
                existing_endpoint: plan.existing_endpoint,
            },
            ah_act_rx,
            ah_vout_rx,
            ah_vin_tx,
            move |ev| {
                let _ = ah_ev_tx.send(ev);
            },
            ah_cancel.clone(),
        ));

        let new_host_addr = ah_addr_rx.await.unwrap();

        // Bob (already-admitted member) STILL succeeds migrating even though room_locked == true!
        let bob_migrated = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if let AppEvent::HostMigrated {
                    new_host_name,
                    local_promoted: false,
                    ..
                } = ev
                {
                    return new_host_name;
                }
            }
            panic!("bob did not migrate to locked host");
        })
        .await
        .unwrap();
        assert_eq!(bob_migrated, "Alice");

        // Charlie (kicked before migration) tries to rejoin Alice -> strictly rejected as banned!
        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c2_act_tx, c2_act_rx) = mpsc::channel(8);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel(8);
        let (c2_vin_tx, _c2_vin_rx) = mpsc::channel(8);
        let c2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Charlie".into(),
                room_code: String::new(),
                room_key: Some(rk_mig.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: charlie_sk_rejoin,
                local_only: true,
                explicit_addr: Some(new_host_addr.clone()),
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));
        let c2_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = c2_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("expected Charlie kick blocklist enforcement after migration");
        })
        .await
        .unwrap();
        assert!(c2_reason.contains("removed"));

        // New outsider tries to join migrated locked host -> strictly rejected with "Room is locked"!
        let (out_ev_tx, mut out_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_o_act_tx, o_act_rx) = mpsc::channel(8);
        let (_o_vout_tx, o_vout_rx) = mpsc::channel(8);
        let (o_vin_tx, _o_vin_rx) = mpsc::channel(8);
        let o_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Outsider".into(),
                room_code: String::new(),
                room_key: Some(rk_mig),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: outsider_sk,
                local_only: true,
                explicit_addr: Some(new_host_addr),
            },
            o_act_rx,
            o_vout_rx,
            o_vin_tx,
            move |ev| {
                let _ = out_ev_tx.send(ev);
            },
            o_cancel.clone(),
        ));
        let out_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = out_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("expected Room is locked rejection");
        })
        .await
        .unwrap();
        assert_eq!(out_reason, "Room is locked");

        bob_cancel.cancel();
        c2_cancel.cancel();
        o_cancel.cancel();
        ah_cancel.cancel();
    }

    #[tokio::test]
    async fn host_sfu_whisper_routing_isolates_private_voice() {
        use std::time::Duration;
        use crate::protocol::messages::{FLAG_WHISPER, VoiceDatagram};
        use crate::protocol::types::HOST_PEER_ID;

        let host_sk = SecretKey::generate();
        let c1_sk = SecretKey::generate();
        let c2_sk = SecretKey::generate();
        let c3_sk = SecretKey::generate();

        let (host_ev_tx, mut _host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_host_act_tx, host_act_rx) = mpsc::channel(32);
        let (host_vout_tx, host_vout_rx) = mpsc::channel::<Bytes>(32);
        let (host_vin_tx, mut host_vin_rx) = mpsc::channel::<Bytes>(32);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            host_act_rx,
            host_vout_rx,
            host_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));

        let host_addr = tokio::time::timeout(Duration::from_secs(5), addr_rx)
            .await
            .unwrap()
            .unwrap();

        let spawn_cli = |name: &str, sk: SecretKey| {
            let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AppEvent>();
            let (act_tx, act_rx) = mpsc::channel(16);
            let (vout_tx, vout_rx) = mpsc::channel(32);
            let (vin_tx, vin_rx) = mpsc::channel(32);
            let cancel = CancellationToken::new();
            let addr = host_addr.clone();
            tokio::spawn(run_client_session(
                ClientLaunchParams {
                    username: name.into(),
                    room_code: String::new(),
                    room_key: None,
                    custom_relay_url: None,
                    relay_only: false,
                    voice_pad_sink: None,
                    initial_muted: false,
                    initial_deafened: false,
                    secret_key: sk,
                    local_only: true,
                    explicit_addr: Some(addr),
                },
                act_rx,
                vout_rx,
                vin_tx,
                move |ev| {
                    let _ = ev_tx.send(ev);
                },
                cancel.clone(),
            ));
            (ev_rx, act_tx, vout_tx, vin_rx, cancel)
        };

        let (mut c1_ev_rx, _c1_act_tx, c1_vout_tx, mut c1_vin_rx, c1_cancel) = spawn_cli("C1", c1_sk);
        let (mut c2_ev_rx, _c2_act_tx, _c2_vout_tx, mut c2_vin_rx, c2_cancel) = spawn_cli("C2", c2_sk);
        let (mut c3_ev_rx, _c3_act_tx, _c3_vout_tx, mut c3_vin_rx, c3_cancel) = spawn_cli("C3", c3_sk);

        async fn wait_peer_id(rx: &mut mpsc::UnboundedReceiver<AppEvent>) -> u16 {
            tokio::time::timeout(Duration::from_secs(12), async {
                while let Some(ev) = rx.recv().await {
                    if let AppEvent::RosterReplaced { local_peer_id, .. } = ev {
                        return local_peer_id;
                    }
                }
                panic!("missing roster");
            })
            .await
            .unwrap()
        }

        let c1_id = wait_peer_id(&mut c1_ev_rx).await;
        let c2_id = wait_peer_id(&mut c2_ev_rx).await;
        let _c3_id = wait_peer_id(&mut c3_ev_rx).await;

        // 1. C1 whispers specifically to C2 -> C2 receives it; Host and C3 receive NOTHING.
        let w_c1_c2 = VoiceDatagram {
            sender_id: 0,
            target_peer_id: c2_id,
            audio_seq: 1,
            flags: FLAG_WHISPER,
            opus_data: Bytes::from_static(b"c1-to-c2"),
        }
        .encode()
        .unwrap();
        c1_vout_tx.send(w_c1_c2).await.unwrap();

        let c2_got = tokio::time::timeout(Duration::from_secs(3), c2_vin_rx.recv())
            .await
            .expect("c2 whisper recv timeout")
            .unwrap();
        let c2_dg = VoiceDatagram::decode(&c2_got).unwrap();
        assert_eq!(c2_dg.sender_id, c1_id);
        assert_eq!(c2_dg.target_peer_id, c2_id);
        assert!(c2_dg.is_whisper());
        assert_eq!(c2_dg.opus_data.as_ref(), b"c1-to-c2");

        assert!(
            tokio::time::timeout(Duration::from_millis(200), host_vin_rx.recv())
                .await
                .is_err(),
            "Host must NOT hear C1->C2 private whisper"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(200), c3_vin_rx.recv())
                .await
                .is_err(),
            "C3 must NOT hear C1->C2 private whisper"
        );

        // 2. C1 whispers specifically to Host -> Host receives it; C2 and C3 receive NOTHING.
        let w_c1_host = VoiceDatagram {
            sender_id: 0,
            target_peer_id: HOST_PEER_ID,
            audio_seq: 2,
            flags: FLAG_WHISPER,
            opus_data: Bytes::from_static(b"c1-to-host"),
        }
        .encode()
        .unwrap();
        c1_vout_tx.send(w_c1_host).await.unwrap();

        let host_got = tokio::time::timeout(Duration::from_secs(3), host_vin_rx.recv())
            .await
            .expect("host whisper recv timeout")
            .unwrap();
        let host_dg = VoiceDatagram::decode(&host_got).unwrap();
        assert_eq!(host_dg.sender_id, c1_id);
        assert_eq!(host_dg.target_peer_id, HOST_PEER_ID);
        assert!(host_dg.is_whisper());

        assert!(
            tokio::time::timeout(Duration::from_millis(200), c2_vin_rx.recv())
                .await
                .is_err(),
            "C2 must NOT hear C1->Host whisper"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(200), c3_vin_rx.recv())
                .await
                .is_err(),
            "C3 must NOT hear C1->Host whisper"
        );

        // 3. Host whispers specifically to C2 -> C2 receives it; C1 and C3 receive NOTHING.
        let w_host_c2 = VoiceDatagram {
            sender_id: 0,
            target_peer_id: c2_id,
            audio_seq: 1,
            flags: FLAG_WHISPER,
            opus_data: Bytes::from_static(b"host-to-c2"),
        }
        .encode()
        .unwrap();
        host_vout_tx.send(w_host_c2).await.unwrap();

        let c2_got2 = tokio::time::timeout(Duration::from_secs(3), c2_vin_rx.recv())
            .await
            .expect("c2 from host whisper recv timeout")
            .unwrap();
        let c2_dg2 = VoiceDatagram::decode(&c2_got2).unwrap();
        assert_eq!(c2_dg2.sender_id, HOST_PEER_ID);
        assert_eq!(c2_dg2.target_peer_id, c2_id);
        assert!(c2_dg2.is_whisper());

        assert!(
            tokio::time::timeout(Duration::from_millis(200), c1_vin_rx.recv())
                .await
                .is_err(),
            "C1 must NOT hear Host->C2 whisper"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(200), c3_vin_rx.recv())
                .await
                .is_err(),
            "C3 must NOT hear Host->C2 whisper"
        );

        c1_cancel.cancel();
        c2_cancel.cancel();
        c3_cancel.cancel();
        host_cancel.cancel();
    }

    #[tokio::test]
    async fn room_key_host_migration_enforces_same_psk_without_wire_transmission() {
        use std::time::Duration;
        let room_key = crate::protocol::auth::generate_room_key().unwrap().to_string();
        let wrong_key = crate::protocol::auth::generate_room_key().unwrap().to_string();
        let parsed_psk = *crate::protocol::auth::parse_room_key(&room_key).unwrap();

        let host_sk = SecretKey::generate();
        let alice_sk = SecretKey::generate();
        let alice_sk_host = alice_sk.clone();
        let bob_sk = SecretKey::generate();

        let (_h_ev_tx, _h_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_h_act_tx, h_act_rx) = mpsc::channel(16);
        let (_h_vout_tx, h_vout_rx) = mpsc::channel::<Bytes>(8);
        let (h_vin_tx, _h_vin_rx) = mpsc::channel::<Bytes>(8);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "OrigHost".into(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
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
            },
            h_act_rx,
            h_vout_rx,
            h_vin_tx,
            |_| {},
            host_cancel.clone(),
        ));
        let host_addr = addr_rx.await.unwrap();

        // Alice joins first (oldest remaining member)
        let (alice_ev_tx, mut alice_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_a_act_tx, a_act_rx) = mpsc::channel(16);
        let (_a_vout_tx, a_vout_rx) = mpsc::channel(8);
        let (a_vin_tx, _a_vin_rx) = mpsc::channel(8);
        let alice_task = tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Alice".into(),
                room_code: String::new(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: alice_sk,
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
            },
            a_act_rx,
            a_vout_rx,
            a_vin_tx,
            move |ev| {
                let _ = alice_ev_tx.send(ev);
            },
            CancellationToken::new(),
        ));
        tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = alice_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("alice join");

        // Bob joins second
        let (bob_ev_tx, mut bob_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (bob_act_tx, bob_act_rx) = mpsc::channel(16);
        let (_b_vout_tx, b_vout_rx) = mpsc::channel(8);
        let (b_vin_tx, _b_vin_rx) = mpsc::channel(8);
        let bob_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Bob".into(),
                room_code: String::new(),
                room_key: Some(room_key),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: bob_sk,
                local_only: true,
                explicit_addr: Some(host_addr),
            },
            bob_act_rx,
            b_vout_rx,
            b_vin_tx,
            move |ev| {
                let _ = bob_ev_tx.send(ev);
            },
            bob_cancel.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(6), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if matches!(ev, AppEvent::RosterReplaced { .. }) {
                    return;
                }
            }
        })
        .await
        .expect("bob join");

        // Original Host leaves cleanly -> Alice is promoted with her LOCAL in-RAM Room Key
        host_cancel.cancel();
        let ClientSessionOutcome::PromoteToHost(plan) =
            tokio::time::timeout(Duration::from_secs(8), alice_task)
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("expected Alice promotion");
        };
        assert!(plan.migration_seed.room_key_required);
        assert_eq!(
            plan.migration_seed.room_psk.as_deref(),
            Some(&parsed_psk),
            "promoted Host must retain local 256-bit Room Key"
        );

        let (ah_ev_tx, mut ah_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_ah_act_tx, ah_act_rx) = mpsc::channel(16);
        let (_ah_vout_tx, ah_vout_rx) = mpsc::channel::<Bytes>(8);
        let (ah_vin_tx, _ah_vin_rx) = mpsc::channel::<Bytes>(8);
        let (ah_addr_tx, ah_addr_rx) = tokio::sync::oneshot::channel();
        let ah_cancel = CancellationToken::new();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: plan.username,
                room_key: None, // Proves migration relies solely on local seed RAM key!
                custom_relay_url: plan.custom_relay_url,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: plan.initial_muted,
                initial_deafened: plan.initial_deafened,
                secret_key: alice_sk_host,
                local_only: true,
                ready_addr_tx: Some(ah_addr_tx),
                require_approval: plan.migration_seed.require_approval,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: Some(plan.migration_seed),
                existing_endpoint: plan.existing_endpoint,
            },
            ah_act_rx,
            ah_vout_rx,
            ah_vin_tx,
            move |ev| {
                let _ = ah_ev_tx.send(ev);
            },
            ah_cancel.clone(),
        ));
        let new_host_addr = ah_addr_rx.await.unwrap();

        // Bob migrates cleanly with the same Room Key and sends encrypted chat to promoted Host Alice
        let bob_migrated = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(ev) = bob_ev_rx.recv().await {
                if let AppEvent::HostMigrated {
                    new_host_name,
                    local_promoted: false,
                    ..
                } = ev
                {
                    return new_host_name;
                }
            }
            panic!("bob did not migrate to Room-Key host");
        })
        .await
        .unwrap();
        assert_eq!(bob_migrated, "Alice");

        bob_act_tx
            .send(ClientAction::SendChat("after pq-psk migration".into()))
            .await
            .unwrap();
        let got_chat = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = ah_ev_rx.recv().await {
                if let AppEvent::ChatReceived(crate::net::events::ChatEntry::User { text, .. }) = ev {
                    if text == "after pq-psk migration" {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(got_chat);

        // Outsider with wrong Room Key MUST be rejected by promoted Host Alice
        let (bad_ev_tx, mut bad_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_bad_act_tx, bad_act_rx) = mpsc::channel(8);
        let (_bad_vout_tx, bad_vout_rx) = mpsc::channel(8);
        let (bad_vin_tx, _bad_vin_rx) = mpsc::channel(8);
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "WrongKey".into(),
                room_code: String::new(),
                room_key: Some(wrong_key),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: SecretKey::generate(),
                local_only: true,
                explicit_addr: Some(new_host_addr.clone()),
            },
            bad_act_rx,
            bad_vout_rx,
            bad_vin_tx,
            move |ev| {
                let _ = bad_ev_tx.send(ev);
            },
            CancellationToken::new(),
        ));
        let bad_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = bad_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("outsider with wrong key should be rejected");
        })
        .await
        .unwrap();
        assert!(bad_reason.contains("Invalid Room Key"));

        // Outsider with NO Room Key MUST also be rejected cleanly
        let (no_ev_tx, mut no_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_no_act_tx, no_act_rx) = mpsc::channel(8);
        let (_no_vout_tx, no_vout_rx) = mpsc::channel(8);
        let (no_vin_tx, _no_vin_rx) = mpsc::channel(8);
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "NoKey".into(),
                room_code: String::new(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: SecretKey::generate(),
                local_only: true,
                explicit_addr: Some(new_host_addr),
            },
            no_act_rx,
            no_vout_rx,
            no_vin_tx,
            move |ev| {
                let _ = no_ev_tx.send(ev);
            },
            CancellationToken::new(),
        ));
        let no_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = no_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
            }
            panic!("outsider with no key should be rejected");
        })
        .await
        .unwrap();
        assert!(no_reason.contains("256-bit Room Key"));

        bob_cancel.cancel();
        ah_cancel.cancel();
    }

    #[tokio::test]
    async fn room_key_approval_rejection_does_not_poison_trusted_peers_and_psk_client_fails_closed() {
        use std::time::Duration;
        let room_key = crate::protocol::auth::generate_room_key().unwrap().to_string();
        let host_sk = SecretKey::generate();
        let host_id = host_sk.public();
        let peer_sk = SecretKey::generate();
        let peer_id_str = peer_sk.public().to_string();

        let (host_ev_tx, mut host_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (host_act_tx, host_act_rx) = mpsc::channel(32);
        let (_host_vout_tx, host_vout_rx) = mpsc::channel::<Bytes>(32);
        let (host_vin_tx, _host_vin_rx) = mpsc::channel::<Bytes>(32);
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel();
        let host_cancel = CancellationToken::new();

        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "Host".into(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: host_sk,
                local_only: true,
                ready_addr_tx: Some(addr_tx),
                require_approval: true,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: None,
                existing_endpoint: None,
            },
            host_act_rx,
            host_vout_rx,
            host_vin_tx,
            move |ev| {
                let _ = host_ev_tx.send(ev);
            },
            host_cancel.clone(),
        ));
        let host_addr = tokio::time::timeout(Duration::from_secs(5), addr_rx)
            .await
            .unwrap()
            .unwrap();
        let room_code = crate::protocol::room_code::format_room_code(host_id, None);

        // Attempt 1: Peer presents valid Room Key, host REJECTS approval request.
        let (c1_ev_tx, mut c1_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c1_act_tx, c1_act_rx) = mpsc::channel(16);
        let (_c1_vout_tx, c1_vout_rx) = mpsc::channel::<Bytes>(16);
        let (c1_vin_tx, _c1_vin_rx) = mpsc::channel::<Bytes>(16);
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Mallory".into(),
                room_code: room_code.clone(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                initial_muted: false,
                initial_deafened: false,
                secret_key: peer_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr.clone()),
                voice_pad_sink: None,
            },
            c1_act_rx,
            c1_vout_rx,
            c1_vin_tx,
            move |ev| {
                let _ = c1_ev_tx.send(ev);
            },
            CancellationToken::new(),
        ));

        let req_id_1 = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                match ev {
                    AppEvent::AccessListsUpdated { trusted_peers, .. } => {
                        assert!(
                            !trusted_peers.iter().any(|t| t.node_id == peer_id_str),
                            "peer must NOT be added to trusted_peers before host approval!"
                        );
                    }
                    AppEvent::JoinRequestReceived { request_id, node_id, .. }
                        if node_id == peer_id_str =>
                    {
                        return request_id;
                    }
                    _ => {}
                }
            }
            panic!("host did not receive first knock");
        })
        .await
        .unwrap();

        host_act_tx
            .send(HostAction::RespondJoinRequest {
                request_id: req_id_1,
                decision: crate::net::events::KnockDecision::Reject,
            })
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = c1_ev_rx.recv().await {
                if matches!(ev, AppEvent::AuthRejected { .. }) {
                    return;
                }
            }
            panic!("peer did not receive rejection");
        })
        .await
        .unwrap();

        // Attempt 2: Same peer reconnects — MUST still require host approval (not bypassed!)
        let (c2_ev_tx, mut c2_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_c2_act_tx, c2_act_rx) = mpsc::channel(16);
        let (_c2_vout_tx, c2_vout_rx) = mpsc::channel::<Bytes>(16);
        let (c2_vin_tx, _c2_vin_rx) = mpsc::channel::<Bytes>(16);
        let c2_cancel = CancellationToken::new();
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "Mallory".into(),
                room_code: room_code.clone(),
                room_key: Some(room_key.clone()),
                custom_relay_url: None,
                relay_only: false,
                initial_muted: false,
                initial_deafened: false,
                secret_key: peer_sk.clone(),
                local_only: true,
                explicit_addr: Some(host_addr),
                voice_pad_sink: None,
            },
            c2_act_rx,
            c2_vout_rx,
            c2_vin_tx,
            move |ev| {
                let _ = c2_ev_tx.send(ev);
            },
            c2_cancel.clone(),
        ));

        let req_id_2 = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = host_ev_rx.recv().await {
                if let AppEvent::JoinRequestReceived { request_id, node_id, .. } = ev {
                    if node_id == peer_id_str {
                        return request_id;
                    }
                }
            }
            panic!("rejected peer bypassed approval on reconnect!");
        })
        .await
        .unwrap();
        assert_ne!(req_id_1, req_id_2);
        c2_cancel.cancel();
        let _ = &mut c2_ev_rx;
        host_cancel.cancel();

        // Fail-closed test: client supplying a Room Key rejects host running without Room Key
        let open_host_sk = SecretKey::generate();
        let open_host_id = open_host_sk.public();
        let (oh_ev_tx, _oh_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_oh_act_tx, oh_act_rx) = mpsc::channel(16);
        let (_oh_vout_tx, oh_vout_rx) = mpsc::channel::<Bytes>(16);
        let (oh_vin_tx, _oh_vin_rx) = mpsc::channel::<Bytes>(16);
        let (oh_addr_tx, oh_addr_rx) = tokio::sync::oneshot::channel();
        let oh_cancel = CancellationToken::new();
        tokio::spawn(run_host_session(
            HostLaunchParams {
                username: "OpenHost".into(),
                room_key: None,
                custom_relay_url: None,
                relay_only: false,
                voice_pad_sink: None,
                initial_muted: false,
                initial_deafened: false,
                secret_key: open_host_sk,
                local_only: true,
                ready_addr_tx: Some(oh_addr_tx),
                require_approval: false,
                trusted_peers: Vec::new(),
                banned_peers: Vec::new(),
                migration_seed: None,
                existing_endpoint: None,
            },
            oh_act_rx,
            oh_vout_rx,
            oh_vin_tx,
            move |ev| {
                let _ = oh_ev_tx.send(ev);
            },
            oh_cancel.clone(),
        ));
        let oh_addr = tokio::time::timeout(Duration::from_secs(5), oh_addr_rx)
            .await
            .unwrap()
            .unwrap();
        let (fc_ev_tx, mut fc_ev_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (_fc_act_tx, fc_act_rx) = mpsc::channel(16);
        let (_fc_vout_tx, fc_vout_rx) = mpsc::channel::<Bytes>(16);
        let (fc_vin_tx, _fc_vin_rx) = mpsc::channel::<Bytes>(16);
        tokio::spawn(run_client_session(
            ClientLaunchParams {
                username: "StrictClient".into(),
                room_code: crate::protocol::room_code::format_room_code(open_host_id, None),
                room_key: Some(room_key),
                custom_relay_url: None,
                relay_only: false,
                initial_muted: false,
                initial_deafened: false,
                secret_key: SecretKey::generate(),
                local_only: true,
                explicit_addr: Some(oh_addr),
                voice_pad_sink: None,
            },
            fc_act_rx,
            fc_vout_rx,
            fc_vin_tx,
            move |ev| {
                let _ = fc_ev_tx.send(ev);
            },
            CancellationToken::new(),
        ));
        let fc_reason = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = fc_ev_rx.recv().await {
                if let AppEvent::AuthRejected { reason } = ev {
                    return reason;
                }
                if matches!(ev, AppEvent::SessionChanged(SessionState::Connected)) {
                    panic!("client with Room Key must NOT connect to host without Room Key!");
                }
            }
            panic!("client channel closed without AuthRejected");
        })
        .await
        .unwrap();
        assert!(fc_reason.contains("refusing downgrade"));
        oh_cancel.cancel();
    }
}
