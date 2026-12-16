# Ekip

A small, serverless voice and text chat app for Windows, built in Rust.

I made Ekip because I wanted a fast, private way to talk with friends while gaming or hanging out—without accounts, central servers, or heavy apps eating hundreds of megabytes of RAM. Just open one `.exe`, host a room, and share your `EkipID`.

<!-- Screenshots: add 1 or 2 screenshots here later, e.g. ![Ekip Room](docs/room.png) -->

## What it does

- **Serverless P2P rooms (`iroh` / QUIC):** Connect directly using an `EkipID` with TLS 1.3 encryption and live ping/connection stats.
- **Flexible room access:** Passwords are optional. If a room has no password, new people can knock to join and the host can Accept, Accept & Trust, or Reject. Trusted peers can rejoin with one click.
- **Clean voice pipeline:** 48 kHz Opus audio with quality presets (48 / 64 / 96 kbps), Voice Activity Detection (VAD), global Push-to-Talk, noise suppression, AGC, mic loopback test, and per-person volume sliders.
- **Chat and file sharing:** Messenger-style chat bubbles with full Persian (RTL) support, `Ctrl+V` image pasting, drag-and-drop file sharing (up to 50 MB), fullscreen image preview, and message deletion for the host and sender.
- **Lightweight desktop app:** Portable single-file Windows build (~6 MB), custom frameless dark UI, global Mute/Deafen hotkeys, Kick/Ban controls, and a system tray icon that changes color when you're muted or deafened.

## Quick start

1. Download `ekip.exe` from the **Releases** section on GitHub.
2. Run `ekip.exe` directly. There is no installer—it creates a local `config.toml` on first launch.
3. Enter a username, click **Host Room**, and send your `EkipID` to your friends (or switch to **Join Room** to connect to theirs).

> **Windows SmartScreen note:** Because this is an unsigned beta build, Windows will likely show an *"Unknown publisher"* warning the first time you open it. Click **More info → Run anyway** if you trust the release, or compile it yourself from source below.

## A quick note on privacy

All traffic runs over `iroh` (QUIC with TLS 1.3), and nothing is saved on a central server—when a room ends, chat history clears from memory. Keep in mind that rooms use a peer-to-host setup (the host routes audio and messages for everyone in the room) and direct P2P connections can reveal your IP address to other members, so Ekip is meant for friends and people you actually trust.

## Building from source

**Requirements (Windows):**
- Rust (MSVC toolchain + Visual Studio C++ Build Tools)
- CMake (required to build Opus)

```bash
git clone [https://github.com/Yasin-Az/ekip.git](https://github.com/Yasin-Az/ekip.git)
cd ekip
cargo build --release
```

The compiled executable will be at `target/release/ekip.exe`.

## Tech stack

- **Language:** Rust
- **Networking:** `iroh` (QUIC / P2P)
- **UI:** `eframe` / `egui`
- **Audio:** Opus

## Status

Currently in beta (`v1.3.0-beta`). Still actively refining features and fixing bugs from real sessions with friends—feedback and bug reports are welcome.

Built by [Yasin](https://github.com/Yasin-Az).
