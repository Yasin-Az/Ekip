# Security Policy & Architecture

Ekip is a serverless peer-to-host voice and text chat application for Windows built as a Cargo workspace separating the platform-agnostic core engine (`crates/ekip-core`) from the Windows desktop shell (`crates/ekip-desktop`). This document summarizes the implemented security architecture (`Protocol v6`), explicit non-goals, local secret handling, update verification, and how to report vulnerabilities.

---

## Threat Model & Defenses

- **Post-Quantum Transport & Session Confidentiality:** All peer connections run over `iroh` QUIC (TLS 1.3), layered with an always-on ephemeral **Hybrid `X25519` + `ML-KEM-768` (FIPS 203)** + `HKDF-SHA256` link handshake (`PROTOCOL_VERSION = 6`) and per-session `ChaCha20-Poly1305` room keys (`media-voice`, `media-chat`, and `media-file` subkeys derived via `HKDF-SHA256`). Initial binary handshake frames (`HostHello`: 1234 bytes, `ClientHello`: 1138 bytes) carry only protocol version, ephemeral public keys/ciphertext, and 16-byte nonces with no plaintext application or cipher identifiers. The first 2 version bytes are checked before reading the remaining payload so older protocol peers fail fast without hanging.
- **Continuous Forward Secrecy (Automatic Session Rekeying):** Active rooms automatically rotate the room master key, session salt, and Safety Code via `rekey_next_epoch()` every 10 minutes (as well as immediately on Kick/Ban), preserving the local 256-bit Room Key (if set) and retaining only one prior voice epoch transiently for in-flight datagrams.
- **MITM Detection (Safety Code):** Each session deterministically derives a 19-character Safety Code from the active epoch, room master key, optional 256-bit Room Key (PSK), host `EndpointId`, and session salt. Comparing codes out-of-band across peers detects man-in-the-middle substitution.
- **256-Bit Out-of-Band Room Key (PSK) & Rate Limiting:** Instead of weak human-chosen passwords, Room Key mode generates a uniform 256-bit CSPRNG key (`ekipk1:...`, 50 chars). The key is **never transmitted over the network** (including during join, rekey, or Host Migration). Peers prove possession via a keyed `BLAKE3` challenge-response proof (`ekip-v5-auth-proof`) bound to both host and client `EndpointId`s using constant-time `blake3::Hash` equality, and mix the 256-bit PSK directly into `RoomSessionCrypto` key derivation alongside the room master key. Failed join attempts trigger per-peer exponential backoff (temporary block starting at 120 seconds after 5 failed tries), and incoming chat uses a sliding-window rate limiter (5 messages / 3 seconds).
- **Protocol-Level Join Approval:** In **Host Approval** mode (default) — or when combined with a Room Key — pending peers remain isolated before room-key distribution and receive zero chat history, messages, or voice frames until the host explicitly accepts them.
- **Traffic Analysis & IP Privacy Controls (`Protocol v6`):**
  - **Encrypted Inner Voice Framing & Traffic Masking:** Non-routing voice flags (`END_OF_TALKSPURT`, `DUMMY`) and exact Opus frame lengths are encrypted inside the `ChaCha20-Poly1305` plaintext rather than exposed in the outer AAD header. When optional **Traffic Masking** is enabled, Opus is locked to CBR, outgoing voice packets are padded to fixed bitrate-preset buckets, and encrypted dummy cover packets are emitted at 50 Hz during silence or mute.
  - **Chat Length Padding:** Encrypted chat messages are length-prefixed and padded to 256-byte multiples before sealing so short vs. medium message lengths are masked on the wire.
  - **Hide IP (Relay-Only):** When enabled, direct IP/UDP transports and portmapping are disabled on the `iroh` endpoint and direct addresses are omitted from control messages, routing all traffic through the configured relay server so peer IPs are not exposed to the Host or other members.
- **AEAD-Bound Whisper Routing Isolation:** Private Whisper voice datagrams carry `target_peer_id` and `FLAG_WHISPER` inside the authenticated 11-byte AEAD associated-data (AAD) header. Tampering with routing metadata fails `ChaCha20-Poly1305` verification, and the host SFU enforces sender identity and forwards Whisper packets exclusively to the target peer.
- **On-Demand Microphone Capture:** The microphone capture stream remains closed outside active rooms unless the user opens the live mic meter or runs the microphone loopback test in Settings.
- **Image Header Validation Without Pixel Decoding in Core:** `crates/ekip-core/src/protocol/file_transfer.rs` validates magic bytes (`PNG`, `JPEG`, `WebP`) and parses header dimensions (`<= 4096×4096`) in pure Rust with zero dependency on the `image` crate before `ekip-desktop` decodes textures.
- **Screen-Share Privacy & Sanitization:** The in-room **Copy Key** button never renders any characters of the 256-bit Room Key on screen, and `EkipID` QR codes encode only `ekip1:...` (never embedding the out-of-band Room Key). Clickable chat URLs are strictly restricted to sanitized `http://` and `https://` schemes launched via Win32 `ShellExecuteW` without shell interpolation. Network control frames enforce strict length limits before allocation. Image attachments are capped at 8 MiB, validated via magic bytes (`PNG`, `JPEG`, `WebP`), and checked for safe pixel dimensions (`<= 4096×4096`) before full decoding. Dangerous bidirectional-override and invisible control characters are stripped from usernames, filenames, and chat text while preserving Persian/RTL display.

