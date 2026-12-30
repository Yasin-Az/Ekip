# Security Policy & Architecture

Ekip (`v2.0.2`) is a serverless peer-to-host voice and text chat application for **Windows** and **Android** built as a Cargo workspace separating the platform-agnostic core engine (`crates/ekip-core`) from the Windows desktop shell (`crates/ekip-desktop`) and the Android UniFFI bridge (`crates/ekip-android` + `android/`). This document summarizes the implemented security architecture (`Protocol v7`), security hardening improvements, explicit non-goals, local secret handling, update verification, and how to report vulnerabilities.

---

## Threat Model & Defenses

- **Post-Quantum Transport & Session Confidentiality:** All peer connections run over `iroh` QUIC (TLS 1.3), layered with an always-on ephemeral **Hybrid `X25519` + `ML-KEM-768` (FIPS 203)** + `HKDF-SHA256` link handshake (`PROTOCOL_VERSION = 7`) and per-session `ChaCha20-Poly1305` room keys (`media-voice`, `media-chat`, and `media-file` subkeys derived via `HKDF-SHA256`). Initial binary handshake frames (`HostHello`: 1234 bytes, `ClientHello`: 1138 bytes) carry only protocol version, ephemeral public keys/ciphertext, and 16-byte nonces with no plaintext application or cipher identifiers. The first 2 version bytes are checked before reading the remaining payload so older protocol peers fail fast without hanging.
- **Continuous Forward Secrecy & Voice Replay Protection:** Active rooms automatically rotate the room master key, session salt, and Safety Code every 10 minutes (retaining the prior voice epoch only for a 5-second TTL), while Kick/Ban immediately drops the previous voice epoch with zero grace window and cancels the kicked peer's media handlers and any in-flight file uploads before the 120 ms close delay. If a peer's control queue is congested during critical `SessionRekey` delivery, the host disconnects that stalled peer so it cleanly reconnects with fresh keys. Incoming voice datagrams pass through a per-`(sender_id, epoch)` 128-bit sliding replay filter that prunes entries on peer disconnect. File transfers generate fresh 16-byte CSPRNG `hdr_nonce` and `transfer_nonce` values per transfer so chunk nonces never depend on sender-chosen `transfer_id`s.
- **MITM Detection (Safety Code):** Each session deterministically derives a 19-character Safety Code from the active epoch, room master key, optional 256-bit Room Key (PSK), host `EndpointId`, and session salt. Comparing codes out-of-band across peers detects man-in-the-middle substitution.
- **256-Bit Out-of-Band Room Key (PSK), Host Key Confirmation & Rate Limiting:** Instead of weak human-chosen passwords, Room Key mode generates a uniform 256-bit CSPRNG key (`ekipk1:...`, 50 chars). The key is **never transmitted over the network** (including during join, rekey, or Host Migration). Peers prove possession via a keyed `BLAKE3` challenge-response proof (`ekip-v5-auth-proof`) bound to both host and client `EndpointId`s, and the host returns a keyed `BLAKE3` confirmation tag (`ekip-v7-host-psk-confirm`) inside `JoinAccept` verified in constant time by the client (`blake3::Hash` equality delegates to `constant_time_eq`). Clients supplying a `room_psk` fail closed if the host does not require one. Failed join attempts trigger per-peer exponential backoff (with a hard cap on tracked peers) plus global pre-auth/knock token-bucket rate limits; incoming chat uses a sliding-window rate limiter (5 messages / 3 seconds).
- **Protocol-Level Join Approval:** In **Host Approval** mode (default) — or when combined atomically with a Room Key — pending peers remain isolated before room-key distribution and receive zero chat history, messages, or voice frames until the host explicitly accepts them. Verified Room Key peers requiring approval are **not** persisted to `trusted_peers` until the host explicitly chooses **Accept & Trust**.
- **Traffic Analysis & IP Privacy Controls (`Protocol v7`):**
  - **Encrypted Inner Voice Framing & Traffic Masking:** Non-routing voice flags (`END_OF_TALKSPURT`, `DUMMY`) and exact Opus frame lengths are encrypted inside the `ChaCha20-Poly1305` plaintext rather than exposed in the outer AAD header. When optional **Traffic Masking** is enabled, Opus is locked to CBR, outgoing voice packets are padded to fixed bitrate-preset buckets (136 B for `Balanced`, 200 B for `High`, 280 B for `Studio`), and encrypted dummy cover packets are emitted at 50 Hz during silence/mute without doubling on `END_OF_TALKSPURT` ticks.
  - **Chat Length Padding:** Encrypted chat messages are length-prefixed and padded to 256-byte multiples before sealing so short vs. medium message lengths are masked on the wire.
  - **Hide IP (Relay-Only) & Custom Relay Isolation:** When enabled, direct IP/UDP transports and portmapping are disabled on the `iroh` endpoint and direct addresses are omitted from control messages, routing all traffic through the configured relay server. Setting a custom relay URL also clears public `n0` DNS/Pkarr address lookup so custom relay metadata is not published to `dns.iroh.link`.
