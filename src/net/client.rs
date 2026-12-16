use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, SecretKey};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use zeroize::{Zeroize, Zeroizing};

use crate::net::endpoint::{build_ekip_endpoint, EndpointProfile, EKIP_ALPN};
use crate::net::events::{
    AppEvent, AttachmentKind, ChatEntry, NetworkMetrics, PathKind, PeerDisplay, SessionState,
};
use crate::net::ProcessCpuSampler;
use crate::protocol::auth::{compute_auth_proof, derive_room_psk};
use crate::protocol::crypto::{
    perform_link_handshake, HandshakeError, LinkRx, LinkTx, RoomSessionCrypto,
};
use crate::protocol::file_transfer::{
    read_encrypted_file_header, read_encrypted_file_payload_streaming, sanitize_file_name,
    send_encrypted_attachment_on_conn, validate_image_attachment, FileStreamHeader,
    MAX_FILE_TRANSFER_BYTES, MAX_IMAGE_BYTES,
};
use crate::protocol::messages::{
    read_encrypted_control_message, write_encrypted_control_message, ControlMessage,
    VoiceDatagram, MAX_VOICE_DATAGRAM_BYTES,
};
use crate::protocol::room_code::parse_room_code;
use crate::protocol::types::{sanitize_chat_text, sanitize_username, PeerId};

const AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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
}

pub struct ClientLaunchParams {
    pub username: String,
    pub room_code: String,
    pub password: Option<String>,
    pub custom_relay_url: Option<String>,
    pub initial_muted: bool,
    pub initial_deafened: bool,
    pub secret_key: SecretKey,
    pub local_only: bool,
    pub explicit_addr: Option<EndpointAddr>,
}

