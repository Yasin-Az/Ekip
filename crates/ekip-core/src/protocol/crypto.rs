use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use iroh::endpoint::{RecvStream, SendStream};
use ml_kem::{
    kem::{Decapsulate, KeyExport},
    array::Array,
    B32, Ciphertext, DecapsulationKey768, EncapsulationKey768, MlKem768, Seed,
};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::hkdf::{KeyType, Prk, Salt, HKDF_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

/// Current wire protocol version verified immediately from the first 2 bytes of the binary hello.
pub const PROTOCOL_VERSION: u16 = 7;

/// Wall-clock TTL for retaining the previous epoch's voice key during periodic rekeys.
pub const PREVIOUS_VOICE_TTL: Duration = Duration::from_secs(5);

/// FIPS 203 ML-KEM-768 encapsulation key & ciphertext sizes.
pub const MLKEM768_EK_LEN: usize = 1184;
pub const MLKEM768_CT_LEN: usize = 1088;

/// Fixed 1234-byte initial host hello (no plaintext app or cipher identifiers):
/// `[protocol_version(2 BE) | eph_x25519_pub(32) | nonce(16) | mlkem768_ek(1184)]`
pub const HOST_HELLO_LEN: usize = 2 + 32 + 16 + MLKEM768_EK_LEN;

/// Fixed 1138-byte initial client hello (no plaintext app or cipher identifiers):
/// `[protocol_version(2 BE) | eph_x25519_pub(32) | nonce(16) | mlkem768_ct(1088)]`
pub const CLIENT_HELLO_LEN: usize = 2 + 32 + 16 + MLKEM768_CT_LEN;

/// Encrypted voice datagram outer AAD header (carries ONLY routing metadata; `outer_flags` = `FLAG_WHISPER` only):
/// `[sender_id(2 BE) | target_peer_id(2 BE) | key_epoch(2 BE) | audio_seq(4 BE) | outer_flags(1)]`
pub const ENCRYPTED_VOICE_HEADER_LEN: usize = 11;
/// Encrypted inner voice header inside ChaCha20-Poly1305 plaintext:
/// `[inner_flags(1) | opus_len(2 BE) | opus_bytes(opus_len) | zero_padding(...)]`
pub const VOICE_INNER_HEADER_LEN: usize = 3;
pub const INNER_FLAG_END_OF_TALKSPURT: u8 = 0x01;
pub const INNER_FLAG_DUMMY: u8 = 0x02;
/// Chat plaintext padding bucket size (minimum 256 bytes, rounded up to next 256-byte multiple).
pub const CHAT_PAD_BUCKET: usize = 256;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostHello {
    pub protocol_version: u16,
    pub eph_pub: [u8; 32],
    pub nonce: [u8; 16],
    pub mlkem_ek: [u8; MLKEM768_EK_LEN],
}

impl HostHello {
    pub fn encode(&self) -> [u8; HOST_HELLO_LEN] {
        let mut out = [0u8; HOST_HELLO_LEN];
        out[0..2].copy_from_slice(&self.protocol_version.to_be_bytes());
        out[2..34].copy_from_slice(&self.eph_pub);
        out[34..50].copy_from_slice(&self.nonce);
        out[50..HOST_HELLO_LEN].copy_from_slice(&self.mlkem_ek);
        out
    }

    #[cfg(test)]
    pub fn decode(raw: &[u8; HOST_HELLO_LEN]) -> Self {
        let protocol_version = u16::from_be_bytes([raw[0], raw[1]]);
        let mut eph_pub = [0u8; 32];
        eph_pub.copy_from_slice(&raw[2..34]);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&raw[34..50]);
        let mut mlkem_ek = [0u8; MLKEM768_EK_LEN];
        mlkem_ek.copy_from_slice(&raw[50..HOST_HELLO_LEN]);
        Self {
            protocol_version,
            eph_pub,
            nonce,
            mlkem_ek,
        }
    }

    pub fn decode_after_version(version: u16, rest: &[u8; HOST_HELLO_LEN - 2]) -> Self {
        let mut eph_pub = [0u8; 32];
        eph_pub.copy_from_slice(&rest[0..32]);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&rest[32..48]);
        let mut mlkem_ek = [0u8; MLKEM768_EK_LEN];
        mlkem_ek.copy_from_slice(&rest[48..HOST_HELLO_LEN - 2]);
        Self {
            protocol_version: version,
            eph_pub,
            nonce,
            mlkem_ek,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub protocol_version: u16,
    pub eph_pub: [u8; 32],
    pub nonce: [u8; 16],
    pub mlkem_ct: [u8; MLKEM768_CT_LEN],
}

impl ClientHello {
    pub fn encode(&self) -> [u8; CLIENT_HELLO_LEN] {
        let mut out = [0u8; CLIENT_HELLO_LEN];
        out[0..2].copy_from_slice(&self.protocol_version.to_be_bytes());
        out[2..34].copy_from_slice(&self.eph_pub);
        out[34..50].copy_from_slice(&self.nonce);
        out[50..CLIENT_HELLO_LEN].copy_from_slice(&self.mlkem_ct);
        out
    }

    #[cfg(test)]
    pub fn decode(raw: &[u8; CLIENT_HELLO_LEN]) -> Self {
        let protocol_version = u16::from_be_bytes([raw[0], raw[1]]);
        let mut eph_pub = [0u8; 32];
        eph_pub.copy_from_slice(&raw[2..34]);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&raw[34..50]);
        let mut mlkem_ct = [0u8; MLKEM768_CT_LEN];
        mlkem_ct.copy_from_slice(&raw[50..CLIENT_HELLO_LEN]);
        Self {
            protocol_version,
            eph_pub,
            nonce,
            mlkem_ct,
        }
    }

    pub fn decode_after_version(version: u16, rest: &[u8; CLIENT_HELLO_LEN - 2]) -> Self {
        let mut eph_pub = [0u8; 32];
        eph_pub.copy_from_slice(&rest[0..32]);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&rest[32..48]);
        let mut mlkem_ct = [0u8; MLKEM768_CT_LEN];
        mlkem_ct.copy_from_slice(&rest[48..CLIENT_HELLO_LEN - 2]);
        Self {
            protocol_version: version,
            eph_pub,
            nonce,
            mlkem_ct,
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

/// Ephemeral Hybrid X25519 + ML-KEM-768 + HKDF-SHA256 + ChaCha20-Poly1305 per-connection
/// control stream cipher providing post-quantum forward secrecy and replay protection.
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

    pub fn from_hybrid(
        is_host: bool,
        x25519_ss: &[u8],
        mlkem_ss: &[u8; 32],
        host_id: &[u8; 32],
        client_id: &[u8; 32],
        host_hello: &HostHello,
        client_hello: &ClientHello,
    ) -> Result<Self> {
        if x25519_ss.len() != 32 {
            bail!("unexpected X25519 shared secret length: {}", x25519_ss.len());
        }
        let mut hybrid_ikm = Zeroizing::new([0u8; 64]);
        hybrid_ikm[0..32].copy_from_slice(x25519_ss);
        hybrid_ikm[32..64].copy_from_slice(mlkem_ss);

        let mut transcript = blake3::Hasher::new();
        transcript.update(&PROTOCOL_VERSION.to_be_bytes());
        transcript.update(host_id);
        transcript.update(client_id);
        transcript.update(&host_hello.eph_pub);
        transcript.update(&client_hello.eph_pub);
        transcript.update(&host_hello.nonce);
        transcript.update(&client_hello.nonce);
        transcript.update(&host_hello.mlkem_ek);
        transcript.update(&client_hello.mlkem_ct);
        let salt_bytes = transcript.finalize();

        let salt = Salt::new(HKDF_SHA256, salt_bytes.as_bytes());
        let prk = salt.extract(&*hybrid_ikm);
        hybrid_ikm.zeroize();

        let h2c_bytes = expand_32(&prk, b"ekip-v5-link-h2c")?;
        let c2h_bytes = expand_32(&prk, b"ekip-v5-link-c2h")?;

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

pub fn random_bytes_64() -> Result<Zeroizing<[u8; 64]>> {
    let rng = SystemRandom::new();
    let mut out = Zeroizing::new([0u8; 64]);
    rng.fill(&mut *out)
        .map_err(|_| anyhow!("OS CSPRNG failed generating 64-byte seed"))?;
    Ok(out)
}

async fn read_and_check_version(recv_stream: &mut RecvStream) -> Result<u16> {
    let mut ver_buf = [0u8; 2];
    recv_stream.read_exact(&mut ver_buf).await?;
    let remote_version = u16::from_be_bytes(ver_buf);
    if remote_version != PROTOCOL_VERSION {
        return Err(HandshakeError::VersionMismatch {
            local: PROTOCOL_VERSION,
            remote: remote_version,
        }
        .into());
    }
    Ok(remote_version)
}

fn mlkem768_generate_with_sysrng() -> Result<(DecapsulationKey768, [u8; MLKEM768_EK_LEN])> {
    let mut seed_bytes = random_bytes_64()?;
    let mut seed = Seed::from(*seed_bytes);
    seed_bytes.zeroize();
    let dk = DecapsulationKey768::from_seed(seed);
    seed.as_mut_slice().zeroize();
    let ek_bytes = dk.encapsulation_key().to_bytes();
    let mut ek_out = [0u8; MLKEM768_EK_LEN];
    ek_out.copy_from_slice(ek_bytes.as_slice());
    Ok((dk, ek_out))
}

fn mlkem768_encapsulate_with_sysrng(
    ek_bytes: &[u8; MLKEM768_EK_LEN],
) -> Result<([u8; MLKEM768_CT_LEN], Zeroizing<[u8; 32]>)> {
    let ek_arr = Array::try_from(ek_bytes.as_slice())
        .map_err(|_| anyhow!("invalid ML-KEM-768 encapsulation key length"))?;
    let ek = EncapsulationKey768::new(&ek_arr)
        .map_err(|_| anyhow!("invalid ML-KEM-768 encapsulation key"))?;
    let mut m_bytes = random_bytes_32()?;
    let mut m = B32::from(*m_bytes);
    m_bytes.zeroize();
    let (ct, mut k_send) = ek.encapsulate_deterministic(&m);
    m.as_mut_slice().zeroize();
    let mut ct_out = [0u8; MLKEM768_CT_LEN];
    ct_out.copy_from_slice(ct.as_slice());
    let mut ss_out = Zeroizing::new([0u8; 32]);
    ss_out.copy_from_slice(k_send.as_slice());
    k_send.as_mut_slice().zeroize();
    Ok((ct_out, ss_out))
}

fn mlkem768_decapsulate(
    dk: DecapsulationKey768,
    ct_bytes: &[u8; MLKEM768_CT_LEN],
) -> Result<Zeroizing<[u8; 32]>> {
    let ct: Ciphertext<MlKem768> = Ciphertext::<MlKem768>::try_from(ct_bytes.as_slice())
        .map_err(|_| anyhow!("invalid ML-KEM-768 ciphertext length"))?;
    let mut k_recv = dk.decapsulate(&ct);
    let mut ss_out = Zeroizing::new([0u8; 32]);
    ss_out.copy_from_slice(k_recv.as_slice());
    k_recv.as_mut_slice().zeroize();
    // `dk` drops here and is zeroized via ml-kem's `zeroize` feature.
    drop(dk);
    Ok(ss_out)
}

/// Runs the always-on Hybrid Post-Quantum X25519 + ML-KEM-768 (FIPS 203) link handshake
/// with immediate 2-byte `protocol_version` check before reading the full payload.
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

    if is_host {
        let host_nonce = random_bytes_16()?;
        let (dk, mlkem_ek) = mlkem768_generate_with_sysrng()?;
        let host_hello = HostHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: pub_bytes,
            nonce: host_nonce,
            mlkem_ek,
        };
        let encoded = host_hello.encode();
        send_stream.write_all(&encoded).await?;

        // Check 2-byte version immediately so older v4 peers fail fast without hanging.
        let remote_ver = read_and_check_version(recv_stream).await?;
        let mut rest = [0u8; CLIENT_HELLO_LEN - 2];
        recv_stream.read_exact(&mut rest).await?;
        let client_hello = ClientHello::decode_after_version(remote_ver, &rest);

        let mut mlkem_ss = mlkem768_decapsulate(dk, &client_hello.mlkem_ct)?;
        let peer_pk = UnparsedPublicKey::new(&X25519, client_hello.eph_pub);
        let cipher = agree_ephemeral(eph_priv, &peer_pk, |shared_secret| {
            let mut x_ss = Zeroizing::new([0u8; 32]);
            x_ss.copy_from_slice(shared_secret);
            let res = LinkCipher::from_hybrid(
                true,
                &*x_ss,
                &*mlkem_ss,
                local_id,
                remote_id,
                &host_hello,
                &client_hello,
            );
            x_ss.zeroize();
            res
        })
        .map_err(|_| anyhow!("X25519 ephemeral key agreement failed"))??;
        mlkem_ss.zeroize();
        Ok(cipher)
    } else {
        // Check 2-byte version immediately so older v4 hosts fail fast without hanging.
        let remote_ver = read_and_check_version(recv_stream).await?;
        let mut rest = [0u8; HOST_HELLO_LEN - 2];
        recv_stream.read_exact(&mut rest).await?;
        let host_hello = HostHello::decode_after_version(remote_ver, &rest);

        let (mlkem_ct, mut mlkem_ss) = mlkem768_encapsulate_with_sysrng(&host_hello.mlkem_ek)?;
        let client_nonce = random_bytes_16()?;
        let client_hello = ClientHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: pub_bytes,
            nonce: client_nonce,
            mlkem_ct,
        };
        let encoded = client_hello.encode();
        send_stream.write_all(&encoded).await?;

        let peer_pk = UnparsedPublicKey::new(&X25519, host_hello.eph_pub);
        let cipher = agree_ephemeral(eph_priv, &peer_pk, |shared_secret| {
            let mut x_ss = Zeroizing::new([0u8; 32]);
            x_ss.copy_from_slice(shared_secret);
            let res = LinkCipher::from_hybrid(
                false,
                &*x_ss,
                &*mlkem_ss,
                remote_id,
                local_id,
                &host_hello,
                &client_hello,
            );
            x_ss.zeroize();
            res
        })
        .map_err(|_| anyhow!("X25519 ephemeral key agreement failed"))??;
        mlkem_ss.zeroize();
        Ok(cipher)
    }
}

