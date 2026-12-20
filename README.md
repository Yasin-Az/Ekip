# Ekip

![Release](https://img.shields.io/github/v/release/Yasin-Az/Ekip?style=flat-square)
![License](https://img.shields.io/github/license/Yasin-Az/Ekip?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Windows-blue?style=flat-square)
![Built with](https://img.shields.io/badge/built%20with-Rust-orange?style=flat-square)

A lightweight, serverless P2P voice & text chat app for Windows — built to be fast, private, and completely install-free.

I built Ekip because most voice apps require accounts and central servers, sit heavy in RAM while gaming, or get cluttered with features nobody in a small group actually needs. With Ekip, you run a single portable `.exe` (~19.6 MB), create a room, share your `EkipID` (or QR code), and talk. No accounts, no cloud database, no setup.

---

## Core Features

### Voice & Spatial Audio Engine
- **48 kHz Opus + RNNoise Pipeline:** Low-latency voice engine with an 80 Hz high-pass filter, persistent RNNoise (`nnnoiseless`) denoising, per-sample smooth AGC (up to `+20 dB`), soft `-1 dBFS` limiting, and adaptive per-peer jitter buffers.
- **Quiet Mic Boost (Raw Mode):** Built for low-output headsets and quiet microphones. One toggle bypasses noise suppression, AGC, and the voice gate (forcing Always Open) while unlocking smooth amplification up to `+30 dB` (~3160%) with a safety limiter intact. Multi-channel capture also auto-compensates single-active-channel stereo mics to avoid `-6 dB` downmix loss.
- **Push-to-Whisper (Private In-Room Voice):** Hold a hotkey or click-and-hold a peer in the sidebar to talk privately to one person inside a group room. Whisper targets are authenticated inside the AEAD voice header (`Protocol v4`), routed strictly to the recipient, and smoothly duck background room audio (~15 ms attack / ~200 ms release).
- **Spatial Audio (2D Stereo Positioning):** Deterministic left-to-right seating across room members (`Off`, `Natural`, `Wide`) using center-matched equal-power panning, smooth pan slewing, and subtle fractional Interaural Time Delay (ITD).
- **Per-Peer RX Voice Enhancement:** Listener-side cleanup toggle for any individual peer with a noisy or muddy mic. Lazily allocates a dedicated RNNoise denoiser, 90 Hz Butterworth HPF, +3.5 dB 3 kHz presence EQ, and auto-leveler only while active — zero overhead when off.
- **On-Demand Microphone Capture:** The microphone device stays completely closed on the Login screen and releases automatically when you leave a room (opening only while inside a room or running Mic Test in Settings).

### Privacy & End-to-End Encryption
- **Serverless Encrypted Transport:** Ephemeral `X25519` key exchange + `HKDF-SHA256` transcript-bound link keys, with `ChaCha20-Poly1305` AEAD and domain-separated session keys (`media-voice`, `media-chat`, `media-file`).
- **Session Safety Code:** Every room generates a verifiable session code displayed in the chat header (click to copy) to detect MITM interception out-of-band.
- **Protocol-Level Join Approval:** For passwordless rooms (or when the host enables **Require approval**), joining peers wait outside and receive zero encryption keys, chat history, or audio until accepted.
- **Room Controls & Memory Hygiene:** `Argon2id` password hardening, constant-time `BLAKE3` auth verification, **Lock** and **Kick/Ban** with instant session rekeying, fallible OS CSPRNG handling, monotonic voice nonce overflow guards, and `zeroize` scrubbing on disconnect or exit.

> For the complete cryptographic design, key lifecycle, local storage model, and threat boundaries, see [**SECURITY.md**](SECURITY.md).

### Reliability & Everyday UX
- **Automatic Host Migration:** If the host leaves or drops offline, the oldest remaining peer deterministically takes over as host, room locks and ban lists persist, peers reconnect automatically in the background, and the `EkipID` updates for new invites.
- **Auto-Reconnect & QR Invites:** Brief drops preserve chat history and reconnect with exponential backoff. Click the QR icon next to `EkipID` for a scannable modal code.
- **Desktop Polish & Persian/RTL Support:** Custom taskbar-friendly borderless window, `Segoe UI Semibold` typography, vector icons, 4 themes (`Nordic Frost`, `Midnight Violet`, `Pure Black`, `Daylight`), drag-and-drop / `Ctrl+V` encrypted image & file sharing, and cached Persian/RTL text shaping.
- **Verified In-App Updates:** Built-in **Check for Updates** backed by GitHub Releases with `SHA-256` verification against `SHA256SUMS.txt` and atomic self-replacement on Windows.

---

## Engineering & Optimization Snapshot (`v1.6.5`)

| Area | Optimization | Outcome |
| :--- | :--- | :--- |
| **Binary Footprint** | Fat LTO, single codegen unit, symbol stripping, pruned unused crates/features, lossless `icon.ico` compression, no UPX packers | **~19.6 MB** single portable `.exe` |
| **Audio DSP Hot Path** | Steady-pan & center fast-paths in `PeerSpatialProcessor`, zero-copy `VoiceDatagram::decode_bytes`, reused 20 ms buffers, lock-free playback ring buffers | **~960× fewer trig calls** in steady spatial playback & zero per-packet decode copies |
| **Idle & Background CPU** | On-demand mic capture, gated meter repaints, zero-allocation cached-VK hotkey polling, lock-free silent playback ticks | Near-zero idle CPU/GPU & mic closed on login |
| **Security & Reliability** | Fallible OS CSPRNG error propagation, monotonic `audio_seq` overflow guard, AEAD-bound Whisper routing, `zeroize` cleanup | Verified across **75+ offline unit & integration tests** |
| **Memory Bounds** | Bounded caches for RTL text shaping (256 entries) and decoded image textures (32 entries, preserving originals for `Save As`) | Stable RAM/VRAM across long sessions |

---

## Tech Stack

- **Language:** Rust (Edition 2021)
- **UI:** `egui` / `eframe` (`glow` renderer)
- **Networking:** `iroh` (P2P / Relay QUIC transport)
- **Cryptography:** `ring` (`X25519`, `HKDF-SHA256`, `ChaCha20-Poly1305`), `blake3`, `Argon2id`, `zeroize`
- **Audio:** `audiopus` (Opus), `nnnoiseless` (RNNoise), `cpal`, `rubato`, `ringbuf`

---

## Getting Started

1. Open the [**Latest Release**](https://github.com/Yasin-Az/Ekip/releases/latest) page.
2. Download `Ekip.exe` from **Assets**.
3. Run it directly — no installation required.

> **Note on Windows SmartScreen:** Because Ekip is an independent open-source project without a paid code-signing certificate, Windows may show *"Windows protected your PC"* on first launch. You can verify the executable against `SHA256SUMS.txt` included in every release, or build directly from source below.

### Building from Source

Requires the Rust toolchain (`cargo`) on Windows:

```bash
git clone [https://github.com/Yasin-Az/Ekip.git](https://github.com/Yasin-Az/Ekip.git)
cd Ekip
cargo test
cargo build --release
```

## Development Workflow

Ekip is built with an AI-assisted workflow. Systems programming in Rust is not my primary background, so I use AI coding tools as an implementation tool to write and refactor the codebase.

Product direction, feature design, UI/UX decisions, architectural and security trade-offs (serverless P2P topology, deterministic host migration, protocol-level join approval, and audio pipeline tuning), real-world multi-peer testing, bug tracking, and release management are all driven hands-on.

## License

Ekip is licensed under the [**GNU General Public License v3.0 (GPL-3.0)**](LICENSE).