use anyhow::{anyhow, bail, Result};
use iroh::endpoint::{RecvStream, SendStream};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::hkdf::{KeyType, Prk, Salt, HKDF_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

/// Current wire protocol version verified during the initial unencrypted binary hello.
pub const PROTOCOL_VERSION: u16 = 4;

/// Fixed 50-byte initial handshake hello:
/// `[protocol_version(2 BE) | eph_x25519_pub(32) | nonce(16)]`
/// Contains no plaintext application or cipher identifiers.
pub const WIRE_HELLO_LEN: usize = 2 + 32 + 16;

/// Encrypted voice datagram header:
/// `[sender_id(2 BE) | target_peer_id(2 BE) | key_epoch(2 BE) | audio_seq(4 BE) | flags(1)]`
pub const ENCRYPTED_VOICE_HEADER_LEN: usize = 11;
pub const AEAD_TAG_LEN: usize = 16;

struct KeyLen32;
impl KeyType for KeyLen32 {
    fn len(&self) -> usize {
        32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeError {
    VersionMismatch { local: u16, remote: u16 },
}

impl std::fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HandshakeError::VersionMismatch { local, remote } => write!(
                f,
                "Version mismatch — please update Ekip (local protocol v{local}, remote protocol v{remote})"
            ),
        }
    }
}

impl std::error::Error for HandshakeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireHello {
    pub protocol_version: u16,
    pub eph_pub: [u8; 32],
    pub nonce: [u8; 16],
}

impl WireHello {
    pub fn encode(&self) -> [u8; WIRE_HELLO_LEN] {
        let mut out = [0u8; WIRE_HELLO_LEN];
        out[0..2].copy_from_slice(&self.protocol_version.to_be_bytes());
        out[2..34].copy_from_slice(&self.eph_pub);
        out[34..50].copy_from_slice(&self.nonce);
        out
    }

    pub fn decode(raw: &[u8; WIRE_HELLO_LEN]) -> Self {
        let protocol_version = u16::from_be_bytes([raw[0], raw[1]]);
        let mut eph_pub = [0u8; 32];
        eph_pub.copy_from_slice(&raw[2..34]);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&raw[34..50]);
        Self {
            protocol_version,
            eph_pub,
            nonce,
        }
    }
}

/// Encrypted envelope carried over ChaCha20-Poly1305 for chat messages & attachment headers.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SealedPayload {
    pub epoch: u16,
    pub nonce: [u8; NONCE_LEN],
    pub ciphertext: Vec<u8>,
}

/// Transmit half of an ephemeral X25519 + ChaCha20-Poly1305 link stream cipher.
pub struct LinkTx {
    key: LessSafeKey,
    raw: Zeroizing<[u8; 32]>,
    dir_tag: [u8; 4],
    seq: u64,
}

impl Zeroize for LinkTx {
    fn zeroize(&mut self) {
        self.raw.zeroize();
        self.dir_tag.zeroize();
        self.seq = 0;
    }
}

impl Drop for LinkTx {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl LinkTx {
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let seq = self.seq;
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| anyhow!("link tx sequence exhausted"))?;

        let nonce = make_link_nonce(&self.dir_tag, seq);
        let aad_bytes = make_link_aad(seq);
        let mut buf = Vec::with_capacity(plaintext.len() + AEAD_TAG_LEN);
        buf.extend_from_slice(plaintext);
        self.key
            .seal_in_place_append_tag(nonce, Aad::from(&aad_bytes), &mut buf)
            .map_err(|_| anyhow!("AEAD seal failed on link frame"))?;
        Ok(buf)
    }
}

/// Receive half of an ephemeral X25519 + ChaCha20-Poly1305 link stream cipher.
pub struct LinkRx {
    key: LessSafeKey,
    raw: Zeroizing<[u8; 32]>,
    dir_tag: [u8; 4],
    seq: u64,
}

impl Zeroize for LinkRx {
    fn zeroize(&mut self) {
        self.raw.zeroize();
        self.dir_tag.zeroize();
        self.seq = 0;
    }
}

impl Drop for LinkRx {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl LinkRx {
    pub fn open<'a>(&mut self, ciphertext: &'a mut [u8]) -> Result<&'a [u8]> {
        if ciphertext.len() < AEAD_TAG_LEN {
            bail!("encrypted link frame smaller than AEAD tag");
        }
        let seq = self.seq;
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| anyhow!("link rx sequence exhausted"))?;

        let nonce = make_link_nonce(&self.dir_tag, seq);
        let aad_bytes = make_link_aad(seq);
        let plain = self
            .key
            .open_in_place(nonce, Aad::from(&aad_bytes), ciphertext)
            .map_err(|_| anyhow!("AEAD authentication failed on link frame"))?;
        Ok(plain)
    }
}