pub async fn run_client_session(
    mut params: ClientLaunchParams,
    mut action_rx: mpsc::Receiver<ClientAction>,
    mut voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    emit: impl Fn(AppEvent) + Send + Sync + 'static,
    cancel: CancellationToken,
) {
    let emit: Arc<dyn Fn(AppEvent) + Send + Sync> = Arc::new(emit);
    let password_buf: Option<Zeroizing<String>> = params.password.take().map(Zeroizing::new);

    let target_addr = match params.explicit_addr {
        Some(addr) => addr,
        None => match parse_room_code(&params.room_code) {
            Ok(parsed) => parsed.to_endpoint_addr(),
            Err(e) => {
                emit(AppEvent::NetworkError {
                    message: format!("Invalid EkipID: {e}"),
                });
                emit(AppEvent::SessionChanged(SessionState::Disconnected));
                return;
            }
        },
    };

    let profile = if params.local_only {
        EndpointProfile::LocalOnly
    } else {
        EndpointProfile::Production {
            custom_relay_url: params.custom_relay_url.clone(),
        }
    };

    let ep = match build_ekip_endpoint(params.secret_key, profile).await {
        Ok(ep) => ep,
        Err(e) => {
            emit(AppEvent::NetworkError {
                message: format!("Failed to start iroh endpoint: {e:#}"),
            });
            emit(AppEvent::SessionChanged(SessionState::Disconnected));
            return;
        }
    };

    let clean_username = sanitize_username(&params.username);
    let my_node_id = ep.id().to_string();
    let local_muted = Arc::new(AtomicBool::new(params.initial_muted));
    let local_deafened = Arc::new(AtomicBool::new(params.initial_deafened));

    let mut attempt: u32 = 1;
    let mut backoff = Duration::from_secs(2);

    loop {
        if cancel.is_cancelled() {
            break;
        }

        emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
            attempt,
        }));
        emit(AppEvent::SessionChanged(SessionState::Connecting));

        let conn_res = tokio::select! {
            _ = cancel.cancelled() => break,
            res = timeout(CONNECT_TIMEOUT, ep.connect(target_addr.clone(), EKIP_ALPN)) => res,
        };

        let conn = match conn_res {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                debug!("Connect attempt {} failed: {:#}", attempt, e);
                emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                    attempt,
                }));
                if sleep_or_cancel(backoff, &cancel).await {
                    break;
                }
                attempt = attempt.saturating_add(1);
                backoff = Duration::from_secs(5);
                continue;
            }
            Err(_) => {
                debug!("Connect attempt {} timed out", attempt);
                emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                    attempt,
                }));
                if sleep_or_cancel(backoff, &cancel).await {
                    break;
                }
                attempt = attempt.saturating_add(1);
                backoff = Duration::from_secs(5);
                continue;
            }
        };

        emit(AppEvent::SessionChanged(SessionState::Authenticating));

        let auth_outcome = tokio::select! {
            _ = cancel.cancelled() => {
                conn.close(0u32.into(), b"cancelled");
                break;
            }
            res = perform_auth(
                &conn,
                *ep.id().as_bytes(),
                password_buf.as_deref().map(|s| s.as_str()),
                &clean_username,
                local_muted.load(Ordering::Relaxed),
                local_deafened.load(Ordering::Relaxed),
                &emit,
            ) => res,
        };

        match auth_outcome {
            Ok(AuthOutcome::Accepted {
                your_peer_id,
                room_name,
                roster,
                send_stream,
                recv_stream,
                link_tx,
                link_rx,
                room_crypto,
                room_locked,
            }) => {
                attempt = 1;
                backoff = Duration::from_secs(2);
                info!("Connected to room '{}' as peer_id={}", room_name, your_peer_id);

                let host_name = roster
                    .iter()
                    .find(|p| p.is_host)
                    .map(|p| p.username.trim().to_string())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| {
                        let trimmed = room_name.trim();
                        if trimmed.eq_ignore_ascii_case("Ekip Squad") {
                            String::new()
                        } else {
                            trimmed.to_string()
                        }
                    });

                if !params.room_code.trim().is_empty() {
                    emit(AppEvent::SavedRoomSuccess {
                        room_name: host_name,
                        room_code: params.room_code.clone(),
                    });
                }

                emit(AppEvent::SafetyCodeUpdated(Some(
                    room_crypto.safety_code().to_string(),
                )));
                emit(AppEvent::RoomLockChanged(room_locked));
                emit(AppEvent::SessionChanged(SessionState::Connected {
                    room_name,
                }));

                let mut peer_names: HashMap<PeerId, String> = HashMap::new();
                let displays: Vec<PeerDisplay> = roster
                    .into_iter()
                    .map(|p| {
                        peer_names.insert(p.peer_id, p.username.clone());
                        PeerDisplay {
                            peer_id: p.peer_id,
                            endpoint_id: p.endpoint_id,
                            username: p.username,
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

                let exit = run_connected_loop(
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
                    &mut action_rx,
                    &mut voice_out_rx,
                    &voice_in_tx,
                    &local_muted,
                    &local_deafened,
                    &emit,
                    &cancel,
                )
                .await;

                emit(AppEvent::SafetyCodeUpdated(None));
                emit(AppEvent::RoomLockChanged(false));

                match exit {
                    ConnectedExit::UserCancelled => break,
                    ConnectedExit::Kicked(reason) => {
                        emit(AppEvent::AuthRejected { reason });
                        emit(AppEvent::SessionChanged(SessionState::Disconnected));
                        drop(password_buf);
                        ep.close().await;
                        return;
                    }
                    ConnectedExit::HostLost => {
                        warn!("Lost connection to host; entering WaitingForHost auto-reconnect");
                        emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                            attempt: 1,
                        }));
                        if sleep_or_cancel(Duration::from_secs(2), &cancel).await {
                            break;
                        }
                    }
                }
            }
            Ok(AuthOutcome::Rejected(reason)) => {
                conn.close(1u32.into(), b"rejected");
                emit(AppEvent::SafetyCodeUpdated(None));
                emit(AppEvent::RoomLockChanged(false));
                emit(AppEvent::AuthRejected { reason });
                emit(AppEvent::SessionChanged(SessionState::Disconnected));
                drop(password_buf);
                ep.close().await;
                return;
            }
            Err(err) => {
                debug!("Auth handshake failed on attempt {}: {:#}", attempt, err);
                conn.close(0u32.into(), b"auth error");
                emit(AppEvent::SessionChanged(SessionState::WaitingForHost {
                    attempt,
                }));
                if sleep_or_cancel(backoff, &cancel).await {
                    break;
                }
                attempt = attempt.saturating_add(1);
                backoff = Duration::from_secs(5);
            }
        }
    }

    drop(password_buf);
    emit(AppEvent::SafetyCodeUpdated(None));
    emit(AppEvent::RoomLockChanged(false));
    ep.close().await;
    emit(AppEvent::SessionChanged(SessionState::Disconnected));
}

