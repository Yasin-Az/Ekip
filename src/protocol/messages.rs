use anyhow::{bail, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::protocol::crypto::{LinkRx, LinkTx, SealedPayload, AEAD_TAG_LEN};
use crate::protocol::types::{LeaveReason, PeerId, PeerInfo, MAX_ROOM_PEERS};

pub const MAX_CONTROL_FRAME_BYTES: usize = 8 * 1024; // 8 KiB hard cap checked before allocation
pub const MAX_VOICE_DATAGRAM_BYTES: usize = 1200; // Fits single QUIC datagram MTU including 96kbps Studio VBR peaks + AEAD tag
pub const VOICE_HEADER_LEN: usize = 7;
pub const FLAG_END_OF_TALKSPURT: u8 = 0x01;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    /// Step 1 (Host -> Client): sent over X25519 link cipher immediately after WireHello
    AuthChallenge {
        room_salt: [u8; 16],
        challenge: [u8; 32],
    },
    /// Step 2 (Client -> Host): proves knowledge of password + sends initial profile
    AuthResponse {
        proof: [u8; 32],  // Keyed BLAKE3 MAC using Argon2id room_psk
        username: String, // Sanitized, no control/bidi spoofing chars, max 24 chars
        muted: bool,
        deafened: bool,
    },
    /// Step 3 (Host -> Client): delivers active session roster & ephemeral E2EE room session key
    JoinAccept {
        your_peer_id: PeerId,
        room_name: String,
        roster: Vec<PeerInfo>,
        key_epoch: u16,
        room_master_key: [u8; 32],
        session_salt: [u8; 16],
        room_locked: bool,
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
    },
    Kicked {
        reason: String,
    },

    /// Chat Message Deletion (Client -> Host request, Host -> Clients confirmed broadcast)
    DeleteMessage {
        msg_id: u64,
    },

    /// Passwordless Room Knock / Host Approval Flow
    KnockPrompt,
    KnockRequest {
        username: String,
        muted: bool,
        deafened: bool,
    },

    /// Host Session Key Rotation (e.g., immediately after kicking a peer for post-compromise forward secrecy)
    SessionRekey {
        key_epoch: u16,
        master_key: [u8; 32],
        session_salt: [u8; 16],
    },

    /// Room Lock state change notification
    RoomLockUpdated {
        locked: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceDatagram {
    pub sender_id: PeerId,
    pub audio_seq: u32,
    pub flags: u8,
    pub opus_data: Bytes,
}

impl VoiceDatagram {
    pub fn is_end_of_talkspurt(&self) -> bool {
        (self.flags & FLAG_END_OF_TALKSPURT) != 0
    }

    pub fn encode(&self) -> Result<Bytes> {
        let total = VOICE_HEADER_LEN + self.opus_data.len();
        if total > MAX_VOICE_DATAGRAM_BYTES {
            bail!(
                "voice datagram size {} exceeds max {}",
                total,
                MAX_VOICE_DATAGRAM_BYTES
            );
        }
        let mut buf = BytesMut::with_capacity(total);
        buf.put_u16(self.sender_id);
        buf.put_u32(self.audio_seq);
        buf.put_u8(self.flags);
        buf.extend_from_slice(&self.opus_data);
        Ok(buf.freeze())
    }

    pub fn decode(raw: &[u8]) -> Result<Self> {
        if raw.len() < VOICE_HEADER_LEN || raw.len() > MAX_VOICE_DATAGRAM_BYTES {
            bail!("invalid voice datagram length: {}", raw.len());
        }
        let sender_id = u16::from_be_bytes([raw[0], raw[1]]);
        let audio_seq = u32::from_be_bytes([raw[2], raw[3], raw[4], raw[5]]);
        let flags = raw[6];
        let opus_data = Bytes::copy_from_slice(&raw[VOICE_HEADER_LEN..]);
        Ok(Self {
            sender_id,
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
    let msg: ControlMessage =
        postcard::from_bytes(plain).context("deserialize encrypted ControlMessage")?;
    ciphertext.zeroize();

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
            audio_seq: 42,
            flags: FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::from_static(b"abc"),
        };
        let encoded = dg.encode().unwrap();
        assert_eq!(encoded.len(), VOICE_HEADER_LEN + 3);

        let decoded = VoiceDatagram::decode(&encoded).unwrap();
        assert_eq!(decoded.sender_id, 2);
        assert_eq!(decoded.audio_seq, 42);
        assert!(decoded.is_end_of_talkspurt());
        assert_eq!(decoded.opus_data.as_ref(), b"abc");
    }

    #[test]
    fn voice_datagram_rejects_oversized_and_undersized() {
        assert!(VoiceDatagram::decode(&[0u8; 6]).is_err());
        assert!(VoiceDatagram::decode(&[0u8; MAX_VOICE_DATAGRAM_BYTES + 1]).is_err());

        let big = VoiceDatagram {
            sender_id: 1,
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
            room_name: "Squad".into(),
            roster: vec![PeerInfo {
                peer_id: 1,
                endpoint_id: "ep1".into(),
                username: "Host".into(),
                muted: false,
                deafened: false,
                is_host: true,
            }],
            key_epoch: 1,
            room_master_key: [0x55u8; 32],
            session_salt: [0x22u8; 16],
            room_locked: false,
        };
        let bytes = postcard::to_allocvec(&msg).unwrap();
        let decoded: ControlMessage = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }
}
