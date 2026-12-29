use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, SecretKey};
use tokio::sync::{mpsc, Semaphore};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use zeroize::{Zeroize, Zeroizing};

use crate::net::endpoint::{build_ekip_endpoint, EndpointProfile, EKIP_ALPN};
use crate::net::events::{
    AppEvent, AttachmentKind, ChatEntry, NetworkMetrics, PathKind, PeerDisplay, SessionState,
};
use crate::net::host::HostMigrationSeed;
use crate::net::{AudioBackendSink, ProcessCpuSampler};
use crate::protocol::auth::{compute_auth_proof, parse_room_key, verify_host_psk_proof};
use crate::protocol::crypto::{
    perform_link_handshake, HandshakeError, LinkRx, LinkTx, RoomSessionCrypto, VoiceReplayFilter,
};
use crate::protocol::file_transfer::{
    read_encrypted_file_header, read_encrypted_file_payload_streaming, sanitize_file_name,
    send_encrypted_attachment_on_conn, validate_image_attachment, FileStreamHeader,
    MAX_FILE_TRANSFER_BYTES, MAX_IMAGE_BYTES,
};
use crate::protocol::messages::{
    read_encrypted_control_message, write_encrypted_control_message, ControlMessage,
    MigrationSnapshot, SecretKey32, VoiceDatagram, FLAG_DUMMY, FLAG_END_OF_TALKSPURT,
    MAX_VOICE_DATAGRAM_BYTES,
};
use crate::protocol::room_code::{format_room_code, parse_room_code};
use crate::protocol::types::{
    collect_local_endpoint_hints, peer_info_to_endpoint_addr, sanitize_chat_text, sanitize_username,
    select_migration_candidates, PeerId, PeerInfo,
};

const AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CONCURRENT_UPLOADS: usize = 3;
const KNOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(125);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const HEARTBEAT_STALE_TIMEOUT: Duration = Duration::from_secs(6);
const MIGRATION_CANDIDATE_TIMEOUT: Duration = Duration::from_millis(5500);
const RECONNECT_BACKOFF_SECS: [u64; 5] = [1, 2, 4, 8, 8];

#[derive(Debug)]
pub enum ClientAction {
    SendChat(String),
    DeleteMessage {
        msg_id: u64,
    },
    SendAttachment {
        transfer_id: u64,
        file_name: String,
        mime_type: String,
        kind: AttachmentKind,
        bytes: Vec<u8>,
    },
    UpdateLocalMuteState { muted: bool, deafened: bool },
    RetryConnect,
}

pub struct ClientMigrationPlan {
    pub username: String,
    pub custom_relay_url: Option<String>,
    pub relay_only: bool,
    pub initial_muted: bool,
    pub initial_deafened: bool,
    pub local_only: bool,
    pub migration_seed: HostMigrationSeed,
    pub existing_endpoint: Option<iroh::Endpoint>,
}

pub enum ClientSessionOutcome {
    Stopped,
    PromoteToHost(ClientMigrationPlan),
}

pub struct ClientLaunchParams {
    pub username: String,
    pub room_code: String,
    pub room_key: Option<String>,
    pub custom_relay_url: Option<String>,
    pub relay_only: bool,
    pub initial_muted: bool,
    pub initial_deafened: bool,
    pub secret_key: SecretKey,
    pub local_only: bool,
    pub explicit_addr: Option<EndpointAddr>,
    pub voice_pad_sink: Option<Arc<dyn AudioBackendSink>>,
}