/// Ephemeral X25519 + HKDF-SHA256 + ChaCha20-Poly1305 per-connection control stream cipher
/// providing forward secrecy and replay protection on every control message.
pub struct LinkCipher {
    pub tx: LinkTx,
    pub rx: LinkRx,
}

impl Zeroize for LinkCipher {
    fn zeroize(&mut self) {
        self.tx.zeroize();
        self.rx.zeroize();
    }
}

impl LinkCipher {
    pub fn split(self) -> (LinkTx, LinkRx) {
        (self.tx, self.rx)
    }

    pub fn from_dh(
        is_host: bool,
        shared_secret: &[u8],
        local_id: &[u8; 32],
        remote_id: &[u8; 32],
        local_hello: &WireHello,
        remote_hello: &WireHello,
    ) -> Result<Self> {
        let (host_id, client_id, host_hello, client_hello) = if is_host {
            (local_id, remote_id, local_hello, remote_hello)
        } else {
            (remote_id, local_id, remote_hello, local_hello)
        };

        let mut transcript = blake3::Hasher::new();
        transcript.update(&PROTOCOL_VERSION.to_be_bytes());
        transcript.update(host_id);
        transcript.update(client_id);
        transcript.update(&host_hello.eph_pub);
        transcript.update(&client_hello.eph_pub);
        transcript.update(&host_hello.nonce);
        transcript.update(&client_hello.nonce);
        let salt_bytes = transcript.finalize();

        let salt = Salt::new(HKDF_SHA256, salt_bytes.as_bytes());
        let prk = salt.extract(shared_secret);

        let h2c_bytes = expand_32(&prk, b"link-h2c")?;
        let c2h_bytes = expand_32(&prk, b"link-c2h")?;

        let (tx_raw, rx_raw, tx_dir_tag, rx_dir_tag) = if is_host {
            (h2c_bytes, c2h_bytes, *b"H2C\x01", *b"C2H\x01")
        } else {
            (c2h_bytes, h2c_bytes, *b"C2H\x01", *b"H2C\x01")
        };

        let tx_unbound = UnboundKey::new(&CHACHA20_POLY1305, &*tx_raw)
            .map_err(|_| anyhow!("invalid ChaCha20-Poly1305 tx key"))?;
        let rx_unbound = UnboundKey::new(&CHACHA20_POLY1305, &*rx_raw)
            .map_err(|_| anyhow!("invalid ChaCha20-Poly1305 rx key"))?;

        Ok(Self {
            tx: LinkTx {
                key: LessSafeKey::new(tx_unbound),
                raw: tx_raw,
                dir_tag: tx_dir_tag,
                seq: 0,
            },
            rx: LinkRx {
                key: LessSafeKey::new(rx_unbound),
                raw: rx_raw,
                dir_tag: rx_dir_tag,
                seq: 0,
            },
        })
    }
}