- **AEAD-Bound Whisper Routing Isolation:** Private Whisper voice datagrams carry `target_peer_id` and `FLAG_WHISPER` inside the authenticated 11-byte AEAD associated-data (AAD) header. Tampering with routing metadata fails `ChaCha20-Poly1305` verification, and the host SFU enforces sender identity and forwards Whisper packets exclusively to the target peer.
- **On-Demand Microphone Capture:** The microphone capture stream remains closed outside active rooms unless the user opens the live mic meter or runs the microphone loopback test in Settings, and closes automatically when minimizing to tray or leaving a room.
- **Bounded File Transfers & Safe Image Decoding:** Concurrent file uploads are capped globally and per peer (with a per-peer cooldown), relayed via zero-copy `Bytes` with stream-open and per-write timeouts, and validated for strict EOF termination on incoming streams. `RoomState::chat_owners` is bounded with FIFO eviction and only records uploads after validation succeeds. Image attachments are capped at 8 MiB; `crates/ekip-core/src/protocol/file_transfer.rs` validates magic bytes (`PNG`, `JPEG`, `WebP`) and header dimensions (`<= 4096×4096`) in pure Rust before `ekip-desktop` decodes textures on bounded background worker threads with explicit `image::Limits` (`80 MiB` max allocation).
- **Screen-Share Privacy & Sanitization:** The in-room **Copy Key** button never renders any characters of the 256-bit Room Key on screen, and `EkipID` QR codes encode only `ekip1:...` by default. Both Windows Desktop and Android offer an explicit opt-in **`Include Room Key (Sensitive)`** toggle (unchecked by default, with a warning against streaming, and automatically reset when the modal closes) that encodes `ekip1:<endpoint_and_optional_relay>#ekipk1:<key>` strictly for in-person/private scanning. Clickable chat URLs are strictly restricted to sanitized `http://` and `https://` schemes enforced inside the Win32 `ShellExecuteW` helper without shell interpolation and in Android's `SafeUrlValidator`. Network control frames enforce strict length limits before allocation, and dangerous bidirectional-override and invisible control characters are stripped from usernames, filenames, and chat text while preserving Persian/RTL display.

### Android Client (`android/` & `crates/ekip-android`)