pub async fn run_client_session(
    mut params: ClientLaunchParams,
    mut action_rx: mpsc::Receiver<ClientAction>,
    mut voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    emit: impl Fn(AppEvent) + Send + Sync + 'static,
    cancel: CancellationToken,
) -> ClientSessionOutcome {
    let emit: Arc<dyn Fn(AppEvent) + Send + Sync> = Arc::new(emit);
    let room_psk: Option<Zeroizing<[u8; 32]>> = match params.room_key.take() {
        Some(mut raw) => {
            let res = if raw.trim().is_empty() {
                Ok(None)
            } else {
                parse_room_key(&raw).map(Some)
            };
            raw.zeroize();
            match res {
                Ok(k) => k,
                Err(e) => {
                    emit(AppEvent::NetworkError {
                        message: format!("{e}"),
                    });
                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                    return ClientSessionOutcome::Stopped;
                }
            }
        }
        None => None,
    };

    let initial_addr = match params.explicit_addr {
        Some(addr) => addr,
        None => match parse_room_code(&params.room_code) {
            Ok(parsed) => parsed.to_endpoint_addr(),
            Err(e) => {
                emit(AppEvent::NetworkError {
                    message: format!("Invalid EkipID: {e}"),
                });
                emit(AppEvent::SessionChanged(SessionState::Disconnected));
                return ClientSessionOutcome::Stopped;
            }
        },
    };

    let profile = if params.local_only {
        EndpointProfile::LocalOnly
    } else {
        EndpointProfile::Production {
            custom_relay_url: params.custom_relay_url.clone(),
            relay_only: params.relay_only,
        }
    };

    let ep = match build_ekip_endpoint(params.secret_key, profile).await {
        Ok(ep) => ep,
        Err(e) => {
            emit(AppEvent::NetworkError {
                message: format!("Failed to start iroh endpoint: {e:#}"),
            });
            emit(AppEvent::SessionChanged(SessionState::Disconnected));
            return ClientSessionOutcome::Stopped;
        }
    };

    let clean_username = sanitize_username(&params.username);
    let my_node_id = ep.id().to_string();
    let (local_relay_hint, mut local_direct_addrs) = collect_local_endpoint_hints(&ep);
    if params.relay_only {
        local_direct_addrs.clear();
    }
    let local_muted = Arc::new(AtomicBool::new(params.initial_muted));
    let local_deafened = Arc::new(AtomicBool::new(params.initial_deafened));

    let mut current_host_addr = initial_addr;
    let mut current_host_id = current_host_addr.id.to_string();
    let mut current_room_code = params.room_code.clone();
    let mut has_connected_once = false;
    let mut last_roster: Vec<PeerInfo>;
    let mut latest_snapshot: Option<MigrationSnapshot>;
    let mut pending_migrated_host_name: Option<String> = None;
    let mut pending_accepted: Option<(Connection, AuthAccepted)> = None;

    let mut attempt: u32 = 1;

    loop {
        if cancel.is_cancelled() {
            break;
        }

        let (conn, accepted) = if let Some(pair) = pending_accepted.take() {
            pair
        } else {
            emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                attempt,
            }));
            if !has_connected_once && attempt == 1 {
                emit(AppEvent::SessionChanged(SessionState::Connecting));
            }

            let conn_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = timeout(CONNECT_TIMEOUT, ep.connect(current_host_addr.clone(), EKIP_ALPN)) => res,
            };

            let conn = match conn_res {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    debug!("Connect attempt {} failed: {:#}", attempt, e);
                    if !handle_reconnect_delay(
                        &mut attempt,
                        has_connected_once,
                        "Host unreachable",
                        &mut action_rx,
                        &emit,
                        &cancel,
                    )
                    .await
                    {
                        break;
                    }
                    continue;
                }
                Err(_) => {
                    debug!("Connect attempt {} timed out", attempt);
                    if !handle_reconnect_delay(
                        &mut attempt,
                        has_connected_once,
                        "Connection timed out",
                        &mut action_rx,
                        &emit,
                        &cancel,
                    )
                    .await
                    {
                        break;
                    }
                    continue;
                }
            };

            if !has_connected_once {
                emit(AppEvent::SessionChanged(SessionState::Authenticating));
            }

            let auth_outcome = tokio::select! {
                _ = cancel.cancelled() => {
                    conn.close(0u32.into(), b"cancelled");
                    break;
                }
                res = perform_auth(
                    &conn,
                    *ep.id().as_bytes(),
                    room_psk.as_deref(),
                    &clean_username,
                    local_muted.load(Ordering::Relaxed),
                    local_deafened.load(Ordering::Relaxed),
                    local_relay_hint.clone(),
                    local_direct_addrs.clone(),
                    &emit,
                ) => res,
            };

            match auth_outcome {
                Ok(AuthOutcome::Accepted(acc)) => (conn, acc),
                Ok(AuthOutcome::Rejected(reason)) => {
                    conn.close(1u32.into(), b"rejected");
                    emit(AppEvent::SafetyCodeUpdated(None));
                    emit(AppEvent::RoomSecurityModeChanged {
                        room_key_active: false,
                    });
                    emit(AppEvent::RoomLockChanged(false));
                    emit(AppEvent::AuthRejected { reason });
                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                    drop(room_psk);
                    ep.close().await;
                    return ClientSessionOutcome::Stopped;
                }
                Err(err) => {
                    debug!("Auth handshake failed on attempt {}: {:#}", attempt, err);
                    conn.close(0u32.into(), b"auth error");
                    if !handle_reconnect_delay(
                        &mut attempt,
                        has_connected_once,
                        "Authentication interrupted",
                        &mut action_rx,
                        &emit,
                        &cancel,
                    )
                    .await
                    {
                        break;
                    }
                    continue;
                }
            }
        };

        has_connected_once = true;
        attempt = 1;
        let AuthAccepted {
            your_peer_id,
            roster,
            send_stream,
            recv_stream,
            link_tx,
            link_rx,
            room_crypto,
            room_locked,
            require_approval,
            migration_snapshot,
        } = accepted;
        info!("Connected to room as peer_id={}", your_peer_id);

        last_roster = roster.clone();
        let room_key_active = migration_snapshot.room_key_required;
        latest_snapshot = Some(migration_snapshot);

        let host_name = roster
            .iter()
            .find(|p| p.is_host)
            .map(|p| p.username.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_default();

        if !current_room_code.trim().is_empty() {
            emit(AppEvent::SavedRoomSuccess {
                host_name,
                room_code: current_room_code.clone(),
            });
        }

        if let Some(new_host) = pending_migrated_host_name.take() {
            emit(AppEvent::HostMigrated {
                new_host_name: new_host,
                new_room_code: current_room_code.clone(),
                local_promoted: false,
            });
        }

        emit(AppEvent::RoomSecurityModeChanged { room_key_active });
        emit(AppEvent::SafetyCodeUpdated(Some(
            room_crypto.safety_code().to_string(),
        )));
        emit(AppEvent::RoomLockChanged(room_locked));
        emit(AppEvent::RequireApprovalChanged(require_approval));
        emit(AppEvent::SessionChanged(SessionState::Connected));

        let mut peer_names: HashMap<PeerId, String> = HashMap::new();
        let displays: Vec<PeerDisplay> = roster
            .iter()
            .map(|p| {
                peer_names.insert(p.peer_id, p.username.clone());
                PeerDisplay {
                    peer_id: p.peer_id,
                    endpoint_id: p.endpoint_id.clone(),
                    username: p.username.clone(),
                    muted: p.muted,
                    deafened: p.deafened,
                    is_host: p.is_host,
                    speaking: false,
                }
            })
            .collect();

        emit(AppEvent::RosterReplaced {
            local_peer_id: your_peer_id,
            peers: displays,
        });

        let (exit, mut updated_roster, maybe_snap) = run_connected_loop(
            conn,
            your_peer_id,
            my_node_id.clone(),
            clean_username.clone(),
            send_stream,
            recv_stream,
            link_tx,
            link_rx,
            room_crypto,
            peer_names,
            roster,
            latest_snapshot.take().unwrap(),
            &mut action_rx,
            &mut voice_out_rx,
            &voice_in_tx,
            &params.voice_pad_sink,
            &local_muted,
            &local_deafened,
            &emit,
            &cancel,
        )
        .await;

        if !updated_roster.is_empty() {
            last_roster = std::mem::take(&mut updated_roster);
        }
        latest_snapshot = Some(maybe_snap);

        emit(AppEvent::SafetyCodeUpdated(None));
        emit(AppEvent::RoomSecurityModeChanged {
            room_key_active: false,
        });
        emit(AppEvent::RoomLockChanged(false));

        match exit {
            ConnectedExit::UserCancelled => break,
            ConnectedExit::Kicked(reason) => {
                emit(AppEvent::AuthRejected { reason });
                emit(AppEvent::SessionChanged(SessionState::Disconnected));
                drop(room_psk);
                ep.close().await;
                return ClientSessionOutcome::Stopped;
            }
            ConnectedExit::HostMigrating | ConnectedExit::HostLost => {
                let immediate_migration = matches!(exit, ConnectedExit::HostMigrating);
                if immediate_migration {
                    info!("Host signalled clean departure; starting immediate Host Migration");
                } else {
                    warn!("Lost connection to host; attempting quick reconnect before migration");
                    emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                        attempt: 1,
                    }));
                    // Brief reconnect check in case Host had a transient 1-2s network hiccup
                    let mut reconnected_same = None;
                    for quick_attempt in 1..=2u32 {
                        if cancel.is_cancelled() {
                            break;
                        }
                        emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                            attempt: quick_attempt,
                        }));
                        let try_c = tokio::select! {
                            _ = cancel.cancelled() => break,
                            r = timeout(Duration::from_millis(1400), ep.connect(current_host_addr.clone(), EKIP_ALPN)) => r,
                        };
                        if let Ok(Ok(c)) = try_c {
                            let auth = tokio::select! {
                                _ = cancel.cancelled() => {
                                    c.close(0u32.into(), b"cancelled");
                                    break;
                                }
                                r = perform_auth(
                                    &c,
                                    *ep.id().as_bytes(),
                                    room_psk.as_deref(),
                                    &clean_username,
                                    local_muted.load(Ordering::Relaxed),
                                    local_deafened.load(Ordering::Relaxed),
                                    local_relay_hint.clone(),
                                    local_direct_addrs.clone(),
                                    &emit,
                                ) => r,
                            };
                            match auth {
                                Ok(AuthOutcome::Accepted(acc)) => {
                                    reconnected_same = Some((c, acc));
                                    break;
                                }
                                Ok(AuthOutcome::Rejected(reason)) => {
                                    c.close(1u32.into(), b"rejected");
                                    emit(AppEvent::AuthRejected { reason });
                                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                                    drop(room_psk);
                                    ep.close().await;
                                    return ClientSessionOutcome::Stopped;
                                }
                                Err(_) => {
                                    c.close(0u32.into(), b"auth retry err");
                                }
                            }
                        }
                        if quick_attempt == 1 && sleep_or_cancel(Duration::from_millis(600), &cancel).await {
                            break;
                        }
                    }
                    if cancel.is_cancelled() {
                        break;
                    }
                    if let Some(pair) = reconnected_same {
                        pending_accepted = Some(pair);
                        continue;
                    }
                }

                // Deterministically migrate across remaining members ordered by `join_order`
                let mut excluded_hosts = vec![current_host_id.clone()];
                let mut migrated_to_new_host = false;

                loop {
                    if cancel.is_cancelled() {
                        ep.close().await;
                        return ClientSessionOutcome::Stopped;
                    }
                    let candidates = select_migration_candidates(&last_roster, &excluded_hosts);
                    if candidates.is_empty() {
                        break;
                    }
                    let candidate = candidates[0].clone();
                    if candidate.endpoint_id == my_node_id {
                        info!(
                            "Local peer '{}' (join_order={}) elected as new Host!",
                            clean_username, candidate.join_order
                        );
                        emit(AppEvent::SessionChanged(SessionState::Migrating {
                            target_name: clean_username.clone(),
                        }));
                        let Some(snap) = latest_snapshot.take() else {
                            break;
                        };
                        let seed = build_host_migration_seed(
                            &snap,
                            &last_roster,
                            &excluded_hosts,
                            if snap.room_key_required {
                                room_psk.clone()
                            } else {
                                None
                            },
                        );
                        drop(snap);
                        drop(room_psk);
                        return ClientSessionOutcome::PromoteToHost(ClientMigrationPlan {
                            username: clean_username,
                            custom_relay_url: params.custom_relay_url,
                            relay_only: params.relay_only,
                            initial_muted: local_muted.load(Ordering::Relaxed),
                            initial_deafened: local_deafened.load(Ordering::Relaxed),
                            local_only: params.local_only,
                            migration_seed: seed,
                            existing_endpoint: Some(ep),
                        });
                    }

                    info!(
                        "Migrating to older member '{}' (join_order={})",
                        candidate.username, candidate.join_order
                    );
                    emit(AppEvent::SessionChanged(SessionState::Migrating {
                        target_name: candidate.username.clone(),
                    }));

                    let Ok(cand_addr) = peer_info_to_endpoint_addr(&candidate) else {
                        excluded_hosts.push(candidate.endpoint_id);
                        continue;
                    };

                    // Stagger initial candidate dial slightly so promoted Host can bind Endpoint
                    if excluded_hosts.len() == 1
                        && sleep_or_cancel(Duration::from_millis(350), &cancel).await
                    {
                        ep.close().await;
                        return ClientSessionOutcome::Stopped;
                    }

                    let deadline = Instant::now() + MIGRATION_CANDIDATE_TIMEOUT;
                    while Instant::now() < deadline {
                        if cancel.is_cancelled() {
                            ep.close().await;
                            return ClientSessionOutcome::Stopped;
                        }
                        let try_conn = tokio::select! {
                            _ = cancel.cancelled() => {
                                ep.close().await;
                                return ClientSessionOutcome::Stopped;
                            }
                            r = timeout(Duration::from_secs(2), ep.connect(cand_addr.clone(), EKIP_ALPN)) => r,
                        };
                        if let Ok(Ok(c)) = try_conn {
                            let auth = tokio::select! {
                                _ = cancel.cancelled() => {
                                    c.close(0u32.into(), b"cancelled");
                                    ep.close().await;
                                    return ClientSessionOutcome::Stopped;
                                }
                                r = perform_auth(
                                    &c,
                                    *ep.id().as_bytes(),
                                    room_psk.as_deref(),
                                    &clean_username,
                                    local_muted.load(Ordering::Relaxed),
                                    local_deafened.load(Ordering::Relaxed),
                                    local_relay_hint.clone(),
                                    local_direct_addrs.clone(),
                                    &emit,
                                ) => r,
                            };
                            match auth {
                                Ok(AuthOutcome::Accepted(acc)) => {
                                    let new_relay = params
                                        .custom_relay_url
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .and_then(|s| s.parse().ok());
                                    let new_code = format_room_code(cand_addr.id, new_relay.as_ref());
                                    current_host_addr = cand_addr;
                                    current_host_id = candidate.endpoint_id.clone();
                                    current_room_code = new_code;
                                    pending_migrated_host_name = Some(candidate.username.clone());
                                    pending_accepted = Some((c, acc));
                                    migrated_to_new_host = true;
                                    break;
                                }
                                Ok(AuthOutcome::Rejected(reason)) => {
                                    c.close(1u32.into(), b"rejected");
                                    emit(AppEvent::AuthRejected { reason });
                                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                                    drop(room_psk);
                                    ep.close().await;
                                    return ClientSessionOutcome::Stopped;
                                }
                                Err(e) => {
                                    debug!("Migration auth attempt to {} failed: {:#}", candidate.username, e);
                                    c.close(0u32.into(), b"mig auth err");
                                }
                            }
                        }
                        if sleep_or_cancel(Duration::from_millis(350), &cancel).await {
                            ep.close().await;
                            return ClientSessionOutcome::Stopped;
                        }
                    }

                    if migrated_to_new_host {
                        break;
                    }
                    warn!(
                        "Migration candidate '{}' unreachable; failing over to next oldest member",
                        candidate.username
                    );
                    excluded_hosts.push(candidate.endpoint_id);
                }

                if migrated_to_new_host {
                    continue;
                }

                // Fallback to regular exponential-backoff Auto-Reconnect if all migration options exhausted
                attempt = 1;
                if !handle_reconnect_delay(
                    &mut attempt,
                    has_connected_once,
                    "Host disconnected",
                    &mut action_rx,
                    &emit,
                    &cancel,
                )
                .await
                {
                    break;
                }
            }
        }
    }

    drop(room_psk);
    emit(AppEvent::SafetyCodeUpdated(None));
    emit(AppEvent::RoomSecurityModeChanged {
        room_key_active: false,
    });
    emit(AppEvent::RoomLockChanged(false));
    ep.close().await;
    emit(AppEvent::SessionChanged(SessionState::Disconnected));
    ClientSessionOutcome::Stopped
}