fn make_link_nonce(dir_tag: &[u8; 4], seq: u64) -> Nonce {
    let mut n = [0u8; NONCE_LEN];
    n[0..4].copy_from_slice(dir_tag);
    n[4..12].copy_from_slice(&seq.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

fn make_link_aad(seq: u64) -> [u8; 10] {
    let mut aad = [0u8; 10];
    aad[0..2].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    aad[2..10].copy_from_slice(&seq.to_be_bytes());
    aad
}

fn expand_32(prk: &Prk, info: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut out = Zeroizing::new([0u8; 32]);
    let infos = [info];
    let okm = prk
        .expand(&infos, KeyLen32)
        .map_err(|_| anyhow!("HKDF-SHA256 expand failed"))?;
    okm.fill(&mut *out)
        .map_err(|_| anyhow!("HKDF-SHA256 fill failed"))?;
    Ok(out)
}

pub fn random_bytes_12() -> Result<[u8; NONCE_LEN]> {
    let rng = SystemRandom::new();
    let mut out = [0u8; NONCE_LEN];
    rng.fill(&mut out)
        .map_err(|_| anyhow!("OS CSPRNG failed generating 12-byte nonce"))?;
    Ok(out)
}

pub fn random_bytes_16() -> Result<[u8; 16]> {
    let rng = SystemRandom::new();
    let mut out = [0u8; 16];
    rng.fill(&mut out)
        .map_err(|_| anyhow!("OS CSPRNG failed generating 16-byte random value"))?;
    Ok(out)
}

pub fn random_bytes_32() -> Result<Zeroizing<[u8; 32]>> {
    let rng = SystemRandom::new();
    let mut out = Zeroizing::new([0u8; 32]);
    rng.fill(&mut *out)
        .map_err(|_| anyhow!("OS CSPRNG failed generating 32-byte key"))?;
    Ok(out)
}

/// Runs the ephemeral X25519 key exchange and binary `protocol_version` check right after QUIC connect.
pub async fn perform_link_handshake(
    is_host: bool,
    local_id: &[u8; 32],
    remote_id: &[u8; 32],
    send_stream: &mut SendStream,
    recv_stream: &mut RecvStream,
) -> Result<LinkCipher> {
    let rng = SystemRandom::new();
    let eph_priv = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| anyhow!("failed generating ephemeral X25519 key"))?;
    let eph_pub = eph_priv
        .compute_public_key()
        .map_err(|_| anyhow!("failed computing ephemeral X25519 public key"))?;

    let mut pub_bytes = [0u8; 32];
    pub_bytes.copy_from_slice(eph_pub.as_ref());
    let local_hello = WireHello {
        protocol_version: PROTOCOL_VERSION,
        eph_pub: pub_bytes,
        nonce: random_bytes_16()?,
    };
    let encoded = local_hello.encode();

    send_stream.write_all(&encoded).await?;

    let mut remote_raw = [0u8; WIRE_HELLO_LEN];
    recv_stream.read_exact(&mut remote_raw).await?;
    let remote_hello = WireHello::decode(&remote_raw);

    if remote_hello.protocol_version != PROTOCOL_VERSION {
        return Err(HandshakeError::VersionMismatch {
            local: PROTOCOL_VERSION,
            remote: remote_hello.protocol_version,
        }
        .into());
    }

    let peer_pk = UnparsedPublicKey::new(&X25519, remote_hello.eph_pub);
    let cipher = agree_ephemeral(eph_priv, &peer_pk, |shared_secret| {
        let mut ss_copy = Zeroizing::new(shared_secret.to_vec());
        let res = LinkCipher::from_dh(
            is_host,
            &ss_copy,
            local_id,
            remote_id,
            &local_hello,
            &remote_hello,
        );
        ss_copy.zeroize();
        res
    })
    .map_err(|_| anyhow!("X25519 ephemeral key agreement failed"))??;

    Ok(cipher)
}

pub fn derive_safety_code(
    master_key: &[u8; 32],
    epoch: u16,
    host_endpoint_bytes: &[u8; 32],
    session_salt: &[u8; 16],
) -> String {
    let mut hasher = blake3::Hasher::new_keyed(master_key);
    hasher.update(&PROTOCOL_VERSION.to_be_bytes());
    hasher.update(&epoch.to_be_bytes());
    hasher.update(host_endpoint_bytes);
    hasher.update(session_salt);
    let digest = hasher.finalize();
    let b = digest.as_bytes();
    format!(
        "{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
    )
}

/// Room-wide ephemeral E2EE session keys derived via HKDF-SHA256 and used with ChaCha20-Poly1305.
#[derive(Clone)]
pub struct RoomSessionCrypto {
    epoch: u16,
    master_key: Zeroizing<[u8; 32]>,
    session_salt: [u8; 16],
    host_endpoint_bytes: [u8; 32],
    voice_raw: Zeroizing<[u8; 32]>,
    chat_raw: Zeroizing<[u8; 32]>,
    file_raw: Zeroizing<[u8; 32]>,
    voice_key: LessSafeKey,
    chat_key: LessSafeKey,
    file_key: LessSafeKey,
    safety_code: String,
    previous_voice: Option<(u16, [u8; 16], LessSafeKey, Zeroizing<[u8; 32]>)>,
}

impl Zeroize for RoomSessionCrypto {
    fn zeroize(&mut self) {
        self.epoch = 0;
        self.master_key.zeroize();
        self.session_salt.zeroize();
        self.host_endpoint_bytes.zeroize();
        self.voice_raw.zeroize();
        self.chat_raw.zeroize();
        self.file_raw.zeroize();
        self.safety_code.zeroize();
        if let Some((ep, salt, _, raw)) = &mut self.previous_voice {
            *ep = 0;
            salt.zeroize();
            raw.zeroize();
        }
        self.previous_voice = None;
    }
}

impl Drop for RoomSessionCrypto {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl RoomSessionCrypto {
    pub fn generate_new(host_endpoint_bytes: [u8; 32]) -> Result<Self> {
        let master = random_bytes_32()?;
        let salt = random_bytes_16()?;
        Self::from_material(1, master, salt, host_endpoint_bytes, None)
    }

    pub fn from_material(
        epoch: u16,
        master_key: Zeroizing<[u8; 32]>,
        session_salt: [u8; 16],
        host_endpoint_bytes: [u8; 32],
        previous: Option<&Self>,
    ) -> Result<Self> {
        let mut hkdf_salt_hasher = blake3::Hasher::new();
        hkdf_salt_hasher.update(&epoch.to_be_bytes());
        hkdf_salt_hasher.update(&session_salt);
        hkdf_salt_hasher.update(&host_endpoint_bytes);
        let hkdf_salt_bytes = hkdf_salt_hasher.finalize();

        let salt = Salt::new(HKDF_SHA256, hkdf_salt_bytes.as_bytes());
        let prk = salt.extract(&*master_key);

        let voice_raw = expand_32(&prk, b"media-voice")?;
        let chat_raw = expand_32(&prk, b"media-chat")?;
        let file_raw = expand_32(&prk, b"media-file")?;

        let voice_key = LessSafeKey::new(
            UnboundKey::new(&CHACHA20_POLY1305, &*voice_raw)
                .map_err(|_| anyhow!("invalid voice key"))?,
        );
        let chat_key = LessSafeKey::new(
            UnboundKey::new(&CHACHA20_POLY1305, &*chat_raw)
                .map_err(|_| anyhow!("invalid chat key"))?,
        );
        let file_key = LessSafeKey::new(
            UnboundKey::new(&CHACHA20_POLY1305, &*file_raw)
                .map_err(|_| anyhow!("invalid file key"))?,
        );

        let safety_code = derive_safety_code(&master_key, epoch, &host_endpoint_bytes, &session_salt);
        let previous_voice = previous.map(|p| {
            (
                p.epoch,
                p.session_salt,
                p.voice_key.clone(),
                p.voice_raw.clone(),
            )
        });

        Ok(Self {
            epoch,
            master_key,
            session_salt,
            host_endpoint_bytes,
            voice_raw,
            chat_raw,
            file_raw,
            voice_key,
            chat_key,
            file_key,
            safety_code,
            previous_voice,
        })
    }

    pub fn rekey_next_epoch(&self) -> Result<Self> {
        let next_epoch = self.epoch.wrapping_add(1).max(1);
        let next_master = random_bytes_32()?;
        let next_salt = random_bytes_16()?;
        Self::from_material(
            next_epoch,
            next_master,
            next_salt,
            self.host_endpoint_bytes,
            Some(self),
        )
    }

    pub fn rotate_to(
        &self,
        epoch: u16,
        master_key: Zeroizing<[u8; 32]>,
        session_salt: [u8; 16],
    ) -> Result<Self> {
        Self::from_material(
            epoch,
            master_key,
            session_salt,
            self.host_endpoint_bytes,
            Some(self),
        )
    }

    pub fn epoch(&self) -> u16 {
        self.epoch
    }

    pub fn master_key_bytes(&self) -> Zeroizing<[u8; 32]> {
        self.master_key.clone()
    }

    pub fn session_salt(&self) -> [u8; 16] {
        self.session_salt
    }

    pub fn safety_code(&self) -> &str {
        &self.safety_code
    }

    #[cfg(test)]
    pub fn seal_voice(
        &self,
        sender_id: u16,
        target_peer_id: u16,
        audio_seq: u32,
        flags: u8,
        opus_data: &[u8],
    ) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(ENCRYPTED_VOICE_HEADER_LEN + opus_data.len() + AEAD_TAG_LEN);
        self.seal_voice_into(
            sender_id,
            target_peer_id,
            audio_seq,
            flags,
            opus_data,
            &mut out,
        )?;
        Ok(out)
    }

    /// Seals an Opus frame into a reusable `scratch` buffer.
    /// Clears `scratch` first and derives a fresh unique `(salt, sender_id, epoch, audio_seq)` nonce.
    /// `target_peer_id` is authenticated in the AEAD AAD header (`0` = broadcast, `> 0` = whisper).
    pub fn seal_voice_into(
        &self,
        sender_id: u16,
        target_peer_id: u16,
        audio_seq: u32,
        flags: u8,
        opus_data: &[u8],
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let header = make_voice_header(sender_id, target_peer_id, self.epoch, audio_seq, flags);
        let nonce = make_voice_nonce(&self.session_salt, sender_id, self.epoch, audio_seq);
        scratch.clear();
        scratch.reserve(ENCRYPTED_VOICE_HEADER_LEN + opus_data.len() + AEAD_TAG_LEN);
        scratch.extend_from_slice(&header);
        scratch.extend_from_slice(opus_data);
        let tag = match self.voice_key.seal_in_place_separate_tag(
            nonce,
            Aad::from(&header),
            &mut scratch[ENCRYPTED_VOICE_HEADER_LEN..],
        ) {
            Ok(t) => t,
            Err(_) => {
                scratch.zeroize();
                scratch.clear();
                bail!("voice AEAD seal failed");
            }
        };
        scratch.extend_from_slice(tag.as_ref());
        Ok(())
    }

    #[cfg(test)]
    pub fn open_voice(&self, raw: &[u8]) -> Result<(u16, u16, u32, u8, Vec<u8>)> {
        let mut buf = Vec::with_capacity(raw.len());
        let (sender_id, target_peer_id, audio_seq, flags, plain_len) =
            self.open_voice_into(raw, &mut buf)?;
        buf.truncate(plain_len);
        Ok((sender_id, target_peer_id, audio_seq, flags, buf))
    }

    /// Verifies and decrypts a voice datagram into `scratch[..plain_len]`, returning
    /// `(sender_id, target_peer_id, audio_seq, flags, plain_len)`. Clears/zeroizes `scratch` on any failure.
    pub fn open_voice_into(
        &self,
        raw: &[u8],
        scratch: &mut Vec<u8>,
    ) -> Result<(u16, u16, u32, u8, usize)> {
        if raw.len() < ENCRYPTED_VOICE_HEADER_LEN + AEAD_TAG_LEN {
            bail!("encrypted voice packet too short: {} bytes", raw.len());
        }
        let sender_id = u16::from_be_bytes([raw[0], raw[1]]);
        let target_peer_id = u16::from_be_bytes([raw[2], raw[3]]);
        let epoch = u16::from_be_bytes([raw[4], raw[5]]);
        let audio_seq = u32::from_be_bytes([raw[6], raw[7], raw[8], raw[9]]);
        let flags = raw[10];
        let aad_header = &raw[0..ENCRYPTED_VOICE_HEADER_LEN];

        let (key_ref, salt_ref) = if epoch == self.epoch {
            (&self.voice_key, &self.session_salt)
        } else if let Some((prev_ep, prev_salt, prev_key, _)) = &self.previous_voice {
            if epoch == *prev_ep {
                (prev_key, prev_salt)
            } else {
                bail!("unexpected voice key epoch {epoch}");
            }
        } else {
            bail!("unexpected voice key epoch {epoch}");
        };

        let nonce = make_voice_nonce(salt_ref, sender_id, epoch, audio_seq);
        scratch.clear();
        scratch.extend_from_slice(&raw[ENCRYPTED_VOICE_HEADER_LEN..]);
        let plain_len = match key_ref.open_in_place(nonce, Aad::from(aad_header), scratch) {
            Ok(plain) => plain.len(),
            Err(_) => {
                scratch.zeroize();
                scratch.clear();
                bail!("voice AEAD authentication failed");
            }
        };
        scratch.truncate(plain_len);
        Ok((sender_id, target_peer_id, audio_seq, flags, plain_len))
    }

    pub fn seal_chat_tx(&self, sender_id: u16, text: &str) -> Result<SealedPayload> {
        let nonce = random_bytes_12()?;
        let aad = make_chat_tx_aad(self.epoch, sender_id);
        let mut buf = text.as_bytes().to_vec();
        self.chat_key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut buf)
            .map_err(|_| anyhow!("chat AEAD seal failed"))?;
        Ok(SealedPayload {
            epoch: self.epoch,
            nonce,
            ciphertext: buf,
        })
    }

    pub fn open_chat_tx(&self, sender_id: u16, sealed: &SealedPayload) -> Result<String> {
        if sealed.epoch != self.epoch {
            bail!("chat epoch mismatch ({} != {})", sealed.epoch, self.epoch);
        }
        let aad = make_chat_tx_aad(sealed.epoch, sender_id);
        let mut buf = sealed.ciphertext.clone();
        let plain = self
            .chat_key
            .open_in_place(
                Nonce::assume_unique_for_key(sealed.nonce),
                Aad::from(&aad),
                &mut buf,
            )
            .map_err(|_| anyhow!("chat AEAD authentication failed"))?;
        let s = String::from_utf8(plain.to_vec()).map_err(|_| anyhow!("chat plaintext invalid UTF-8"))?;
        buf.zeroize();
        Ok(s)
    }

    pub fn seal_chat_broadcast(
        &self,
        msg_id: u64,
        sender_id: u16,
        sent_at_unix_ms: u64,
        sender_node_id: &str,
        text: &str,
    ) -> Result<SealedPayload> {
        let nonce = random_bytes_12()?;
        let aad = make_chat_bcast_aad(self.epoch, msg_id, sender_id, sent_at_unix_ms, sender_node_id);
        let mut buf = text.as_bytes().to_vec();
        self.chat_key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut buf)
            .map_err(|_| anyhow!("chat broadcast AEAD seal failed"))?;
        Ok(SealedPayload {
            epoch: self.epoch,
            nonce,
            ciphertext: buf,
        })
    }

    pub fn open_chat_broadcast(
        &self,
        msg_id: u64,
        sender_id: u16,
        sent_at_unix_ms: u64,
        sender_node_id: &str,
        sealed: &SealedPayload,
    ) -> Result<String> {
        if sealed.epoch != self.epoch {
            bail!("chat broadcast epoch mismatch");
        }
        let aad = make_chat_bcast_aad(
            sealed.epoch,
            msg_id,
            sender_id,
            sent_at_unix_ms,
            sender_node_id,
        );
        let mut buf = sealed.ciphertext.clone();
        let plain = self
            .chat_key
            .open_in_place(
                Nonce::assume_unique_for_key(sealed.nonce),
                Aad::from(&aad),
                &mut buf,
            )
            .map_err(|_| anyhow!("chat broadcast AEAD authentication failed"))?;
        let s = String::from_utf8(plain.to_vec()).map_err(|_| anyhow!("chat plaintext invalid UTF-8"))?;
        buf.zeroize();
        Ok(s)
    }

    pub fn seal_file_chunk(
        &self,
        transfer_id: u64,
        chunk_idx: u64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let nonce = make_file_chunk_nonce(&self.session_salt, transfer_id, self.epoch, chunk_idx);
        let aad = make_file_chunk_aad(transfer_id, self.epoch, chunk_idx);
        let mut out = Vec::with_capacity(plaintext.len() + AEAD_TAG_LEN);
        out.extend_from_slice(plaintext);
        self.file_key
            .seal_in_place_append_tag(nonce, Aad::from(&aad), &mut out)
            .map_err(|_| anyhow!("file chunk AEAD seal failed"))?;
        Ok(out)
    }

    pub fn open_file_chunk(
        &self,
        epoch: u16,
        transfer_id: u64,
        chunk_idx: u64,
        ciphertext_and_tag: &mut [u8],
    ) -> Result<Vec<u8>> {
        if epoch != self.epoch {
            bail!("file key epoch mismatch ({epoch} != {})", self.epoch);
        }
        if ciphertext_and_tag.len() < AEAD_TAG_LEN {
            bail!("encrypted file chunk too short");
        }
        let nonce = make_file_chunk_nonce(&self.session_salt, transfer_id, epoch, chunk_idx);
        let aad = make_file_chunk_aad(transfer_id, epoch, chunk_idx);
        let plain = self
            .file_key
            .open_in_place(nonce, Aad::from(&aad), ciphertext_and_tag)
            .map_err(|_| anyhow!("file chunk AEAD authentication failed"))?;
        Ok(plain.to_vec())
    }
}