pub fn derive_safety_code(
    master_key: &[u8; 32],
    room_psk: Option<&[u8; 32]>,
    epoch: u16,
    host_endpoint_bytes: &[u8; 32],
    session_salt: &[u8; 16],
) -> String {
    let mut key_hasher = blake3::Hasher::new();
    key_hasher.update(master_key);
    key_hasher.update(room_psk.unwrap_or(&[0u8; 32]));
    let sc_key = Zeroizing::new(*key_hasher.finalize().as_bytes());

    let psk_present: u8 = u8::from(room_psk.is_some());
    let mut hasher = blake3::Hasher::new_keyed(&*sc_key);
    hasher.update(&PROTOCOL_VERSION.to_be_bytes());
    hasher.update(&epoch.to_be_bytes());
    hasher.update(host_endpoint_bytes);
    hasher.update(session_salt);
    hasher.update(&[psk_present]);
    let digest = hasher.finalize();
    let b = digest.as_bytes();
    format!(
        "{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
    )
}

#[derive(Clone)]
struct PreviousVoiceKey {
    epoch: u16,
    session_salt: [u8; 16],
    key: LessSafeKey,
    raw: Zeroizing<[u8; 32]>,
    expires_at: Instant,
}

/// Sliding 128-bit replay protection window per `(sender_id, epoch)` for incoming voice datagrams.
/// Rejects exact duplicates and packets older than 128 frames while permitting legitimate
/// out-of-order jitter delivery within the window.
#[derive(Debug, Default)]
pub struct VoiceReplayFilter {
    windows: HashMap<(u16, u16), (u32, u128, Instant)>,
}