async fn handle_reconnect_delay(
    attempt: &mut u32,
    has_connected_once: bool,
    reason: &str,
    action_rx: &mut mpsc::Receiver<ClientAction>,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> bool {
    let idx = (*attempt as usize).saturating_sub(1);
    if has_connected_once && idx >= RECONNECT_BACKOFF_SECS.len() {
        emit(AppEvent::SessionChanged(SessionState::ReconnectPaused {
            last_attempt: *attempt,
            reason: reason.to_string(),
        }));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return false,
                act = action_rx.recv() => {
                    match act {
                        Some(ClientAction::RetryConnect) => {
                            *attempt = 1;
                            return true;
                        }
                        Some(_) => {}
                        None => return false,
                    }
                }
            }
        }
    }

    let wait_secs = if has_connected_once {
        RECONNECT_BACKOFF_SECS[idx]
    } else if *attempt == 1 {
        2
    } else {
        5
    };
    emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
        attempt: *attempt,
    }));
    if sleep_or_cancel(Duration::from_secs(wait_secs), cancel).await {
        return false;
    }
    *attempt = attempt.saturating_add(1);
    true
}

fn build_host_migration_seed(
    snap: &MigrationSnapshot,
    roster: &[PeerInfo],
    excluded_hosts: &[String],
    room_psk: Option<Zeroizing<[u8; 32]>>,
) -> HostMigrationSeed {
    let max_pid = roster.iter().map(|p| p.peer_id).max().unwrap_or(1).max(1);
    let max_ord = roster.iter().map(|p| p.join_order).max().unwrap_or(0);
    let mut admitted: Vec<String> = snap.session_admitted.clone();
    for p in roster {
        if !excluded_hosts.contains(&p.endpoint_id) && !admitted.contains(&p.endpoint_id) {
            admitted.push(p.endpoint_id.clone());
        }
    }
    admitted.retain(|id| {
        !excluded_hosts.contains(id)
            && !snap.banned_peers.iter().any(|(banned_id, _)| banned_id == id)
    });

    HostMigrationSeed {
        room_psk,
        room_key_required: snap.room_key_required,
        room_locked: snap.room_locked,
        require_approval: snap.require_approval,
        next_peer_id: snap.next_peer_id.max(max_pid.saturating_add(1)),
        next_join_order: snap.next_join_order.max(max_ord.saturating_add(1)),
        session_admitted: admitted,
        trusted_peers: snap
            .trusted_peers
            .iter()
            .filter(|(node_id, _)| {
                !snap.banned_peers.iter().any(|(banned_id, _)| banned_id == node_id)
            })
            .map(|(node_id, display_name)| crate::config::TrustedPeer {
                node_id: node_id.clone(),
                display_name: display_name.clone(),
                added_at: unix_ms(),
            })
            .collect(),
        banned_peers: snap
            .banned_peers
            .iter()
            .map(|(node_id, display_name)| crate::config::BannedPeer {
                node_id: node_id.clone(),
                display_name: display_name.clone(),
            })
            .collect(),
    }
}