---

## Explicit Non-Goals

Ekip is built for small, trusted friend groups and explicitly does **not** defend against:

1. **Compromised Endpoints:** Malware, keyloggers, screen scrapers, or administrative attackers on a participant's PC.
2. **Global Passive Adversaries & Timing Correlation:** While `Relay-Only` hides peer IPs from other room members and `Traffic Masking` hides speech/silence patterns, an ISP or relay operator can still observe connection timing and overall session duration (and direct P2P connections expose peer IP addresses when `Relay-Only` is off).
3. **Host Distrust in Star SFU Topology:** The room host forwards audio/chat/files and enforces lock, kick/ban, and approval policy. Do not join a room hosted by someone you do not trust.
4. **Asymmetric Split-Brain During Host Migration:** Severe partial-partition networks (where some peers can reach the old host or each other inconsistently) can temporarily split a migrating room until connectivity converges.

---

## Cryptographic Primitives

| Purpose | Algorithm / Mechanism | Crate / Notes |
| :--- | :--- | :--- |
| **Long-Term Identity** | `Ed25519` | `iroh::SecretKey` (persistent Room `EkipID` & peer identity) |
| **Post-Quantum Link Key Exchange** | Ephemeral `X25519` + `ML-KEM-768` (FIPS 203) + `HKDF-SHA256` | `ring` + `ml-kem` (`Protocol v6`, 64-byte hybrid IKM, full `BLAKE3` transcript binding) |
| **AEAD Encryption** | `ChaCha20-Poly1305` | `ring` (12-byte nonce, 16-byte tag, header AAD binding, encrypted inner voice header & 256-byte chat padding) |
| **Out-of-Band Room Key (PSK)** | 256-bit OS CSPRNG (`ekipk1:...`) | Never sent on the wire; mixed into `HKDF-SHA256` session subkeys & Safety Code |
| **Periodic Rekeying** | Automatic 10-minute epoch rotation | `rekey_next_epoch()` rotates master key & salt silently while preserving `room_psk` |
| **Auth Challenge Proof** | Keyed `BLAKE3` | `blake3` (constant-time `blake3::Hash` equality) |
| **CSPRNG** | OS CSPRNG (`SystemRandom`) | `ring` (fallible `Result` error propagation in `crypto.rs`, `auth.rs`, & `file_transfer.rs`) |
| **Nonce / Replay Guards** | Monotonic sequences (`checked_add`) | `LinkTx` `u64` sequence; capture `audio_seq` `u32` stops at `u32::MAX` without wrapping and resets only on session disconnect |
| **Memory Hygiene** | Explicit zero-on-drop | `zeroize` / `Zeroizing` on ML-KEM/X25519 secrets, Room Keys, session keys, control payloads, and scratch buffers |

---

## Local Secret Storage

- **Primary Storage (`crates/ekip-desktop/src/secrets_win.rs`):** Implements `ekip_core::secrets::SecretStore` using Windows Credential Manager (DPAPI-backed via `keyring` `windows-native`) to store the persistent `Ed25519` identity key (`identity_secret_key`) and, only when **Remember Room Key** is enabled, the 256-bit Room Key (`remembered_room_key`). `ekip-core` itself never touches OS keyrings or the filesystem.
- **Fallback:** If Windows Credential Manager is unavailable or returns an error, Ekip stores the identity key in `identity.key` next to `config.toml` inside the local app config directory.
- **No Plaintext Room Keys on Disk:** Room Keys are never written to `config.toml` or any plaintext file; if Credential Manager is unavailable, they remain in memory only (`Zeroizing`) and are scrubbed on disconnect or exit.

---

## Update Integrity

- In-app updates query `https://api.github.com/repos/Yasin-Az/Ekip/releases?per_page=10` over HTTPS (`rustls`) and restrict downloads/redirects to GitHub release hosts (`github.com`, `api.github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`, `github-releases.githubusercontent.com`).
- The updater ignores drafts, prereleases, and non-Windows releases (requiring an `Ekip.exe` asset) to remain compatible with future multi-platform releases in the same repository.
- Before replacing the executable, the updater checks for a valid Windows PE (`MZ`) header and verifies the `SHA-256` digest against the release's `SHA256SUMS.txt` (when provided) using `ring::digest::SHA256`.
- Release binaries are compiled directly with Cargo (`strip = "symbols"`, fat LTO) and are **never** wrapped with UPX or other runtime packers.

---

## Reporting a Vulnerability

If you discover a security vulnerability in Ekip, please **do not** open a public GitHub issue with exploit details.

Instead, report it privately through **GitHub Security Advisories**:
<https://github.com/Yasin-Az/Ekip/security/advisories/new>

Include the Ekip version, reproduction steps, and impact if known.