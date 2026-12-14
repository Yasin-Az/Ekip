use anyhow::{bail, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};

use crate::protocol::types::{LeaveReason, PeerId, PeerInfo};

pub const MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024; // 4 KiB
pub const MAX_VOICE_DATAGRAM_BYTES: usize = 1200; // Fits single QUIC datagram MTU including 96kbps Studio VBR peaks
pub const VOICE_HEADER_LEN: usize = 7;
pub const FLAG_END_OF_TALKSPURT: u8 = 0x01;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    /// Step 1 (Host -> Client): sent immediately after control stream opens
    AuthChallenge {
        room_salt: [u8; 16],
        challenge: [u8; 32],
    },
    /// Step 2 (Client -> Host): proves knowledge of password + sends initial profile
    AuthResponse {
        proof: [u8; 32],  // Keyed BLAKE3 MAC using room_psk
        username: String, // Trimmed, no control chars, max 24 chars
        muted: bool,
        deafened: bool,
    },
    /// Step 3 (Host -> Client):
    JoinAccept {
        your_peer_id: PeerId,
        room_name: String,
        roster: Vec<PeerInfo>,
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

    /// Ephemeral Text Chat
    ChatSend {
        text: String, // Max 500 chars
    },
    ChatBroadcast {
        msg_id: u64,
        sender_id: PeerId,
        sender_node_id: String,
        sender_name: String,
        text: String,
        sent_at_unix_ms: u64,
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

    /// Zero-decode Host SFU helper: validates datagram bounds and stamps verified `sender_id`.
    pub fn stamp_sender(raw: &[u8], sender_id: PeerId) -> Result<(u8, Bytes)> {
        if raw.len() < VOICE_HEADER_LEN || raw.len() > MAX_VOICE_DATAGRAM_BYTES {
            bail!("invalid voice datagram length: {}", raw.len());
        }
        let flags = raw[6];
        let mut buf = BytesMut::with_capacity(raw.len());
        buf.extend_from_slice(raw);
        let id_bytes = sender_id.to_be_bytes();
        buf[0] = id_bytes[0];
        buf[1] = id_bytes[1];
        Ok((flags, buf.freeze()))
    }
}

pub async fn write_control_message(stream: &mut SendStream, msg: &ControlMessage) -> Result<()> {
    let payload = postcard::to_allocvec(msg).context("serialize ControlMessage")?;
    if payload.len() > MAX_CONTROL_FRAME_BYTES {
        bail!(
            "control frame size {} exceeds max {}",
            payload.len(),
            MAX_CONTROL_FRAME_BYTES
        );
    }
    let len_prefix = (payload.len() as u32).to_be_bytes();
    stream
        .write_all(&len_prefix)
        .await
        .context("write control length prefix")?;
    stream
        .write_all(&payload)
        .await
        .context("write control payload")?;
    Ok(())
}

pub async fn read_control_message(stream: &mut RecvStream) -> Result<Option<ControlMessage>> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(e).context("read control length prefix"),
    }

    let len = u32::from_be_bytes(len_buf) as usize;
    // Check length prefix and reject BEFORE allocating buffer.
    if len == 0 || len > MAX_CONTROL_FRAME_BYTES {
        bail!("invalid control frame length: {} bytes", len);
    }

    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .await
        .context("read control payload")?;
    let msg = postcard::from_bytes(&payload).context("deserialize ControlMessage")?;
    Ok(Some(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_datagram_roundtrip_and_flags() {
        let dg = VoiceDatagram {
            sender_id: 0,
            audio_seq: 42,
            flags: FLAG_END_OF_TALKSPURT,
            opus_data: Bytes::new(),
        };
        let encoded = dg.encode().unwrap();
        assert_eq!(encoded.len(), VOICE_HEADER_LEN);

        let (_flags, stamped) = VoiceDatagram::stamp_sender(&encoded, 7).unwrap();
        let decoded = VoiceDatagram::decode(&stamped).unwrap();
        assert_eq!(decoded.sender_id, 7);
        assert_eq!(decoded.audio_seq, 42);
        assert!(decoded.is_end_of_talkspurt());
        assert!(decoded.opus_data.is_empty());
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
        };
        let bytes = postcard::to_allocvec(&msg).unwrap();
        let decoded: ControlMessage = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }
}
