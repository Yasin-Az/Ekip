# Ekip (`v1.0.0-beta`)

A lightweight, standalone Windows peer-to-peer voice and ephemeral text chat desktop application written in Rust.

One participant hosts a room (acting as a zero-decode QUIC Selective Forwarding Unit / SFU) and peers connect directly using a shareable `ekip1:<endpoint_id>` Room Code and room password — with no central server, account registration, or manual port forwarding.

---

## Key Features

- **P2P QUIC Networking (`iroh`):** Automatic NAT traversal and direct peer-to-peer UDP connections with relay fallback (`ekip1:<id>` or `ekip1:<id>@<relay>`), live RTT/throughput metrics, and an automatic `"Waiting for host..."` reconnection loop.
- **48 kHz Fullband Opus Voice:** Persistent 48 kHz mono 20 ms encoder/decoder with VBR, complexity 10, in-band FEC, and three quality presets:
  - **Balanced** (`48 kbps · Voice`)
  - **High** (`64 kbps · Voice`, default)
  - **Studio** (`96 kbps · Fullband`)
- **Clean Capture & Playback Pipeline:** Native 48 kHz `cpal` device negotiation with `rubato` FFT/Sinc resampling, 80 Hz high-pass filter, configurable `nnnoiseless` RNNoise suppression (**Off** / **Light** 60% phase-aligned mix / **Strong**), per-sample AGC + `-1 dBFS` soft limiter, 200 ms pre-roll buffer, per-peer volume (`0–200%`) & local mute, live device switching/hot-swap recovery, and an Opus encode/decode Mic Test loopback.
- **Voice Modes & Global Hotkeys:** Supports **Voice Activity (VAD)**, **Push-to-Talk** (keyboard keys and `Mouse4`/`Mouse5` side mouse buttons polled globally via `GetAsyncKeyState` with a 200 ms release tail), and **Always Open**, alongside global Mute/Deafen hotkeys.
- **Authentication & Peer Access Control:** Argon2id password derivation paired with a keyed BLAKE3 challenge-response handshake, persistent cryptographic identity (Windows Credential Manager with local `identity.key` fallback), host-side Trusted Peers (1-click Saved Room rejoin without re-entering the password), and Host Kick/Ban management.
- **Ephemeral Text Chat & File Sharing:** Supports RTL/LTR text shaping (including Persian/Farsi via `arabic_reshaper`, `unicode-bidi`, and Windows `Tahoma`/`Segoe UI` font loading), `Ctrl+V` clipboard screenshot paste, drag-and-drop, and file/image attachments up to `50 MB` transferred over dedicated QUIC unidirectional streams (isolated from voice datagrams; session cache capped at `150 MB`, cleared when leaving a room).
- **Windows System Tray & Standalone Binary:** Minimize-to-tray on window close, tray Mute/Deafen toggles, custom icon resources embedded directly via `build.rs` + `include_bytes!`, and a single portable `ekip.exe`.

---

## Screenshots

> *Screenshots coming soon — add UI previews of the Lobby, Voice Room, and Settings modal here.*

```text
docs/screenshots/
├── lobby.png
├── room-voice-chat.png
└── settings.png
```

---

## Tech Stack

| Layer | Crates |
| --- | --- |
| **UI & Desktop** | `eframe` / `egui` (`0.29`), `tray-icon`, `rfd`, `arboard`, `image`, `windows-sys`, `global-hotkey` |
| **Networking** | `iroh` (`1.7`), `tokio`, `tokio-util`, `postcard`, `serde` |
| **Audio** | `cpal`, `audiopus` (Opus), `nnnoiseless` (RNNoise), `rubato` (FFT/Sinc resampler), `ringbuf` |
| **Security & Storage** | `argon2`, `blake3`, `keyring`, `directories`, `toml` |
| **RTL / Text Shaping** | `arabic_reshaper`, `unicode-bidi` |
| **Build** | `winresource` |

---

## Build & Run from Source (Windows)

### Prerequisites

- **Rust** toolchain (`rustup` / `cargo`, edition 2021)
- **Visual Studio Build Tools** (MSVC C++ compiler & Windows 10/11 SDK, required for linking native Windows libraries and `winresource`)
- **CMake** (required on `PATH` to build `audiopus` / `libopus`)

### Commands

```powershell
# Clone the repository
git clone https://github.com/Yasin-Az/Ekip.git
cd Ekip

# Run the test suite
cargo test

# Build the optimized release binary (recommended — Argon2id & RNNoise run significantly faster in release mode)
cargo build --release

# Run directly from source in release mode
cargo run --release
```

After `cargo build --release`, the standalone portable executable is produced at:

```text
target\release\ekip.exe
```

No external runtime assets or installers are required — you can copy `ekip.exe` anywhere and run it directly.

---

## Author

Built by **Yasin** — [github.com/Yasin-Az](https://github.com/Yasin-Az)
