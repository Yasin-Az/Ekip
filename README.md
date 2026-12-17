# Ekip

![Release](https://img.shields.io/github/v/release/Yasin-Az/Ekip?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Windows-blue?style=flat-square)
![Built with](https://img.shields.io/badge/built%20with-Rust-orange?style=flat-square)

A lightweight, serverless P2P voice & text chat app for Windows — built to be fast, private, and completely install-free.

I built Ekip because most chat apps either require accounts and central servers, eat way too much RAM in the background, or feel bloated for just hopping on a quick call with friends. With Ekip, you run a single ~19.6 MB `.exe`, create a room, share your `EkipID` (or QR code), and talk. No accounts, no cloud database, no setup.

---

## What It Does

### Privacy & Security (No Central Server)
- **End-to-End Encrypted Everything:** Chat messages, shared images/files, and real-time voice streams are encrypted using `X25519` key exchange and `ChaCha20-Poly1305` with ephemeral per-session keys.
- **Session Safety Code:** Every room displays a short verification code in the header so peers can confirm nobody is sitting in the middle of the connection.
- **Real Protocol-Level Join Approval:** For passwordless rooms (or whenever the host toggles **Require approval**), incoming peers wait at the door and receive zero encryption keys, chat messages, or audio packets until the host clicks **Accept**.
- **Room Controls & Abuse Protection:** Room passwords are hardened with `Argon2id`, join attempts and chat spam are rate-limited, and hosts can **Lock** rooms or **Kick/Ban** peers.
- **Memory Hygiene & Input Sanitization:** Images and network frames are strictly validated (size caps, magic bytes, resolution limits) before decoding. Session keys, passwords, and in-memory chat history are wiped from RAM (`zeroize`) when you leave a room or close the app.

### Built for Real-World Networks
- **Automatic Host Migration:** If the host leaves or loses power/internet, the room doesn't die. The oldest remaining member deterministically takes over as the new host, everyone else reconnects in the background, room locks/ban lists carry over, and the `EkipID` updates automatically for new invites.
- **Auto-Reconnect:** Brief internet drops don't kick you back to the login screen — Ekip keeps your chat history intact and reconnects automatically using exponential backoff.
- **On-Demand QR Code:** A small QR button next to `EkipID` opens a high-contrast scannable modal (with a proper white quiet zone across all dark themes).

### Everyday Usability & Performance
- **Single Portable Binary (~19.6 MB):** No installer, no background updater service, and no UPX/executable packers (to avoid false-positive antivirus flags).
- **Clean Voice Pipeline:** Opus audio encoding with RNNoise (`nnnoiseless`) noise suppression, lock-free decoding, and reused hot-path buffers.
- **Taskbar-Friendly Desktop UX:** Custom borderless window that maximizes cleanly to the Windows work area so your taskbar stays accessible without screen flicker.
- **4 Themes & Persian/RTL Support:** Includes `Nordic Frost`, `Midnight Violet`, `Pure Black`, and `Daylight`, with cached Persian/RTL text shaping so mixed Persian/English chats render smoothly.
- **In-App Updates:** Built-in **Check for Updates** backed by GitHub Releases with live download progress, `SHA-256` verification (`SHA256SUMS.txt`), and safe self-replacement on Windows.

---

## Engineering & Optimization Snapshot (`v1.5.0`)

Before dropping the `-beta` tag, Ekip went through a dedicated optimization and security-regression pass (with no features cut):

| Area | What Changed | Result |
| :--- | :--- | :--- |
| **Binary Size** | Enabled fat LTO, single codegen unit, symbol stripping, pruned unused crates/features (`rand`, `sha2`, `hex`, `thiserror`, Linux GUI backends), and losslessly compressed `icon.ico` | **~19.8% smaller** (`24.41 MiB` → `19.58 MiB`) |
| **Idle CPU / GPU** | Gated background mic-meter repaints so the UI stops waking up ~18 times/sec when silent and idle | Near-zero idle repaint overhead |
| **Audio & Crypto Hot Path** | Reused pre-allocated buffers in the 20ms capture/crypto loop, processed RNNoise in-place, and moved Opus decoding out of mutex locks | Lower latency & fewer per-frame allocations |
| **Memory Footprint** | Added bounded caches for RTL text shaping (256 entries) and decoded image textures (32 entries, while keeping full originals for `Save As`) | Stable RAM/VRAM in long sessions |
| **Verification** | Audited host migration state transfer, approval-bypass edge cases, and spoofed control frames | **62 offline unit & regression tests passing** |

---

## Tech Stack

- **Language:** Rust
- **UI:** `egui` / `eframe` (glow renderer)
- **Networking:** `iroh` (P2P / Relay QUIC transport)
- **Cryptography:** `ring`, `X25519`, `ChaCha20-Poly1305`, `Argon2id`, `zeroize`
- **Audio:** `audiopus` (Opus), RNNoise (`nnnoiseless`)

---

## Getting Started

1. Go to the [**Latest Release**](https://github.com/Yasin-Az/Ekip/releases/latest) page.
2. Download the `.exe` binary (you can rename it to `Ekip.exe` so future in-app updates keep your shortcuts and taskbar pins intact).
3. Run it directly — no installation required.

> **Note on Windows SmartScreen:** Because Ekip is an independent open-source project without a paid code-signing certificate, Windows may show *"Windows protected your PC"* on first launch. You can verify the binary's integrity against the `SHA256SUMS.txt` file included in every release, or build it directly from source below.

### Building from Source

Requires the Rust toolchain (`cargo`) on Windows:

```bash
git clone https://github.com/Yasin-Az/Ekip.git
cd Ekip
cargo test --offline
cargo build --release
```

---

## How It Was Built (Transparency)

Ekip is a **product-led, AI-assisted engineering project**. I believe in being straightforward about how modern software gets built:

- **My Role (Product, Architecture, QA & Release):** I defined the problem, product scope, UX/UI direction, and feature roadmap; made the technical and security trade-off calls (serverless P2P architecture, deterministic host migration rules, protocol-level join approval, taskbar-friendly windowing, avoiding UPX packers, and update integrity checks); ran iterative real-world multi-peer testing; caught edge-case bugs; and managed versioning and releases.
- **Gemini (Design & Audit Collaborator):** Used as a technical thought partner for architecture reviews, security threat modeling, optimization planning, and release documentation.
- **Antigravity (Implementation Agent):** Used to write, refactor, and compile the Rust codebase based on detailed specifications, audit prompts, and iterative bug reports.

Using this workflow allowed me to take an idea from rough prototypes to a stable, security-hardened, and optimized desktop release (`v1.5.0`) while focusing heavily on product decisions, system reliability, and real-world testing.
