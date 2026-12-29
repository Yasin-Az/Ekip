use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, RelayUrl, SecretKey};
use tokio::sync::{mpsc, RwLock, Semaphore};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use zeroize::{Zeroize, Zeroizing};

use crate::config::{BannedPeer, TrustedPeer};
use crate::net::endpoint::{build_ekip_endpoint, EndpointProfile};
use crate::net::events::{
    AppEvent, AttachmentKind, ChatEntry, KnockDecision, NetworkMetrics, PathKind, PeerDisplay,
    SessionState,
};
use crate::net::{AudioBackendSink, ProcessCpuSampler};
use crate::protocol::auth::{
    compute_host_psk_proof, generate_challenge, parse_room_key, verify_auth_proof,
    AuthRateLimiter, ChatRateDecision, ChatRateLimiter, PreAuthTokenBucket,
};
use crate::protocol::crypto::{
    perform_link_handshake, LinkRx, LinkTx, RoomSessionCrypto, VoiceReplayFilter, AEAD_TAG_LEN,
    ENCRYPTED_VOICE_HEADER_LEN,
};
use crate::protocol::file_transfer::{
    read_encrypted_file_header, read_encrypted_file_payload_streaming, sanitize_file_name,
    send_encrypted_attachment_bytes_on_conn, validate_image_attachment, FileStreamHeader,
    MAX_FILE_TRANSFER_BYTES, MAX_IMAGE_BYTES,
};
use crate::protocol::messages::{
    read_encrypted_control_message, write_encrypted_control_message, ControlMessage,
    MigrationSnapshot, SecretKey32, VoiceDatagram, FLAG_DUMMY, FLAG_WHISPER,
    MAX_VOICE_DATAGRAM_BYTES,
};
use crate::protocol::room_code::format_room_code;
use crate::protocol::types::{
    collect_local_endpoint_hints, sanitize_chat_text, sanitize_username, LeaveReason, PeerId,
    PeerInfo, HOST_PEER_ID, MAX_ROOM_PEERS,
};

const MAX_UNAUTH_CONNS: usize = 8;
const MAX_PENDING_KNOCKS: usize = 12;
const MAX_CONCURRENT_UPLOADS: usize = 3;
const MAX_CHAT_OWNERS: usize = 4096;
const UPLOAD_COOLDOWN: Duration = Duration::from_secs(1);
const HELLO_TIMEOUT: Duration = Duration::from_secs(3);
const AUTH_TIMEOUT: Duration = Duration::from_secs(6);
const KNOCK_APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
const AUTH_FAIL_DELAY: Duration = Duration::from_millis(300);

pub struct HostMigrationSeed {
    pub room_psk: Option<Zeroizing<[u8; 32]>>,
    pub room_key_required: bool,
    pub room_locked: bool,
    pub require_approval: bool,
    pub next_peer_id: PeerId,
    pub next_join_order: u64,
    pub session_admitted: Vec<String>,
    pub trusted_peers: Vec<TrustedPeer>,
    pub banned_peers: Vec<BannedPeer>,
}

impl Drop for HostMigrationSeed {
    fn drop(&mut self) {
        if let Some(psk) = &mut self.room_psk {
            psk.zeroize();
        }
        self.room_psk = None;
    }
}

#[derive(Debug)]
pub enum HostAction {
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
    KickPeer(PeerId),
    RespondJoinRequest {
        request_id: u64,
        decision: KnockDecision,
    },
    UpdateAccessLists {
        trusted: Vec<TrustedPeer>,
        banned: Vec<BannedPeer>,
    },
    SetRoomLocked(bool),
    SetRequireApproval(bool),
}

struct PendingKnock {
    node_id: String,
    reply_tx: tokio::sync::oneshot::Sender<KnockDecision>,
}

pub struct HostLaunchParams {
    pub username: String,
    pub room_key: Option<String>,
    pub custom_relay_url: Option<String>,
    pub relay_only: bool,
    pub initial_muted: bool,
    pub initial_deafened: bool,
    pub secret_key: SecretKey,
    pub local_only: bool,
    pub ready_addr_tx: Option<tokio::sync::oneshot::Sender<EndpointAddr>>,
    pub require_approval: bool,
    pub trusted_peers: Vec<TrustedPeer>,
    pub banned_peers: Vec<BannedPeer>,
    pub migration_seed: Option<HostMigrationSeed>,
    pub existing_endpoint: Option<iroh::Endpoint>,
    pub voice_pad_sink: Option<Arc<dyn AudioBackendSink>>,
}

struct AccessList {
    trusted: Vec<TrustedPeer>,
    banned: Vec<BannedPeer>,
}

impl AccessList {
    fn is_banned(&self, node_id: &str) -> bool {
        self.banned.iter().any(|b| b.node_id == node_id)
    }

    fn is_trusted(&self, node_id: &str) -> bool {
        self.trusted.iter().any(|t| t.node_id == node_id)
    }

    fn trust(&mut self, node_id: String, display_name: String) {
        self.trusted.retain(|t| t.node_id != node_id);
        self.trusted.push(TrustedPeer {
            node_id,
            display_name,
            added_at: unix_ms(),
        });
    }

    fn ban(&mut self, node_id: String, display_name: String) {
        self.trusted.retain(|t| t.node_id != node_id);
        self.banned.retain(|b| b.node_id != node_id);
        self.banned.push(BannedPeer {
            node_id,
            display_name,
        });
    }
}

struct BoundedChatOwners {
    map: HashMap<u64, String>,
    order: VecDeque<u64>,
    cap: usize,
}