impl VoiceReplayFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_and_record(&mut self, sender_id: u16, epoch: u16, audio_seq: u32) -> bool {
        let now = Instant::now();
        if self.windows.len() > 64 {
            // Drop expired previous-epoch entries first; preserve active current/recent-grace windows.
            self.windows.retain(|&(_, ep), &mut (_, _, last_seen)| {
                ep == epoch || now.saturating_duration_since(last_seen) <= PREVIOUS_VOICE_TTL
            });
            if self.windows.len() > 64 {
                self.windows.retain(|&(_, ep), _| ep == epoch);
            }
            // Hard fallback if stale senders somehow accumulate inside a single epoch.
            while self.windows.len() > 128 {
                let Some(oldest) = self
                    .windows
                    .iter()
                    .min_by_key(|(_, &(_, _, last_seen))| last_seen)
                    .map(|(&k, _)| k)
                else {
                    break;
                };
                self.windows.remove(&oldest);
            }
        }
        let entry = self.windows.entry((sender_id, epoch)).or_insert((0, 0, now));
        let (highest, bitmap, _) = *entry;
        if bitmap == 0 && highest == 0 {
            *entry = (audio_seq, 1u128, now);
            return true;
        }
        if audio_seq > highest {
            let diff = audio_seq - highest;
            let shifted = if diff >= 128 {
                0u128
            } else {
                bitmap << diff
            };
            *entry = (audio_seq, shifted | 1u128, now);
            true
        } else {
            let diff = highest - audio_seq;
            if diff >= 128 {
                return false;
            }
            let mask = 1u128 << diff;
            if (bitmap & mask) != 0 {
                return false;
            }
            *entry = (highest, bitmap | mask, now);
            true
        }
    }

    pub fn remove_sender(&mut self, sender_id: u16) {
        self.windows.retain(|&(sid, _), _| sid != sender_id);
    }

    pub fn retain_epoch(&mut self, current_epoch: u16, prev_epoch: Option<u16>) {
        self.windows
            .retain(|&(_, ep), _| ep == current_epoch || prev_epoch == Some(ep));
    }
}

/// Room-wide ephemeral E2EE session keys derived via HKDF-SHA256 (mixing optional out-of-band
/// 256-bit Room Key PSK WireGuard-style) and used with ChaCha20-Poly1305.
#[derive(Clone)]
pub struct RoomSessionCrypto {
    epoch: u16,
    master_key: Zeroizing<[u8; 32]>,
    room_psk: Option<Zeroizing<[u8; 32]>>,
    session_salt: [u8; 16],
    host_endpoint_bytes: [u8; 32],
    voice_raw: Zeroizing<[u8; 32]>,
    chat_raw: Zeroizing<[u8; 32]>,
    file_raw: Zeroizing<[u8; 32]>,
    voice_key: LessSafeKey,
    chat_key: LessSafeKey,
    file_key: LessSafeKey,
    safety_code: String,
    previous_voice: Option<PreviousVoiceKey>,
}