- **Android Keystore Secret Storage:** `KeystoreSecretStore` implements `ekip_core::secrets::SecretStore` via `AndroidKeyStore` (`AES/GCM/NoPadding`, 256-bit non-exportable key, hardware-backed via TEE/StrongBox where supported by the device), storing only Base64-encoded IV + ciphertext in private `SharedPreferences`. Plaintext identity keys and remembered Room Keys are never written to disk, `joinRoomKey` is kept in RAM only (excluded from Android `savedInstanceState`), and UniFFI immediately wraps returned secrets in `Zeroizing<String>` on the Rust side.
- **On-Demand Permissions:** `RECORD_AUDIO` and the Android 14+ `FOREGROUND_SERVICE_MICROPHONE` call service are active only while inside a room or running the Settings Mic Test, and release immediately upon leaving or closing Settings. `CAMERA` is requested lazily only when the user taps **Scan QR** (pure open-source CameraX + ZXing; no Play Services / ML Kit).
- **Disk-Backed Bounded Attachment Cache & Off-Thread Image Decoding:** Completed session attachments are stored in an ephemeral app-private cache (`cacheDir/ekip_session_att`, capped at 150 MiB with FIFO/LRU eviction and wiped on init, disconnect, and shutdown) rather than held as raw `ByteArray`s in UI state. Incoming chat images are decoded off the main thread (`Dispatchers.Default`) using `inJustDecodeBounds = true` first, rejecting dimensions above `4096×4096`, downsampling via `inSampleSize` for thumbnails, and storing decoded bitmaps in a bounded `LruCache` (max 24 entries).
- **Release Integrity & Signing Hygiene:** Release builds keep `com.sun.jna.**` and `uniffi.**` via explicit ProGuard/R8 rules, support optional signing via environment variables (`EKIP_KEYSTORE_PATH`, `EKIP_KEYSTORE_PASSWORD`, `EKIP_KEY_ALIAS`, `EKIP_KEY_PASSWORD`), and exclude `*.jks`, `*.keystore`, and `keystore.properties` in `.gitignore`.

---

## Explicit Non-Goals

Ekip is built for small, trusted friend groups and explicitly does **not** defend against:

1. **Compromised Endpoints:** Malware, keyloggers, screen scrapers, or administrative attackers on a participant's PC or phone.
2. **Global Passive Adversaries & Timing Correlation:** While `Relay-Only` hides peer IPs from other room members and `Traffic Masking` hides speech/silence patterns, an ISP or relay operator can still observe connection timing and overall session duration (and direct P2P connections expose peer IP addresses when `Relay-Only` is off).
3. **Host Distrust in Star SFU Topology:** The room host forwards audio/chat/files and enforces lock, kick/ban, and approval policy. Do not join a room hosted by someone you do not trust.
4. **Asymmetric Split-Brain During Host Migration:** Severe partial-partition networks (where some peers can reach the old host or each other inconsistently) can temporarily split a migrating room until connectivity converges.

---

## Cryptographic Primitives

| Purpose | Algorithm / Mechanism | Crate / Notes |
| :--- | :--- | :--- |
| **Long-Term Identity** | `Ed25519` | `iroh::SecretKey` (persistent Room `EkipID` & peer identity) |
| **Post-Quantum Link Key Exchange** | Ephemeral `X25519` + `ML-KEM-768` (FIPS 203) + `HKDF-SHA256` | `ring` + `ml-kem` (`Protocol v7`, 64-byte hybrid IKM, full `BLAKE3` transcript binding) |
| **AEAD Encryption** | `ChaCha20-Poly1305` | `ring` (12-byte nonce, 16-byte tag, header AAD binding, encrypted inner voice header & 256-byte chat padding) |
| **Out-of-Band Room Key (PSK)** | 256-bit OS CSPRNG (`ekipk1:...`) | Never sent on the wire; mixed into `HKDF-SHA256` session subkeys & Safety Code |
| **Periodic Rekeying** | Automatic 10-minute epoch rotation | Rotates master key & salt silently while preserving `room_psk` (5 s prior-voice TTL; zero grace on kick/ban) |
| **Auth & Key Confirmation Proofs** | Keyed `BLAKE3` | `blake3` (constant-time `ekip-v5-auth-proof` from client & `ekip-v7-host-psk-confirm` from host in `JoinAccept`) |
| **CSPRNG** | OS CSPRNG (`SystemRandom`) | `ring` (fallible `Result` error propagation in `crypto.rs`, `auth.rs`, & `file_transfer.rs`) |
| **Nonce & Replay Guards** | Monotonic sequences, sliding bitmap & CSPRNG nonces | `LinkTx` `u64` & capture `audio_seq` `u32` (`checked_add`, no wrap); 128-bit per-`(sender_id, epoch)` voice replay filter; fresh 16-byte CSPRNG `transfer_nonce` per file transfer |
| **Memory Hygiene** | Explicit zero-on-drop | `zeroize` / `Zeroizing` / `SecretKey32` on ML-KEM/X25519 secrets, Room Keys, session keys, control payloads, and scratch buffers |

