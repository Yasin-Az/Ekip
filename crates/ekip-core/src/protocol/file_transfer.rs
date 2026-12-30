use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use zeroize::Zeroize;

use crate::net::events::{AttachmentInfo, AttachmentKind};
use crate::protocol::crypto::{random_bytes_16, RoomSessionCrypto, AEAD_TAG_LEN};
use crate::protocol::types::{is_dangerous_control_or_bidi, PeerId};

/// Hard maximum size per non-image file attachment (50 MiB) enforced before full allocation.
pub const MAX_FILE_TRANSFER_BYTES: u64 = 50 * 1024 * 1024;
/// Strict maximum size for image attachments (8 MiB) to bound memory/decoding cost.
pub const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
/// Strict maximum image pixel dimensions (width or height <= 4096) checked from header before full decode.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;
/// Maximum in-memory session cache for received/sent attachments (150 MiB), evicting oldest first.
pub const MAX_SESSION_CACHE_BYTES: usize = 150 * 1024 * 1024;
pub const MAX_FILE_HEADER_BYTES: usize = 4096;
pub const FILE_CHUNK_SIZE: usize = 64 * 1024;
const STREAM_CHUNK_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireAttachmentKind {
    Image,
    File,
}

impl From<AttachmentKind> for WireAttachmentKind {
    fn from(v: AttachmentKind) -> Self {
        match v {
            AttachmentKind::Image => Self::Image,
            AttachmentKind::File => Self::File,
        }
    }
}

impl From<WireAttachmentKind> for AttachmentKind {
    fn from(v: WireAttachmentKind) -> Self {
        match v {
            WireAttachmentKind::Image => Self::Image,
            WireAttachmentKind::File => Self::File,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileStreamHeader {
    pub transfer_id: u64,
    pub key_epoch: u16,
    pub sender_id: PeerId,
    pub sender_node_id: String,
    pub sender_name: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub kind: WireAttachmentKind,
    pub sent_at_unix_ms: u64,
}

/// Allowed image container formats validated directly from magic bytes (zero `image` crate dep in core).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EkipImageFormat {
    Png,
    Jpeg,
    WebP,
}

/// Validates image size (<= 8 MiB), real magic bytes (PNG/JPEG/WebP), and image header
/// dimensions (<= 4096x4096) BEFORE performing full pixel decoding (anti-decompression-bomb / anti-OOM).
pub fn validate_image_attachment(bytes: &[u8]) -> Result<(u32, u32, EkipImageFormat)> {
    if bytes.is_empty() || (bytes.len() as u64) > MAX_IMAGE_BYTES {
        bail!(
            "Image size {} exceeds 8 MB limit ({} bytes)",
            bytes.len(),
            MAX_IMAGE_BYTES
        );
    }

    let fmt = detect_image_magic(bytes)
        .context("Invalid or unsupported image magic header (allowed: PNG, JPEG, WebP)")?;

    let (w, h) = parse_image_dimensions(bytes, fmt)
        .context("Failed reading image header dimensions")?;

    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION {
        bail!(
            "Image dimensions {}x{} exceed 4096x4096 safety limit",
            w,
            h
        );
    }

    Ok((w, h, fmt))
}

fn detect_image_magic(bytes: &[u8]) -> Option<EkipImageFormat> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(EkipImageFormat::Png)
    } else if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(EkipImageFormat::Jpeg)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(EkipImageFormat::WebP)
    } else {
        None
    }
}