impl Zeroize for RoomSessionCrypto {
    fn zeroize(&mut self) {
        self.epoch = 0;
        self.master_key.zeroize();
        if let Some(psk) = &mut self.room_psk {
            psk.zeroize();
        }
        self.room_psk = None;
        self.session_salt.zeroize();
        self.host_endpoint_bytes.zeroize();
        self.voice_raw.zeroize();
        self.chat_raw.zeroize();
        self.file_raw.zeroize();
        self.safety_code.zeroize();
        if let Some(prev) = &mut self.previous_voice {
            prev.epoch = 0;
            prev.session_salt.zeroize();
            prev.raw.zeroize();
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
    pub fn generate_new(
        host_endpoint_bytes: [u8; 32],
        room_psk: Option<&[u8; 32]>,
    ) -> Result<Self> {
        let master = random_bytes_32()?;
        let salt = random_bytes_16()?;
        Self::from_material(1, master, salt, host_endpoint_bytes, room_psk, None)
    }

    pub fn from_material(
        epoch: u16,
        master_key: Zeroizing<[u8; 32]>,
        session_salt: [u8; 16],
        host_endpoint_bytes: [u8; 32],
        room_psk: Option<&[u8; 32]>,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let psk_present: u8 = u8::from(room_psk.is_some());
        let mut hkdf_salt_hasher = blake3::Hasher::new();
        hkdf_salt_hasher.update(&PROTOCOL_VERSION.to_be_bytes());
        hkdf_salt_hasher.update(&epoch.to_be_bytes());
        hkdf_salt_hasher.update(&session_salt);
        hkdf_salt_hasher.update(&host_endpoint_bytes);
        hkdf_salt_hasher.update(&[psk_present]);
        let hkdf_salt_bytes = hkdf_salt_hasher.finalize();

        let mut ikm = Zeroizing::new([0u8; 64]);
        ikm[0..32].copy_from_slice(&*master_key);
        if let Some(psk) = room_psk {
            ikm[32..64].copy_from_slice(psk);
        }

        let salt = Salt::new(HKDF_SHA256, hkdf_salt_bytes.as_bytes());
        let prk = salt.extract(&*ikm);
        ikm.zeroize();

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

        let safety_code = derive_safety_code(
            &master_key,
            room_psk,
            epoch,
            &host_endpoint_bytes,
            &session_salt,
        );
        let previous_voice = previous.map(|p| PreviousVoiceKey {
            epoch: p.epoch,
            session_salt: p.session_salt,
            key: p.voice_key.clone(),
            raw: p.voice_raw.clone(),
            expires_at: Instant::now() + PREVIOUS_VOICE_TTL,
        });
        let stored_psk = room_psk.map(|p| Zeroizing::new(*p));

        Ok(Self {
            epoch,
            master_key,
            room_psk: stored_psk,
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
        self.rekey_next_epoch_with_grace(true)
    }

    pub fn rekey_next_epoch_with_grace(&self, keep_previous_voice: bool) -> Result<Self> {
        let next_epoch = if self.epoch == u16::MAX {
            1
        } else {
            self.epoch + 1
        };
        let next_master = random_bytes_32()?;
        let next_salt = random_bytes_16()?;
        let psk_ref = self.room_psk.as_deref();
        Self::from_material(
            next_epoch,
            next_master,
            next_salt,
            self.host_endpoint_bytes,
            psk_ref,
            if keep_previous_voice { Some(self) } else { None },
        )
    }

    pub fn rotate_to(
        &self,
        epoch: u16,
        master_key: Zeroizing<[u8; 32]>,
        session_salt: [u8; 16],
        drop_previous_voice: bool,
    ) -> Result<Self> {
        let psk_ref = self.room_psk.as_deref();
        Self::from_material(
            epoch,
            master_key,
            session_salt,
            self.host_endpoint_bytes,
            psk_ref,
            if drop_previous_voice { None } else { Some(self) },
        )
    }

    pub fn previous_voice_epoch(&self) -> Option<u16> {
        self.previous_voice
            .as_ref()
            .filter(|p| Instant::now() <= p.expires_at)
            .map(|p| p.epoch)
    }

    #[cfg(test)]
    pub fn expire_previous_voice_for_test(&mut self) {
        if let Some(prev) = &mut self.previous_voice {
            prev.expires_at = Instant::now() - Duration::from_secs(1);
        }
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

    /// Seals an Opus frame into a reusable `scratch` buffer with no extra padding.
    #[cfg(test)]
    pub fn seal_voice_into(
        &self,
        sender_id: u16,
        target_peer_id: u16,
        audio_seq: u32,
        flags: u8,
        opus_data: &[u8],
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        self.seal_voice_padded_into(
            sender_id,
            target_peer_id,
            audio_seq,
            flags,
            opus_data,
            0,
            scratch,
        )
    }

    /// Seals an Opus frame (or dummy cover frame) into `scratch` using Protocol v6 inner framing:
    /// - Outer 11-byte AAD header carries ONLY `FLAG_WHISPER` in `outer_flags`.
    /// - Encrypted inner plaintext: `[inner_flags(1) | opus_len(2 BE) | opus_bytes | zero_pad]`.
    /// - When `pad_inner_len > 0` and fits within `MAX_VOICE_DATAGRAM_BYTES`, zero-pads to exact
    ///   `pad_inner_len` bytes; if an encoded frame exceeds the bucket, falls back to exact `3 + opus_len`.
    #[allow(clippy::too_many_arguments)]
    pub fn seal_voice_padded_into(
        &self,
        sender_id: u16,
        target_peer_id: u16,
        audio_seq: u32,
        flags: u8,
        opus_data: &[u8],
        pad_inner_len: usize,
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        use crate::protocol::messages::{
            FLAG_DUMMY, FLAG_END_OF_TALKSPURT, FLAG_WHISPER, MAX_VOICE_DATAGRAM_BYTES,
        };

        let opus_len = opus_data.len();
        if opus_len > u16::MAX as usize {
            bail!("opus frame too large: {opus_len} bytes");
        }
        let outer_flags = if (flags & FLAG_WHISPER) != 0 {
            FLAG_WHISPER
        } else {
            0
        };
        let mut inner_flags = 0u8;
        if (flags & FLAG_END_OF_TALKSPURT) != 0 {
            inner_flags |= INNER_FLAG_END_OF_TALKSPURT;
        }
        if (flags & FLAG_DUMMY) != 0 {
            inner_flags |= INNER_FLAG_DUMMY;
        }

        let min_inner = VOICE_INNER_HEADER_LEN + opus_len;
        let max_inner = MAX_VOICE_DATAGRAM_BYTES
            .saturating_sub(ENCRYPTED_VOICE_HEADER_LEN + AEAD_TAG_LEN);
        if min_inner > max_inner {
            bail!(
                "voice frame inner size {min_inner} exceeds max {max_inner}"
            );
        }
        let inner_total = if pad_inner_len > min_inner && pad_inner_len <= max_inner {
            pad_inner_len
        } else {
            min_inner
        };

        let header = make_voice_header(sender_id, target_peer_id, self.epoch, audio_seq, outer_flags);
        let nonce = make_voice_nonce(&self.session_salt, sender_id, self.epoch, audio_seq);
        scratch.clear();
        scratch.reserve(ENCRYPTED_VOICE_HEADER_LEN + inner_total + AEAD_TAG_LEN);
        scratch.extend_from_slice(&header);
        scratch.push(inner_flags);
        scratch.extend_from_slice(&(opus_len as u16).to_be_bytes());
        scratch.extend_from_slice(opus_data);
        if inner_total > min_inner {
            scratch.resize(ENCRYPTED_VOICE_HEADER_LEN + inner_total, 0u8);
        }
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

    /// Verifies and decrypts a Protocol v6 voice datagram into `scratch[..opus_len]`, returning
    /// `(sender_id, target_peer_id, audio_seq, reconstructed_flags, opus_len)`.
    /// Clears/zeroizes `scratch` on any failure and zeroizes trailing padding bytes.
    pub fn open_voice_into(
        &self,
        raw: &[u8],
        scratch: &mut Vec<u8>,
    ) -> Result<(u16, u16, u32, u8, usize)> {
        use crate::protocol::messages::{FLAG_DUMMY, FLAG_END_OF_TALKSPURT, FLAG_WHISPER};

        if raw.len() < ENCRYPTED_VOICE_HEADER_LEN + VOICE_INNER_HEADER_LEN + AEAD_TAG_LEN {
            bail!("encrypted voice packet too short: {} bytes", raw.len());
        }
        let sender_id = u16::from_be_bytes([raw[0], raw[1]]);
        let target_peer_id = u16::from_be_bytes([raw[2], raw[3]]);
        let epoch = u16::from_be_bytes([raw[4], raw[5]]);
        let audio_seq = u32::from_be_bytes([raw[6], raw[7], raw[8], raw[9]]);
        let outer_flags = raw[10];
        let aad_header = &raw[0..ENCRYPTED_VOICE_HEADER_LEN];

        let (key_ref, salt_ref) = if epoch == self.epoch {
            (&self.voice_key, &self.session_salt)
        } else if let Some(prev) = &self.previous_voice {
            if epoch == prev.epoch && Instant::now() <= prev.expires_at {
                (&prev.key, &prev.session_salt)
            } else {
                bail!("unexpected or expired voice key epoch {epoch}");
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
        if plain_len < VOICE_INNER_HEADER_LEN {
            scratch.zeroize();
            scratch.clear();
            bail!("malformed inner voice payload: too short");
        }
        let inner_flags = scratch[0];
        let opus_len = u16::from_be_bytes([scratch[1], scratch[2]]) as usize;
        if VOICE_INNER_HEADER_LEN + opus_len > plain_len {
            scratch.zeroize();
            scratch.clear();
            bail!("malformed inner voice payload: opus_len out of bounds");
        }

        let mut flags = outer_flags & FLAG_WHISPER;
        if (inner_flags & INNER_FLAG_END_OF_TALKSPURT) != 0 {
            flags |= FLAG_END_OF_TALKSPURT;
        }
        if (inner_flags & INNER_FLAG_DUMMY) != 0 {
            flags |= FLAG_DUMMY;
        }

        scratch.copy_within(VOICE_INNER_HEADER_LEN..VOICE_INNER_HEADER_LEN + opus_len, 0);
        scratch[opus_len..plain_len].zeroize();
        scratch.truncate(opus_len);
        Ok((sender_id, target_peer_id, audio_seq, flags, opus_len))
    }

    pub fn seal_chat_tx(&self, sender_id: u16, text: &str) -> Result<SealedPayload> {
        let nonce = random_bytes_12()?;
        let aad = make_chat_tx_aad(self.epoch, sender_id);
        let mut buf = pad_chat_plaintext(text)?;
        self.chat_key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut *buf)
            .map_err(|_| anyhow!("chat AEAD seal failed"))?;
        let ciphertext = std::mem::take(&mut *buf);
        Ok(SealedPayload {
            epoch: self.epoch,
            nonce,
            ciphertext,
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
        let res = unpad_chat_plaintext(plain);
        buf.zeroize();
        res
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
        let mut buf = pad_chat_plaintext(text)?;
        self.chat_key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut *buf)
            .map_err(|_| anyhow!("chat broadcast AEAD seal failed"))?;
        let ciphertext = std::mem::take(&mut *buf);
        Ok(SealedPayload {
            epoch: self.epoch,
            nonce,
            ciphertext,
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
        let res = unpad_chat_plaintext(plain);
        buf.zeroize();
        res
    }

    pub fn seal_file_chunk(
        &self,
        transfer_nonce: &[u8; 16],
        chunk_idx: u64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let nonce = make_file_chunk_nonce(&self.session_salt, transfer_nonce, self.epoch, chunk_idx);
        let aad = make_file_chunk_aad(transfer_nonce, self.epoch, chunk_idx);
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
        transfer_nonce: &[u8; 16],
        chunk_idx: u64,
        ciphertext_and_tag: &mut [u8],
    ) -> Result<Vec<u8>> {
        if epoch != self.epoch {
            ciphertext_and_tag.zeroize();
            bail!("file key epoch mismatch ({epoch} != {})", self.epoch);
        }
        if ciphertext_and_tag.len() < AEAD_TAG_LEN {
            ciphertext_and_tag.zeroize();
            bail!("encrypted file chunk too short");
        }
        let nonce = make_file_chunk_nonce(&self.session_salt, transfer_nonce, epoch, chunk_idx);
        let aad = make_file_chunk_aad(transfer_nonce, epoch, chunk_idx);
        let res = match self
            .file_key
            .open_in_place(nonce, Aad::from(&aad), ciphertext_and_tag)
        {
            Ok(plain) => Ok(plain.to_vec()),
            Err(_) => Err(anyhow!("file chunk AEAD authentication failed")),
        };
        ciphertext_and_tag.zeroize();
        res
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

fn make_file_chunk_nonce(
    salt: &[u8; 16],
    transfer_nonce: &[u8; 16],
    epoch: u16,
    chunk_idx: u64,
) -> Nonce {
    let mut hasher = blake3::Hasher::new();
    hasher.update(salt);
    hasher.update(&epoch.to_be_bytes());
    hasher.update(transfer_nonce);
    hasher.update(&chunk_idx.to_be_bytes());
    let h = hasher.finalize();
    let mut n = [0u8; NONCE_LEN];
    n.copy_from_slice(&h.as_bytes()[..NONCE_LEN]);
    Nonce::assume_unique_for_key(n)
}

fn make_file_chunk_aad(transfer_nonce: &[u8; 16], epoch: u16, chunk_idx: u64) -> [u8; 26] {
    let mut aad = [0u8; 26];
    aad[0..2].copy_from_slice(&epoch.to_be_bytes());
    aad[2..18].copy_from_slice(transfer_nonce);
    aad[18..26].copy_from_slice(&chunk_idx.to_be_bytes());
    aad
}

fn pad_chat_plaintext(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    let bytes = text.as_bytes();
    if bytes.len() > u16::MAX as usize {
        bail!("chat message too large for padding prefix: {} bytes", bytes.len());
    }
    let min_len = 2 + bytes.len();
    let padded_len = min_len.div_ceil(CHAT_PAD_BUCKET) * CHAT_PAD_BUCKET;
    let mut out = Zeroizing::new(Vec::with_capacity(padded_len + AEAD_TAG_LEN));
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
    out.resize(padded_len, 0u8);
    Ok(out)
}

fn unpad_chat_plaintext(plain: &[u8]) -> Result<String> {
    if plain.len() < 2 {
        bail!("chat plaintext too short for length prefix");
    }
    let msg_len = u16::from_be_bytes([plain[0], plain[1]]) as usize;
    if 2 + msg_len > plain.len() {
        bail!("chat plaintext length prefix out of bounds");
    }
    let mut copy = Zeroizing::new(plain[2..2 + msg_len].to_vec());
    match String::from_utf8(std::mem::take(&mut *copy)) {
        Ok(s) => Ok(s),
        Err(err) => {
            let mut bad = err.into_bytes();
            bad.zeroize();
            Err(anyhow!("chat plaintext invalid UTF-8"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_hello_contains_no_plaintext_app_or_cipher_names() {
        let (_, mlkem_ek) = mlkem768_generate_with_sysrng().unwrap();
        let host_hello = HostHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: [0x42u8; 32],
            nonce: [0x11u8; 16],
            mlkem_ek,
        };
        let h_enc = host_hello.encode();
        assert_eq!(h_enc.len(), HOST_HELLO_LEN);
        assert_eq!(HostHello::decode(&h_enc), host_hello);
        assert_eq!(u16::from_be_bytes([h_enc[0], h_enc[1]]), PROTOCOL_VERSION);

        let (mlkem_ct, _) = mlkem768_encapsulate_with_sysrng(&mlkem_ek).unwrap();
        let client_hello = ClientHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: [0x24u8; 32],
            nonce: [0x22u8; 16],
            mlkem_ct,
        };
        let c_enc = client_hello.encode();
        assert_eq!(c_enc.len(), CLIENT_HELLO_LEN);
        assert_eq!(ClientHello::decode(&c_enc), client_hello);

        for bytes in [h_enc.as_slice(), c_enc.as_slice()] {
            let as_str = String::from_utf8_lossy(bytes).to_ascii_uppercase();
            assert!(!as_str.contains("EKIP"));
            assert!(!as_str.contains("CHACHA"));
            assert!(!as_str.contains("POLY"));
            assert!(!as_str.contains("MLKEM"));
        }
    }

    #[test]
    fn hybrid_x25519_mlkem768_roundtrip_tamper_and_replay_protection() {
        let rng = SystemRandom::new();
        let host_priv = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let host_pub: [u8; 32] = host_priv.compute_public_key().unwrap().as_ref().try_into().unwrap();
        let cli_priv = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let cli_pub: [u8; 32] = cli_priv.compute_public_key().unwrap().as_ref().try_into().unwrap();

        let (dk, mlkem_ek) = mlkem768_generate_with_sysrng().unwrap();
        let (mlkem_ct, cli_mlkem_ss) = mlkem768_encapsulate_with_sysrng(&mlkem_ek).unwrap();
        let host_mlkem_ss = mlkem768_decapsulate(dk.clone(), &mlkem_ct).unwrap();
        assert_eq!(*cli_mlkem_ss, *host_mlkem_ss);

        let host_id = [0xAAu8; 32];
        let cli_id = [0xBBu8; 32];
        let host_hello = HostHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: host_pub,
            nonce: random_bytes_16().unwrap(),
            mlkem_ek,
        };
        let cli_hello = ClientHello {
            protocol_version: PROTOCOL_VERSION,
            eph_pub: cli_pub,
            nonce: random_bytes_16().unwrap(),
            mlkem_ct,
        };

        let mut host_cipher = agree_ephemeral(
            host_priv,
            &UnparsedPublicKey::new(&X25519, cli_pub),
            |ss| {
                LinkCipher::from_hybrid(
                    true,
                    ss,
                    &*host_mlkem_ss,
                    &host_id,
                    &cli_id,
                    &host_hello,
                    &cli_hello,
                )
            },
        )
        .unwrap()
        .unwrap();

        let mut cli_cipher = agree_ephemeral(
            cli_priv,
            &UnparsedPublicKey::new(&X25519, host_pub),
            |ss| {
                LinkCipher::from_hybrid(
                    false,
                    ss,
                    &*cli_mlkem_ss,
                    &host_id,
                    &cli_id,
                    &host_hello,
                    &cli_hello,
                )
            },
        )
        .unwrap()
        .unwrap();

        let ct1 = host_cipher.tx.seal(b"hello pq control").unwrap();
        let ct2 = host_cipher.tx.seal(b"second pq msg").unwrap();

        // Out-of-order / replay rejected immediately
        let mut ct2_bad_order = ct2.clone();
        assert!(cli_cipher.rx.open(&mut ct2_bad_order).is_err());

        // Client -> Host roundtrip
        let mut ct_cli = cli_cipher.tx.seal(b"from pq client").unwrap();
        let opened = host_cipher.rx.open(&mut ct_cli).unwrap();
        assert_eq!(opened, b"from pq client");

        // Tamper detection on link ciphertext
        let mut tampered = ct1.clone();
        tampered[5] ^= 0xFF;
        assert!(cli_cipher.rx.open(&mut tampered).is_err());

        // Tamper detection on ML-KEM-768 ciphertext: implicit rejection produces a different shared secret
        let mut tampered_ct = mlkem_ct;
        tampered_ct[17] ^= 0x40;
        let bad_mlkem_ss = mlkem768_decapsulate(dk, &tampered_ct).unwrap();
        assert_ne!(*bad_mlkem_ss, *cli_mlkem_ss);

        // Tamper detection on ML-KEM-768 encapsulation key transcript commitment
        let mut tampered_ek = mlkem_ek;
        tampered_ek[9] ^= 0x01;
        let mut bad_host_hello = host_hello.clone();
        bad_host_hello.mlkem_ek = tampered_ek;
        let mut bad_cipher = LinkCipher::from_hybrid(
            false,
            &[0x33u8; 32],
            &*cli_mlkem_ss,
            &host_id,
            &cli_id,
            &bad_host_hello,
            &cli_hello,
        )
        .unwrap();
        let ref_cipher = LinkCipher::from_hybrid(
            true,
            &[0x33u8; 32],
            &*cli_mlkem_ss,
            &host_id,
            &cli_id,
            &host_hello,
            &cli_hello,
        )
        .unwrap();
        let mut probe = ref_cipher.tx;
        let sealed_probe = probe.seal(b"check-ek").unwrap();
        let mut probe_buf = sealed_probe;
        assert!(bad_cipher.rx.open(&mut probe_buf).is_err());
    }

    #[tokio::test]
    async fn handshake_rejects_v4_peer_immediately_from_first_two_bytes() {
        let ep_a = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![b"ekip-test-v5".to_vec()])
            .bind()
            .await
            .unwrap();
        let ep_b = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![b"ekip-test-v5".to_vec()])
            .bind()
            .await
            .unwrap();

        let mut addr_a = ep_a.addr();
        for sock in ep_a.bound_sockets() {
            addr_a = addr_a.with_ip_addr(sock);
        }

        let host_id = *ep_a.id().as_bytes();
        let cli_id = *ep_b.id().as_bytes();

        let accept_task = tokio::spawn(async move {
            let conn = ep_a.accept().await.unwrap().await.unwrap();
            let (mut s, mut r) = conn.open_bi().await.unwrap();
            let res = perform_link_handshake(true, &host_id, &cli_id, &mut s, &mut r).await;
            (ep_a, res)
        });

        let conn_b = ep_b.connect(addr_a, b"ekip-test-v5").await.unwrap();
        let (mut sb, mut rb) = conn_b.accept_bi().await.unwrap();
        // Send only 2 bytes for legacy Protocol v4 and leave stream open to confirm no hang
        sb.write_all(&4u16.to_be_bytes()).await.unwrap();
        let mut host_ver_bytes = [0u8; 2];
        rb.read_exact(&mut host_ver_bytes).await.unwrap();
        assert_eq!(u16::from_be_bytes(host_ver_bytes), PROTOCOL_VERSION);

        let (ep_a, host_res) = tokio::time::timeout(std::time::Duration::from_secs(3), accept_task)
            .await
            .expect("host must not hang waiting for full v5 ClientHello from v4 peer")
            .unwrap();
        let err = host_res.err().expect("expected VersionMismatch");
        assert_eq!(
            err.downcast_ref::<HandshakeError>().copied(),
            Some(HandshakeError::VersionMismatch {
                local: PROTOCOL_VERSION,
                remote: 4,
            })
        );

        ep_a.close().await;
        ep_b.close().await;
    }

    #[test]
    fn room_session_crypto_encrypts_voice_chat_files_and_safety_code() {
        let host_id = [0x11u8; 32];
        let psk = *random_bytes_32().unwrap();
        let host_room = RoomSessionCrypto::generate_new(host_id, Some(&psk)).unwrap();
        let peer_room = RoomSessionCrypto::from_material(
            host_room.epoch(),
            host_room.master_key_bytes(),
            host_room.session_salt(),
            host_id,
            Some(&psk),
            None,
        )
        .unwrap();

        assert_eq!(host_room.safety_code(), peer_room.safety_code());
        assert_eq!(host_room.safety_code().len(), 19);

        assert_eq!(PROTOCOL_VERSION, 7);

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

        // File chunk encryption roundtrip with random 16-byte per-transfer nonce
        let tf_nonce = random_bytes_16().unwrap();
        let mut ct_chunk = peer_room.seal_file_chunk(&tf_nonce, 0, b"filebytes").unwrap();
        assert_ne!(ct_chunk, b"filebytes");
        let pt_chunk = host_room
            .open_file_chunk(host_room.epoch(), &tf_nonce, 0, &mut ct_chunk)
            .unwrap();
        assert_eq!(pt_chunk, b"filebytes");
        // Buffer passed to open_file_chunk is zeroized after copying
        assert!(ct_chunk.iter().all(|&b| b == 0));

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

    #[test]
    fn room_session_crypto_psk_isolation_and_safety_code_commitment() {
        let host_id = [0x77u8; 32];
        let psk_a = *random_bytes_32().unwrap();
        let psk_b = *random_bytes_32().unwrap();

        let room_a = RoomSessionCrypto::generate_new(host_id, Some(&psk_a)).unwrap();
        let room_b = RoomSessionCrypto::from_material(
            room_a.epoch(),
            room_a.master_key_bytes(),
            room_a.session_salt(),
            host_id,
            Some(&psk_b),
            None,
        )
        .unwrap();
        let room_none = RoomSessionCrypto::from_material(
            room_a.epoch(),
            room_a.master_key_bytes(),
            room_a.session_salt(),
            host_id,
            None,
            None,
        )
        .unwrap();

        // Identical master_key & session_salt with different/missing PSK MUST yield distinct Safety Codes
        assert_ne!(room_a.safety_code(), room_b.safety_code());
        assert_ne!(room_a.safety_code(), room_none.safety_code());
        assert_ne!(room_b.safety_code(), room_none.safety_code());

        // Voice isolation
        let sealed_v = room_a.seal_voice(2, 0, 1, 0, b"secret-voice").unwrap();
        assert!(room_b.open_voice(&sealed_v).is_err());
        assert!(room_none.open_voice(&sealed_v).is_err());

        // Chat isolation
        let sealed_c = room_a.seal_chat_tx(2, "secret chat").unwrap();
        assert!(room_b.open_chat_tx(2, &sealed_c).is_err());
        assert!(room_none.open_chat_tx(2, &sealed_c).is_err());

        // File isolation
        let tf_iso = random_bytes_16().unwrap();
        let sealed_f = room_a.seal_file_chunk(&tf_iso, 0, b"secret file").unwrap();
        assert!(room_b.open_file_chunk(room_a.epoch(), &tf_iso, 0, &mut sealed_f.clone()).is_err());
        assert!(room_none.open_file_chunk(room_a.epoch(), &tf_iso, 0, &mut sealed_f.clone()).is_err());
    }

    #[test]
    fn v6_inner_voice_framing_fixed_padding_and_malformed_rejection() {
        use crate::protocol::messages::{FLAG_DUMMY, FLAG_END_OF_TALKSPURT, FLAG_WHISPER};

        let host_id = [0x33u8; 32];
        let psk = *random_bytes_32().unwrap();
        let rc = RoomSessionCrypto::generate_new(host_id, Some(&psk)).unwrap();

        let mut speech_buf = Vec::new();
        let mut eot_buf = Vec::new();
        let mut dummy_buf = Vec::new();
        let bucket = 200usize;

        rc.seal_voice_padded_into(2, 0, 10, 0, &[0xAB; 65], bucket, &mut speech_buf)
            .unwrap();
        rc.seal_voice_padded_into(
            2,
            0,
            11,
            FLAG_END_OF_TALKSPURT,
            &[],
            bucket,
            &mut eot_buf,
        )
        .unwrap();
        rc.seal_voice_padded_into(2, 0, 12, FLAG_DUMMY, &[], bucket, &mut dummy_buf)
            .unwrap();

        // Identical ciphertext lengths AND identical outer AAD flags (0x00 — never leaks EOT or DUMMY!)
        let expected_wire_len = ENCRYPTED_VOICE_HEADER_LEN + bucket + AEAD_TAG_LEN;
        assert_eq!(speech_buf.len(), expected_wire_len);
        assert_eq!(eot_buf.len(), expected_wire_len);
        assert_eq!(dummy_buf.len(), expected_wire_len);
        assert_eq!(speech_buf[10], 0);
        assert_eq!(eot_buf[10], 0);
        assert_eq!(dummy_buf[10], 0);

        // Decryption reconstructs exact flags & unpadded payload
        let (_, _, _, f_sp, p_sp) = rc.open_voice(&speech_buf).unwrap();
        assert_eq!(f_sp, 0);
        assert_eq!(p_sp, vec![0xAB; 65]);

        let (_, _, _, f_eot, p_eot) = rc.open_voice(&eot_buf).unwrap();
        assert_eq!(f_eot, FLAG_END_OF_TALKSPURT);
        assert!(p_eot.is_empty());

        let (_, _, _, f_dum, p_dum) = rc.open_voice(&dummy_buf).unwrap();
        assert_eq!(f_dum, FLAG_DUMMY);
        assert!(p_dum.is_empty());

        // Whisper sets FLAG_WHISPER in outer AAD while keeping EOT inside encrypted header
        let mut whisper_eot = Vec::new();
        rc.seal_voice_padded_into(
            2,
            5,
            13,
            FLAG_WHISPER | FLAG_END_OF_TALKSPURT,
            &[],
            bucket,
            &mut whisper_eot,
        )
        .unwrap();
        assert_eq!(whisper_eot[10], FLAG_WHISPER);
        let (_, wt, _, wf, wp) = rc.open_voice(&whisper_eot).unwrap();
        assert_eq!(wt, 5);
        assert_eq!(wf, FLAG_WHISPER | FLAG_END_OF_TALKSPURT);
        assert!(wp.is_empty());

        // Oversized speech frame gracefully falls back to exact `3 + opus_len` instead of dropping audio
        let big = vec![0xCD; 250];
        let mut big_buf = Vec::new();
        rc.seal_voice_padded_into(2, 0, 14, 0, &big, bucket, &mut big_buf)
            .unwrap();
        assert_eq!(
            big_buf.len(),
            ENCRYPTED_VOICE_HEADER_LEN + VOICE_INNER_HEADER_LEN + 250 + AEAD_TAG_LEN
        );
        assert_eq!(rc.open_voice(&big_buf).unwrap().4, big);

        // Malformed inner opus_len (> plaintext length) MUST be rejected cleanly
        let header = make_voice_header(2, 0, rc.epoch(), 99, 0);
        let nonce = make_voice_nonce(&rc.session_salt, 2, rc.epoch(), 99);
        let mut bad_plain = vec![0u8, 0x01, 0x00, 0xAA, 0xBB]; // claims 256 bytes, only 2 follow!
        rc.voice_key
            .seal_in_place_append_tag(nonce, Aad::from(&header), &mut bad_plain)
            .unwrap();
        let mut bad_wire = Vec::from(header);
        bad_wire.extend_from_slice(&bad_plain);
        let mut open_scratch = Vec::new();
        assert!(rc.open_voice_into(&bad_wire, &mut open_scratch).is_err());
        assert!(open_scratch.is_empty());
    }

    #[test]
    fn v6_chat_256_byte_padding_and_rekey_preserves_psk_and_rollover() {
        let host_id = [0x44u8; 32];
        let psk = *random_bytes_32().unwrap();
        let rc = RoomSessionCrypto::generate_new(host_id, Some(&psk)).unwrap();

        let short_ct = rc.seal_chat_tx(2, "hi").unwrap();
        assert_eq!(short_ct.ciphertext.len(), 256 + AEAD_TAG_LEN);
        assert_eq!(rc.open_chat_tx(2, &short_ct).unwrap(), "hi");

        let medium_text = "x".repeat(300);
        let med_ct = rc.seal_chat_tx(2, &medium_text).unwrap();
        assert_eq!(med_ct.ciphertext.len(), 512 + AEAD_TAG_LEN);
        assert_eq!(rc.open_chat_tx(2, &med_ct).unwrap(), medium_text);

        // Periodic rekey preserves room_psk & keeps previous voice epoch decryptable
        let v_old = rc.seal_voice(2, 0, 1, 0, b"before-rekey").unwrap();
        let rc2 = rc.rekey_next_epoch().unwrap();
        assert_eq!(rc2.epoch(), 2);
        assert_eq!(rc2.open_voice(&v_old).unwrap().4, b"before-rekey");
        let wrong_psk_rc = RoomSessionCrypto::from_material(
            rc2.epoch(),
            rc2.master_key_bytes(),
            rc2.session_salt(),
            host_id,
            None,
            None,
        )
        .unwrap();
        let v_new = rc2.seal_voice(1, 0, 2, 0, b"after-rekey").unwrap();
        assert!(wrong_psk_rc.open_voice(&v_new).is_err());

        // Epoch rollover skips 0 cleanly (u16::MAX -> 1)
        let rc_max = RoomSessionCrypto::from_material(
            u16::MAX,
            rc.master_key_bytes(),
            rc.session_salt(),
            host_id,
            Some(&psk),
            None,
        )
        .unwrap();
        let rc_wrapped = rc_max.rekey_next_epoch().unwrap();
        assert_eq!(rc_wrapped.epoch(), 1);
        assert!(rc_wrapped.room_psk.is_some());
    }

    #[test]
    fn v7_replay_window_kick_zero_grace_ttl_expiry_and_random_file_nonces() {
        // 1. Sliding 128-bit replay filter allows out-of-order in window & rejects duplicates/old
        let mut rf = VoiceReplayFilter::new();
        assert!(rf.check_and_record(2, 1, 10));
        assert!(rf.check_and_record(2, 1, 12));
        assert!(rf.check_and_record(2, 1, 11)); // out-of-order in window
        assert!(!rf.check_and_record(2, 1, 11)); // duplicate rejected
        assert!(!rf.check_and_record(2, 1, 12)); // duplicate rejected
        assert!(rf.check_and_record(2, 1, 200));
        assert!(!rf.check_and_record(2, 1, 10)); // older than 128-frame window rejected
        assert!(rf.check_and_record(2, 2, 10)); // new epoch starts fresh
        // remove_sender clears stale windows so a reused (peer_id, epoch) can start cleanly at seq 1
        rf.remove_sender(2);
        assert!(rf.check_and_record(2, 1, 1));
        assert!(rf.check_and_record(2, 1, 10));

        // 2. Kick rekey drops previous_voice immediately (zero grace window)
        let host_id = [0x55u8; 32];
        let psk = *random_bytes_32().unwrap();
        let rc1 = RoomSessionCrypto::generate_new(host_id, Some(&psk)).unwrap();
        let old_pkt = rc1.seal_voice(2, 0, 1, 0, b"before-kick").unwrap();
        let rc_kick = rc1.rekey_next_epoch_with_grace(false).unwrap();
        assert!(rc_kick.previous_voice_epoch().is_none());
        assert!(rc_kick.open_voice(&old_pkt).is_err());

        // 3. Periodic rekey keeps previous_voice only until 5s TTL expires
        let mut rc_periodic = rc1.rekey_next_epoch_with_grace(true).unwrap();
        assert!(rc_periodic.open_voice(&old_pkt).is_ok());
        rc_periodic.expire_previous_voice_for_test();
        assert!(rc_periodic.previous_voice_epoch().is_none());
        assert!(rc_periodic.open_voice(&old_pkt).is_err());

        // 4. Random per-transfer file nonces produce distinct ciphertexts for identical plaintext
        let n1 = random_bytes_16().unwrap();
        let n2 = random_bytes_16().unwrap();
        assert_ne!(n1, n2);
        let c1 = rc1.seal_file_chunk(&n1, 0, b"same-payload").unwrap();
        let c2 = rc1.seal_file_chunk(&n2, 0, b"same-payload").unwrap();
        assert_ne!(c1, c2);

        // 5. Traffic Masking Balanced preset produces identical wire sizes for 48kbps CBR & dummy
        let enc = crate::audio::codec::OpusEncoder::new_with_mode(
            crate::config::BitratePreset::Balanced,
            true,
        )
        .unwrap();
        let mut pcm = [0.0f32; crate::audio::codec::FRAME_SAMPLES];
        for (i, s) in pcm.iter_mut().enumerate() {
            *s = 0.25 * (2.0 * std::f32::consts::PI * 330.0 * i as f32 / 48000.0).sin();
        }
        let mut opus_buf = [0u8; 400];
        let opus_len = enc.encode_frame(&pcm, &mut opus_buf).unwrap();
        let bucket = crate::config::BitratePreset::Balanced.traffic_masking_bucket();
        let mut speech_wire = Vec::new();
        let mut dummy_wire = Vec::new();
        rc1.seal_voice_padded_into(2, 0, 1, 0, &opus_buf[..opus_len], bucket, &mut speech_wire)
            .unwrap();
        rc1.seal_voice_padded_into(
            2,
            0,
            2,
            crate::protocol::messages::FLAG_DUMMY,
            &[],
            bucket,
            &mut dummy_wire,
        )
        .unwrap();
        assert_eq!(speech_wire.len(), dummy_wire.len());
    }
}