struct AuthAccepted {
    your_peer_id: PeerId,
    roster: Vec<PeerInfo>,
    send_stream: SendStream,
    recv_stream: RecvStream,
    link_tx: LinkTx,
    link_rx: LinkRx,
    room_crypto: RoomSessionCrypto,
    room_locked: bool,
    require_approval: bool,
    migration_snapshot: MigrationSnapshot,
}

enum AuthOutcome {
    Accepted(AuthAccepted),
    Rejected(String),
}

enum ConnectedExit {
    UserCancelled,
    HostLost,
    HostMigrating,
    Kicked(String),
}

#[allow(clippy::too_many_arguments)]
async fn perform_auth(
    conn: &Connection,
    client_endpoint_bytes: [u8; 32],
    room_psk: Option<&[u8; 32]>,
    username: &str,
    muted: bool,
    deafened: bool,
    relay_url: Option<String>,
    direct_addrs: Vec<String>,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
) -> Result<AuthOutcome> {
    let host_endpoint_bytes = *conn.remote_id().as_bytes();
    let username = username.to_string();

    enum PromptReplyWait {
        Standard {
            send_stream: SendStream,
            recv_stream: RecvStream,
            link_tx: LinkTx,
            link_rx: LinkRx,
        },
        WaitingApproval {
            send_stream: SendStream,
            recv_stream: RecvStream,
            link_tx: LinkTx,
            link_rx: LinkRx,
        },
        EarlyReject(String),
    }

    let wait_mode = timeout(AUTH_TIMEOUT, async {
        let (mut send_stream, mut recv_stream) =
            conn.accept_bi().await.context("accept control stream")?;

        let link_cipher = match perform_link_handshake(
            false,
            &client_endpoint_bytes,
            &host_endpoint_bytes,
            &mut send_stream,
            &mut recv_stream,
        )
        .await
        {
            Ok(cipher) => cipher,
            Err(err) => {
                if let Some(HandshakeError::VersionMismatch { .. }) = err.downcast_ref::<HandshakeError>() {
                    return Ok(PromptReplyWait::EarlyReject(
                        "Version mismatch — please update Ekip".to_string(),
                    ));
                }
                return Err(err);
            }
        };
        let (mut link_tx, mut link_rx) = link_cipher.split();

        let challenge_msg = read_encrypted_control_message(&mut recv_stream, &mut link_rx)
            .await?
            .context("EOF waiting for auth prompt")?;

        match challenge_msg {
            ControlMessage::JoinReject { reason } => {
                return Ok(PromptReplyWait::EarlyReject(reason));
            }
            ControlMessage::TrustedPrompt => {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut link_tx,
                    &ControlMessage::TrustedJoin {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    },
                )
                .await?;
                Ok(PromptReplyWait::Standard {
                    send_stream,
                    recv_stream,
                    link_tx,
                    link_rx,
                })
            }
            ControlMessage::DirectPrompt => {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut link_tx,
                    &ControlMessage::DirectJoin {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    },
                )
                .await?;
                Ok(PromptReplyWait::Standard {
                    send_stream,
                    recv_stream,
                    link_tx,
                    link_rx,
                })
            }
            ControlMessage::AuthChallenge { challenge } => {
                let Some(psk) = room_psk else {
                    let _ = write_encrypted_control_message(
                        &mut send_stream,
                        &mut link_tx,
                        &ControlMessage::Disconnect,
                    )
                    .await;
                    let _ = send_stream.finish();
                    return Ok(PromptReplyWait::EarlyReject(
                        "This room requires a 256-bit Room Key.".to_string(),
                    ));
                };

                let proof = compute_auth_proof(
                    psk,
                    challenge.as_bytes(),
                    &host_endpoint_bytes,
                    &client_endpoint_bytes,
                );

                write_encrypted_control_message(
                    &mut send_stream,
                    &mut link_tx,
                    &ControlMessage::AuthResponse {
                        proof: SecretKey32(proof),
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    },
                )
                .await?;
                Ok(PromptReplyWait::Standard {
                    send_stream,
                    recv_stream,
                    link_tx,
                    link_rx,
                })
            }
            ControlMessage::KnockPrompt => {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut link_tx,
                    &ControlMessage::KnockRequest {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    },
                )
                .await?;
                emit(AppEvent::SessionChanged(SessionState::WaitingForApproval));
                Ok(PromptReplyWait::WaitingApproval {
                    send_stream,
                    recv_stream,
                    link_tx,
                    link_rx,
                })
            }
            _ => bail!("expected AuthChallenge, TrustedPrompt, DirectPrompt, or KnockPrompt"),
        }
    })
    .await
    .context("auth timeout")??;

    let (send_stream, recv_stream, link_tx, link_rx, reply) = match wait_mode {
        PromptReplyWait::EarlyReject(reason) => return Ok(AuthOutcome::Rejected(reason)),
        PromptReplyWait::Standard {
            send_stream,
            mut recv_stream,
            link_tx,
            mut link_rx,
        } => {
            let first = timeout(
                AUTH_TIMEOUT,
                read_encrypted_control_message(&mut recv_stream, &mut link_rx),
            )
            .await
            .context("auth reply timeout")??
            .context("EOF waiting for JoinAccept/JoinReject")?;

            let final_reply = if matches!(first, ControlMessage::WaitingForApprovalNotice) {
                emit(AppEvent::SessionChanged(SessionState::WaitingForApproval));
                match timeout(
                    KNOCK_WAIT_TIMEOUT,
                    read_encrypted_control_message(&mut recv_stream, &mut link_rx),
                )
                .await
                {
                    Ok(Ok(Some(msg))) => msg,
                    Ok(Ok(None)) | Ok(Err(_)) => {
                        bail!("EOF waiting for host approval")
                    }
                    Err(_) => ControlMessage::JoinReject {
                        reason: "Join request declined".to_string(),
                    },
                }
            } else {
                first
            };
            (send_stream, recv_stream, link_tx, link_rx, final_reply)
        }
        PromptReplyWait::WaitingApproval {
            send_stream,
            mut recv_stream,
            link_tx,
            mut link_rx,
        } => {
            let reply = match timeout(
                KNOCK_WAIT_TIMEOUT,
                read_encrypted_control_message(&mut recv_stream, &mut link_rx),
            )
            .await
            {
                Ok(Ok(Some(msg))) => msg,
                Ok(Ok(None)) | Ok(Err(_)) => bail!("EOF waiting for host approval"),
                Err(_) => ControlMessage::JoinReject {
                    reason: "Join request declined".to_string(),
                },
            };
            (send_stream, recv_stream, link_tx, link_rx, reply)
        }
    };

    match reply {
        ControlMessage::JoinAccept {
            your_peer_id,
            roster,
            key_epoch,
            room_master_key,
            session_salt,
            host_psk_proof,
            room_locked,
            require_approval,
            migration_snapshot,
        } => {
            // Fail closed if the user supplied a Room Key but the host is not running in Room Key mode.
            if room_psk.is_some() && !migration_snapshot.room_key_required {
                return Ok(AuthOutcome::Rejected(
                    "Host does not require a Room Key — refusing downgrade.".to_string(),
                ));
            }
            let eff_psk = if migration_snapshot.room_key_required {
                let Some(psk) = room_psk else {
                    bail!("server accepted Room Key session without local Room Key");
                };
                let Some(proof) = host_psk_proof else {
                    return Ok(AuthOutcome::Rejected(
                        "Host failed Room Key confirmation check (missing proof).".to_string(),
                    ));
                };
                if !verify_host_psk_proof(
                    psk,
                    &session_salt,
                    key_epoch,
                    &host_endpoint_bytes,
                    &client_endpoint_bytes,
                    room_master_key.as_bytes(),
                    proof.as_bytes(),
                ) {
                    return Ok(AuthOutcome::Rejected(
                        "Host failed Room Key confirmation check (invalid proof).".to_string(),
                    ));
                }
                Some(psk)
            } else {
                None
            };
            let room_crypto = RoomSessionCrypto::from_material(
                key_epoch,
                Zeroizing::new(*room_master_key.as_bytes()),
                session_salt,
                host_endpoint_bytes,
                eff_psk,
                None,
            )?;
            Ok(AuthOutcome::Accepted(AuthAccepted {
                your_peer_id,
                roster,
                send_stream,
                recv_stream,
                link_tx,
                link_rx,
                room_crypto,
                room_locked,
                require_approval,
                migration_snapshot,
            }))
        }
        ControlMessage::JoinReject { reason } => Ok(AuthOutcome::Rejected(reason)),
        _ => bail!("unexpected auth reply message"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_connected_loop(
    conn: Connection,
    my_peer_id: PeerId,
    my_node_id: String,
    my_username: String,
    mut send_stream: SendStream,
    mut recv_stream: RecvStream,
    mut link_tx: LinkTx,
    mut link_rx: LinkRx,
    room_crypto: RoomSessionCrypto,
    mut peer_names: HashMap<PeerId, String>,
    mut roster: Vec<PeerInfo>,
    mut latest_snapshot: MigrationSnapshot,
    action_rx: &mut mpsc::Receiver<ClientAction>,
    voice_out_rx: &mut mpsc::Receiver<Bytes>,
    voice_in_tx: &mpsc::Sender<Bytes>,
    voice_pad_sink: &Option<Arc<dyn AudioBackendSink>>,
    local_muted: &AtomicBool,
    local_deafened: &AtomicBool,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> (ConnectedExit, Vec<PeerInfo>, MigrationSnapshot) {
    let shared_crypto = Arc::new(std::sync::RwLock::new(Arc::new(room_crypto)));
    let upload_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_UPLOADS));

    let uni_cancel = cancel.child_token();
    let uni_handle = tokio::spawn({
        let conn = conn.clone();
        let emit = emit.clone();
        let crypto = shared_crypto.clone();
        let upload_sem = upload_sem.clone();
        let uni_cancel = uni_cancel.clone();
        async move {
            loop {
                tokio::select! {
                    _ = uni_cancel.cancelled() => break,
                    res = conn.accept_uni() => {
                        match res {
                            Ok(recv) => {
                                let Ok(permit) = upload_sem.clone().try_acquire_owned() else {
                                    debug!("Dropped incoming file stream: max concurrent uploads reached");
                                    continue;
                                };
                                let emit = emit.clone();
                                let crypto = crypto.clone();
                                tokio::spawn(async move {
                                    let _p = permit;
                                    handle_client_incoming_file(recv, crypto, emit).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        }
    });

    let exit = run_connected_loop_inner(
        &conn,
        my_peer_id,
        &my_node_id,
        &my_username,
        &mut send_stream,
        &mut recv_stream,
        &mut link_tx,
        &mut link_rx,
        &shared_crypto,
        &mut peer_names,
        &mut roster,
        &mut latest_snapshot,
        action_rx,
        voice_out_rx,
        voice_in_tx,
        voice_pad_sink,
        local_muted,
        local_deafened,
        emit,
        cancel,
    )
    .await;

    uni_cancel.cancel();
    let _ = uni_handle.await;
    if let Ok(mut guard) = shared_crypto.write() {
        if let Some(rc) = Arc::get_mut(&mut *guard) {
            rc.zeroize();
        }
    }
    (exit, roster, latest_snapshot)
}

#[allow(clippy::too_many_arguments)]
async fn run_connected_loop_inner(
    conn: &Connection,
    my_peer_id: PeerId,
    my_node_id: &str,
    my_username: &str,
    send_stream: &mut SendStream,
    recv_stream: &mut RecvStream,
    link_tx: &mut LinkTx,
    link_rx: &mut LinkRx,
    shared_crypto: &Arc<std::sync::RwLock<Arc<RoomSessionCrypto>>>,
    peer_names: &mut HashMap<PeerId, String>,
    roster: &mut Vec<PeerInfo>,
    latest_snapshot: &mut MigrationSnapshot,
    action_rx: &mut mpsc::Receiver<ClientAction>,
    voice_out_rx: &mut mpsc::Receiver<Bytes>,
    voice_in_tx: &mpsc::Sender<Bytes>,
    voice_pad_sink: &Option<Arc<dyn AudioBackendSink>>,
    local_muted: &AtomicBool,
    local_deafened: &AtomicBool,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> ConnectedExit {
    let mut metrics_tick = tokio::time::interval(Duration::from_secs(1));
    let mut hb_tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ping_seq: u64 = 1;
    let mut last_host_rx = Instant::now();
    let mut prev_tx: u64 = 0;
    let mut prev_rx: u64 = 0;
    let mut prev_sent_pkts: u64 = 0;
    let mut prev_lost_pkts: u64 = 0;
    let mut prev_time = Instant::now();
    let mut voice_pkt_count: u32 = 0;
    let mut cpu_sampler = ProcessCpuSampler::new();
    let mut seal_scratch = Vec::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
    let mut open_scratch = Vec::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
    let mut dgram_scratch = bytes::BytesMut::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
    let mut replay_filter = VoiceReplayFilter::new();

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = write_encrypted_control_message(send_stream, link_tx, &ControlMessage::Disconnect).await;
                let _ = send_stream.finish();
                conn.close(0u32.into(), b"user disconnect");
                return ConnectedExit::UserCancelled;
            }
            maybe_act = action_rx.recv() => {
                match maybe_act {
                    Some(ClientAction::SendChat(mut raw_text)) => {
                        if let Some(mut text) = sanitize_chat_text(&raw_text) {
                            let sealed_res = {
                                shared_crypto
                                    .read()
                                    .map_err(|_| anyhow::anyhow!("crypto lock poisoned"))
                                    .and_then(|c| c.seal_chat_tx(my_peer_id, &text))
                            };
                            text.zeroize();
                            raw_text.zeroize();
                            if let Ok(sealed) = sealed_res {
                                if write_encrypted_control_message(
                                    send_stream,
                                    link_tx,
                                    &ControlMessage::ChatSend { sealed },
                                )
                                .await
                                .is_err()
                                {
                                    return ConnectedExit::HostLost;
                                }
                            }
                        } else {
                            raw_text.zeroize();
                        }
                    }
                    Some(ClientAction::DeleteMessage { msg_id }) => {
                        if write_encrypted_control_message(
                            send_stream,
                            link_tx,
                            &ControlMessage::DeleteMessage { msg_id },
                        )
                        .await
                        .is_err()
                        {
                            return ConnectedExit::HostLost;
                        }
                    }
                    Some(ClientAction::SendAttachment {
                        transfer_id,
                        file_name,
                        mime_type,
                        kind,
                        mut bytes,
                    }) => {
                        let size_bytes = bytes.len() as u64;
                        if size_bytes == 0 || size_bytes > MAX_FILE_TRANSFER_BYTES {
                            bytes.zeroize();
                            emit(AppEvent::AttachmentFailed {
                                transfer_id,
                                file_name,
                                reason: "Attachment exceeds 50 MB size limit.".into(),
                            });
                            continue;
                        }
                        if matches!(kind, AttachmentKind::Image) {
                            if bytes.len() as u64 > MAX_IMAGE_BYTES {
                                bytes.zeroize();
                                emit(AppEvent::AttachmentFailed {
                                    transfer_id,
                                    file_name,
                                    reason: "Image exceeds 8 MB size limit.".into(),
                                });
                                continue;
                            }
                            if let Err(err) = validate_image_attachment(&bytes) {
                                bytes.zeroize();
                                emit(AppEvent::AttachmentFailed {
                                    transfer_id,
                                    file_name,
                                    reason: format!("Invalid image: {err}"),
                                });
                                continue;
                            }
                        }
                        let clean_file = sanitize_file_name(&file_name);
                        let ts = unix_ms();
                        let crypto_arc = match shared_crypto.read() {
                            Ok(c) => Arc::clone(&*c),
                            Err(_) => {
                                bytes.zeroize();
                                continue;
                            }
                        };
                        let header = FileStreamHeader {
                            transfer_id,
                            sender_id: my_peer_id,
                            sender_node_id: my_node_id.to_string(),
                            sender_name: my_username.to_string(),
                            file_name: clean_file.clone(),
                            mime_type: mime_type.clone(),
                            size_bytes,
                            kind: kind.into(),
                            sent_at_unix_ms: ts,
                            key_epoch: crypto_arc.epoch(),
                        };
                        let conn_tx = conn.clone();
                        let emit_tx = emit.clone();
                        tokio::spawn(async move {
                            let hdr_prog = header.clone();
                            let emit_prog = emit_tx.clone();
                            match send_encrypted_attachment_on_conn(
                                &conn_tx,
                                &crypto_arc,
                                &header,
                                &bytes,
                                |done| {
                                    emit_prog(AppEvent::AttachmentProgress {
                                        transfer_id: hdr_prog.transfer_id,
                                        sender_id: hdr_prog.sender_id,
                                        sender_node_id: hdr_prog.sender_node_id.clone(),
                                        sender_name: hdr_prog.sender_name.clone(),
                                        file_name: hdr_prog.file_name.clone(),
                                        mime_type: hdr_prog.mime_type.clone(),
                                        kind,
                                        total_bytes: hdr_prog.size_bytes,
                                        bytes_transferred: done,
                                        sent_at_unix_ms: hdr_prog.sent_at_unix_ms,
                                    });
                                },
                            )
                            .await
                            {
                                Ok(()) => {
                                    emit_tx(AppEvent::AttachmentCompleted {
                                        transfer_id,
                                        sender_id: my_peer_id,
                                        sender_node_id: header.sender_node_id,
                                        sender_name: header.sender_name,
                                        file_name: clean_file,
                                        mime_type,
                                        kind,
                                        bytes: Bytes::from(bytes),
                                        sent_at_unix_ms: ts,
                                    });
                                }
                                Err(err) => {
                                    bytes.zeroize();
                                    emit_tx(AppEvent::AttachmentFailed {
                                        transfer_id,
                                        file_name: clean_file,
                                        reason: format!("Upload failed: {err}"),
                                    });
                                }
                            }
                        });
                    }
                    Some(ClientAction::UpdateLocalMuteState { muted, deafened }) => {
                        local_muted.store(muted, Ordering::Relaxed);
                        local_deafened.store(deafened, Ordering::Relaxed);
                        if write_encrypted_control_message(
                            send_stream,
                            link_tx,
                            &ControlMessage::StateUpdate {
                                peer_id: 0,
                                muted,
                                deafened,
                            },
                        )
                        .await
                        .is_err()
                        {
                            return ConnectedExit::HostLost;
                        }
                    }
                    Some(ClientAction::RetryConnect) => {}
                    None => {
                        conn.close(0u32.into(), b"channel closed");
                        return ConnectedExit::UserCancelled;
                    }
                }
            }
            _ = hb_tick.tick() => {
                if last_host_rx.elapsed() >= HEARTBEAT_STALE_TIMEOUT {
                    warn!("Host heartbeat timed out after {:?}", last_host_rx.elapsed());
                    return ConnectedExit::HostLost;
                }
                let ping = ControlMessage::Ping { seq: ping_seq };
                ping_seq = ping_seq.wrapping_add(1);
                if write_encrypted_control_message(send_stream, link_tx, &ping).await.is_err() {
                    return ConnectedExit::HostLost;
                }
            }
            maybe_voice_out = voice_out_rx.recv() => {
                if let Some(dgram) = maybe_voice_out {
                    if let Ok(dg) = VoiceDatagram::decode_bytes(dgram) {
                        let pad_bucket = voice_pad_sink
                            .as_ref()
                            .map_or(0, |s| s.voice_pad_bucket());
                        let seal_res = shared_crypto
                            .read()
                            .map_err(|_| anyhow::anyhow!("crypto lock poisoned"))
                            .and_then(|c| {
                                c.seal_voice_padded_into(
                                    my_peer_id,
                                    dg.target_peer_id,
                                    dg.audio_seq,
                                    dg.flags,
                                    &dg.opus_data,
                                    pad_bucket,
                                    &mut seal_scratch,
                                )
                            });
                        if seal_res.is_ok() && seal_scratch.len() <= MAX_VOICE_DATAGRAM_BYTES {
                            let _ = conn.send_datagram(Bytes::copy_from_slice(&seal_scratch));
                            voice_pkt_count = voice_pkt_count.saturating_add(1);
                        }
                    }
                }
            }
            dgram_res = conn.read_datagram() => {
                match dgram_res {
                    Ok(raw) => {
                        last_host_rx = Instant::now();
                        if raw.len() >= 6 && raw.len() <= MAX_VOICE_DATAGRAM_BYTES && !local_deafened.load(Ordering::Relaxed) {
                            let pkt_epoch = u16::from_be_bytes([raw[4], raw[5]]);
                            let opened = shared_crypto
                                .read()
                                .ok()
                                .and_then(|c| c.open_voice_into(&raw, &mut open_scratch).ok());
                            if let Some((sender_id, target_peer_id, audio_seq, flags, plain_len)) = opened {
                                let fresh = replay_filter.check_and_record(sender_id, pkt_epoch, audio_seq);
                                let is_dummy = (flags & FLAG_DUMMY) != 0;
                                let is_empty_non_eot =
                                    plain_len == 0 && (flags & FLAG_END_OF_TALKSPURT) == 0;
                                if fresh
                                    && !is_dummy
                                    && !is_empty_non_eot
                                    && sender_id != my_peer_id
                                    && (target_peer_id == 0 || target_peer_id == my_peer_id)
                                {
                                    if let Ok(plain_dg) = VoiceDatagram::encode_parts_into(
                                        sender_id,
                                        target_peer_id,
                                        audio_seq,
                                        flags,
                                        &open_scratch[..plain_len],
                                        &mut dgram_scratch,
                                    ) {
                                        voice_pkt_count = voice_pkt_count.saturating_add(1);
                                        let _ = voice_in_tx.try_send(plain_dg);
                                    }
                                }
                                open_scratch.zeroize();
                                open_scratch.clear();
                            }
                        }
                    }
                    Err(_) => return ConnectedExit::HostLost,
                }
            }
            ctrl_res = read_encrypted_control_message(recv_stream, link_rx) => {
                match ctrl_res {
                    Ok(Some(msg)) => {
                        last_host_rx = Instant::now();
                        match msg {
                        ControlMessage::PeerJoined(info) => {
                            peer_names.insert(info.peer_id, info.username.clone());
                            roster.retain(|p| p.peer_id != info.peer_id && p.endpoint_id != info.endpoint_id);
                            roster.push(info.clone());
                            roster.sort_by_key(|p| p.join_order);
                            emit(AppEvent::ChatReceived(ChatEntry::System {
                                text: format!("{} joined the room", info.username),
                                sent_at_unix_ms: unix_ms(),
                            }));
                            emit(AppEvent::PeerJoined(PeerDisplay {
                                peer_id: info.peer_id,
                                endpoint_id: info.endpoint_id,
                                username: info.username,
                                muted: info.muted,
                                deafened: info.deafened,
                                is_host: info.is_host,
                                speaking: false,
                            }));
                        }
                        ControlMessage::PeerLeft { peer_id, reason } => {
                            replay_filter.remove_sender(peer_id);
                            roster.retain(|p| p.peer_id != peer_id);
                            let name = peer_names
                                .remove(&peer_id)
                                .unwrap_or_else(|| format!("Peer {peer_id}"));
                            emit(AppEvent::ChatReceived(ChatEntry::System {
                                text: format!("{name} {}", reason.label()),
                                sent_at_unix_ms: unix_ms(),
                            }));
                            emit(AppEvent::PeerLeft {
                                peer_id,
                                username: name,
                                reason: reason.label().to_string(),
                            });
                        }
                        ControlMessage::StateUpdate { peer_id, muted, deafened } => {
                            if let Some(p) = roster.iter_mut().find(|p| p.peer_id == peer_id) {
                                p.muted = muted;
                                p.deafened = deafened;
                            }
                            emit(AppEvent::PeerStateUpdated { peer_id, muted, deafened });
                        }
                        ControlMessage::ChatBroadcast {
                            msg_id,
                            sender_id,
                            sender_node_id,
                            sender_name,
                            sent_at_unix_ms,
                            sealed,
                        } => {
                            let opened = shared_crypto.read().ok().and_then(|c| {
                                c.open_chat_broadcast(
                                    msg_id,
                                    sender_id,
                                    sent_at_unix_ms,
                                    &sender_node_id,
                                    &sealed,
                                )
                                .ok()
                            });
                            if let Some(raw_text) = opened {
                                if let Some(text) = sanitize_chat_text(&raw_text) {
                                    emit(AppEvent::ChatReceived(ChatEntry::User {
                                        msg_id,
                                        sender_id,
                                        sender_node_id,
                                        sender_name,
                                        text,
                                        sent_at_unix_ms,
                                    }));
                                }
                            }
                        }
                        ControlMessage::SessionRekey {
                            key_epoch,
                            master_key,
                            session_salt,
                            drop_previous_voice,
                        } => {
                            if let Ok(mut guard) = shared_crypto.write() {
                                match guard.rotate_to(
                                    key_epoch,
                                    Zeroizing::new(*master_key.as_bytes()),
                                    session_salt,
                                    drop_previous_voice,
                                ) {
                                    Ok(rotated) => {
                                        let ep = rotated.epoch();
                                        let prev_ep = rotated.previous_voice_epoch();
                                        let code = rotated.safety_code().to_string();
                                        *guard = Arc::new(rotated);
                                        replay_filter.retain_epoch(ep, prev_ep);
                                        emit(AppEvent::SafetyCodeUpdated(Some(code)));
                                    }
                                    Err(err) => {
                                        warn!("Session rekey failed: {err:#}");
                                        return ConnectedExit::HostLost;
                                    }
                                }
                            }
                        }
                        ControlMessage::RoomLockUpdated { locked } => {
                            emit(AppEvent::RoomLockChanged(locked));
                        }
                        ControlMessage::RequireApprovalUpdated { enabled } => {
                            emit(AppEvent::RequireApprovalChanged(enabled));
                        }
                        ControlMessage::MigrationStateUpdated(snap) => {
                            *latest_snapshot = snap;
                        }
                        ControlMessage::Ping { seq } => {
                            if write_encrypted_control_message(
                                send_stream,
                                link_tx,
                                &ControlMessage::Pong { seq },
                            )
                            .await
                            .is_err()
                            {
                                return ConnectedExit::HostLost;
                            }
                        }
                        ControlMessage::Pong { .. } => {}
                        ControlMessage::DeleteMessage { msg_id } => {
                            emit(AppEvent::MessageDeleted { msg_id });
                        }
                        ControlMessage::Kicked { reason } => {
                            conn.close(3u32.into(), b"kicked");
                            return ConnectedExit::Kicked(reason);
                        }
                        ControlMessage::HostMigrating => {
                            conn.close(0u32.into(), b"host migrating");
                            return ConnectedExit::HostMigrating;
                        }
                        ControlMessage::Disconnect => {
                            return ConnectedExit::HostLost;
                        }
                        _ => {}
                        }
                    }
                    Ok(None) | Err(_) => return ConnectedExit::HostLost,
                }
            }
            _ = metrics_tick.tick() => {
                let now = Instant::now();
                let dt = (now - prev_time).as_secs_f32().max(0.05);
                prev_time = now;

                let stats = conn.stats();
                let d_tx = stats.udp_tx.bytes.saturating_sub(prev_tx);
                let d_rx = stats.udp_rx.bytes.saturating_sub(prev_rx);
                prev_tx = stats.udp_tx.bytes;
                prev_rx = stats.udp_rx.bytes;

                let d_sent = stats.sent_packets.saturating_sub(prev_sent_pkts);
                let d_lost = stats.lost_packets.saturating_sub(prev_lost_pkts);
                prev_sent_pkts = stats.sent_packets;
                prev_lost_pkts = stats.lost_packets;

                let mut path_kind = Some(PathKind::Connecting);
                let mut rtt_ms = None;
                for path in conn.paths().iter() {
                    if path.is_selected() {
                        path_kind = Some(if path.is_ip() {
                            PathKind::Direct
                        } else if path.is_relay() {
                            PathKind::Relay
                        } else {
                            PathKind::Connecting
                        });
                        rtt_ms = Some(path.rtt().as_millis() as u32);
                        break;
                    }
                }

                let loss_pct = if d_sent + d_lost > 0 {
                    (d_lost as f32 / (d_sent + d_lost) as f32) * 100.0
                } else {
                    0.0
                };
                let pkt_rate = (voice_pkt_count as f32 / dt).round() as u32;
                voice_pkt_count = 0;

                emit(AppEvent::MetricsUpdated(NetworkMetrics {
                    path_kind,
                    rtt_ms,
                    tx_kbps: (d_tx as f32 / 1024.0) / dt,
                    rx_kbps: (d_rx as f32 / 1024.0) / dt,
                    voice_pkt_per_sec: pkt_rate,
                    est_loss_pct: loss_pct,
                    process_cpu_pct: cpu_sampler.sample_pct(),
                }));
            }
        }
    }
}

async fn handle_client_incoming_file(
    mut recv: RecvStream,
    shared_crypto: Arc<std::sync::RwLock<Arc<RoomSessionCrypto>>>,
    emit: Arc<dyn Fn(AppEvent) + Send + Sync>,
) {
    let crypto_arc = match shared_crypto.read() {
        Ok(c) => Arc::clone(&*c),
        Err(_) => return,
    };

    let (header, transfer_nonce) = match read_encrypted_file_header(&mut recv, &crypto_arc).await {
        Ok(h) => h,
        Err(err) => {
            warn!("Rejected incoming attachment stream: {err:#}");
            return;
        }
    };
    let kind: AttachmentKind = header.kind.into();
    if matches!(kind, AttachmentKind::Image) && header.size_bytes > MAX_IMAGE_BYTES {
        warn!(
            "Rejected incoming oversized image '{}' ({} bytes)",
            header.file_name, header.size_bytes
        );
        emit(AppEvent::AttachmentFailed {
            transfer_id: header.transfer_id,
            file_name: header.file_name,
            reason: "Image exceeds 8 MB size limit.".into(),
        });
        return;
    }
    emit(AppEvent::AttachmentProgress {
        transfer_id: header.transfer_id,
        sender_id: header.sender_id,
        sender_node_id: header.sender_node_id.clone(),
        sender_name: header.sender_name.clone(),
        file_name: header.file_name.clone(),
        mime_type: header.mime_type.clone(),
        kind,
        total_bytes: header.size_bytes,
        bytes_transferred: 0,
        sent_at_unix_ms: header.sent_at_unix_ms,
    });

    let header_ref = header.clone();
    let mut bytes = match read_encrypted_file_payload_streaming(&mut recv, &crypto_arc, &header, &transfer_nonce, |done| {
        emit(AppEvent::AttachmentProgress {
            transfer_id: header_ref.transfer_id,
            sender_id: header_ref.sender_id,
            sender_node_id: header_ref.sender_node_id.clone(),
            sender_name: header_ref.sender_name.clone(),
            file_name: header_ref.file_name.clone(),
            mime_type: header_ref.mime_type.clone(),
            kind,
            total_bytes: header_ref.size_bytes,
            bytes_transferred: done,
            sent_at_unix_ms: header_ref.sent_at_unix_ms,
        });
    })
    .await
    {
        Ok(b) => b,
        Err(err) => {
            emit(AppEvent::AttachmentFailed {
                transfer_id: header.transfer_id,
                file_name: header.file_name,
                reason: format!("Download interrupted: {err}"),
            });
            return;
        }
    };

    if matches!(kind, AttachmentKind::Image) {
        if let Err(err) = validate_image_attachment(&bytes) {
            bytes.zeroize();
            emit(AppEvent::AttachmentFailed {
                transfer_id: header.transfer_id,
                file_name: header.file_name,
                reason: format!("Rejected invalid image: {err}"),
            });
            return;
        }
    }

    emit(AppEvent::AttachmentCompleted {
        transfer_id: header.transfer_id,
        sender_id: header.sender_id,
        sender_node_id: header.sender_node_id,
        sender_name: header.sender_name,
        file_name: header.file_name,
        mime_type: header.mime_type,
        kind,
        bytes: Bytes::from(bytes),
        sent_at_unix_ms: header.sent_at_unix_ms,
    });
}

async fn sleep_or_cancel(dur: Duration, cancel: &CancellationToken) -> bool {
    tokio::select! {
        _ = cancel.cancelled() => true,
        _ = tokio::time::sleep(dur) => false,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