fn parse_image_dimensions(bytes: &[u8], fmt: EkipImageFormat) -> Option<(u32, u32)> {
    match fmt {
        EkipImageFormat::Png => {
            if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
                return None;
            }
            let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            Some((w, h))
        }
        EkipImageFormat::Jpeg => {
            // Walk JPEG marker segments until SOF (0xC0..=0xCF excluding DHT=0xC4, JPG=0xC8, DAC=0xCC)
            let mut i = 2usize;
            while i + 1 < bytes.len() {
                if bytes[i] != 0xFF {
                    return None;
                }
                while i < bytes.len() && bytes[i] == 0xFF {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                let marker = bytes[i];
                i += 1;
                if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD9) {
                    continue;
                }
                if i + 2 > bytes.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
                if seg_len < 2 || i + seg_len > bytes.len() {
                    return None;
                }
                if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    if seg_len < 7 {
                        return None;
                    }
                    let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                    let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                    return Some((w, h));
                }
                i += seg_len;
            }
            None
        }
        EkipImageFormat::WebP => {
            if bytes.len() < 20 {
                return None;
            }
            match &bytes[12..16] {
                b"VP8X" => {
                    if bytes.len() < 30 {
                        return None;
                    }
                    let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
                    let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
                    Some((w, h))
                }
                b"VP8L" => {
                    if bytes.len() < 25 || bytes[20] != 0x2F {
                        return None;
                    }
                    let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                    let w = (bits & 0x3FFF) + 1;
                    let h = ((bits >> 14) & 0x3FFF) + 1;
                    Some((w, h))
                }
                b"VP8 " => {
                    if bytes.len() < 30 || &bytes[23..26] != [0x9D, 0x01, 0x2A] {
                        return None;
                    }
                    let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
                    let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
                    Some((w, h))
                }
                _ => None,
            }
        }
    }
}

pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| {
            !is_dangerous_control_or_bidi(*c, false)
                && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .take(128)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "attachment.bin".to_string()
    } else {
        cleaned
    }
}

pub fn infer_attachment_kind(file_name: &str, explicit_mime: Option<&str>) -> (AttachmentKind, String) {
    if let Some(m) = explicit_mime {
        let lower = m.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/webp"
        ) {
            return (AttachmentKind::Image, lower);
        }
    }
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => (AttachmentKind::Image, "image/png".into()),
        "jpg" | "jpeg" => (AttachmentKind::Image, "image/jpeg".into()),
        "webp" => (AttachmentKind::Image, "image/webp".into()),
        _ => (
            AttachmentKind::File,
            explicit_mime
                .unwrap_or("application/octet-stream")
                .to_string(),
        ),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Writes an E2EE-encrypted attachment header + AEAD-encrypted chunks over an isolated QUIC uni stream.