impl BoundedChatOwners {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    fn insert(&mut self, id: u64, owner: String) {
        if self.map.contains_key(&id) {
            self.order.retain(|&x| x != id);
        } else {
            while self.map.len() >= self.cap {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(id);
        self.map.insert(id, owner);
    }

    fn get(&self, id: &u64) -> Option<&String> {
        self.map.get(id)
    }

    fn remove(&mut self, id: &u64) -> Option<String> {
        let removed = self.map.remove(id);
        if removed.is_some() {
            self.order.retain(|&x| x != *id);
        }
        removed
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

struct PeerSendHandle {
    peer_id: PeerId,
    ctrl_tx: mpsc::Sender<ControlMessage>,
    conn: Connection,
    media_cancel: CancellationToken,
}

fn collect_peer_handles(peers: &HashMap<PeerId, ConnectedPeer>) -> Vec<PeerSendHandle> {
    peers
        .values()
        .map(|p| PeerSendHandle {
            peer_id: p.info.peer_id,
            ctrl_tx: p.ctrl_tx.clone(),
            conn: p.conn.clone(),
            media_cancel: p.media_cancel.clone(),
        })
        .collect()
}

fn send_critical_or_disconnect(
    peer: &PeerSendHandle,
    msg: ControlMessage,
    label: &str,
) -> bool {
    match peer.ctrl_tx.try_send(msg) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            warn!(
                "Disconnecting peer {} because control queue was full delivering {label}",
                peer.peer_id
            );
            peer.media_cancel.cancel();
            peer.conn.close(4u32.into(), b"control queue overflow");
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    }
}

struct ConnectedPeer {
    info: PeerInfo,
    ctrl_tx: mpsc::Sender<ControlMessage>,
    conn: Connection,
    media_cancel: CancellationToken,
}

struct RoomState {
    host_info: PeerInfo,
    peers: HashMap<PeerId, ConnectedPeer>,
    next_peer_id: PeerId,
    next_join_order: u64,
    chat_owners: BoundedChatOwners,
    seen_uploads: HashSet<(u16, u64)>,
}

impl RoomState {
    fn roster_vec(&self) -> Vec<PeerInfo> {
        let mut list = Vec::with_capacity(self.peers.len() + 1);
        list.push(self.host_info.clone());
        let mut rest: Vec<PeerInfo> = self.peers.values().map(|p| p.info.clone()).collect();
        rest.sort_by_key(|p| p.join_order);
        list.extend(rest);
        list
    }

    fn display_vec(&self) -> Vec<PeerDisplay> {
        self.roster_vec()
            .into_iter()
            .map(|p| PeerDisplay {
                peer_id: p.peer_id,
                endpoint_id: p.endpoint_id,
                username: p.username,
                muted: p.muted,
                deafened: p.deafened,
                is_host: p.is_host,
                speaking: false,
            })
            .collect()
    }
}

pub async fn run_host_session(
    params: HostLaunchParams,
    mut action_rx: mpsc::Receiver<HostAction>,
    mut voice_out_rx: mpsc::Receiver<Bytes>,
    voice_in_tx: mpsc::Sender<Bytes>,
    emit: impl Fn(AppEvent) + Send + Sync + 'static,
    cancel: CancellationToken,
) {
    let emit: Arc<dyn Fn(AppEvent) + Send + Sync> = Arc::new(emit);

    let migration_seed = params.migration_seed;
    let is_migrated_host = migration_seed.is_some();

    // Parse optional 256-bit out-of-band Room Key (or reuse migrated local RAM key — never sent on the wire).
    let (room_key_required, room_psk): (bool, Option<Zeroizing<[u8; 32]>>) =
        if let Some(seed) = &migration_seed {
            if seed.room_key_required && seed.room_psk.is_none() {
                emit(AppEvent::NetworkError {
                    message: "Missing local 256-bit Room Key during host migration.".into(),
                });
                emit(AppEvent::SessionChanged(SessionState::Disconnected));
                return;
            }
            (seed.room_key_required, seed.room_psk.clone())
        } else if let Some(mut raw_key) = params.room_key {
            let trimmed_empty = raw_key.trim().is_empty();
            let parsed_res = if trimmed_empty {
                Ok(None)
            } else {
                parse_room_key(&raw_key).map(Some)
            };
            raw_key.zeroize();
            match parsed_res {
                Ok(Some(psk)) => (true, Some(psk)),
                Ok(None) => (false, None),
                Err(e) => {
                    emit(AppEvent::NetworkError {
                        message: format!("{e}"),
                    });
                    emit(AppEvent::SessionChanged(SessionState::Disconnected));
                    return;
                }
            }
        } else {
            (false, None)
        };

    let custom_relay_parsed = params
        .custom_relay_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<RelayUrl>().ok());

    let profile = if params.local_only {
        EndpointProfile::LocalOnly
    } else {
        EndpointProfile::Production {
            custom_relay_url: params.custom_relay_url.clone(),
            relay_only: params.relay_only,
        }
    };

    let existing_ep = params.existing_endpoint;
    let ep_res = if let Some(ep) = existing_ep {
        Ok(ep)
    } else {
        build_ekip_endpoint(params.secret_key, profile).await
    };

    let ep = match ep_res {
        Ok(ep) => ep,
        Err(e) => {
            emit(AppEvent::NetworkError {
                message: format!("Failed to start iroh endpoint: {e:#}"),
            });
            emit(AppEvent::SessionChanged(SessionState::Disconnected));
            return;
        }
    };

    let host_endpoint_bytes = *ep.id().as_bytes();
    let initial_room_crypto = match RoomSessionCrypto::generate_new(
        host_endpoint_bytes,
        room_psk.as_deref(),
    ) {
        Ok(c) => c,
        Err(e) => {
            emit(AppEvent::NetworkError {
                message: format!("Failed initializing session encryption: {e:#}"),
            });
            emit(AppEvent::SessionChanged(SessionState::Disconnected));
            return;
        }
    };
    let initial_safety_code = initial_room_crypto.safety_code().to_string();
    let room_crypto = Arc::new(RwLock::new(initial_room_crypto));

    let room_code = format_room_code(ep.id(), custom_relay_parsed.as_ref());
    if let Some(tx) = params.ready_addr_tx {
        let mut addr = ep.addr();
        if addr.ip_addrs().next().is_none() {
            for sock in ep.bound_sockets() {
                addr = addr.with_ip_addr(sock);
            }
        }
        let _ = tx.send(addr);
    }
    let clean_username = sanitize_username(&params.username);

    let (local_relay_hint, mut local_direct_addrs) = collect_local_endpoint_hints(&ep);
    if params.relay_only {
        local_direct_addrs.clear();
    }
    let initial_room_locked = migration_seed.as_ref().is_some_and(|s| s.room_locked);
    let initial_require_approval = migration_seed
        .as_ref()
        .map_or(params.require_approval, |s| s.require_approval);
    let initial_next_peer_id = migration_seed
        .as_ref()
        .map_or(2, |s| s.next_peer_id.max(2));
    let initial_next_join_order = migration_seed
        .as_ref()
        .map_or(1, |s| s.next_join_order.max(1));

    let host_info = PeerInfo {
        peer_id: HOST_PEER_ID,
        endpoint_id: ep.id().to_string(),
        username: clean_username.clone(),
        muted: params.initial_muted,
        deafened: params.initial_deafened,
        is_host: true,
        join_order: 0,
        relay_url: local_relay_hint,
        direct_addrs: local_direct_addrs,
    };

    let state = Arc::new(RwLock::new(RoomState {
        host_info,
        peers: HashMap::new(),
        next_peer_id: initial_next_peer_id,
        next_join_order: initial_next_join_order,
        chat_owners: BoundedChatOwners::new(MAX_CHAT_OWNERS),
        seen_uploads: HashSet::new(),
    }));

    let mut initial_trusted = params.trusted_peers;
    let mut initial_banned = params.banned_peers;
    let mut initial_admitted_set: HashSet<String> = HashSet::new();
    if let Some(seed) = migration_seed {
        for tp in &seed.trusted_peers {
            if !initial_trusted.iter().any(|x| x.node_id == tp.node_id) {
                initial_trusted.push(tp.clone());
            }
        }
        for bp in &seed.banned_peers {
            if !initial_banned.iter().any(|x| x.node_id == bp.node_id) {
                initial_banned.push(bp.clone());
            }
        }
        for id in &seed.session_admitted {
            initial_admitted_set.insert(id.clone());
        }
    }

    let access = Arc::new(RwLock::new(AccessList {
        trusted: initial_trusted,
        banned: initial_banned,
    }));
    let session_kicked: Arc<RwLock<HashSet<String>>> = Arc::new(RwLock::new(HashSet::new()));
    let session_admitted: Arc<RwLock<HashSet<String>>> =
        Arc::new(RwLock::new(initial_admitted_set));
    let auth_rate_limiter = Arc::new(RwLock::new(AuthRateLimiter::default()));
    let room_locked = Arc::new(AtomicBool::new(initial_room_locked));
    let require_approval = Arc::new(AtomicBool::new(initial_require_approval));
    let pending_knocks: Arc<RwLock<HashMap<u64, PendingKnock>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let next_knock_id = Arc::new(AtomicU64::new(1));
    let next_msg_id = Arc::new(AtomicU64::new(0x8000_0000_0000_0000));

    emit(AppEvent::SessionChanged(SessionState::Hosting {
        room_code: room_code.clone(),
    }));
    if is_migrated_host {
        emit(AppEvent::HostMigrated {
            new_host_name: clean_username,
            new_room_code: room_code.clone(),
            local_promoted: true,
        });
    }
    emit(AppEvent::RoomSecurityModeChanged {
        room_key_active: room_key_required,
    });
    emit(AppEvent::SafetyCodeUpdated(Some(initial_safety_code)));
    emit(AppEvent::RoomLockChanged(initial_room_locked));
    emit(AppEvent::RequireApprovalChanged(initial_require_approval));
    {
        let guard = state.read().await;
        emit(AppEvent::RosterReplaced {
            local_peer_id: HOST_PEER_ID,
            peers: guard.display_vec(),
        });
    }

    info!("Host listening with EkipID: {}", room_code);

    let pre_auth_sem = Arc::new(Semaphore::new(MAX_UNAUTH_CONNS));
    let global_upload_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_UPLOADS));
    let pre_auth_bucket = Arc::new(tokio::sync::Mutex::new(PreAuthTokenBucket::new(16, 4.0)));
    let knock_bucket = Arc::new(tokio::sync::Mutex::new(PreAuthTokenBucket::new(8, 0.5)));
    let replay_filter = Arc::new(RwLock::new(VoiceReplayFilter::new()));
    let voice_pkts_sec = Arc::new(AtomicU64::new(0));
    let host_deafened = Arc::new(AtomicBool::new(params.initial_deafened));

