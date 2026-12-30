# Ekip

![Release](https://img.shields.io/github/v/release/Yasin-Az/Ekip?style=flat-square)
![CI](https://img.shields.io/github/actions/workflow/status/Yasin-Az/Ekip/ci.yml?branch=master&style=flat-square&label=CI)
![License](https://img.shields.io/github/license/Yasin-Az/Ekip?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Windows%20%26%20Android-blue?style=flat-square)
![Built with](https://img.shields.io/badge/built%20with-Rust%20%26%20Kotlin-orange?style=flat-square)

A lightweight, serverless P2P voice & text chat app for **Windows** and **Android** — built to be fast, private, and completely account-free.

I built Ekip because most voice apps require accounts and central servers, sit heavy in RAM while gaming, or get cluttered with features nobody in a small group actually needs. Run a single portable `Ekip.exe` on Windows or install `Ekip-v2.0.2-arm64.apk` on Android, start a room, share your `EkipID` (or QR code), and talk across platforms over `Protocol v7`. No accounts, no cloud database, no setup.

---

## Core Features

### Voice & Spatial Audio Engine
- **48 kHz Opus + In-Band FEC + RNNoise Pipeline:** Low-latency voice engine with **Opus In-Band FEC** (recovers dropped packets from the next frame on unstable connections), DTX in standard mode, an 80 Hz high-pass filter, persistent RNNoise (`nnnoiseless`) denoising, per-sample smooth AGC (up to `+20 dB`), soft `-1 dBFS` limiting, and adaptive per-peer jitter buffers.
- **Quiet Mic Boost (Raw Mode):** Built for low-output headsets and quiet microphones. One toggle bypasses noise suppression, AGC, and the voice gate (forcing Always Open) while unlocking smooth amplification up to `+30 dB` (~3160%) with a safety limiter intact. Multi-channel capture also auto-compensates single-active-channel stereo mics to avoid `-6 dB` downmix loss.
- **Push-to-Whisper (Private In-Room Voice):** Hold a hotkey or click-and-hold a peer in the sidebar to talk privately to one person inside a group room. Whisper targets are authenticated inside the AEAD voice header, routed strictly to the recipient, and smoothly duck background room audio (~15 ms attack / ~200 ms release).
- **Spatial Audio (2D Stereo Positioning):** Deterministic left-to-right seating across room members (`Off`, `Natural`, `Wide`) using center-matched equal-power panning, smooth pan slewing, and subtle fractional Interaural Time Delay (ITD).
- **Per-Peer RX Voice Enhancement:** Listener-side cleanup toggle for any individual peer with a noisy or muddy mic. Lazily allocates a dedicated RNNoise denoiser, 90 Hz Butterworth HPF, +3.5 dB 3 kHz presence EQ, and auto-leveler only while active — zero overhead when off.
- **On-Demand Microphone Capture:** The microphone device stays completely closed on the Login screen and releases automatically when you leave a room (opening only while inside a room or running Mic Test in Settings).

### Post-Quantum Privacy & End-to-End Encryption (`Protocol v7`)
- **Always-On Hybrid Post-Quantum Handshake:** Every peer connection uses an ephemeral **X25519 + ML-KEM-768 (FIPS 203)** hybrid key exchange + `HKDF-SHA256` transcript-bound link keys, with `ChaCha20-Poly1305` AEAD and domain-separated session keys (`media-voice`, `media-chat`, `media-file`).
- **Two Clean Access Modes (No Weak Passwords):**
  - **Host Approval (Default):** Joining peers wait outside with zero encryption keys, chat history, or audio until the host explicitly accepts them.
  - **256-Bit Out-of-Band Room Key (PSK) (`ekipk1:...`):** Generated purely from the OS CSPRNG and **never transmitted over the network**. Mixed WireGuard-style into session key derivation and Safety Codes alongside `X25519 + ML-KEM-768`, with explicit Host-to-Client key confirmation in `JoinAccept`, fail-closed downgrade prevention on the client, and a privacy-preserving **`Copy Key`** button in the room header that never exposes key text on screen.
- **Continuous Forward Secrecy & Replay Protection:** Active rooms automatically rotate session keys every 10 minutes (with a 5-second prior-voice grace TTL; kick/ban drops the previous voice epoch immediately). Incoming voice datagrams enforce a 128-bit sliding replay window (pruned on peer disconnect), and file transfers use fresh random 16-byte per-transfer nonces with strict EOF validation and stream-open/write timeouts.
- **Traffic Masking & IP Privacy (Optional):**
  - **Traffic Masking (Constant-Rate):** Locks Opus to CBR, pads voice payloads to fixed buckets, emits encrypted dummy cover packets at 50 Hz during silence/mute, and hides talkspurt/dummy flags inside the encrypted payload. Chat messages are always padded to 256-byte multiples.
  - **Hide IP (Relay-Only):** Disables direct IP/UDP transports and strips direct addresses from control frames so your IP is hidden from the Host and peers.
- **Session Safety Code & Live Security Badge:** Every room displays a verifiable Safety Code alongside a **`PQ`** or **`PQ+PSK`** indicator in the chat header to verify session integrity out-of-band.
- **Room Controls & Memory Hygiene:** Constant-time `BLAKE3` auth verification with rate limiting, **Lock** and **Kick/Ban** with instant session rekeying (and immediate cancellation of in-flight uploads), fallible OS CSPRNG handling, monotonic voice nonce overflow guards, and `zeroize` scrubbing on disconnect or exit.

> For the complete cryptographic design, key lifecycle, local storage model, and threat boundaries, see [**SECURITY.md**](SECURITY.md).

### Reliability & Everyday UX
- **Automatic Host Migration:** If the host leaves or drops offline, the oldest remaining peer deterministically takes over as host, room locks, ban lists, and local Room Keys persist seamlessly, peers reconnect automatically in the background, and the `EkipID` updates for new invites.
- **Streamlined Ephemeral Rooms:** No unnecessary room names — just pick your display name, choose an access mode, and share your `EkipID` (or scannable QR code). Brief drops preserve chat history and auto-reconnect with exponential backoff.
- **Desktop Polish & Persian/RTL Support:** Custom taskbar-friendly borderless window, `Segoe UI Semibold` typography, crisp vector icons, 4 themes (`Nordic Frost`, `Midnight Violet`, `Pure Black`, `Daylight`), drag-and-drop / `Ctrl+V` encrypted image & file sharing, safe clickable `http(s)://` links in chat, non-intrusive taskbar flash alerts for background messages/knocks, and cached Persian/RTL text shaping.
- **Verified In-App Updates:** Built-in **Check for Updates** backed by GitHub Releases with **fail-closed `SHA-256` verification** against `SHA256SUMS.txt`, atomic self-replacement on Windows, repo-pinned URLs, and monorepo-aware release filtering (automatically skips non-Windows/mobile-only releases).

### Android Client (`v2.0.2`)
- **Native Jetpack Compose Material 3 UI:** Built directly on top of `crates/ekip-core` via UniFFI (`crates/ekip-android` / `libekip_android.so`), sharing **100% `Protocol v7` wire compatibility** with Windows and all 4 authentic Ekip themes (`Nordic Frost`, `Midnight Violet`, `Pure Black`, `Daylight`).
- **Low-Latency Voice & Foreground Calls:** Uses Android's `VOICE_COMMUNICATION` capture path with hardware Acoustic Echo Cancellation (AEC), zero-boxing 48 kHz PCM16-LE ring buffers, strict on-demand microphone capture, automatic audio recovery on Bluetooth/device disconnects, and an Android 14+ compliant Foreground Call Service for locked-screen calls with Mute/Disconnect notification actions.
- **Android Keystore Secret Storage & Persistent Preferences:** Implements `SecretStore` using `AndroidKeyStore` (`AES/GCM/NoPadding`, non-exportable 256-bit key, hardware-backed via TEE/StrongBox where supported by the device) with cloud and device-to-device (D2D) backup exclusion so plaintext identity keys and remembered Room Keys are never written to disk. Trusted/banned peer lists and per-peer audio settings persist cleanly across app restarts.
- **Default-Safe QR Scanner & Generator:** Pure open-source CameraX + ZXing QR scanner (zero Google Play Services / ML Kit) supporting `ekip1:...`, `ekipk1:...`, and opt-in combined `ekip1:...#ekipk1:...` invites. Both Desktop and Android QR modals default to **`EkipID Only`** and require explicit opt-in (with streaming warning and auto-reset on close) to include a Room Key.
- **Live Chat, Speakers Strip & Disk-Backed Attachments:** Compact live speaker avatar strip inside Chat, native Persian/RTL BiDi support, safe clickable `http(s)://` links, bounded disk-backed session attachment cache (150 MiB cap, cleared on disconnect) with off-thread image decoding, pinch-to-zoom preview, and Gallery/Downloads saving.

---

## Engineering & Optimization Snapshot (`v2.0.2`)

| Area | Optimization | Outcome |
| :--- | :--- | :--- |
| **Workspace Architecture** | **`crates/ekip-core`** (platform-agnostic engine, `SecretStore`, `AudioDeviceBackend`, pure-Rust QR & image header validation) + **`crates/ekip-desktop`** + **`crates/ekip-android`** (UniFFI bridge) | Single core powers both **Windows** (`Ekip.exe`) and **Android (`arm64-v8a`)** (`Ekip-v2.0.2-arm64.apk`) with zero GUI/OS deps in core |
| **Post-Quantum Crypto** | Always-on `X25519 + ML-KEM-768` (`Protocol v7`) + optional 256-bit out-of-band PSK + Host key confirmation + 10-min auto-rekey + random file nonces | Hardened via independent code & security review |
| **Voice Resilience & Privacy** | Opus In-Band FEC recovery on packet loss, DTX in standard mode, Android audio device auto-recovery, optional CBR + fixed-bucket Traffic Masking & 256-byte chat padding | Smooth audio over lossy networks & optional constant-rate traffic protection |
| **Audio DSP Hot Path** | Steady-pan & center fast-paths in `PeerSpatialProcessor`, zero-copy `VoiceDatagram::decode_bytes`, reused 20 ms buffers, lock-free playback ring buffers | **~960× fewer trig calls** in steady spatial playback & zero per-packet decode copies |
| **Idle & Background CPU** | On-demand mic capture, gated meter repaints, zero-allocation cached-VK hotkey polling, lock-free silent playback ticks | Near-zero idle CPU/GPU & mic closed on login |
| **Security & Reliability** | Fallible OS CSPRNG error propagation, monotonic `audio_seq` overflow guard, AEAD-bound Whisper routing, DPAPI Windows fallback, `zeroize` cleanup | Verified across **112 offline unit & integration tests** (Rust: **98**, Kotlin: **14**; 1 live-network test ignored) |
| **Memory Bounds** | Bounded `chat_owners` FIFO map (4096 entries), 150 MiB disk-backed Android session attachment cache, 500-message Android chat cap, bounded RTL/texture/thumbnail caches | Stable RAM/VRAM & stutter-free UI across long sessions |

---

## Tech Stack

- **Core & Desktop:** Rust (Edition 2021), `egui` / `eframe` (`glow`), `iroh`, `ring`, `ml-kem`, `blake3`, `zeroize`, `audiopus`, `nnnoiseless`, `cpal`, `rubato`, `ringbuf`
- **Android (`v2.0.2`):** Kotlin, Jetpack Compose (Material 3), UniFFI (`0.33`), CameraX + ZXing (`core`), Android Keystore (`AES/GCM`), `AudioRecord` / `AudioTrack`

---

## Getting Started

1. Open the [**Latest Release**](https://github.com/Yasin-Az/Ekip/releases/latest) page.
2. Download the artifact for your platform from **Assets**:
   - **Windows:** `Ekip.exe` — run directly, no installation required.
   - **Android (`arm64-v8a`, Android 8.0+):** `Ekip-v2.0.2-arm64.apk` — tap to sideload/install.
3. Verify your download against `SHA256SUMS.txt` included in every release.

> **Note on Windows SmartScreen & Android Play Protect:** Because Ekip is an independent open-source project without paid code-signing certificates, Windows may show *"Windows protected your PC"* on first launch and Android may show a sideloading / Play Protect prompt. You can verify both files against `SHA256SUMS.txt` in every release, or build directly from source below.

### Building from Source

Requires the Rust toolchain (`cargo`) on Windows (and Android NDK + JDK 17 + `cargo-ndk` for Android):

```bash
git clone https://github.com/Yasin-Az/Ekip.git
cd Ekip
cargo test --workspace
cargo build --release -p ekip-desktop
# Android release APK (arm64-v8a):
powershell -ExecutionPolicy Bypass -File scripts/build-android-apk.ps1 -Release
```

## Development Workflow

Ekip is built with an AI-assisted workflow. Systems programming in Rust is not my primary background, so I use AI coding tools as an implementation tool to write and refactor the codebase.

Product direction, feature design, UI/UX decisions, architectural and security trade-offs (serverless P2P topology, post-quantum hybrid key exchange, deterministic host migration, protocol-level join approval, and audio pipeline tuning), real-world multi-peer testing, bug tracking, and release management are all driven hands-on.

## License

Ekip is licensed under the [**GNU General Public License v3.0 (GPL-3.0)**](LICENSE).