pub async fn write_encrypted_file_stream_chunked<F>(
    send: &mut SendStream,
    crypto: &RoomSessionCrypto,
    header: &FileStreamHeader,
    payload: &[u8],
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64),
{
    if payload.len() as u64 != header.size_bytes {
        bail!(
            "payload length {} does not match header size {}",
            payload.len(),
            header.size_bytes
        );
    }
    let max_allowed = match header.kind {
        WireAttachmentKind::Image => MAX_IMAGE_BYTES,
        WireAttachmentKind::File => MAX_FILE_TRANSFER_BYTES,
    };
    if header.size_bytes == 0 || header.size_bytes > max_allowed {
        bail!(
            "attachment size {} exceeds limit ({} bytes)",
            header.size_bytes,
            max_allowed
        );
    }
    if header.kind == WireAttachmentKind::Image {
        validate_image_attachment(payload)?;
    }

    let mut hdr_to_send = header.clone();
    hdr_to_send.key_epoch = crypto.epoch();

    let hdr_bytes = postcard::to_allocvec(&hdr_to_send).context("serialize FileStreamHeader")?;
    if hdr_bytes.len() > MAX_FILE_HEADER_BYTES {
        bail!("FileStreamHeader too large: {} bytes", hdr_bytes.len());
    }

    let hdr_nonce = random_bytes_16()?;
    let transfer_nonce = random_bytes_16()?;
    let sealed_hdr = crypto.seal_file_chunk(&hdr_nonce, u64::MAX, &hdr_bytes)?;
    let max_wire_hdr = MAX_FILE_HEADER_BYTES + AEAD_TAG_LEN;
    if sealed_hdr.len() > max_wire_hdr {
        bail!("sealed file header exceeds max bound");
    }

    // Prefix (38 bytes): [epoch(2 BE) | hdr_nonce(16) | transfer_nonce(16) | sealed_len(4 BE)]
    let mut prefix = [0u8; 38];
    prefix[0..2].copy_from_slice(&crypto.epoch().to_be_bytes());
    prefix[2..18].copy_from_slice(&hdr_nonce);
    prefix[18..34].copy_from_slice(&transfer_nonce);
    prefix[34..38].copy_from_slice(&(sealed_hdr.len() as u32).to_be_bytes());
    timeout(STREAM_WRITE_TIMEOUT, send.write_all(&prefix))
        .await
        .context("timed out writing encrypted file header prefix")?
        .context("write encrypted file header prefix")?;
    timeout(STREAM_WRITE_TIMEOUT, send.write_all(&sealed_hdr))
        .await
        .context("timed out writing encrypted file header")?
        .context("write encrypted file header")?;

    let mut sent: u64 = 0;
    let mut last_reported: u64 = 0;
    on_progress(0);
    for (chunk_idx, plain_chunk) in payload.chunks(FILE_CHUNK_SIZE).enumerate() {
        let sealed_chunk = crypto.seal_file_chunk(&transfer_nonce, chunk_idx as u64, plain_chunk)?;
        let len_bytes = (sealed_chunk.len() as u32).to_be_bytes();
        timeout(STREAM_WRITE_TIMEOUT, send.write_all(&len_bytes))
            .await
            .context("timed out writing encrypted chunk length")?
            .context("write encrypted chunk length")?;
        timeout(STREAM_WRITE_TIMEOUT, send.write_all(&sealed_chunk))
            .await
            .context("timed out writing encrypted file chunk")?
            .context("write encrypted file chunk")?;
        sent += plain_chunk.len() as u64;
        if sent - last_reported >= 256 * 1024 || sent == header.size_bytes {
            last_reported = sent;
            on_progress(sent);
        }
    }
    send.finish().context("finish encrypted file SendStream")?;
    Ok(())
}

pub async fn send_encrypted_attachment_on_conn<F>(
    conn: &Connection,
    crypto: &RoomSessionCrypto,
    header: &FileStreamHeader,
    payload: &[u8],
    on_progress: F,
) -> Result<()>
where
    F: FnMut(u64),
{
    let mut send = timeout(STREAM_WRITE_TIMEOUT, conn.open_uni())
        .await
        .context("timed out opening uni file stream")?
        .context("open uni file stream")?;
    write_encrypted_file_stream_chunked(&mut send, crypto, header, payload, on_progress).await
}

pub async fn send_encrypted_attachment_bytes_on_conn(
    conn: &Connection,
    crypto: &RoomSessionCrypto,
    header: &FileStreamHeader,
    payload: &[u8],
) -> Result<()> {
    let mut send = timeout(STREAM_WRITE_TIMEOUT, conn.open_uni())
        .await
        .context("timed out opening uni file stream")?
        .context("open uni file stream")?;
    write_encrypted_file_stream_chunked(&mut send, crypto, header, payload, |_| {}).await
}