    // Task: E2EE encrypt and forward Host's outgoing voice datagrams to non-deafened clients.
    {
        let state = state.clone();
        let room_crypto = room_crypto.clone();
        let voice_pkts_sec = voice_pkts_sec.clone();
        let voice_pad_sink = params.voice_pad_sink.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut seal_scratch = Vec::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    maybe_raw = voice_out_rx.recv() => {
                        let Some(raw) = maybe_raw else { break; };
                        let Ok(dg) = VoiceDatagram::decode_bytes(raw) else { continue; };
                        let pad_bucket = voice_pad_sink
                            .as_ref()
                            .map_or(0, |s| s.voice_pad_bucket());
                        let seal_res = {
                            let rc = room_crypto.read().await;
                            rc.seal_voice_padded_into(
                                HOST_PEER_ID,
                                dg.target_peer_id,
                                dg.audio_seq,
                                dg.flags,
                                &dg.opus_data,
                                pad_bucket,
                                &mut seal_scratch,
                            )
                        };
                        if seal_res.is_ok() && seal_scratch.len() <= MAX_VOICE_DATAGRAM_BYTES {
                            let sealed_bytes = Bytes::copy_from_slice(&seal_scratch);
                            let guard = state.read().await;
                            let mut sent_any = false;
                            if dg.target_peer_id == 0 {
                                for peer in guard.peers.values() {
                                    if !peer.info.deafened {
                                        let _ = peer.conn.send_datagram(sealed_bytes.clone());
                                        sent_any = true;
                                    }
                                }
                            } else if dg.target_peer_id != HOST_PEER_ID {
                                if let Some(peer) = guard.peers.get(&dg.target_peer_id) {
                                    if !peer.info.deafened {
                                        let _ = peer.conn.send_datagram(sealed_bytes);
                                        sent_any = true;
                                    }
                                }
                            }
                            if sent_any {
                                voice_pkts_sec.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        });
    }

    // Task: periodic silent session rekeying every 10 minutes for continuous forward secrecy.
    {
        const PERIODIC_REKEY_INTERVAL: Duration = Duration::from_secs(600);
        let state = state.clone();
        let room_crypto = room_crypto.clone();
        let replay_filter = replay_filter.clone();
        let emit = emit.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(PERIODIC_REKEY_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await; // skip immediate first tick
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = interval.tick() => {
                        let peers_out: Vec<PeerSendHandle> = {
                            let guard = state.read().await;
                            if guard.peers.is_empty() {
                                continue;
                            }
                            collect_peer_handles(&guard.peers)
                        };
                        let rekey_msg_opt = {
                            let mut rc = room_crypto.write().await;
                            match rc.rekey_next_epoch_with_grace(true) {
                                Ok(next_rc) => {
                                    let ep = next_rc.epoch();
                                    let prev_ep = next_rc.previous_voice_epoch();
                                    let msg = ControlMessage::SessionRekey {
                                        key_epoch: ep,
                                        master_key: SecretKey32(*next_rc.master_key_bytes()),
                                        session_salt: next_rc.session_salt(),
                                        drop_previous_voice: false,
                                    };
                                    let new_code = next_rc.safety_code().to_string();
                                    *rc = next_rc;
                                    drop(rc);
                                    replay_filter.write().await.retain_epoch(ep, prev_ep);
                                    state.write().await.seen_uploads.retain(|&(e, _)| e == ep);
                                    emit(AppEvent::SafetyCodeUpdated(Some(new_code)));
                                    Some(msg)
                                }
                                Err(err) => {
                                    warn!("Periodic session rekey failed: {err:#}");
                                    None
                                }
                            }
                        };
                        if let Some(rekey_msg) = rekey_msg_opt {
                            for peer in &peers_out {
                                send_critical_or_disconnect(peer, rekey_msg.clone(), "SessionRekey");
                            }
                        }
                    }
                }
            }
        });
    }

    // Task: handle local Host UI actions (chat send/delete, mute/deafen, kick/ban, lock room, knock decisions).
    {
        let state = state.clone();
        let access = access.clone();
        let session_kicked = session_kicked.clone();
        let session_admitted = session_admitted.clone();
        let room_locked = room_locked.clone();
        let require_approval = require_approval.clone();
        let room_crypto = room_crypto.clone();
        let replay_filter = replay_filter.clone();
        let pending_knocks = pending_knocks.clone();
        let next_msg_id = next_msg_id.clone();
        let emit = emit.clone();
        let host_deafened = host_deafened.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    maybe_act = action_rx.recv() => {
                        let Some(act) = maybe_act else { break; };
                        match act {
                            HostAction::SendChat(mut raw_text) => {
                                let clean_opt = sanitize_chat_text(&raw_text);
                                raw_text.zeroize();
                                if let Some(text) = clean_opt {
                                    let ts = unix_ms();
                                    let msg_id = next_msg_id.fetch_add(1, Ordering::Relaxed);
                                    let sender_name;
                                    let sender_node_id;
                                    let txs: Vec<mpsc::Sender<ControlMessage>>;
                                    {
                                        let mut guard = state.write().await;
                                        sender_name = guard.host_info.username.clone();
                                        sender_node_id = guard.host_info.endpoint_id.clone();
                                        guard.chat_owners.insert(msg_id, sender_node_id.clone());
                                        txs = guard.peers.values().map(|p| p.ctrl_tx.clone()).collect();
                                    }
                                    let sealed_opt = {
                                        let rc = room_crypto.read().await;
                                        rc.seal_chat_broadcast(
                                            msg_id,
                                            HOST_PEER_ID,
                                            ts,
                                            &sender_node_id,
                                            &text,
                                        )
                                        .ok()
                                    };
                                    if let Some(sealed) = sealed_opt {
                                        let bcast = ControlMessage::ChatBroadcast {
                                            msg_id,
                                            sender_id: HOST_PEER_ID,
                                            sender_node_id: sender_node_id.clone(),
                                            sender_name: sender_name.clone(),
                                            sent_at_unix_ms: ts,
                                            sealed,
                                        };
                                        for tx in txs {
                                            let _ = tx.try_send(bcast.clone());
                                        }
                                        emit(AppEvent::ChatReceived(ChatEntry::User {
                                            msg_id,
                                            sender_id: HOST_PEER_ID,
                                            sender_node_id,
                                            sender_name,
                                            text,
                                            sent_at_unix_ms: ts,
                                        }));
                                    }
                                }
                            }
                            HostAction::DeleteMessage { msg_id } => {
                                let txs_opt: Option<Vec<mpsc::Sender<ControlMessage>>> = {
                                    let mut guard = state.write().await;
                                    if guard.chat_owners.remove(&msg_id).is_some() {
                                        Some(guard.peers.values().map(|p| p.ctrl_tx.clone()).collect())
                                    } else {
                                        None
                                    }
                                };
                                if let Some(txs) = txs_opt {
                                    let bcast = ControlMessage::DeleteMessage { msg_id };
                                    for tx in txs {
                                        let _ = tx.try_send(bcast.clone());
                                    }
                                    emit(AppEvent::MessageDeleted { msg_id });
                                }
                            }
                            HostAction::UpdateLocalMuteState { muted, deafened } => {
                                host_deafened.store(deafened, Ordering::Relaxed);
                                let txs: Vec<mpsc::Sender<ControlMessage>>;
                                {
                                    let mut guard = state.write().await;
                                    guard.host_info.muted = muted;
                                    guard.host_info.deafened = deafened;
                                    txs = guard.peers.values().map(|p| p.ctrl_tx.clone()).collect();
                                }
                                let upd = ControlMessage::StateUpdate {
                                    peer_id: HOST_PEER_ID,
                                    muted,
                                    deafened,
                                };
                                for tx in txs {
                                    let _ = tx.try_send(upd.clone());
                                }
                            }
                            HostAction::KickPeer(target_id) => {
                                if target_id == HOST_PEER_ID {
                                    continue;
                                }
                                let removed = {
                                    let mut guard = state.write().await;
                                    guard.peers.remove(&target_id)
                                };
                                if let Some(peer) = removed {
                                    // Immediately stop kicked peer's voice/file handlers BEFORE the 120ms Kicked frame close.
                                    peer.media_cancel.cancel();
                                    session_kicked.write().await.insert(peer.info.endpoint_id.clone());
                                    session_admitted.write().await.remove(&peer.info.endpoint_id);
                                    {
                                        let mut acc = access.write().await;
                                        acc.ban(peer.info.endpoint_id.clone(), peer.info.username.clone());
                                        emit(AppEvent::AccessListsUpdated {
                                            trusted_peers: acc.trusted.clone(),
                                            banned_peers: acc.banned.clone(),
                                        });
                                    }

                                    let _ = peer.ctrl_tx.try_send(ControlMessage::Kicked {
                                        reason: "You were removed by the host".to_string(),
                                    });
                                    let conn_to_close = peer.conn;
                                    tokio::spawn(async move {
                                        tokio::time::sleep(Duration::from_millis(120)).await;
                                        conn_to_close.close(3u32.into(), b"kicked");
                                    });

                                    // Rotate session keys immediately with ZERO previous-voice grace window
                                    // so the kicked peer cannot read future chat/voice or inject old-epoch frames.
                                    let rekey_msg_opt = {
                                        let mut rc = room_crypto.write().await;
                                        match rc.rekey_next_epoch_with_grace(false) {
                                            Ok(next_rc) => {
                                                let ep = next_rc.epoch();
                                                let msg = ControlMessage::SessionRekey {
                                                    key_epoch: ep,
                                                    master_key: SecretKey32(*next_rc.master_key_bytes()),
                                                    session_salt: next_rc.session_salt(),
                                                    drop_previous_voice: true,
                                                };
                                                let new_code = next_rc.safety_code().to_string();
                                                *rc = next_rc;
                                                drop(rc);
                                                {
                                                    let mut rf = replay_filter.write().await;
                                                    rf.remove_sender(target_id);
                                                    rf.retain_epoch(ep, None);
                                                }
                                                state.write().await.seen_uploads.retain(|&(e, _)| e == ep);
                                                emit(AppEvent::SafetyCodeUpdated(Some(new_code)));
                                                Some(msg)
                                            }
                                            Err(err) => {
                                                warn!("Failed rotating session key after kick: {err:#}");
                                                None
                                            }
                                        }
                                    };

                                    let snapshot = build_migration_snapshot(
                                        room_key_required,
                                        require_approval.load(Ordering::Acquire),
                                        room_locked.load(Ordering::Acquire),
                                        &state,
                                        &session_admitted,
                                        &access,
                                    )
                                    .await;
                                    let snap_msg = ControlMessage::MigrationStateUpdated(snapshot);

                                    let peers_out: Vec<PeerSendHandle> = {
                                        let guard = state.read().await;
                                        collect_peer_handles(&guard.peers)
                                    };
                                    let left_msg = ControlMessage::PeerLeft {
                                        peer_id: target_id,
                                        reason: LeaveReason::Kicked,
                                    };
                                    for peer in &peers_out {
                                        let _ = peer.ctrl_tx.try_send(left_msg.clone());
                                        if let Some(ref rekey) = rekey_msg_opt {
                                            if !send_critical_or_disconnect(
                                                peer,
                                                rekey.clone(),
                                                "SessionRekey",
                                            ) {
                                                continue;
                                            }
                                        }
                                        send_critical_or_disconnect(
                                            peer,
                                            snap_msg.clone(),
                                            "MigrationStateUpdated",
                                        );
                                    }
                                    emit(AppEvent::PeerLeft {
                                        peer_id: target_id,
                                        username: peer.info.username.clone(),
                                        reason: LeaveReason::Kicked.label().to_string(),
                                    });
                                    emit(AppEvent::ChatReceived(ChatEntry::System {
                                        text: format!("{} {}", peer.info.username, LeaveReason::Kicked.label()),
                                        sent_at_unix_ms: unix_ms(),
                                    }));
                                }
                            }
                            HostAction::SetRoomLocked(locked) => {
                                let prev = room_locked.swap(locked, Ordering::SeqCst);
                                if prev != locked {
                                    if locked {
                                        let drained: Vec<(u64, PendingKnock)> = {
                                            let mut pk = pending_knocks.write().await;
                                            pk.drain().collect()
                                        };
                                        for (req_id, entry) in drained {
                                            let _ = entry.reply_tx.send(KnockDecision::Reject);
                                            emit(AppEvent::JoinRequestCleared { request_id: req_id });
                                        }
                                    }
                                    let snapshot = build_migration_snapshot(
                                        room_key_required,
                                        require_approval.load(Ordering::Acquire),
                                        locked,
                                        &state,
                                        &session_admitted,
                                        &access,
                                    )
                                    .await;
                                    let peers_out: Vec<PeerSendHandle> = {
                                        let guard = state.read().await;
                                        collect_peer_handles(&guard.peers)
                                    };
                                    let note = ControlMessage::RoomLockUpdated { locked };
                                    let snap_msg = ControlMessage::MigrationStateUpdated(snapshot);
                                    for peer in &peers_out {
                                        let _ = peer.ctrl_tx.try_send(note.clone());
                                        send_critical_or_disconnect(
                                            peer,
                                            snap_msg.clone(),
                                            "MigrationStateUpdated",
                                        );
                                    }
                                    emit(AppEvent::RoomLockChanged(locked));
                                    emit(AppEvent::ChatReceived(ChatEntry::System {
                                        text: if locked {
                                            "Room locked by host — new join requests blocked".to_string()
                                        } else {
                                            "Room unlocked by host".to_string()
                                        },
                                        sent_at_unix_ms: unix_ms(),
                                    }));
                                }
                            }
                            HostAction::SetRequireApproval(enabled) => {
                                let prev = require_approval.swap(enabled, Ordering::SeqCst);
                                if prev != enabled {
                                    let snapshot = build_migration_snapshot(
                                        room_key_required,
                                        enabled,
                                        room_locked.load(Ordering::Acquire),
                                        &state,
                                        &session_admitted,
                                        &access,
                                    )
                                    .await;
                                    let peers_out: Vec<PeerSendHandle> = {
                                        let guard = state.read().await;
                                        collect_peer_handles(&guard.peers)
                                    };
                                    let note = ControlMessage::RequireApprovalUpdated { enabled };
                                    let snap_msg = ControlMessage::MigrationStateUpdated(snapshot);
                                    for peer in &peers_out {
                                        let _ = peer.ctrl_tx.try_send(note.clone());
                                        send_critical_or_disconnect(
                                            peer,
                                            snap_msg.clone(),
                                            "MigrationStateUpdated",
                                        );
                                    }
                                    emit(AppEvent::RequireApprovalChanged(enabled));
                                    emit(AppEvent::ChatReceived(ChatEntry::System {
                                        text: if enabled {
                                            "Host enabled join approval — new peers must be accepted".to_string()
                                        } else {
                                            "Host disabled join approval".to_string()
                                        },
                                        sent_at_unix_ms: unix_ms(),
                                    }));
                                }
                            }
                            HostAction::UpdateAccessLists { trusted, banned } => {
                                {
                                    let mut acc = access.write().await;
                                    acc.trusted = trusted;
                                    acc.banned = banned;
                                }
                                let snapshot = build_migration_snapshot(
                                    room_key_required,
                                    require_approval.load(Ordering::Acquire),
                                    room_locked.load(Ordering::Acquire),
                                    &state,
                                    &session_admitted,
                                    &access,
                                )
                                .await;
                                let peers_out: Vec<PeerSendHandle> = {
                                    let guard = state.read().await;
                                    collect_peer_handles(&guard.peers)
                                };
                                let snap_msg = ControlMessage::MigrationStateUpdated(snapshot);
                                for peer in &peers_out {
                                    send_critical_or_disconnect(
                                        peer,
                                        snap_msg.clone(),
                                        "MigrationStateUpdated",
                                    );
                                }
                            }
                            HostAction::RespondJoinRequest { request_id, decision } => {
                                let pending = {
                                    let mut pk = pending_knocks.write().await;
                                    pk.remove(&request_id)
                                };
                                if let Some(entry) = pending {
                                    let _ = entry.reply_tx.send(decision);
                                }
                                emit(AppEvent::JoinRequestCleared { request_id });
                            }
                            HostAction::SendAttachment {
                                transfer_id,
                                file_name,
                                mime_type,
                                kind,
                                bytes,
                            } => {
                                let max_allowed = match kind {
                                    AttachmentKind::Image => MAX_IMAGE_BYTES,
                                    AttachmentKind::File => MAX_FILE_TRANSFER_BYTES,
                                };
                                let size_bytes = bytes.len() as u64;
                                if size_bytes == 0 || size_bytes > max_allowed {
                                    emit(AppEvent::AttachmentFailed {
                                        transfer_id,
                                        file_name,
                                        reason: if kind == AttachmentKind::Image {
                                            "Image exceeds 8 MB safety limit.".into()
                                        } else {
                                            "Attachment exceeds 50 MB size limit.".into()
                                        },
                                    });
                                    continue;
                                }
                                if kind == AttachmentKind::Image {
                                    if let Err(err) = validate_image_attachment(&bytes) {
                                        emit(AppEvent::AttachmentFailed {
                                            transfer_id,
                                            file_name,
                                            reason: format!("Rejected invalid image: {err}"),
                                        });
                                        continue;
                                    }
                                }
                                let clean_file = sanitize_file_name(&file_name);
                                let ts = unix_ms();
                                let crypto_snap = room_crypto.read().await.clone();
                                let (sender_name, sender_node_id, peer_conns) = {
                                    let mut guard = state.write().await;
                                    let node_id = guard.host_info.endpoint_id.clone();
                                    guard.chat_owners.insert(transfer_id, node_id.clone());
                                    let conns: Vec<Connection> =
                                        guard.peers.values().map(|p| p.conn.clone()).collect();
                                    (guard.host_info.username.clone(), node_id, conns)
                                };
                                let header = FileStreamHeader {
                                    transfer_id,
                                    key_epoch: crypto_snap.epoch(),
                                    sender_id: HOST_PEER_ID,
                                    sender_node_id: sender_node_id.clone(),
                                    sender_name: sender_name.clone(),
                                    file_name: clean_file.clone(),
                                    mime_type: mime_type.clone(),
                                    size_bytes,
                                    kind: kind.into(),
                                    sent_at_unix_ms: ts,
                                };
                                let payload = Bytes::from(bytes);
                                emit(AppEvent::AttachmentCompleted {
                                    transfer_id,
                                    sender_id: HOST_PEER_ID,
                                    sender_node_id,
                                    sender_name,
                                    file_name: clean_file.clone(),
                                    mime_type,
                                    kind,
                                    bytes: payload.clone(),
                                    sent_at_unix_ms: ts,
                                });
                                for peer_conn in peer_conns {
                                    let hdr = header.clone();
                                    let data = payload.clone();
                                    let rc = crypto_snap.clone();
                                    tokio::spawn(async move {
                                        if let Err(err) = send_encrypted_attachment_bytes_on_conn(
                                            &peer_conn,
                                            &rc,
                                            &hdr,
                                            &data,
                                        )
                                        .await
                                        {
                                            debug!("Relay host encrypted attachment error: {:#}", err);
                                        }
                                    });
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    // Task: periodic metrics sampler (1s)
    {
        let state = state.clone();
        let emit = emit.clone();
        let voice_pkts_sec = voice_pkts_sec.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            let mut prev_tx: u64 = 0;
            let mut prev_rx: u64 = 0;
            let mut prev_sent_pkts: u64 = 0;
            let mut prev_lost_pkts: u64 = 0;
            let mut prev_time = Instant::now();
            let mut cpu_sampler = ProcessCpuSampler::new();

            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = interval.tick() => {
                        let now = Instant::now();
                        let dt = (now - prev_time).as_secs_f32().max(0.05);
                        prev_time = now;

                        let mut total_tx = 0u64;
                        let mut total_rx = 0u64;
                        let mut total_sent = 0u64;
                        let mut total_lost = 0u64;
                        let mut max_rtt_ms: Option<u32> = None;
                        let mut any_relay = false;
                        let mut any_direct = false;

                        {
                            let guard = state.read().await;
                            for p in guard.peers.values() {
                                let stats = p.conn.stats();
                                total_tx = total_tx.saturating_add(stats.udp_tx.bytes);
                                total_rx = total_rx.saturating_add(stats.udp_rx.bytes);
                                total_sent = total_sent.saturating_add(stats.sent_packets);
                                total_lost = total_lost.saturating_add(stats.lost_packets);

                                for path in p.conn.paths().iter() {
                                    if path.is_selected() {
                                        if path.is_ip() {
                                            any_direct = true;
                                        } else if path.is_relay() {
                                            any_relay = true;
                                        }
                                        let rtt = path.rtt().as_millis() as u32;
                                        max_rtt_ms = Some(max_rtt_ms.map_or(rtt, |m| m.max(rtt)));
                                    }
                                }
                            }
                        }

                        let d_tx = total_tx.saturating_sub(prev_tx);
                        let d_rx = total_rx.saturating_sub(prev_rx);
                        prev_tx = total_tx;
                        prev_rx = total_rx;

                        let d_sent = total_sent.saturating_sub(prev_sent_pkts);
                        let d_lost = total_lost.saturating_sub(prev_lost_pkts);
                        prev_sent_pkts = total_sent;
                        prev_lost_pkts = total_lost;

                        let pkt_rate = (voice_pkts_sec.swap(0, Ordering::Relaxed) as f32 / dt).round() as u32;
                        let loss_pct = if d_sent + d_lost > 0 {
                            (d_lost as f32 / (d_sent + d_lost) as f32) * 100.0
                        } else {
                            0.0
                        };

                        let path_kind = if any_relay {
                            Some(PathKind::Relay)
                        } else if any_direct {
                            Some(PathKind::Direct)
                        } else {
                            None
                        };

                        emit(AppEvent::MetricsUpdated(NetworkMetrics {
                            path_kind,
                            rtt_ms: max_rtt_ms,
                            tx_kbps: (d_tx as f32 / 1024.0) / dt,
                            rx_kbps: (d_rx as f32 / 1024.0) / dt,
                            voice_pkt_per_sec: pkt_rate,
                            est_loss_pct: loss_pct,
                            process_cpu_pct: cpu_sampler.sample_pct(),
                        }));
                    }
                }
            }
        });
    }

    // Main accept loop
    let peer_shutdown = CancellationToken::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            maybe_incoming = ep.accept() => {
                let Some(incoming) = maybe_incoming else { break; };
                if !pre_auth_bucket.lock().await.try_acquire(Instant::now()) {
                    warn!("Refusing connection: global pre-auth rate limit reached");
                    incoming.refuse();
                    continue;
                }
                let Ok(permit) = pre_auth_sem.clone().try_acquire_owned() else {
                    warn!("Refusing connection: max unauthenticated concurrent connections ({}) reached", MAX_UNAUTH_CONNS);
                    incoming.refuse();
                    continue;
                };

                let room_psk_copy = room_psk.clone();
                let state = state.clone();
                let access = access.clone();
                let session_kicked = session_kicked.clone();
                let session_admitted = session_admitted.clone();
                let auth_rate_limiter = auth_rate_limiter.clone();
                let knock_bucket = knock_bucket.clone();
                let global_upload_sem = global_upload_sem.clone();
                let replay_filter = replay_filter.clone();
                let room_locked = room_locked.clone();
                let require_approval = require_approval.clone();
                let room_crypto = room_crypto.clone();
                let pending_knocks = pending_knocks.clone();
                let next_knock_id = next_knock_id.clone();
                let next_msg_id = next_msg_id.clone();
                let emit = emit.clone();
                let voice_in_tx = voice_in_tx.clone();
                let voice_pkts_sec = voice_pkts_sec.clone();
                let host_deafened = host_deafened.clone();
                let cancel = cancel.clone();
                let peer_shutdown = peer_shutdown.clone();

                tokio::spawn(async move {
                    if let Err(err) = handle_incoming_peer(
                        incoming,
                        permit,
                        room_psk_copy,
                        room_key_required,
                        host_endpoint_bytes,
                        state,
                        access,
                        session_kicked,
                        session_admitted,
                        auth_rate_limiter,
                        knock_bucket,
                        global_upload_sem,
                        replay_filter,
                        room_locked,
                        require_approval,
                        room_crypto,
                        pending_knocks,
                        next_knock_id,
                        next_msg_id,
                        emit,
                        voice_in_tx,
                        voice_pkts_sec,
                        host_deafened,
                        cancel,
                        peer_shutdown,
                    ).await {
                        debug!("Incoming peer ended: {:#}", err);
                    }
                });
            }
        }
    }

    // Graceful shutdown: send HostMigrating while peer writers are still alive, then shut down peers.
    let had_peers = {
        let guard = state.read().await;
        if guard.peers.is_empty() {
            false
        } else {
            for peer in guard.peers.values() {
                let _ = peer.ctrl_tx.try_send(ControlMessage::HostMigrating);
            }
            true
        }
    };
    if had_peers {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    peer_shutdown.cancel();
    {
        let guard = state.read().await;
        for peer in guard.peers.values() {
            peer.conn.close(0u32.into(), b"host migrating");
        }
    }
    room_crypto.write().await.zeroize();
    emit(AppEvent::SafetyCodeUpdated(None));
    emit(AppEvent::RoomSecurityModeChanged {
        room_key_active: false,
    });
    ep.close().await;
    emit(AppEvent::SessionChanged(SessionState::Disconnected));
}