---

## Local Secret Storage

`ekip-core` never touches OS keyrings or the filesystem directly; each platform provides its own `ekip_core::secrets::SecretStore` implementation:

### Windows (`crates/ekip-desktop/src/secrets_win.rs`)
- **Primary Storage:** Uses Windows Credential Manager (DPAPI-backed via `keyring` `windows-native`) to store the persistent `Ed25519` identity key (`identity_secret_key`) and, only when **Remember Room Key** is enabled, the 256-bit Room Key (`remembered_room_key`).
- **DPAPI-Encrypted Fallback:** If Windows Credential Manager is unavailable or returns an error, Ekip logs a warning and atomically stores the identity key encrypted with Windows **DPAPI** (`CryptProtectData`, `CRYPTPROTECT_UI_FORBIDDEN`, current-user scope, prefixed with `EKIP-DPAPI-V1\n`) in `identity.key` inside the local app config directory. Any legacy plaintext `identity.key` from earlier versions is automatically migrated on read. Once Credential Manager is available and readback succeeds, `identity.key` is overwritten with zeros (best-effort on modern SSDs/NTFS) and deleted.
- **No Plaintext Room Keys on Disk:** Room Keys are never written to `config.toml` or any plaintext file; if Credential Manager is unavailable, they remain in memory only (`Zeroizing`) and are scrubbed on disconnect or exit.

### Android (`android/.../data/KeystoreSecretStore.kt`)
- **Primary Storage:** Uses `AndroidKeyStore` (`AES/GCM/NoPadding`, 256-bit non-exportable key, hardware-backed via TEE/StrongBox where supported by the device) to encrypt `identity_secret_key` and optional `remembered_room_key`, persisting only Base64-encoded IV + ciphertext in private `SharedPreferences`.
- **Backup & Transfer Exclusion:** `AndroidManifest.xml` sets `android:allowBackup="false"`, `android:fullBackupContent="false"`, and `android:dataExtractionRules="@xml/data_extraction_rules"`, explicitly excluding encrypted secret preferences from both cloud backups and Android 12+ device-to-device (D2D) transfers.

---

## Update Integrity

- In-app updates query `https://api.github.com/repos/Yasin-Az/Ekip/releases?per_page=10` over HTTPS (`rustls`) with capped streaming reads, pin `github.com`/`api.github.com` URLs strictly to `Yasin-Az/Ekip` (plus GitHub release asset CDN hosts), reject explicit non-443 ports and encoded dot segments (`%2e`), re-validate final binary and checksum response URLs, and validate `html_url` before opening in a browser.
- The updater ignores drafts, prereleases, and non-Windows releases (requiring an `Ekip.exe` asset) to remain compatible with multi-platform releases in the same repository.
- Before replacing the executable, the updater writes to a randomized `create_new` temporary file, checks for a valid Windows PE (`MZ`) header, and **fails closed** unless `SHA-256` verification succeeds against the release's `SHA256SUMS.txt` using `ring::digest::SHA256`.
- Release binaries are compiled directly with Cargo (`strip = "symbols"`, fat LTO) and are **never** wrapped with UPX or other runtime packers.

---

## Reporting a Vulnerability

If you discover a security vulnerability in Ekip, please **do not** open a public GitHub issue with exploit details.

Instead, report it privately through **GitHub Security Advisories**:
<https://github.com/Yasin-Az/Ekip/security/advisories/new>

Include the Ekip version, reproduction steps, and impact if known.