pub async fn read_encrypted_file_header(
    recv: &mut RecvStream,
    crypto: &RoomSessionCrypto,
) -> Result<(FileStreamHeader, [u8; 16])> {
    let mut prefix = [0u8; 38];
    timeout(STREAM_CHUNK_TIMEOUT, recv.read_exact(&mut prefix))
        .await
        .context("timed out reading encrypted file header prefix")?
        .context("read encrypted file header prefix")?;

    let epoch = u16::from_be_bytes([prefix[0], prefix[1]]);
    let mut hdr_nonce = [0u8; 16];
    hdr_nonce.copy_from_slice(&prefix[2..18]);
    let mut transfer_nonce = [0u8; 16];
    transfer_nonce.copy_from_slice(&prefix[18..34]);
    let hdr_len = u32::from_be_bytes(prefix[34..38].try_into().unwrap()) as usize;
    let max_wire = MAX_FILE_HEADER_BYTES + AEAD_TAG_LEN;
    if hdr_len <= AEAD_TAG_LEN || hdr_len > max_wire {
        bail!("invalid encrypted file header length: {hdr_len} bytes");
    }

    let mut sealed_hdr = vec![0u8; hdr_len];
    timeout(STREAM_CHUNK_TIMEOUT, recv.read_exact(&mut sealed_hdr))
        .await
        .context("timed out reading encrypted file header")?
        .context("read encrypted file header bytes")?;

    let mut plain_hdr = crypto.open_file_chunk(epoch, &hdr_nonce, u64::MAX, &mut sealed_hdr)?;
    let header_res: Result<FileStreamHeader> =
        postcard::from_bytes(&plain_hdr).context("deserialize encrypted FileStreamHeader");
    plain_hdr.zeroize();
    let mut header = header_res?;

    let max_allowed = match header.kind {
        WireAttachmentKind::Image => MAX_IMAGE_BYTES,
        WireAttachmentKind::File => MAX_FILE_TRANSFER_BYTES,
    };
    if header.size_bytes == 0 || header.size_bytes > max_allowed {
        bail!(
            "rejected attachment '{}': {} bytes exceeds limit ({} bytes)",
            header.file_name,
            header.size_bytes,
            max_allowed
        );
    }
    header.key_epoch = epoch;
    header.file_name = sanitize_file_name(&header.file_name);
    Ok((header, transfer_nonce))
}

