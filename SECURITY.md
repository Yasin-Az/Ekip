# Security Policy & Architecture

Ekip is a serverless peer-to-host voice and text chat application for Windows designed for trusted small groups. This document summarizes the implemented security architecture, explicit non-goals, local secret handling, update verification, and how to report vulnerabilities.

---

## Threat Model & Defenses

- **Transport & Session Confidentiality:** All peer connections run over `iroh` QUIC (TLS 1.3), layered with an ephemeral `X25519` + `HKDF-SHA256` link handshake (`PROTOCOL_VERSION = 4`) and per-session `ChaCha20-Poly1305` room keys (`voice`, `chat`, and `file` subkeys derived via `HKDF-SHA256`). The 50-byte initial binary hello carries only `[protocol_version | eph_x25519_pub | nonce]` with no plaintext application or cipher identifiers.
- **MITM Detection (Safety Code):** Each session deterministically derives a 19-character Safety Code from the active epoch, room master key, host `EndpointId`, and session salt. Comparing codes out-of-band across peers detects man-in-the-middle substitution.
- **Room Password Authentication & Rate Limiting:** Password-protected rooms derive a 32-byte key with `Argon2id` (`m = 19 MiB, t = 2, p = 1`) and a random 16-byte salt, then verify a keyed `BLAKE3` challenge-response proof bound to both host and client `EndpointId`s using constant-time `blake3::Hash` equality. Failed join attempts trigger per-peer exponential backoff (temporary block starting at 120 seconds after 5 failed tries), and incoming chat uses a sliding-window rate limiter (5 messages / 3 seconds).
- **Protocol-Level Join Approval:** When approval is required (default for passwordless rooms), pending peers remain isolated before room-key distribution and receive zero chat history, messages, or voice frames until the host explicitly accepts them.
- **Kick / Ban Session Rekeying:** Kicking or banning a peer disconnects them and triggers `rekey_next_epoch()` on the host, rotating the room master key, session salt, and Safety Code so removed peers cannot decrypt subsequent frames (one prior voice epoch is retained transiently only for in-flight datagrams).
- **AEAD-Bound Whisper Routing Isolation:** Private Whisper voice datagrams carry `target_peer_id` and `FLAG_WHISPER` inside the authenticated 11-byte AEAD associated-data (AAD) header. Tampering with routing metadata fails `ChaCha20-Poly1305` verification, and the host SFU enforces sender identity and forwards Whisper packets exclusively to the target peer.
- **On-Demand Microphone Capture:** The microphone capture stream remains closed outside active rooms unless the user opens the live mic meter or runs the microphone loopback test in Settings.
- **Frame & Attachment Sanitization:** Network control frames enforce strict length limits before allocation. Image attachments are capped at 8 MiB, validated via magic bytes (`PNG`, `JPEG`, `WebP`), and checked for safe pixel dimensions (`<= 4096×4096`) before full decoding. Dangerous bidirectional-override and invisible control characters are stripped from usernames, filenames, and chat text while preserving Persian/RTL display.

---

## Explicit Non-Goals

Ekip is built for small, trusted friend groups and explicitly does **not** defend against:

1. **Compromised Endpoints:** Malware, keyloggers, screen scrapers, or administrative attackers on a participant's PC.
2. **IP / Connection Metadata Exposure:** Direct P2P QUIC connections expose peer IP addresses to other members; relayed connections traverse `iroh` relay servers (which cannot decrypt room payloads).
3. **Host Distrust in Star SFU Topology:** The room host forwards audio/chat/files and enforces lock, kick/ban, and approval policy. Do not join a room hosted by someone you do not trust.
4. **Asymmetric Split-Brain During Host Migration:** Severe partial-partition networks (where some peers can reach the old host or each other inconsistently) can temporarily split a migrating room until connectivity converges.

---

## Cryptographic Primitives

| Purpose | Algorithm / Mechanism | Crate / Notes |
| :--- | :--- | :--- |
| **Long-Term Identity** | `Ed25519` | `iroh::SecretKey` (persistent Room `EkipID` & peer identity) |
| **Link Key Exchange** | Ephemeral `X25519` + `HKDF-SHA256` | `ring` (`Protocol v4`, 50-byte binary hello) |
| **AEAD Encryption** | `ChaCha20-Poly1305` | `ring` (12-byte nonce, 16-byte tag, header AAD binding) |
| **Password KDF** | `Argon2id` (`m = 19 MiB, t = 2, p = 1`) | `argon2` (16-byte random salt, `Zeroizing<[u8; 32]>` output) |
| **Auth Challenge Proof** | Keyed `BLAKE3` | `blake3` (constant-time `blake3::Hash` equality) |
| **CSPRNG** | OS CSPRNG (`SystemRandom`) | `ring` (fallible `Result` error propagation in `crypto.rs` & `file_transfer.rs`) |
| **Nonce / Replay Guards** | Monotonic sequences (`checked_add`) | `LinkTx` `u64` sequence; capture `audio_seq` `u32` stops at `u32::MAX` without wrapping and resets only on session disconnect |
| **Memory Hygiene** | Explicit zero-on-drop | `zeroize` / `Zeroizing` on keys, control payloads, scratch buffers, and key hex buffers |

---

## Local Secret Storage

- **Primary Storage:** Windows Credential Manager (DPAPI-backed via `keyring` `windows-native`) stores the persistent `Ed25519` identity key (`identity_secret_key`) and, only when **Remember password** is enabled, the room password (`remembered_room_password`).
- **Fallback:** If Windows Credential Manager is unavailable or returns an error, Ekip stores the identity key in `identity.key` next to `config.toml` inside the local app config directory.
- **No Plaintext Passwords in Config:** Room passwords are never written to `config.toml`.

---

## Update Integrity

- In-app updates query `https://api.github.com/repos/Yasin-Az/Ekip/releases?per_page=10` over HTTPS (`rustls`) and restrict downloads/redirects to GitHub release hosts (`github.com`, `api.github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`, `github-releases.githubusercontent.com`).
- Before replacing the executable, the updater checks for a valid Windows PE (`MZ`) header and verifies the `SHA-256` digest against the release's `SHA256SUMS.txt` (when provided) using `ring::digest::SHA256`.
- Release binaries are compiled directly with Cargo (`strip = "symbols"`, fat LTO) and are **never** wrapped with UPX or other runtime packers.

---

## Reporting a Vulnerability

If you discover a security vulnerability in Ekip, please **do not** open a public GitHub issue with exploit details.

Instead, report it privately through **GitHub Security Advisories**:
<https://github.com/Yasin-Az/Ekip/security/advisories/new>

Include the Ekip version, reproduction steps, and impact if known.