enum AuthBranchResult {
    AdmittedDirectly {
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    },
    RoomKeyCheck {
        challenge: [u8; 32],
        proof: [u8; 32],
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
        needs_approval: bool,
    },
    KnockPending {
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
        notify_waiting: bool,
    },
    RejectedEarly,
}

#[allow(clippy::too_many_arguments)]
async fn handle_incoming_peer(
    incoming: iroh::endpoint::Incoming,
    permit: tokio::sync::OwnedSemaphorePermit,
    room_psk: Option<Zeroizing<[u8; 32]>>,
    room_key_required: bool,
    host_endpoint_bytes: [u8; 32],
    state: Arc<RwLock<RoomState>>,
    access: Arc<RwLock<AccessList>>,
    session_kicked: Arc<RwLock<HashSet<String>>>,
    session_admitted: Arc<RwLock<HashSet<String>>>,
    auth_rate_limiter: Arc<RwLock<AuthRateLimiter>>,
    knock_bucket: Arc<tokio::sync::Mutex<PreAuthTokenBucket>>,
    global_upload_sem: Arc<Semaphore>,
    replay_filter: Arc<RwLock<VoiceReplayFilter>>,
    room_locked: Arc<AtomicBool>,
    require_approval: Arc<AtomicBool>,
    room_crypto: Arc<RwLock<RoomSessionCrypto>>,
    pending_knocks: Arc<RwLock<HashMap<u64, PendingKnock>>>,
    next_knock_id: Arc<AtomicU64>,
    next_msg_id: Arc<AtomicU64>,
    emit: Arc<dyn Fn(AppEvent) + Send + Sync>,
    voice_in_tx: mpsc::Sender<Bytes>,
    voice_pkts_sec: Arc<AtomicU64>,
    host_deafened: Arc<AtomicBool>,
    cancel: CancellationToken,
    peer_shutdown: CancellationToken,
) -> Result<()> {
    // Split initial handshake/hello timeout (3s) from interactive credential reply timeout (6s).
    let hello_result = timeout(HELLO_TIMEOUT, async {
        let conn = incoming.await.context("QUIC handshake")?;
        let client_id = conn.remote_id();
        let (mut send_stream, mut recv_stream) =
            conn.open_bi().await.context("open control stream")?;

        let cipher = perform_link_handshake(
            true,
            &host_endpoint_bytes,
            client_id.as_bytes(),
            &mut send_stream,
            &mut recv_stream,
        )
        .await?;
        Ok::<_, anyhow::Error>((conn, send_stream, recv_stream, cipher, client_id))
    })
    .await;

    let (conn, mut send_stream, mut recv_stream, mut cipher, client_id) = match hello_result {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            drop(permit);
            return Err(e);
        }
        Err(_) => {
            drop(permit);
            bail!("peer hello handshake timed out after {:?}", HELLO_TIMEOUT);
        }
    };

    let auth_result = timeout(AUTH_TIMEOUT, async {
        let client_id_str = client_id.to_string();

        let is_session_kicked = session_kicked.read().await.contains(&client_id_str);
        let (is_banned, is_trusted) = {
            let acc = access.read().await;
            (acc.is_banned(&client_id_str), acc.is_trusted(&client_id_str))
        };

        if is_session_kicked || is_banned {
            let _ = write_encrypted_control_message(
                &mut send_stream,
                &mut cipher.tx,
                &ControlMessage::JoinReject {
                    reason: "You were removed by the host".to_string(),
                },
            )
            .await;
            let _ = send_stream.finish();
            return Ok(AuthBranchResult::RejectedEarly);
        }

        let is_session_admitted = session_admitted.read().await.contains(&client_id_str);

        // Lock Room blocks any new/unapproved joins while still letting already-admitted
        // room members restore their session on Auto-Reconnect or Host Migration.
        if room_locked.load(Ordering::Acquire) && !is_session_admitted {
            let _ = write_encrypted_control_message(
                &mut send_stream,
                &mut cipher.tx,
                &ControlMessage::JoinReject {
                    reason: "Room is locked".to_string(),
                },
            )
            .await;
            let _ = send_stream.finish();
            return Ok(AuthBranchResult::RejectedEarly);
        }

        if let Err(retry_secs) = auth_rate_limiter
            .write()
            .await
            .check_allowed(&client_id_str, Instant::now())
        {
            let _ = write_encrypted_control_message(
                &mut send_stream,
                &mut cipher.tx,
                &ControlMessage::JoinReject {
                    reason: format!(
                        "Too many failed attempts — temporarily blocked ({retry_secs}s remaining)"
                    ),
                },
            )
            .await;
            let _ = send_stream.finish();
            return Ok(AuthBranchResult::RejectedEarly);
        }

        if room_key_required {
            // Case A: Room Key mode — ALWAYS send AuthChallenge first (even for trusted or
            // session-admitted peers) because every member MUST hold the 256-bit PSK locally.
            let needs_approval =
                require_approval.load(Ordering::Acquire) && !is_trusted && !is_session_admitted;
            let challenge = generate_challenge()?;
            write_encrypted_control_message(
                &mut send_stream,
                &mut cipher.tx,
                &ControlMessage::AuthChallenge {
                    challenge: SecretKey32(challenge),
                },
            )
            .await?;

            let resp = read_encrypted_control_message(&mut recv_stream, &mut cipher.rx)
                .await?
                .context("EOF before AuthResponse")?;

            match resp {
                ControlMessage::AuthResponse {
                    proof,
                    username,
                    muted,
                    deafened,
                    relay_url,
                    direct_addrs,
                } => Ok(AuthBranchResult::RoomKeyCheck {
                    challenge,
                    proof: *proof.as_bytes(),
                    username,
                    muted,
                    deafened,
                    relay_url,
                    direct_addrs,
                    needs_approval,
                }),
                ControlMessage::Disconnect => {
                    bail!("peer disconnected without providing required Room Key")
                }
                _ => bail!("expected AuthResponse"),
            }
        } else {
            // Case B: Host Approval mode — trusted/admitted rejoin directly; untrusted wait for approval.
            let approval_needed = require_approval.load(Ordering::Acquire) && !is_session_admitted;
            if is_session_admitted || (is_trusted && !approval_needed) {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::TrustedPrompt,
                )
                .await?;
                let resp = read_encrypted_control_message(&mut recv_stream, &mut cipher.rx)
                    .await?
                    .context("EOF waiting for TrustedJoin")?;
                match resp {
                    ControlMessage::TrustedJoin {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    } => Ok(AuthBranchResult::AdmittedDirectly {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    }),
                    _ => bail!("expected TrustedJoin from trusted peer"),
                }
            } else if approval_needed {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::KnockPrompt,
                )
                .await?;
                let resp = read_encrypted_control_message(&mut recv_stream, &mut cipher.rx)
                    .await?
                    .context("EOF before KnockRequest")?;

                match resp {
                    ControlMessage::KnockRequest {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    } => Ok(AuthBranchResult::KnockPending {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                        notify_waiting: false,
                    }),
                    _ => bail!("expected KnockRequest"),
                }
            } else {
                write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::DirectPrompt,
                )
                .await?;
                let resp = read_encrypted_control_message(&mut recv_stream, &mut cipher.rx)
                    .await?
                    .context("EOF before DirectJoin")?;

                match resp {
                    ControlMessage::DirectJoin {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    } => Ok(AuthBranchResult::AdmittedDirectly {
                        username,
                        muted,
                        deafened,
                        relay_url,
                        direct_addrs,
                    }),
                    _ => bail!("expected DirectJoin"),
                }
            }
        }
    })
    .await;

    let branch = match auth_result {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            drop(permit);
            return Err(e);
        }
        Err(_) => {
            drop(permit);
            bail!("peer authentication timed out after {:?}", AUTH_TIMEOUT);
        }
    };

    drop(permit);

    let post_cred = match branch {
        AuthBranchResult::RejectedEarly => {
            tokio::time::sleep(AUTH_FAIL_DELAY).await;
            conn.close(3u32.into(), b"rejected");
            bail!("rejected peer {}", client_id.fmt_short());
        }
        AuthBranchResult::AdmittedDirectly {
            username,
            muted,
            deafened,
            relay_url,
            direct_addrs,
        } => {
            let cid_str = client_id.to_string();
            auth_rate_limiter.write().await.record_success(&cid_str);
            session_admitted.write().await.insert(cid_str);
            info!("Admitted peer {} directly", client_id.fmt_short());
            Ok((username, muted, deafened, relay_url, direct_addrs))
        }
        AuthBranchResult::RoomKeyCheck {
            challenge,
            proof,
            username,
            muted,
            deafened,
            relay_url,
            direct_addrs,
            needs_approval,
        } => {
            let client_id_str = client_id.to_string();
            let valid = room_psk.as_deref().is_some_and(|psk| {
                verify_auth_proof(
                    psk,
                    &challenge,
                    &host_endpoint_bytes,
                    client_id.as_bytes(),
                    &proof,
                )
            });
            if !valid {
                let cooldown = auth_rate_limiter
                    .write()
                    .await
                    .record_failure(&client_id_str, Instant::now());
                let msg = if cooldown >= Duration::from_secs(60) {
                    format!(
                        "Invalid Room Key — too many failed tries, blocked for {}s",
                        cooldown.as_secs()
                    )
                } else {
                    "Invalid Room Key".to_string()
                };
                let _ = write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::JoinReject { reason: msg },
                )
                .await;
                let _ = send_stream.finish();
                tokio::time::sleep(AUTH_FAIL_DELAY).await;
                conn.close(1u32.into(), b"invalid room key");
                bail!("rejected peer {} (invalid Room Key)", client_id.fmt_short());
            }

            auth_rate_limiter.write().await.record_success(&client_id_str);
            if needs_approval {
                // Do NOT persist trust before Host Approval; trust only happens if Host clicks Accept & Trust.
                Err((username, muted, deafened, relay_url, direct_addrs, true))
            } else {
                let clean = sanitize_username(&username);
                {
                    let mut acc = access.write().await;
                    acc.trust(client_id_str.clone(), clean);
                    emit(AppEvent::AccessListsUpdated {
                        trusted_peers: acc.trusted.clone(),
                        banned_peers: acc.banned.clone(),
                    });
                }
                session_admitted.write().await.insert(client_id_str);
                Ok((username, muted, deafened, relay_url, direct_addrs))
            }
        }
        AuthBranchResult::KnockPending {
            username,
            muted,
            deafened,
            relay_url,
            direct_addrs,
            notify_waiting,
        } => Err((
            username,
            muted,
            deafened,
            relay_url,
            direct_addrs,
            notify_waiting,
        )),
    };

    let (raw_username, muted, deafened, peer_relay_url, peer_direct_addrs) = match post_cred {
        Ok(vals) => vals,
        Err((username, muted, deafened, relay_url, direct_addrs, notify_waiting)) => {
            let clean_knock_name = sanitize_username(&username);
            let client_node_id = client_id.to_string();

            if !knock_bucket.lock().await.try_acquire(Instant::now()) {
                let _ = write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::JoinReject {
                        reason: "Too many join requests — please retry shortly".to_string(),
                    },
                )
                .await;
                let _ = send_stream.finish();
                tokio::time::sleep(AUTH_FAIL_DELAY).await;
                conn.close(2u32.into(), b"knock rate limited");
                bail!("global knock rate limit exceeded");
            }

            if notify_waiting {
                if let Err(err) = write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::WaitingForApprovalNotice,
                )
                .await
                {
                    conn.close(1u32.into(), b"notify failed");
                    return Err(err);
                }
            }

            {
                let guard = state.read().await;
                if guard.peers.len() + 1 >= MAX_ROOM_PEERS {
                    drop(guard);
                    let _ = write_encrypted_control_message(
                        &mut send_stream,
                        &mut cipher.tx,
                        &ControlMessage::JoinReject {
                            reason: "Room is full (max 16 peers)".to_string(),
                        },
                    )
                    .await;
                    let _ = send_stream.finish();
                    tokio::time::sleep(AUTH_FAIL_DELAY).await;
                    conn.close(2u32.into(), b"room full");
                    bail!("room full");
                }
            }

            let req_id = next_knock_id.fetch_add(1, Ordering::Relaxed);
            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<KnockDecision>();

            {
                let mut pk = pending_knocks.write().await;
                let superseded: Vec<u64> = pk
                    .iter()
                    .filter(|(_, p)| p.node_id == client_node_id)
                    .map(|(id, _)| *id)
                    .collect();
                for old_id in superseded {
                    pk.remove(&old_id);
                    emit(AppEvent::JoinRequestCleared { request_id: old_id });
                }
                if pk.len() >= MAX_PENDING_KNOCKS {
                    drop(pk);
                    let _ = write_encrypted_control_message(
                        &mut send_stream,
                        &mut cipher.tx,
                        &ControlMessage::JoinReject {
                            reason: "Too many pending join requests".to_string(),
                        },
                    )
                    .await;
                    let _ = send_stream.finish();
                    tokio::time::sleep(AUTH_FAIL_DELAY).await;
                    conn.close(2u32.into(), b"knock queue full");
                    bail!("pending knock queue full");
                }
                pk.insert(
                    req_id,
                    PendingKnock {
                        node_id: client_node_id.clone(),
                        reply_tx,
                    },
                );
            }

            emit(AppEvent::JoinRequestReceived {
                request_id: req_id,
                node_id: client_node_id.clone(),
                username: clean_knock_name.clone(),
            });

            let decision = tokio::select! {
                _ = cancel.cancelled() => {
                    pending_knocks.write().await.remove(&req_id);
                    emit(AppEvent::JoinRequestCleared { request_id: req_id });
                    let _ = write_encrypted_control_message(&mut send_stream, &mut cipher.tx, &ControlMessage::JoinReject {
                        reason: "Host closed the room".to_string(),
                    }).await;
                    let _ = send_stream.finish();
                    conn.close(0u32.into(), b"host closed");
                    return Ok(());
                }
                _ = tokio::time::sleep(KNOCK_APPROVAL_TIMEOUT) => {
                    pending_knocks.write().await.remove(&req_id);
                    emit(AppEvent::JoinRequestCleared { request_id: req_id });
                    let _ = write_encrypted_control_message(&mut send_stream, &mut cipher.tx, &ControlMessage::JoinReject {
                        reason: "Join request declined".to_string(),
                    }).await;
                    let _ = send_stream.finish();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    conn.close(1u32.into(), b"approval timeout");
                    bail!("knock approval timed out for {}", client_id.fmt_short());
                }
                _ = read_encrypted_control_message(&mut recv_stream, &mut cipher.rx) => {
                    pending_knocks.write().await.remove(&req_id);
                    emit(AppEvent::JoinRequestCleared { request_id: req_id });
                    conn.close(0u32.into(), b"peer cancelled");
                    return Ok(());
                }
                dec = reply_rx => match dec {
                    Ok(d) => d,
                    Err(_) => {
                        let _ = write_encrypted_control_message(&mut send_stream, &mut cipher.tx, &ControlMessage::JoinReject {
                            reason: "Request superseded".to_string(),
                        }).await;
                        let _ = send_stream.finish();
                        conn.close(0u32.into(), b"superseded");
                        return Ok(());
                    }
                }
            };

            if room_locked.load(Ordering::Acquire) {
                let _ = write_encrypted_control_message(
                    &mut send_stream,
                    &mut cipher.tx,
                    &ControlMessage::JoinReject {
                        reason: "Room is locked".to_string(),
                    },
                )
                .await;
                let _ = send_stream.finish();
                conn.close(1u32.into(), b"room locked");
                bail!("room locked during pending knock");
            }

            match decision {
                KnockDecision::Reject => {
                    let _ = write_encrypted_control_message(
                        &mut send_stream,
                        &mut cipher.tx,
                        &ControlMessage::JoinReject {
                            reason: "Join request declined".to_string(),
                        },
                    )
                    .await;
                    let _ = send_stream.finish();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    conn.close(1u32.into(), b"declined");
                    bail!("host declined join request for {}", client_id.fmt_short());
                }
                KnockDecision::Accept => {
                    session_admitted.write().await.insert(client_node_id);
                    info!("Host accepted knock from {}", client_id.fmt_short());
                    (username, muted, deafened, relay_url, direct_addrs)
                }
                KnockDecision::AcceptAndTrust => {
                    info!("Host accepted & trusted {}", client_id.fmt_short());
                    session_admitted.write().await.insert(client_node_id.clone());
                    {
                        let mut acc = access.write().await;
                        acc.trust(client_node_id, clean_knock_name);
                        emit(AppEvent::AccessListsUpdated {
                            trusted_peers: acc.trusted.clone(),
                            banned_peers: acc.banned.clone(),
                        });
                    }
                    (username, muted, deafened, relay_url, direct_addrs)
                }
            }
        }
    };

    let clean_name = sanitize_username(&raw_username);
    let client_ep_str = client_id.to_string();
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<ControlMessage>(64);

    // Deduplicate if the same EndpointId is reconnecting cleanly after a temporary drop
    let stale_peer_id = {
        let guard = state.read().await;
        guard
            .peers
            .iter()
            .find(|(_, p)| p.info.endpoint_id == client_ep_str)
            .map(|(id, _)| *id)
    };
    if let Some(old_pid) = stale_peer_id {
        remove_peer_and_broadcast(old_pid, LeaveReason::Quit, &state, &replay_filter, &emit).await;
    }

    let media_cancel = peer_shutdown.child_token();
    let (peer_id, peer_info, roster, existing_peers) = {
        let mut guard = state.write().await;
        if guard.peers.len() + 1 >= MAX_ROOM_PEERS {
            drop(guard);
            let _ = write_encrypted_control_message(
                &mut send_stream,
                &mut cipher.tx,
                &ControlMessage::JoinReject {
                    reason: "Room is full (max 16 peers)".to_string(),
                },
            )
            .await;
            let _ = send_stream.finish();
            tokio::time::sleep(AUTH_FAIL_DELAY).await;
            conn.close(2u32.into(), b"room full");
            bail!("room full");
        }

        let mut pid = guard.next_peer_id;
        while pid <= HOST_PEER_ID || guard.peers.contains_key(&pid) {
            pid = pid.wrapping_add(1);
            if pid <= HOST_PEER_ID {
                pid = 2;
            }
        }
        guard.next_peer_id = pid.wrapping_add(1).max(2);
        let join_order = guard.next_join_order;
        guard.next_join_order = join_order.saturating_add(1);

        let info = PeerInfo {
            peer_id: pid,
            endpoint_id: client_ep_str,
            username: clean_name.clone(),
            muted,
            deafened,
            is_host: false,
            join_order,
            relay_url: peer_relay_url,
            direct_addrs: peer_direct_addrs,
        };

        let existing_peers: Vec<PeerSendHandle> = collect_peer_handles(&guard.peers);

        guard.peers.insert(
            pid,
            ConnectedPeer {
                info: info.clone(),
                ctrl_tx: ctrl_tx.clone(),
                conn: conn.clone(),
                media_cancel: media_cancel.clone(),
            },
        );

        let roster = guard.roster_vec();
        (pid, info, roster, existing_peers)
    };

    let migration_snapshot = build_migration_snapshot(
        room_key_required,
        require_approval.load(Ordering::Acquire),
        room_locked.load(Ordering::Acquire),
        &state,
        &session_admitted,
        &access,
    )
    .await;

    // Send encrypted JoinAccept delivering ephemeral E2EE room session keys, optional Host PSK confirmation, & migration snapshot
    let (key_epoch, room_master_key, session_salt) = {
        let rc = room_crypto.read().await;
        (rc.epoch(), rc.master_key_bytes(), rc.session_salt())
    };
    let host_psk_proof = if room_key_required {
        room_psk.as_deref().map(|psk| {
            SecretKey32(compute_host_psk_proof(
                psk,
                &session_salt,
                key_epoch,
                &host_endpoint_bytes,
                client_id.as_bytes(),
                &room_master_key,
            ))
        })
    } else {
        None
    };
    if let Err(err) = write_encrypted_control_message(
        &mut send_stream,
        &mut cipher.tx,
        &ControlMessage::JoinAccept {
            your_peer_id: peer_id,
            roster,
            key_epoch,
            room_master_key: SecretKey32(*room_master_key),
            session_salt,
            host_psk_proof,
            room_locked: room_locked.load(Ordering::Acquire),
            require_approval: require_approval.load(Ordering::Acquire),
            migration_snapshot: migration_snapshot.clone(),
        },
    )
    .await
    {
        remove_peer_and_broadcast(peer_id, LeaveReason::ProtocolError, &state, &replay_filter, &emit).await;
        return Err(err);
    }

    // Notify existing peers & Host UI
    let joined_msg = ControlMessage::PeerJoined(peer_info.clone());
    let snap_upd_msg = ControlMessage::MigrationStateUpdated(migration_snapshot);
    for peer in &existing_peers {
        let _ = peer.ctrl_tx.try_send(joined_msg.clone());
        send_critical_or_disconnect(peer, snap_upd_msg.clone(), "MigrationStateUpdated");
    }
    emit(AppEvent::PeerJoined(PeerDisplay {
        peer_id: peer_info.peer_id,
        endpoint_id: peer_info.endpoint_id.clone(),
        username: peer_info.username.clone(),
        muted: peer_info.muted,
        deafened: peer_info.deafened,
        is_host: false,
        speaking: false,
    }));
    emit(AppEvent::ChatReceived(ChatEntry::System {
        text: format!("{} joined the room", peer_info.username),
        sent_at_unix_ms: unix_ms(),
    }));

    let (link_tx, mut link_rx) = cipher.split();

    let writer_cancel = peer_shutdown.child_token();
    let writer_handle = tokio::spawn({
        let writer_cancel = writer_cancel.clone();
        async move {
            control_writer_loop(send_stream, link_tx, &mut ctrl_rx, writer_cancel).await;
        }
    });

    // Verified E2EE datagram SFU forwarder task for this peer (cancelled immediately on KickPeer)
    let dgram_cancel = media_cancel.child_token();
    let dgram_handle = tokio::spawn({
        let conn = conn.clone();
        let state = state.clone();
        let room_crypto = room_crypto.clone();
        let replay_filter = replay_filter.clone();
        let voice_in_tx = voice_in_tx.clone();
        let voice_pkts_sec = voice_pkts_sec.clone();
        let host_deafened = host_deafened.clone();
        let dgram_cancel = dgram_cancel.clone();
        async move {
            let mut open_scratch = Vec::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
            let mut dgram_scratch = bytes::BytesMut::with_capacity(MAX_VOICE_DATAGRAM_BYTES);
            loop {
                tokio::select! {
                    _ = dgram_cancel.cancelled() => break,
                    res = conn.read_datagram() => {
                        match res {
                            Ok(raw) => {
                                if raw.len() < ENCRYPTED_VOICE_HEADER_LEN + AEAD_TAG_LEN
                                    || raw.len() > MAX_VOICE_DATAGRAM_BYTES
                                {
                                    continue;
                                }
                                // Enforce authentic sender_id matching the authenticated peer_id
                                let claimed_sender = u16::from_be_bytes([raw[0], raw[1]]);
                                if claimed_sender != peer_id {
                                    continue;
                                }
                                let pkt_epoch = u16::from_be_bytes([raw[4], raw[5]]);
                                let opened = {
                                    let rc = room_crypto.read().await;
                                    rc.open_voice_into(&raw, &mut open_scratch)
                                };
                                let Ok((sid, target_peer_id, seq, flags, plain_len)) = opened else {
                                    continue;
                                };
                                if !replay_filter.write().await.check_and_record(sid, pkt_epoch, seq) {
                                    open_scratch.zeroize();
                                    open_scratch.clear();
                                    continue;
                                }
                                if target_peer_id == 0 && (flags & FLAG_WHISPER) != 0 {
                                    open_scratch.zeroize();
                                    open_scratch.clear();
                                    continue;
                                }
                                let is_dummy = (flags & FLAG_DUMMY) != 0;
                                voice_pkts_sec.fetch_add(1, Ordering::Relaxed);
                                if target_peer_id == 0 {
                                    if !is_dummy && !host_deafened.load(Ordering::Relaxed) {
                                        if let Ok(local_dg) = VoiceDatagram::encode_parts_into(
                                            sid,
                                            0,
                                            seq,
                                            flags,
                                            &open_scratch[..plain_len],
                                            &mut dgram_scratch,
                                        ) {
                                            let _ = voice_in_tx.try_send(local_dg);
                                        }
                                    }
                                    open_scratch.zeroize();
                                    open_scratch.clear();
                                    // Always forward raw encrypted datagrams (including dummies) to
                                    // preserve constant-rate egress for masked senders.
                                    let guard = state.read().await;
                                    for (other_id, other) in &guard.peers {
                                        if *other_id != peer_id && !other.info.deafened {
                                            let _ = other.conn.send_datagram(raw.clone());
                                        }
                                    }
                                } else if target_peer_id == HOST_PEER_ID {
                                    if !is_dummy && !host_deafened.load(Ordering::Relaxed) {
                                        if let Ok(local_dg) = VoiceDatagram::encode_parts_into(
                                            sid,
                                            HOST_PEER_ID,
                                            seq,
                                            flags,
                                            &open_scratch[..plain_len],
                                            &mut dgram_scratch,
                                        ) {
                                            let _ = voice_in_tx.try_send(local_dg);
                                        }
                                    }
                                    open_scratch.zeroize();
                                    open_scratch.clear();
                                } else {
                                    // Private peer-to-peer whisper: forward ONLY to target_peer_id; never deliver to Host audio or other peers.
                                    open_scratch.zeroize();
                                    open_scratch.clear();
                                    let guard = state.read().await;
                                    if let Some(target_peer) = guard.peers.get(&target_peer_id) {
                                        if target_peer_id != peer_id && !target_peer.info.deafened {
                                            let _ = target_peer.conn.send_datagram(raw);
                                        }
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        }
    });

    // Dedicated unidirectional QUIC stream listener for E2EE file/image attachments
    let client_node_id_str = client_id.to_string();
    let uni_cancel = media_cancel.child_token();
    let peer_upload_sem = Arc::new(Semaphore::new(1));
    let peer_last_upload: Arc<tokio::sync::Mutex<Option<Instant>>> =
        Arc::new(tokio::sync::Mutex::new(None));
    let uni_handle = tokio::spawn({
        let conn = conn.clone();
        let state = state.clone();
        let room_crypto = room_crypto.clone();
        let emit = emit.clone();
        let sender_name = clean_name.clone();
        let sender_node_id = client_node_id_str.clone();
        let global_upload_sem = global_upload_sem.clone();
        let peer_upload_sem = peer_upload_sem.clone();
        let peer_last_upload = peer_last_upload.clone();
        let uni_cancel = uni_cancel.clone();
        async move {
            loop {
                tokio::select! {
                    _ = uni_cancel.cancelled() => break,
                    res = conn.accept_uni() => {
                        match res {
                            Ok(recv) => {
                                let Ok(peer_permit) = peer_upload_sem.clone().try_acquire_owned() else {
                                    debug!("Dropped concurrent upload from peer {peer_id}");
                                    continue;
                                };
                                let Ok(global_permit) = global_upload_sem.clone().try_acquire_owned() else {
                                    debug!("Dropped upload from peer {peer_id}: global upload limit reached");
                                    drop(peer_permit);
                                    continue;
                                };
                                {
                                    let mut last = peer_last_upload.lock().await;
                                    let now = Instant::now();
                                    if last.is_some_and(|t| now.saturating_duration_since(t) < UPLOAD_COOLDOWN) {
                                        debug!("Dropped upload from peer {peer_id}: cooldown active");
                                        drop(global_permit);
                                        drop(peer_permit);
                                        continue;
                                    }
                                    *last = Some(now);
                                }
                                let state = state.clone();
                                let rc = room_crypto.clone();
                                let emit = emit.clone();
                                let sender_name = sender_name.clone();
                                let sender_node_id = sender_node_id.clone();
                                let upload_cancel = uni_cancel.child_token();
                                tokio::spawn(async move {
                                    let _p = peer_permit;
                                    let _g = global_permit;
                                    handle_host_incoming_file(
                                        peer_id,
                                        sender_node_id,
                                        sender_name,
                                        recv,
                                        rc,
                                        state,
                                        emit,
                                        upload_cancel,
                                    )
                                    .await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        }
    });

    let leave_reason = control_reader_loop(
        peer_id,
        &client_node_id_str,
        &clean_name,
        &mut recv_stream,
        &mut link_rx,
        &ctrl_tx,
        &room_crypto,
        &state,
        &next_msg_id,
        &emit,
        &peer_shutdown,
    )
    .await;

    writer_cancel.cancel();
    dgram_cancel.cancel();
    uni_cancel.cancel();
    let _ = writer_handle.await;
    let _ = dgram_handle.await;
    let _ = uni_handle.await;
    conn.close(0u32.into(), b"peer left");

    remove_peer_and_broadcast(peer_id, leave_reason, &state, &replay_filter, &emit).await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_host_incoming_file(
    sender_id: PeerId,
    verified_sender_node_id: String,
    verified_sender_name: String,
    mut recv: RecvStream,
    room_crypto: Arc<RwLock<RoomSessionCrypto>>,
    state: Arc<RwLock<RoomState>>,
    emit: Arc<dyn Fn(AppEvent) + Send + Sync>,
    uni_cancel: CancellationToken,
) {
    let crypto_snap = room_crypto.read().await.clone();
    let hdr_res = tokio::select! {
        _ = uni_cancel.cancelled() => {
            debug!("Cancelled incoming attachment header from peer {sender_id}");
            return;
        }
        res = read_encrypted_file_header(&mut recv, &crypto_snap) => res,
    };
    let (mut header, transfer_nonce) = match hdr_res {
        Ok(h) => h,
        Err(err) => {
            warn!("Rejected incoming encrypted attachment stream from peer {sender_id}: {err:#}");
            return;
        }
    };
    // Enforce verified sender metadata rather than trusting client header fields.
    header.sender_id = sender_id;
    header.sender_node_id = verified_sender_node_id.clone();
    header.sender_name = verified_sender_name;
    {
        let mut guard = state.write().await;
        if let Some(existing_owner) = guard.chat_owners.get(&header.transfer_id) {
            if existing_owner != &verified_sender_node_id {
                warn!(
                    "Rejected spoofed attachment transfer_id={} from peer {}",
                    header.transfer_id, sender_id
                );
                return;
            }
        }
        // Reject duplicate transfer_id within the same epoch even from the same peer (defense-in-depth).
        if !guard.seen_uploads.insert((header.key_epoch, header.transfer_id)) {
            warn!(
                "Rejected duplicate attachment transfer_id={} in epoch {} from peer {}",
                header.transfer_id, header.key_epoch, sender_id
            );
            return;
        }
    }
    let kind: AttachmentKind = header.kind.into();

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
    let payload_res = tokio::select! {
        _ = uni_cancel.cancelled() => {
            debug!("Cancelled in-flight attachment {} from peer {sender_id}", header.transfer_id);
            emit(AppEvent::AttachmentFailed {
                transfer_id: header.transfer_id,
                file_name: header.file_name,
                reason: "Transfer cancelled (sender removed or disconnected)".into(),
            });
            return;
        }
        res = read_encrypted_file_payload_streaming(&mut recv, &crypto_snap, &header, &transfer_nonce, |done| {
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
        }) => res,
    };
    let mut bytes = match payload_res {
        Ok(b) => b,
        Err(err) => {
            emit(AppEvent::AttachmentFailed {
                transfer_id: header.transfer_id,
                file_name: header.file_name,
                reason: format!("Transfer rejected/interrupted: {err}"),
            });
            return;
        }
    };

    if uni_cancel.is_cancelled() {
        bytes.zeroize();
        return;
    }

    // Commit ownership only after the upload completes, validates, and sender is still admitted.
    let relay_payload = Bytes::from(bytes);
    let targets: Vec<Connection> = {
        let mut guard = state.write().await;
        if let Some(existing_owner) = guard.chat_owners.get(&header.transfer_id) {
            if existing_owner != &verified_sender_node_id {
                warn!(
                    "Rejected late spoofed attachment transfer_id={} from peer {}",
                    header.transfer_id, sender_id
                );
                return;
            }
        }
        guard
            .chat_owners
            .insert(header.transfer_id, verified_sender_node_id);
        guard
            .peers
            .iter()
            .filter(|(&other_id, _)| other_id != sender_id)
            .map(|(_, peer)| peer.conn.clone())
            .collect()
    };

    emit(AppEvent::AttachmentCompleted {
        transfer_id: header.transfer_id,
        sender_id: header.sender_id,
        sender_node_id: header.sender_node_id.clone(),
        sender_name: header.sender_name.clone(),
        file_name: header.file_name.clone(),
        mime_type: header.mime_type.clone(),
        kind,
        bytes: relay_payload.clone(),
        sent_at_unix_ms: header.sent_at_unix_ms,
    });

    let current_crypto = room_crypto.read().await.clone();
    for conn in targets {
        let hdr = header.clone();
        let data = relay_payload.clone();
        let rc = current_crypto.clone();
        tokio::spawn(async move {
            if let Err(err) = send_encrypted_attachment_bytes_on_conn(&conn, &rc, &hdr, &data).await {
                debug!("Relay peer encrypted attachment error: {:#}", err);
            }
        });
    }
}

async fn control_writer_loop(
    mut send_stream: SendStream,
    mut link_tx: LinkTx,
    ctrl_rx: &mut mpsc::Receiver<ControlMessage>,
    cancel: CancellationToken,
) {
    let mut ping_tick = tokio::time::interval(Duration::from_secs(2));
    ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut seq: u64 = 1;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = ping_tick.tick() => {
                let ping = ControlMessage::Ping { seq };
                seq = seq.wrapping_add(1);
                if write_encrypted_control_message(&mut send_stream, &mut link_tx, &ping).await.is_err() {
                    break;
                }
            }
            maybe_msg = ctrl_rx.recv() => {
                let Some(msg) = maybe_msg else { break; };
                let is_end = matches!(
                    msg,
                    ControlMessage::Disconnect
                        | ControlMessage::Kicked { .. }
                        | ControlMessage::HostMigrating
                );
                if write_encrypted_control_message(&mut send_stream, &mut link_tx, &msg).await.is_err() {
                    break;
                }
                if is_end {
                    let _ = send_stream.finish();
                    break;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn control_reader_loop(
    peer_id: PeerId,
    peer_node_id: &str,
    username: &str,
    recv_stream: &mut RecvStream,
    link_rx: &mut LinkRx,
    ctrl_tx: &mpsc::Sender<ControlMessage>,
    room_crypto: &Arc<RwLock<RoomSessionCrypto>>,
    state: &Arc<RwLock<RoomState>>,
    next_msg_id: &Arc<AtomicU64>,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
    cancel: &CancellationToken,
) -> LeaveReason {
    let mut chat_rl = ChatRateLimiter::default();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return LeaveReason::HostClosed,
            res = read_encrypted_control_message(recv_stream, link_rx) => {
                match res {
                    Ok(Some(ControlMessage::StateUpdate { muted, deafened, .. })) => {
                        let txs: Vec<mpsc::Sender<ControlMessage>>;
                        {
                            let mut guard = state.write().await;
                            if let Some(p) = guard.peers.get_mut(&peer_id) {
                                p.info.muted = muted;
                                p.info.deafened = deafened;
                            }
                            txs = guard.peers.values().map(|p| p.ctrl_tx.clone()).collect();
                        }
                        let upd = ControlMessage::StateUpdate {
                            peer_id,
                            muted,
                            deafened,
                        };
                        for tx in txs {
                            let _ = tx.try_send(upd.clone());
                        }
                        emit(AppEvent::PeerStateUpdated {
                            peer_id,
                            muted,
                            deafened,
                        });
                    }
                    Ok(Some(ControlMessage::ChatSend { sealed })) => {
                        match chat_rl.check_and_record(Instant::now()) {
                            ChatRateDecision::Allow => {}
                            ChatRateDecision::DropSpam => {
                                debug!("Dropped rate-limited chat spam from peer {peer_id}");
                                continue;
                            }
                            ChatRateDecision::DisconnectFlooder => {
                                warn!("Disconnected peer {peer_id} for sustained chat spam flood");
                                return LeaveReason::ProtocolError;
                            }
                        }

                        let decrypted_opt = {
                            let rc = room_crypto.read().await;
                            rc.open_chat_tx(peer_id, &sealed).ok()
                        };
                        if let Some(mut plain_text) = decrypted_opt {
                            let clean_opt = sanitize_chat_text(&plain_text);
                            plain_text.zeroize();
                            if let Some(clean) = clean_opt {
                                let ts = unix_ms();
                                let msg_id = next_msg_id.fetch_add(1, Ordering::Relaxed);
                                let txs: Vec<mpsc::Sender<ControlMessage>>;
                                {
                                    let mut guard = state.write().await;
                                    guard.chat_owners.insert(msg_id, peer_node_id.to_string());
                                    txs = guard.peers.values().map(|p| p.ctrl_tx.clone()).collect();
                                }
                                let sealed_bcast = {
                                    let rc = room_crypto.read().await;
                                    rc.seal_chat_broadcast(
                                        msg_id,
                                        peer_id,
                                        ts,
                                        peer_node_id,
                                        &clean,
                                    )
                                    .ok()
                                };
                                if let Some(sealed) = sealed_bcast {
                                    let bcast = ControlMessage::ChatBroadcast {
                                        msg_id,
                                        sender_id: peer_id,
                                        sender_node_id: peer_node_id.to_string(),
                                        sender_name: username.to_string(),
                                        sent_at_unix_ms: ts,
                                        sealed,
                                    };
                                    for tx in txs {
                                        let _ = tx.try_send(bcast.clone());
                                    }
                                    emit(AppEvent::ChatReceived(ChatEntry::User {
                                        msg_id,
                                        sender_id: peer_id,
                                        sender_node_id: peer_node_id.to_string(),
                                        sender_name: username.to_string(),
                                        text: clean,
                                        sent_at_unix_ms: ts,
                                    }));
                                }
                            }
                        }
                    }
                    Ok(Some(ControlMessage::DeleteMessage { msg_id })) => {
                        let txs_opt: Option<Vec<mpsc::Sender<ControlMessage>>> = {
                            let mut guard = state.write().await;
                            let authorized = guard
                                .chat_owners
                                .get(&msg_id)
                                .is_some_and(|owner| owner == peer_node_id);
                            if authorized {
                                guard.chat_owners.remove(&msg_id);
                                Some(guard.peers.values().map(|p| p.ctrl_tx.clone()).collect())
                            } else {
                                None
                            }
                        };
                        if let Some(txs) = txs_opt {
                            let bcast = ControlMessage::DeleteMessage { msg_id };
                            for tx in txs {
                                let _ = tx.try_send(bcast.clone());
                            }
                            emit(AppEvent::MessageDeleted { msg_id });
                        } else {
                            debug!("Ignored unauthorized/unknown DeleteMessage msg_id={msg_id} from peer {peer_id}");
                        }
                    }
                    Ok(Some(ControlMessage::Ping { seq })) => {
                        let _ = ctrl_tx.try_send(ControlMessage::Pong { seq });
                    }
                    Ok(Some(ControlMessage::Pong { .. })) => {}
                    Ok(Some(ControlMessage::HostMigrating)) => {
                        warn!("Rejected spoofed HostMigrating control message from non-host peer {peer_id}");
                        return LeaveReason::ProtocolError;
                    }
                    Ok(Some(ControlMessage::Disconnect)) | Ok(None) => {
                        return LeaveReason::Quit;
                    }
                    Ok(Some(_)) => {}
                    Err(err) => {
                        debug!("Peer {} control stream error: {:#}", peer_id, err);
                        return LeaveReason::Timeout;
                    }
                }
            }
        }
    }
}

async fn remove_peer_and_broadcast(
    peer_id: PeerId,
    reason: LeaveReason,
    state: &Arc<RwLock<RoomState>>,
    replay_filter: &Arc<RwLock<VoiceReplayFilter>>,
    emit: &Arc<dyn Fn(AppEvent) + Send + Sync>,
) {
    let removed = {
        let mut guard = state.write().await;
        let peer = guard.peers.remove(&peer_id);
        let txs: Vec<mpsc::Sender<ControlMessage>> =
            guard.peers.values().map(|p| p.ctrl_tx.clone()).collect();
        peer.map(|p| (p.info, p.media_cancel, txs))
    };

    if let Some((info, media_cancel, txs)) = removed {
        media_cancel.cancel();
        replay_filter.write().await.remove_sender(peer_id);
        let left_msg = ControlMessage::PeerLeft {
            peer_id,
            reason: reason.clone(),
        };
        for tx in txs {
            let _ = tx.try_send(left_msg.clone());
        }
        emit(AppEvent::PeerLeft {
            peer_id,
            username: info.username.clone(),
            reason: reason.label().to_string(),
        });
        emit(AppEvent::ChatReceived(ChatEntry::System {
            text: format!("{} {}", info.username, reason.label()),
            sent_at_unix_ms: unix_ms(),
        }));
    }
}

#[allow(clippy::too_many_arguments)]
async fn build_migration_snapshot(
    room_key_required: bool,
    require_approval: bool,
    room_locked: bool,
    state: &Arc<RwLock<RoomState>>,
    session_admitted: &Arc<RwLock<HashSet<String>>>,
    access: &Arc<RwLock<AccessList>>,
) -> MigrationSnapshot {
    let (next_peer_id, next_join_order) = {
        let g = state.read().await;
        (g.next_peer_id, g.next_join_order)
    };
    let admitted: Vec<String> = session_admitted.read().await.iter().cloned().collect();
    let (trusted_peers, banned_peers) = {
        let acc = access.read().await;
        (
            acc.trusted
                .iter()
                .map(|t| (t.node_id.clone(), t.display_name.clone()))
                .collect(),
            acc.banned
                .iter()
                .map(|b| (b.node_id.clone(), b.display_name.clone()))
                .collect(),
        )
    };
    MigrationSnapshot {
        room_key_required,
        require_approval,
        room_locked,
        next_peer_id,
        next_join_order,
        session_admitted: admitted,
        trusted_peers,
        banned_peers,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_chat_owners_evicts_oldest_and_updates_in_place() {
        let mut owners = BoundedChatOwners::new(3);
        owners.insert(1, "alice".into());
        owners.insert(2, "bob".into());
        owners.insert(3, "carol".into());
        assert_eq!(owners.len(), 3);

        // Updating an existing ID refreshes its FIFO position without growing past cap.
        owners.insert(1, "alice".into());
        assert_eq!(owners.len(), 3);

        // Inserting a 4th distinct ID must evict id=2 (oldest), keeping 3, 1, 4.
        owners.insert(4, "dave".into());
        assert_eq!(owners.len(), 3);
        assert!(owners.get(&2).is_none());
        assert_eq!(owners.get(&1).map(String::as_str), Some("alice"));
        assert_eq!(owners.get(&3).map(String::as_str), Some("carol"));
        assert_eq!(owners.get(&4).map(String::as_str), Some("dave"));

        // Removing frees capacity cleanly without evicting surviving entries.
        assert_eq!(owners.remove(&3).as_deref(), Some("carol"));
        assert_eq!(owners.len(), 2);
        owners.insert(5, "eve".into());
        assert_eq!(owners.len(), 3);
        assert!(owners.get(&1).is_some());
        assert!(owners.get(&4).is_some());
        assert!(owners.get(&5).is_some());
    }
}