enum AuthOutcome {
    Accepted {
        your_peer_id: PeerId,
        room_name: String,
        roster: Vec<crate::protocol::types::PeerInfo>,
        send_stream: SendStream,
        recv_stream: RecvStream,
        link_tx: LinkTx,
        link_rx: LinkRx,
        room_crypto: RoomSessionCrypto,
        room_locked: bool,
    },
    Rejected(String),
}

enum ConnectedExit {
    UserCancelled,
    HostLost,
    Kicked(String),
}

async fn perform_auth(
    conn: &Connection,
    client_endpoint_bytes: [u8; 32],
    password: Option<&str>,
    username: &str,
    muted: bool,
    deafened: bool,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
) -> Result<AuthOutcome> {
    let host_endpoint_bytes = *conn.remote_id().as_bytes();
    let mut password_owned = password.map(|s| Zeroizing::new(s.to_owned()));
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
            ControlMessage::AuthChallenge {
                room_salt,
                challenge,
            } => {
                let Some(pw) = password_owned.take().filter(|p| !p.is_empty()) else {
                    let _ = write_encrypted_control_message(
                        &mut send_stream,
                        &mut link_tx,
                        &ControlMessage::Disconnect,
                    )
                    .await;
                    let _ = send_stream.finish();
                    return Ok(PromptReplyWait::EarlyReject("Password required".to_string()));
                };

                let room_psk =
                    tokio::task::spawn_blocking(move || derive_room_psk(&pw, &room_salt))
                        .await
                        .context("Argon2id task join")??;

                let proof = compute_auth_proof(
                    &*room_psk,
                    &challenge,
                    &host_endpoint_bytes,
                    &client_endpoint_bytes,
                );

                write_encrypted_control_message(
                    &mut send_stream,
                    &mut link_tx,
                    &ControlMessage::AuthResponse {
                        proof,
                        username,
                        muted,
                        deafened,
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
            _ => bail!("expected AuthChallenge, TrustedPrompt, or KnockPrompt"),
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
            let reply = timeout(
                AUTH_TIMEOUT,
                read_encrypted_control_message(&mut recv_stream, &mut link_rx),
            )
            .await
            .context("auth reply timeout")??
            .context("EOF waiting for JoinAccept/JoinReject")?;
            (send_stream, recv_stream, link_tx, link_rx, reply)
        }
        PromptReplyWait::WaitingApproval {
            send_stream,
            mut recv_stream,
            link_tx,
            mut link_rx,
        } => {
            let reply = read_encrypted_control_message(&mut recv_stream, &mut link_rx)
                .await?
                .context("EOF waiting for host approval")?;
            (send_stream, recv_stream, link_tx, link_rx, reply)
        }
    };

    match reply {
        ControlMessage::JoinAccept {
            your_peer_id,
            room_name,
            roster,
            key_epoch,
            room_master_key,
            session_salt,
            room_locked,
        } => {
            let room_crypto = RoomSessionCrypto::from_material(
                key_epoch,
                Zeroizing::new(room_master_key),
                session_salt,
                host_endpoint_bytes,
                None,
            )?;
            Ok(AuthOutcome::Accepted {
                your_peer_id,
                room_name,
                roster,
                send_stream,
                recv_stream,
                link_tx,
                link_rx,
                room_crypto,
                room_locked,
            })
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
    action_rx: &mut mpsc::Receiver<ClientAction>,
    voice_out_rx: &mut mpsc::Receiver<Bytes>,
    voice_in_tx: &mpsc::Sender<Bytes>,
    local_muted: &AtomicBool,
    local_deafened: &AtomicBool,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> ConnectedExit {
    let shared_crypto = Arc::new(std::sync::RwLock::new(Arc::new(room_crypto)));

    let uni_cancel = cancel.child_token();
    let uni_handle = tokio::spawn({
        let conn = conn.clone();
        let emit = emit.clone();
        let crypto = shared_crypto.clone();
        let uni_cancel = uni_cancel.clone();
        async move {
            loop {
                tokio::select! {
                    _ = uni_cancel.cancelled() => break,
                    res = conn.accept_uni() => {
                        match res {
                            Ok(recv) => {
                                let emit = emit.clone();
                                let crypto = crypto.clone();
                                tokio::spawn(async move {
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
        action_rx,
        voice_out_rx,
        voice_in_tx,
        local_muted,
        local_deafened,
        emit,
        cancel,
    )
    .await;

    uni_cancel.cancel();
    let _ = uni_handle.await;
    // Drop/zeroize any remaining unique RoomSessionCrypto owned inside shared_crypto
    if let Ok(mut guard) = shared_crypto.write() {
        if let Some(rc) = Arc::get_mut(&mut *guard) {
            rc.zeroize();
        }
    }
    exit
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
    action_rx: &mut mpsc::Receiver<ClientAction>,
    voice_out_rx: &mut mpsc::Receiver<Bytes>,
    voice_in_tx: &mpsc::Sender<Bytes>,
    local_muted: &AtomicBool,
    local_deafened: &AtomicBool,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> ConnectedExit {
    let mut metrics_tick = tokio::time::interval(Duration::from_secs(1));
    let mut prev_tx: u64 = 0;
    let mut prev_rx: u64 = 0;
    let mut prev_sent_pkts: u64 = 0;
    let mut prev_lost_pkts: u64 = 0;
    let mut prev_time = Instant::now();
    let mut voice_pkt_count: u32 = 0;
    let mut cpu_sampler = ProcessCpuSampler::new();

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
                                        bytes,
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
                    None => {
                        conn.close(0u32.into(), b"channel closed");
                        return ConnectedExit::UserCancelled;
                    }
                }
            }
            maybe_voice_out = voice_out_rx.recv() => {
                if let Some(dgram) = maybe_voice_out {
                    if let Ok(dg) = VoiceDatagram::decode(&dgram) {
                        let sealed_opt = shared_crypto
                            .read()
                            .ok()
                            .and_then(|c| c.seal_voice(my_peer_id, dg.audio_seq, dg.flags, &dg.opus_data).ok());
                        if let Some(sealed) = sealed_opt {
                            if sealed.len() <= MAX_VOICE_DATAGRAM_BYTES {
                                let _ = conn.send_datagram(Bytes::from(sealed));
                                voice_pkt_count = voice_pkt_count.saturating_add(1);
                            }
                        }
                    }
                }
            }
            dgram_res = conn.read_datagram() => {
                match dgram_res {
                    Ok(raw) => {
                        if raw.len() <= MAX_VOICE_DATAGRAM_BYTES && !local_deafened.load(Ordering::Relaxed) {
                            let opened = shared_crypto
                                .read()
                                .ok()
                                .and_then(|c| c.open_voice(&raw).ok());
                            if let Some((sender_id, audio_seq, flags, opus_data)) = opened {
                                if sender_id != my_peer_id {
                                    if let Ok(plain_dg) = (VoiceDatagram {
                                        sender_id,
                                        audio_seq,
                                        flags,
                                        opus_data: Bytes::from(opus_data),
                                    })
                                    .encode()
                                    {
                                        voice_pkt_count = voice_pkt_count.saturating_add(1);
                                        let _ = voice_in_tx.try_send(plain_dg);
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => return ConnectedExit::HostLost,
                }
            }
            ctrl_res = read_encrypted_control_message(recv_stream, link_rx) => {
                match ctrl_res {
                    Ok(Some(msg)) => match msg {
                        ControlMessage::PeerJoined(info) => {
                            peer_names.insert(info.peer_id, info.username.clone());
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
                        } => {
                            if let Ok(mut guard) = shared_crypto.write() {
                                match guard.rotate_to(
                                    key_epoch,
                                    Zeroizing::new(master_key),
                                    session_salt,
                                ) {
                                    Ok(rotated) => {
                                        let code = rotated.safety_code().to_string();
                                        *guard = Arc::new(rotated);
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
                        ControlMessage::DeleteMessage { msg_id } => {
                            emit(AppEvent::MessageDeleted { msg_id });
                        }
                        ControlMessage::Kicked { reason } => {
                            conn.close(3u32.into(), b"kicked");
                            return ConnectedExit::Kicked(reason);
                        }
                        ControlMessage::Disconnect => {
                            return ConnectedExit::HostLost;
                        }
                        _ => {}
                    },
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

    let header = match read_encrypted_file_header(&mut recv, &crypto_arc).await {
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
    let mut bytes = match read_encrypted_file_payload_streaming(&mut recv, &crypto_arc, &header, |done| {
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
        bytes,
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
