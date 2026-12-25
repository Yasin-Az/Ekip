use anyhow::{bail, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// 32-byte sensitive field wrapper that serializes transparently as `[u8; 32]`,
/// redacts its `Debug` representation, and zeroizes memory automatically on drop.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretKey32(pub [u8; 32]);

impl SecretKey32 {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for SecretKey32 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey32([REDACTED])")
    }
}

impl Serialize for SecretKey32 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SecretKey32 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <[u8; 32]>::deserialize(deserializer).map(SecretKey32)
    }
}

use crate::protocol::crypto::{LinkRx, LinkTx, SealedPayload, AEAD_TAG_LEN};
use crate::protocol::types::{LeaveReason, PeerId, PeerInfo, MAX_ROOM_PEERS};

pub const MAX_CONTROL_FRAME_BYTES: usize = 32 * 1024; // 32 KiB hard cap checked before allocation
pub const MAX_VOICE_DATAGRAM_BYTES: usize = 1200; // Fits single QUIC datagram MTU including 96kbps Studio VBR peaks + AEAD tag
pub const VOICE_HEADER_LEN: usize = 9;
pub const FLAG_END_OF_TALKSPURT: u8 = 0x01;
pub const FLAG_WHISPER: u8 = 0x02;
pub const FLAG_DUMMY: u8 = 0x04;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct MigrationSnapshot {
    pub room_key_required: bool,
    pub require_approval: bool,
    pub room_locked: bool,
    pub next_peer_id: PeerId,
    pub next_join_order: u64,
    pub session_admitted: Vec<String>,
    pub trusted_peers: Vec<(String, String)>,
    pub banned_peers: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    /// Step 1 (Host -> Client): sent over hybrid PQ link cipher immediately after HostHello/ClientHello
    AuthChallenge {
        challenge: SecretKey32,
    },
    /// Step 2 (Client -> Host): proves knowledge of 256-bit Room Key PSK + sends profile & reachability hints
    AuthResponse {
        proof: SecretKey32, // Keyed BLAKE3 MAC using 256-bit Room Key PSK
        username: String,   // Sanitized, no control/bidi spoofing chars, max 24 chars
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    },
    /// Step 3 (Host -> Client): delivers active session roster & ephemeral E2EE room session key
    JoinAccept {
        your_peer_id: PeerId,
        roster: Vec<PeerInfo>,
        key_epoch: u16,
        room_master_key: SecretKey32,
        session_salt: [u8; 16],
        /// Keyed BLAKE3 confirmation MAC proving the host holds `room_psk` when `room_key_required == true`.
        host_psk_proof: Option<SecretKey32>,
        room_locked: bool,
        require_approval: bool,
        migration_snapshot: MigrationSnapshot,
    },
    JoinReject {
        reason: String,
    },

    /// Room & State Sync
    PeerJoined(PeerInfo),
    PeerLeft {
        peer_id: PeerId,
        reason: LeaveReason,
    },
    StateUpdate {
        peer_id: PeerId,
        muted: bool,
        deafened: bool,
    },

    /// Ephemeral E2EE Text Chat (sealed with RoomSessionCrypto chat_key inside link cipher)
    ChatSend {
        sealed: SealedPayload,
    },
    ChatBroadcast {
        msg_id: u64,
        sender_id: PeerId,
        sender_node_id: String,
        sender_name: String,
        sent_at_unix_ms: u64,
        sealed: SealedPayload,
    },
    Disconnect,

    /// Trusted Peer Passwordless Rejoin & Kick/Ban Notification
    TrustedPrompt,
    TrustedJoin {
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    },
    /// Open passwordless room when Host explicitly disabled "Require approval"
    DirectPrompt,
    DirectJoin {
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    },
    Kicked {
        reason: String,
    },

    /// Chat Message Deletion (Client -> Host request, Host -> Clients confirmed broadcast)
    DeleteMessage {
        msg_id: u64,
    },

    /// Room Knock / Host Approval Flow (mandatory when Require Approval is enabled)
    KnockPrompt,
    KnockRequest {
        username: String,
        muted: bool,
        deafened: bool,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    },
    /// Sent by Host once an already password/trust-verified peer enters the pending approval queue
    WaitingForApprovalNotice,

    /// Host Session Key Rotation (e.g., immediately after kicking a peer for post-compromise forward secrecy)
    SessionRekey {
        key_epoch: u16,
        master_key: SecretKey32,
        session_salt: [u8; 16],
        /// When `true` (e.g., Kick/Ban), peers immediately drop `previous_voice` with zero grace window.
        drop_previous_voice: bool,
    },

    /// Room Lock state change notification
    RoomLockUpdated {
        locked: bool,
    },

    /// Host Approval Requirement toggle notification
    RequireApprovalUpdated {
        enabled: bool,
    },

    /// Encrypted control-stream heartbeat for fast dead-host detection (5-8s)
    Ping {
        seq: u64,
    },
    Pong {
        seq: u64,
    },

    /// Synced room state so the next oldest member can seamlessly assume Host duties
    MigrationStateUpdated(MigrationSnapshot),

    /// Sent by Host immediately before a clean leave so peers migrate with zero timeout delay
    HostMigrating,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceDatagram {
    pub sender_id: PeerId,
    /// `0` = broadcast to room, `> 0` = private whisper to that exact `PeerId`.
    pub target_peer_id: PeerId,
    pub audio_seq: u32,
    pub flags: u8,
    pub opus_data: Bytes,
}

impl VoiceDatagram {
    pub fn is_end_of_talkspurt(&self) -> bool {
        (self.flags & FLAG_END_OF_TALKSPURT) != 0
    }

    pub fn is_whisper(&self) -> bool {
        (self.flags & FLAG_WHISPER) != 0 || self.target_peer_id != 0
    }

    pub fn is_dummy(&self) -> bool {
        (self.flags & FLAG_DUMMY) != 0
    }

    #[cfg(test)]
    pub fn encode(&self) -> Result<Bytes> {
        let mut scratch = BytesMut::with_capacity(VOICE_HEADER_LEN + self.opus_data.len());
        Self::encode_parts_into(
            self.sender_id,
            self.target_peer_id,
            self.audio_seq,
            self.flags,
            &self.opus_data,
            &mut scratch,
        )
    }

    pub fn encode_parts_into(
        sender_id: u16,
        target_peer_id: u16,
        audio_seq: u32,
        flags: u8,
        opus_data: &[u8],
        scratch: &mut BytesMut,
    ) -> Result<Bytes> {
        let total = VOICE_HEADER_LEN + opus_data.len();
        if total > MAX_VOICE_DATAGRAM_BYTES {
            bail!(
                "voice datagram size {} exceeds max {}",
                total,
                MAX_VOICE_DATAGRAM_BYTES
            );
        }
        scratch.clear();
        scratch.reserve(total);
        scratch.put_u16(sender_id);
        scratch.put_u16(target_peer_id);
        scratch.put_u32(audio_seq);
        scratch.put_u8(flags);
        scratch.extend_from_slice(opus_data);
        Ok(scratch.split().freeze())
    }

    #[cfg(test)]
    pub fn decode(raw: &[u8]) -> Result<Self> {
        if raw.len() < VOICE_HEADER_LEN || raw.len() > MAX_VOICE_DATAGRAM_BYTES {
            bail!("invalid voice datagram length: {}", raw.len());
        }
        let sender_id = u16::from_be_bytes([raw[0], raw[1]]);
        let target_peer_id = u16::from_be_bytes([raw[2], raw[3]]);
        let audio_seq = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let flags = raw[8];
        let opus_data = Bytes::copy_from_slice(&raw[VOICE_HEADER_LEN..]);
        Ok(Self {
            sender_id,
            target_peer_id,
            audio_seq,
            flags,
            opus_data,
        })
    }

    /// Zero-copy decoder that slices the Opus payload directly out of an owned `Bytes` buffer.
    pub fn decode_bytes(raw: Bytes) -> Result<Self> {
        if raw.len() < VOICE_HEADER_LEN || raw.len() > MAX_VOICE_DATAGRAM_BYTES {
            bail!("invalid voice datagram length: {}", raw.len());
        }
        let sender_id = u16::from_be_bytes([raw[0], raw[1]]);
        let target_peer_id = u16::from_be_bytes([raw[2], raw[3]]);
        let audio_seq = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let flags = raw[8];
        let opus_data = raw.slice(VOICE_HEADER_LEN..);
        Ok(Self {
            sender_id,
            target_peer_id,
            audio_seq,
            flags,
            opus_data,
        })
    }
}

pub async fn write_encrypted_control_message(
    stream: &mut SendStream,
    tx_cipher: &mut LinkTx,
    msg: &ControlMessage,
) -> Result<()> {
    let payload = Zeroizing::new(postcard::to_allocvec(msg).context("serialize ControlMessage")?);
    if payload.len() > MAX_CONTROL_FRAME_BYTES {
        bail!(
            "control frame size {} exceeds max {}",
            payload.len(),
            MAX_CONTROL_FRAME_BYTES
        );
    }
    let sealed = tx_cipher.seal(&payload)?;
    let max_wire = MAX_CONTROL_FRAME_BYTES + AEAD_TAG_LEN;
    if sealed.len() > max_wire {
        bail!("encrypted control frame exceeds wire bound");
    }
    let len_prefix = (sealed.len() as u32).to_be_bytes();
    stream
        .write_all(&len_prefix)
        .await
        .context("write encrypted control length prefix")?;
    stream
        .write_all(&sealed)
        .await
        .context("write encrypted control payload")?;
    Ok(())
}

pub async fn read_encrypted_control_message(
    stream: &mut RecvStream,
    rx_cipher: &mut LinkRx,
) -> Result<Option<ControlMessage>> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(e).context("read encrypted control length prefix"),
    }

    let len = u32::from_be_bytes(len_buf) as usize;
    let max_wire = MAX_CONTROL_FRAME_BYTES + AEAD_TAG_LEN;
    // Enforce strict upper & lower frame bounds BEFORE allocating buffer.
    if len <= AEAD_TAG_LEN || len > max_wire {
        bail!("invalid encrypted control frame length: {} bytes", len);
    }

    let mut ciphertext = vec![0u8; len];
    stream
        .read_exact(&mut ciphertext)
        .await
        .context("read encrypted control payload")?;

    let plain = rx_cipher.open(&mut ciphertext)?;
    let msg_res = postcard::from_bytes(plain);
    ciphertext.zeroize();
    let msg: ControlMessage = msg_res.context("deserialize encrypted ControlMessage")?;

    if let ControlMessage::JoinAccept { roster, .. } = &msg {
        if roster.len() > MAX_ROOM_PEERS {
            bail!("roster exceeds max room peers ({})", roster.len());
        }
    }

    Ok(Some(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_datagram_roundtrip_and_flags() {
        let dg = VoiceDatagram {
            sender_id: 2,
            target_peer_id: 0,
            audio_seq: 42,
            flags: FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::from_static(b"abc"),
        };
        let encoded = dg.encode().unwrap();
        assert_eq!(encoded.len(), VOICE_HEADER_LEN + 3);

        let decoded = VoiceDatagram::decode(&encoded).unwrap();
        assert_eq!(decoded.sender_id, 2);
        assert_eq!(decoded.target_peer_id, 0);
        assert_eq!(decoded.audio_seq, 42);
        assert!(decoded.is_end_of_talkspurt());
        assert!(!decoded.is_whisper());
        assert_eq!(decoded.opus_data.as_ref(), b"abc");

        let whisper = VoiceDatagram {
            sender_id: 3,
            target_peer_id: 1,
            audio_seq: 77,
            flags: FLAG_WHISPER,
            opus_data: Bytes::from_static(b"wsp"),
        };
        let w_enc = whisper.encode().unwrap();
        assert_eq!(w_enc.len(), VOICE_HEADER_LEN + 3);
        let w_dec = VoiceDatagram::decode(&w_enc).unwrap();
        assert_eq!(w_dec.sender_id, 3);
        assert_eq!(w_dec.target_peer_id, 1);
        assert_eq!(w_dec.audio_seq, 77);
        assert!(w_dec.is_whisper());
        assert!(!w_dec.is_end_of_talkspurt());
        assert_eq!(w_dec.opus_data.as_ref(), b"wsp");
    }

    #[test]
    fn voice_datagram_decode_bytes_zero_copy_matches_decode() {
        let dg = VoiceDatagram {
            sender_id: 4,
            target_peer_id: 2,
            audio_seq: 1337,
            flags: FLAG_WHISPER | FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::from_static(b"hello-opus"),
        };
        let encoded = dg.encode().unwrap();
        let expected_ptr = unsafe { encoded.as_ptr().add(VOICE_HEADER_LEN) };

        let dec_ref = VoiceDatagram::decode(&encoded).unwrap();
        let dec_zc = VoiceDatagram::decode_bytes(encoded).unwrap();
        assert_eq!(dec_zc, dec_ref);
        assert_eq!(dec_zc.opus_data.as_ptr(), expected_ptr);

        assert!(VoiceDatagram::decode_bytes(Bytes::from_static(&[0u8; 8])).is_err());
        assert!(
            VoiceDatagram::decode_bytes(Bytes::from(vec![0u8; MAX_VOICE_DATAGRAM_BYTES + 1]))
                .is_err()
        );
    }

    #[test]
    fn voice_datagram_rejects_oversized_and_undersized() {
        assert!(VoiceDatagram::decode(&[0u8; 8]).is_err());
        assert!(VoiceDatagram::decode(&[0u8; MAX_VOICE_DATAGRAM_BYTES + 1]).is_err());

        let big = VoiceDatagram {
            sender_id: 1,
            target_peer_id: 0,
            audio_seq: 1,
            flags: 0,
            opus_data: Bytes::from(vec![0u8; MAX_VOICE_DATAGRAM_BYTES]),
        };
        assert!(big.encode().is_err());
    }

    #[test]
    fn control_message_postcard_roundtrip() {
        let msg = ControlMessage::JoinAccept {
            your_peer_id: 3,
            roster: vec![PeerInfo {
                peer_id: 1,
                endpoint_id: "ep1".into(),
                username: "Host".into(),
                muted: false,
                deafened: false,
                is_host: true,
                join_order: 0,
                relay_url: None,
                direct_addrs: vec![],
            }],
            key_epoch: 1,
            room_master_key: SecretKey32([0x55u8; 32]),
            session_salt: [0x22u8; 16],
            host_psk_proof: Some(SecretKey32([0x33u8; 32])),
            room_locked: false,
            require_approval: true,
            migration_snapshot: MigrationSnapshot {
                room_key_required: false,
                require_approval: true,
                room_locked: false,
                next_peer_id: 4,
                next_join_order: 1,
                session_admitted: vec![],
                trusted_peers: vec![],
                banned_peers: vec![],
            },
        };
        let bytes = postcard::to_allocvec(&msg).unwrap();
        let decoded: ControlMessage = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }
}