pub async fn read_encrypted_file_payload_streaming<F>(
    recv: &mut RecvStream,
    crypto: &RoomSessionCrypto,
    header: &FileStreamHeader,
    transfer_nonce: &[u8; 16],
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    F: FnMut(u64),
{
    let max_allowed = match header.kind {
        WireAttachmentKind::Image => MAX_IMAGE_BYTES,
        WireAttachmentKind::File => MAX_FILE_TRANSFER_BYTES,
    };
    if header.size_bytes == 0 || header.size_bytes > max_allowed {
        bail!(
            "attachment payload size {} exceeds safety limit ({})",
            header.size_bytes,
            max_allowed
        );
    }
    let target = header.size_bytes as usize;
    // Bound initial allocation to 256 KiB so a fake declared header size cannot OOM before data arrives.
    let mut out = Vec::with_capacity(target.min(256 * 1024));
    let mut chunk_idx: u64 = 0;
    let mut last_reported: u64 = 0;
    let max_chunk_wire = FILE_CHUNK_SIZE + AEAD_TAG_LEN;

    while out.len() < target {
        let mut len_buf = [0u8; 4];
        timeout(STREAM_CHUNK_TIMEOUT, recv.read_exact(&mut len_buf))
            .await
            .context("timed out waiting for file chunk")?
            .context("attachment stream truncated reading chunk length")?;

        let chunk_wire_len = u32::from_be_bytes(len_buf) as usize;
        if chunk_wire_len <= AEAD_TAG_LEN || chunk_wire_len > max_chunk_wire {
            bail!("invalid encrypted chunk length: {chunk_wire_len}");
        }

        let mut sealed_chunk = vec![0u8; chunk_wire_len];
        timeout(STREAM_CHUNK_TIMEOUT, recv.read_exact(&mut sealed_chunk))
            .await
            .context("timed out reading encrypted file chunk")?
            .context("attachment stream truncated reading chunk")?;

        let mut plain_chunk =
            crypto.open_file_chunk(header.key_epoch, transfer_nonce, chunk_idx, &mut sealed_chunk)?;
        if out.len() + plain_chunk.len() > target {
            plain_chunk.zeroize();
            bail!("decrypted attachment exceeded declared size {}", header.size_bytes);
        }
        out.extend_from_slice(&plain_chunk);
        plain_chunk.zeroize();
        chunk_idx = chunk_idx.saturating_add(1);

        let now = out.len() as u64;
        if now - last_reported >= 256 * 1024 || now == header.size_bytes {
            last_reported = now;
            on_progress(now);
        }
    }

    // Require a clean QUIC FIN immediately after declared size_bytes.
    let mut extra = [0u8; 1];
    match timeout(Duration::from_secs(2), recv.read(&mut extra)).await {
        Ok(Ok(None)) => {}
        Ok(Ok(Some(n))) if n > 0 => {
            bail!("attachment stream exceeded declared size {}", header.size_bytes);
        }
        Ok(Ok(Some(_))) => {
            bail!("attachment stream returned unexpected zero-byte read before EOF");
        }
        Ok(Err(err)) => {
            bail!("attachment stream read error waiting for EOF: {err}");
        }
        Err(_) => {
            bail!("timed out waiting for attachment stream EOF");
        }
    }

    if header.kind == WireAttachmentKind::Image {
        validate_image_attachment(&out)?;
    }

    Ok(out)
}

#[derive(Debug, Clone)]
pub struct CachedAttachment {
    pub info: AttachmentInfo,
    pub bytes: Bytes,
}

/// Session-scoped FIFO/LRU cache capped at `150 MB`, evicting the oldest attachments first.
pub struct AttachmentCache {
    entries: HashMap<u64, CachedAttachment>,
    order: VecDeque<u64>,
    total_bytes: usize,
    cap_bytes: usize,
}

impl Default for AttachmentCache {
    fn default() -> Self {
        Self::new(MAX_SESSION_CACHE_BYTES)
    }
}

impl Drop for AttachmentCache {
    fn drop(&mut self) {
        self.clear();
    }
}

impl AttachmentCache {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            cap_bytes,
        }
    }

    pub fn insert(&mut self, info: AttachmentInfo, bytes: Bytes) -> bool {
        if bytes.len() > self.cap_bytes {
            return false;
        }
        let id = info.transfer_id;
        if let Some(prev) = self.entries.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes.len());
            self.order.retain(|&x| x != id);
        }

        while self.total_bytes + bytes.len() > self.cap_bytes {
            let Some(oldest_id) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest_id) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes.len());
            }
        }

        self.total_bytes += bytes.len();
        self.order.push_back(id);
        self.entries.insert(id, CachedAttachment { info, bytes });
        true
    }

    pub fn get(&self, transfer_id: u64) -> Option<&CachedAttachment> {
        self.entries.get(&transfer_id)
    }

    pub fn remove(&mut self, transfer_id: u64) {
        if let Some(prev) = self.entries.remove(&transfer_id) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes.len());
            self.order.retain(|&x| x != transfer_id);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_bad_chars_and_bidi_spoofing() {
        assert_eq!(sanitize_file_name(r"C:\Users\alice\photo.png"), "photo.png");
        assert_eq!(sanitize_file_name("../../evil:?.exe"), "evil.exe");
        assert_eq!(sanitize_file_name(".."), "attachment.bin");
        assert_eq!(sanitize_file_name("invoice_\u{202E}gpj.exe"), "invoice_gpj.exe");
    }

    #[test]
    fn validates_magic_bytes_8mb_limit_and_4096_decompression_bomb_before_decoding() {
        // Reject fake extension / invalid magic bytes
        assert!(validate_image_attachment(b"not a real png file at all").is_err());

        // Valid 1x1 PNG header works without pulling in the `image` crate
        let tiny_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
            0x00, 0x00, 0x00, 0x01, // width = 1
            0x00, 0x00, 0x00, 0x01, // height = 1
            0x08, 0x06, 0x00, 0x00, 0x00, // bit depth, RGBA, etc.
            0x1F, 0x15, 0xC4, 0x89, // CRC32
        ];
        let (w, h, fmt) = validate_image_attachment(&tiny_png).unwrap();
        assert_eq!((w, h, fmt), (1, 1, EkipImageFormat::Png));

        // Synthesize a minimal PNG IHDR claiming 8192x8192 pixels (decompression bomb) in tiny payload
        let mut bomb_png = tiny_png.clone();
        // PNG IHDR starts at byte 8 (4 len + 4 "IHDR" + 4 width BE + 4 height BE -> width at 16..20, height at 20..24)
        bomb_png[16..20].copy_from_slice(&8192u32.to_be_bytes());
        bomb_png[20..24].copy_from_slice(&8192u32.to_be_bytes());
        // Update PNG IHDR CRC32 over bytes 12..29 so header parsing succeeds and dimension guard triggers
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in &bomb_png[12..29] {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        bomb_png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        let err = validate_image_attachment(&bomb_png).unwrap_err();
        assert!(
            err.to_string().contains("4096x4096"),
            "unexpected image error: {err}"
        );

        // > 8 MB size cap rejected immediately
        let mut huge = tiny_png;
        huge.resize((MAX_IMAGE_BYTES as usize) + 1, 0);
        assert!(validate_image_attachment(&huge).unwrap_err().to_string().contains("8 MB"));
    }

    #[test]
    fn cache_evicts_oldest_and_wipes_on_clear() {
        let mut cache = AttachmentCache::new(100);
        let mk = |id: u64, sz: usize| {
            (
                AttachmentInfo {
                    transfer_id: id,
                    file_name: format!("f{id}.bin"),
                    mime_type: "application/octet-stream".into(),
                    size_bytes: sz as u64,
                    kind: AttachmentKind::File,
                },
                Bytes::from(vec![1u8; sz]),
            )
        };
        let (i1, b1) = mk(1, 60);
        let (i2, b2) = mk(2, 60);
        assert!(cache.insert(i1, b1));
        assert!(cache.insert(i2, b2));
        assert!(cache.get(1).is_none());
        assert!(cache.get(2).is_some());
        assert_eq!(cache.total_bytes(), 60);
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }

    #[tokio::test]
    async fn receiver_rejects_trailing_bytes_read_error_and_non_eof_stall() {
        let ep_tx = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![b"ekip-ft-eof".to_vec()])
            .bind()
            .await
            .unwrap();
        let ep_rx = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![b"ekip-ft-eof".to_vec()])
            .bind()
            .await
            .unwrap();

        let mut addr_rx = ep_rx.addr();
        for sock in ep_rx.bound_sockets() {
            addr_rx = addr_rx.with_ip_addr(sock);
        }

        let accept_task = tokio::spawn({
            let ep_rx = ep_rx.clone();
            async move { ep_rx.accept().await.unwrap().await.unwrap() }
        });
        let conn_tx = ep_tx.connect(addr_rx, b"ekip-ft-eof").await.unwrap();
        let conn_rx = accept_task.await.unwrap();

        let crypto = RoomSessionCrypto::generate_new([0x99u8; 32], None).unwrap();
        let payload = b"hello-eof-test";
        let header = FileStreamHeader {
            transfer_id: 7,
            key_epoch: crypto.epoch(),
            sender_id: 2,
            sender_node_id: "node2".into(),
            sender_name: "Alice".into(),
            file_name: "note.txt".into(),
            mime_type: "text/plain".into(),
            size_bytes: payload.len() as u64,
            kind: WireAttachmentKind::File,
            sent_at_unix_ms: 1,
        };

        async fn write_body(
            send: &mut SendStream,
            crypto: &RoomSessionCrypto,
            header: &FileStreamHeader,
            payload: &[u8],
            tf_nonce: [u8; 16],
        ) {
            let hdr_bytes = postcard::to_allocvec(header).unwrap();
            let hdr_nonce = random_bytes_16().unwrap();
            let sealed_hdr = crypto.seal_file_chunk(&hdr_nonce, u64::MAX, &hdr_bytes).unwrap();
            let mut prefix = [0u8; 38];
            prefix[0..2].copy_from_slice(&crypto.epoch().to_be_bytes());
            prefix[2..18].copy_from_slice(&hdr_nonce);
            prefix[18..34].copy_from_slice(&tf_nonce);
            prefix[34..38].copy_from_slice(&(sealed_hdr.len() as u32).to_be_bytes());
            send.write_all(&prefix).await.unwrap();
            send.write_all(&sealed_hdr).await.unwrap();
            let sealed_chunk = crypto.seal_file_chunk(&tf_nonce, 0, payload).unwrap();
            send.write_all(&(sealed_chunk.len() as u32).to_be_bytes())
                .await
                .unwrap();
            send.write_all(&sealed_chunk).await.unwrap();
        }

        // 1. Trailing byte after declared size_bytes must be rejected.
        let mut s1 = conn_tx.open_uni().await.unwrap();
        write_body(&mut s1, &crypto, &header, payload, random_bytes_16().unwrap()).await;
        s1.write_all(&[0xEE]).await.unwrap();
        s1.finish().unwrap();
        let mut r1 = conn_rx.accept_uni().await.unwrap();
        let (h1, n1) = read_encrypted_file_header(&mut r1, &crypto).await.unwrap();
        let e1 = read_encrypted_file_payload_streaming(&mut r1, &crypto, &h1, &n1, |_| {})
            .await
            .unwrap_err();
        assert!(e1.to_string().contains("exceeded declared size"), "got: {e1}");

        // 2. Stream reset (read error) before clean FIN must be rejected.
        let mut s2 = conn_tx.open_uni().await.unwrap();
        write_body(&mut s2, &crypto, &header, payload, random_bytes_16().unwrap()).await;
        let mut r2 = conn_rx.accept_uni().await.unwrap();
        let (h2, n2) = read_encrypted_file_header(&mut r2, &crypto).await.unwrap();
        let rx_task = tokio::spawn({
            let crypto = crypto.clone();
            async move {
                read_encrypted_file_payload_streaming(&mut r2, &crypto, &h2, &n2, |_| {}).await
            }
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        let _ = s2.reset(1u32.into());
        let e2 = rx_task.await.unwrap().unwrap_err();
        assert!(e2.to_string().contains("read error waiting for EOF"), "got: {e2}");

        // 3. Held-open stream (missing finish()) must time out and fail instead of succeeding.
        let mut s3 = conn_tx.open_uni().await.unwrap();
        write_body(&mut s3, &crypto, &header, payload, random_bytes_16().unwrap()).await;
        let mut r3 = conn_rx.accept_uni().await.unwrap();
        let (h3, n3) = read_encrypted_file_header(&mut r3, &crypto).await.unwrap();
        let e3 = read_encrypted_file_payload_streaming(&mut r3, &crypto, &h3, &n3, |_| {})
            .await
            .unwrap_err();
        assert!(e3.to_string().contains("timed out waiting for attachment stream EOF"), "got: {e3}");
        drop(s3);

        // 4. Clean finish() succeeds.
        let mut s4 = conn_tx.open_uni().await.unwrap();
        write_encrypted_file_stream_chunked(&mut s4, &crypto, &header, payload, |_| {})
            .await
            .unwrap();
        let mut r4 = conn_rx.accept_uni().await.unwrap();
        let (h4, n4) = read_encrypted_file_header(&mut r4, &crypto).await.unwrap();
        let got = read_encrypted_file_payload_streaming(&mut r4, &crypto, &h4, &n4, |_| {})
            .await
            .unwrap();
        assert_eq!(got, payload);

        ep_tx.close().await;
        ep_rx.close().await;
    }
}