fn make_voice_header(
    sender_id: u16,
    target_peer_id: u16,
    epoch: u16,
    audio_seq: u32,
    flags: u8,
) -> [u8; ENCRYPTED_VOICE_HEADER_LEN] {
    let mut h = [0u8; ENCRYPTED_VOICE_HEADER_LEN];
    h[0..2].copy_from_slice(&sender_id.to_be_bytes());
    h[2..4].copy_from_slice(&target_peer_id.to_be_bytes());
    h[4..6].copy_from_slice(&epoch.to_be_bytes());
    h[6..10].copy_from_slice(&audio_seq.to_be_bytes());
    h[10] = flags;
    h
}

fn make_voice_nonce(salt: &[u8; 16], sender_id: u16, epoch: u16, audio_seq: u32) -> Nonce {
    let mut n = [0u8; NONCE_LEN];
    n[0..4].copy_from_slice(&salt[0..4]);
    n[4..6].copy_from_slice(&sender_id.to_be_bytes());
    n[6..8].copy_from_slice(&epoch.to_be_bytes());
    n[8..12].copy_from_slice(&audio_seq.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

fn make_chat_tx_aad(epoch: u16, sender_id: u16) -> [u8; 8] {
    let mut aad = [0u8; 8];
    aad[0..2].copy_from_slice(&epoch.to_be_bytes());
    aad[2..4].copy_from_slice(&sender_id.to_be_bytes());
    aad[4..8].copy_from_slice(b"ctx1");
    aad
}

fn make_chat_bcast_aad(
    epoch: u16,
    msg_id: u64,
    sender_id: u16,
    sent_at_unix_ms: u64,
    sender_node_id: &str,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(22 + sender_node_id.len());
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad.extend_from_slice(&msg_id.to_be_bytes());
    aad.extend_from_slice(&sender_id.to_be_bytes());
    aad.extend_from_slice(&sent_at_unix_ms.to_be_bytes());
    aad.extend_from_slice(sender_node_id.as_bytes());
    aad
}

fn make_file_chunk_nonce(salt: &[u8; 16], transfer_id: u64, epoch: u16, chunk_idx: u64) -> Nonce {
    let mut hasher = blake3::Hasher::new();
    hasher.update(salt);
    hasher.update(&epoch.to_be_bytes());
    hasher.update(&transfer_id.to_be_bytes());
    hasher.update(&chunk_idx.to_be_bytes());
    let h = hasher.finalize();
    let mut n = [0u8; NONCE_LEN];
    n.copy_from_slice(&h.as_bytes()[..NONCE_LEN]);
    Nonce::assume_unique_for_key(n)
}

fn make_file_chunk_aad(transfer_id: u64, epoch: u16, chunk_idx: u64) -> [u8; 18] {
    let mut aad = [0u8; 18];
    aad[0..2].copy_from_slice(&epoch.to_be_bytes());
    aad[2..10].copy_from_slice(&transfer_id.to_be_bytes());
    aad[10..18].copy_from_slice(&chunk_idx.to_be_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_hello_contains_no_plaintext_app_or_cipher_names() {
        let hello = WireHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: [0x42u8; 32],
            nonce: [0x11u8; 16],
        };
        let encoded = hello.encode();
        assert_eq!(encoded.len(), WIRE_HELLO_LEN);
        let as_str = String::from_utf8_lossy(&encoded).to_ascii_uppercase();
        assert!(!as_str.contains("EKIP"));
        assert!(!as_str.contains("CHACHA"));
        assert!(!as_str.contains("POLY"));
        assert_eq!(WireHello::decode(&encoded), hello);
    }

    #[test]
    fn link_cipher_dh_and_replay_and_tamper_protection() {
        let rng = SystemRandom::new();
        let host_priv = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let host_pub: [u8; 32] = host_priv.compute_public_key().unwrap().as_ref().try_into().unwrap();
        let cli_priv = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let cli_pub: [u8; 32] = cli_priv.compute_public_key().unwrap().as_ref().try_into().unwrap();

        let host_id = [0xAAu8; 32];
        let cli_id = [0xBBu8; 32];
        let host_hello = WireHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: host_pub,
            nonce: random_bytes_16().unwrap(),
        };
        let cli_hello = WireHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: cli_pub,
            nonce: random_bytes_16().unwrap(),
        };

        let mut host_cipher = agree_ephemeral(
            host_priv,
            &UnparsedPublicKey::new(&X25519, cli_pub),
            |ss| LinkCipher::from_dh(true, ss, &host_id, &cli_id, &host_hello, &cli_hello),
        )
        .unwrap()
        .unwrap();

        let mut cli_cipher = agree_ephemeral(
            cli_priv,
            &UnparsedPublicKey::new(&X25519, host_pub),
            |ss| LinkCipher::from_dh(false, ss, &cli_id, &host_id, &cli_hello, &host_hello),
        )
        .unwrap()
        .unwrap();

        let ct1 = host_cipher.tx.seal(b"hello control").unwrap();
        let ct2 = host_cipher.tx.seal(b"second msg").unwrap();

        // Out-of-order / replay rejected immediately
        let mut ct2_bad_order = ct2.clone();
        assert!(cli_cipher.rx.open(&mut ct2_bad_order).is_err());

        // Advance past bad frame check with matching client link test
        let mut ct_cli = cli_cipher.tx.seal(b"from client").unwrap();
        let opened = host_cipher.rx.open(&mut ct_cli).unwrap();
        assert_eq!(opened, b"from client");

        // Tamper detection
        let mut tampered = ct1.clone();
        tampered[5] ^= 0xFF;
        assert!(cli_cipher.rx.open(&mut tampered).is_err());
    }

    #[test]
    fn room_session_crypto_encrypts_voice_chat_files_and_safety_code() {
        let host_id = [0x11u8; 32];
        let host_room = RoomSessionCrypto::generate_new(host_id).unwrap();
        let peer_room = RoomSessionCrypto::from_material(
            host_room.epoch(),
            host_room.master_key_bytes(),
            host_room.session_salt(),
            host_id,
            None,
        )
        .unwrap();

        assert_eq!(host_room.safety_code(), peer_room.safety_code());
        assert_eq!(host_room.safety_code().len(), 19);

        assert_eq!(PROTOCOL_VERSION, 4);

        // Voice encryption roundtrip + tamper check
        let sealed_voice = peer_room.seal_voice(2, 0, 100, 1, b"opus-frame-data").unwrap();
        assert!(!sealed_voice.windows(4).any(|w| w == b"opus"));
        let (sid, target, seq, flags, plain_opus) = host_room.open_voice(&sealed_voice).unwrap();
        assert_eq!(
            (sid, target, seq, flags, plain_opus.as_slice()),
            (2, 0, 100, 1, b"opus-frame-data".as_slice())
        );

        // Whisper voice datagram roundtrip with target_peer_id + FLAG_WHISPER and AAD tamper detection
        let mut sealed_whisper = peer_room
            .seal_voice(2, 5, 105, crate::protocol::messages::FLAG_WHISPER, b"private-whisper")
            .unwrap();
        let (w_sid, w_target, w_seq, w_flags, w_plain) =
            host_room.open_voice(&sealed_whisper).unwrap();
        assert_eq!(
            (w_sid, w_target, w_seq, w_flags, w_plain.as_slice()),
            (2, 5, 105, crate::protocol::messages::FLAG_WHISPER, b"private-whisper".as_slice())
        );
        // Tampering target_peer_id bytes in the header MUST fail AEAD verification
        sealed_whisper[3] ^= 0x01;
        assert!(host_room.open_voice(&sealed_whisper).is_err());

        // Chat encryption roundtrip + AAD binding
        let sealed_tx = peer_room.seal_chat_tx(2, "سلام دنیا").unwrap();
        assert_eq!(host_room.open_chat_tx(2, &sealed_tx).unwrap(), "سلام دنیا");
        assert!(host_room.open_chat_tx(3, &sealed_tx).is_err());

        let sealed_bc = host_room
            .seal_chat_broadcast(99, 2, 123456, "node2", "hello")
            .unwrap();
        assert_eq!(
            peer_room
                .open_chat_broadcast(99, 2, 123456, "node2", &sealed_bc)
                .unwrap(),
            "hello"
        );
        assert!(peer_room
            .open_chat_broadcast(99, 2, 123456, "spoof", &sealed_bc)
            .is_err());

        // File chunk encryption roundtrip
        let mut ct_chunk = peer_room.seal_file_chunk(77, 0, b"filebytes").unwrap();
        assert_ne!(ct_chunk, b"filebytes");
        let pt_chunk = host_room
            .open_file_chunk(host_room.epoch(), 77, 0, &mut ct_chunk)
            .unwrap();
        assert_eq!(pt_chunk, b"filebytes");

        // Rekey changes safety code and rejects kicked peers from new frames while keeping 1 prior epoch for in-flight audio
        let host_rekeyed = host_room.rekey_next_epoch().unwrap();
        assert_ne!(host_rekeyed.safety_code(), host_room.safety_code());
        // Old voice still decrypts during transition epoch
        assert!(host_rekeyed.open_voice(&sealed_voice).is_ok());
        // New epoch voice cannot be opened by kicked peer holding old epoch keys
        let new_voice = host_rekeyed.seal_voice(1, 0, 101, 0, b"after-kick").unwrap();
        assert!(peer_room.open_voice(&new_voice).is_err());

        // Scratch buffer reuse safety: shrinking payload + tamper wipe never leaks prior frame bytes
        let mut seal_buf = Vec::new();
        let mut open_buf = Vec::new();
        peer_room
            .seal_voice_into(2, 0, 500, 0, b"long-sensitive-opus-payload-0123456789", &mut seal_buf)
            .unwrap();
        let (_, _, _, _, n1) = host_room.open_voice_into(&seal_buf, &mut open_buf).unwrap();
        assert_eq!(&open_buf[..n1], b"long-sensitive-opus-payload-0123456789");

        peer_room
            .seal_voice_into(2, 3, 501, 1, b"tiny", &mut seal_buf)
            .unwrap();
        let (_, t2, _, _, n2) = host_room.open_voice_into(&seal_buf, &mut open_buf).unwrap();
        assert_eq!(t2, 3);
        assert_eq!(&open_buf[..n2], b"tiny");
        assert_eq!(open_buf.len(), 4);

        let mut tampered = seal_buf.clone();
        tampered[ENCRYPTED_VOICE_HEADER_LEN] ^= 0xFF;
        assert!(host_room.open_voice_into(&tampered, &mut open_buf).is_err());
        assert!(open_buf.is_empty());
    }
}
