use std::collections::{HashMap, VecDeque};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};

use crate::net::events::{AttachmentInfo, AttachmentKind};
use crate::protocol::types::PeerId;

/// Hard maximum size per P2P attachment (50 MiB) enforced before allocation on both sender and receiver.
pub const MAX_FILE_TRANSFER_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum in-memory session cache for received/sent attachments (150 MiB), evicting oldest first.
pub const MAX_SESSION_CACHE_BYTES: usize = 150 * 1024 * 1024;
pub const MAX_FILE_HEADER_BYTES: usize = 4096;
pub const FILE_CHUNK_SIZE: usize = 64 * 1024;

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
    pub sender_id: PeerId,
    pub sender_node_id: String,
    pub sender_name: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub kind: WireAttachmentKind,
    pub sent_at_unix_ms: u64,
}

pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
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
        if lower.starts_with("image/") {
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
        "gif" => (AttachmentKind::Image, "image/gif".into()),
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

pub async fn write_file_stream_chunked<F>(
    send: &mut SendStream,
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
    if header.size_bytes == 0 || header.size_bytes > MAX_FILE_TRANSFER_BYTES {
        bail!(
            "file size {} exceeds 50 MB limit ({} bytes)",
            header.size_bytes,
            MAX_FILE_TRANSFER_BYTES
        );
    }

    let hdr_bytes = postcard::to_allocvec(header).context("serialize FileStreamHeader")?;
    if hdr_bytes.len() > MAX_FILE_HEADER_BYTES {
        bail!("FileStreamHeader too large: {} bytes", hdr_bytes.len());
    }

    send.write_all(&(hdr_bytes.len() as u32).to_be_bytes())
        .await
        .context("write file header length")?;
    send.write_all(&hdr_bytes)
        .await
        .context("write file header")?;

    let mut sent: u64 = 0;
    let mut last_reported: u64 = 0;
    on_progress(0);
    for chunk in payload.chunks(FILE_CHUNK_SIZE) {
        send.write_all(chunk)
            .await
            .context("write file payload chunk")?;
        sent += chunk.len() as u64;
        if sent - last_reported >= 256 * 1024 || sent == header.size_bytes {
            last_reported = sent;
            on_progress(sent);
        }
    }
    send.finish().context("finish file SendStream")?;
    Ok(())
}

pub async fn send_attachment_on_conn<F>(
    conn: &Connection,
    header: &FileStreamHeader,
    payload: &[u8],
    on_progress: F,
) -> Result<()>
where
    F: FnMut(u64),
{
    let mut send = conn.open_uni().await.context("open uni file stream")?;
    write_file_stream_chunked(&mut send, header, payload, on_progress).await
}

pub async fn send_attachment_bytes_on_conn(
    conn: &Connection,
    header: &FileStreamHeader,
    payload: Bytes,
) -> Result<()> {
    let mut send = conn.open_uni().await.context("open uni file stream")?;
    write_file_stream_chunked(&mut send, header, &payload, |_| {}).await
}

pub async fn read_file_header(recv: &mut RecvStream) -> Result<FileStreamHeader> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .context("read file header length")?;
    let hdr_len = u32::from_be_bytes(len_buf) as usize;
    if hdr_len == 0 || hdr_len > MAX_FILE_HEADER_BYTES {
        bail!("invalid file header length: {hdr_len} bytes");
    }
    let mut hdr_buf = vec![0u8; hdr_len];
    recv.read_exact(&mut hdr_buf)
        .await
        .context("read file header bytes")?;
    let mut header: FileStreamHeader =
        postcard::from_bytes(&hdr_buf).context("deserialize FileStreamHeader")?;
    if header.size_bytes == 0 || header.size_bytes > MAX_FILE_TRANSFER_BYTES {
        bail!(
            "rejected attachment '{}': {} bytes exceeds 50 MB limit",
            header.file_name,
            header.size_bytes
        );
    }
    header.file_name = sanitize_file_name(&header.file_name);
    Ok(header)
}

pub async fn read_file_payload_streaming<F>(
    recv: &mut RecvStream,
    size_bytes: u64,
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    F: FnMut(u64),
{
    if size_bytes == 0 || size_bytes > MAX_FILE_TRANSFER_BYTES {
        bail!(
            "attachment payload size {} exceeds 50 MB limit",
            size_bytes
        );
    }
    let target = size_bytes as usize;
    let mut out = Vec::with_capacity(target);
    let mut chunk = vec![0u8; FILE_CHUNK_SIZE];
    let mut last_reported: u64 = 0;

    while out.len() < target {
        let remaining = target - out.len();
        let max_read = remaining.min(chunk.len());
        match recv.read(&mut chunk[..max_read]).await? {
            Some(0) => continue,
            Some(n) => {
                out.extend_from_slice(&chunk[..n]);
                let now = out.len() as u64;
                if now - last_reported >= 256 * 1024 || now == size_bytes {
                    last_reported = now;
                    on_progress(now);
                }
            }
            None => {
                bail!(
                    "attachment stream truncated: got {} of {} bytes",
                    out.len(),
                    target
                );
            }
        }
    }

    // Ensure sender did not append bytes past declared size_bytes.
    let mut extra = [0u8; 1];
    if let Ok(Some(n)) = recv.read(&mut extra).await {
        if n > 0 {
            bail!("attachment stream exceeded declared size {size_bytes}");
        }
    }

    Ok(out)
}

#[derive(Debug, Clone)]
pub struct CachedAttachment {
    pub info: AttachmentInfo,
    pub bytes: Vec<u8>,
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

impl AttachmentCache {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            cap_bytes,
        }
    }

    pub fn insert(&mut self, info: AttachmentInfo, bytes: Vec<u8>) -> bool {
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

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_and_bad_chars() {
        assert_eq!(sanitize_file_name(r"C:\Users\alice\photo.png"), "photo.png");
        assert_eq!(sanitize_file_name("../../evil:?.exe"), "evil.exe");
        assert_eq!(sanitize_file_name(".."), "attachment.bin");
    }

    #[test]
    fn cache_evicts_oldest_when_cap_exceeded() {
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
                vec![1u8; sz],
            )
        };
        let (i1, b1) = mk(1, 60);
        let (i2, b2) = mk(2, 60);
        assert!(cache.insert(i1, b1));
        assert!(cache.insert(i2, b2));
        assert!(cache.get(1).is_none());
        assert!(cache.get(2).is_some());
        assert_eq!(cache.total_bytes(), 60);
    }
}
