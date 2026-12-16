<p align="center">
  <img src="assets/soundbot.svg" alt="SoundBot logo" width="112">
</p>

<h1 align="center">SoundBot</h1>

<p align="center">
  <strong>Local-first sound library, HiDPI waveform &amp; multitrack editor, universal MCP hub, and game audio workbench.</strong><br>
  Search 10,000+ sounds instantaneously, shape them with native FFmpeg 8 &amp; VST3 processing, collaborate with any MCP client, and deliver WAVs straight to Wwise, AudioMesh, or your DAW.
</p>

<p align="center">
  <a href="https://github.com/Huckrick/SoundBot/releases/latest"><img src="https://img.shields.io/badge/release-v2.1.0-18181b?style=flat-square&labelColor=09090b" alt="Release v2.1.0"></a>
  <a href="https://github.com/Huckrick/SoundBot/actions/workflows/validate.yml"><img src="https://img.shields.io/github/actions/workflow/status/Huckrick/SoundBot/validate.yml?branch=main&style=flat-square&label=CI&labelColor=09090b" alt="CI status"></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/backend-Rust%202024%20%C2%B7%20FFmpeg%208-27272a?style=flat-square&labelColor=09090b" alt="Rust 2024 and FFmpeg 8"></a>
  <a href="docs/automation.md"><img src="https://img.shields.io/badge/MCP-11%20Tools%20%C2%B7%20STDIO-27272a?style=flat-square&labelColor=09090b" alt="Universal MCP Server"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-3f3f46?style=flat-square&labelColor=09090b" alt="GPL-3.0-or-later License"></a>
</p>

<p align="center">
  <a href="README.md#简体中文">简体中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="#download-soundbot">Downloads</a> ·
  <a href="#workspace-walkthrough">Screenshots</a> ·
  <a href="docs/middleware.md#english">Workbench</a> ·
  <a href="docs/automation.md">MCP</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

![SoundBot v2.1.0 Dark Liquid Obsidian Glass library with folder hierarchy, tags, waveforms, region selection, and details inspector](docs/images/rust-library.png)

---

## Why SoundBot

SoundBot brings instant offline sound search, true mono/stereo HiDPI waveform & multitrack editing, autonomous universal MCP collaboration, and direct game-audio middleware delivery together in one pure monochrome desktop workspace:

- **Native Rust 2024 Engine & Infinite Virtual Catalog**: Standalone Tokio + Hyper service with a bounded SQLite WAL/FTS5 read pool, covering-index cursor seeks across all sort modes, `PRAGMA data_version` caching, parallel batch waveform decoding, SHA-256 deduplicated cover-art caching, and infinite lookahead virtual scrolling with delayed off-screen unloading—zero Python runtime required.
- **True Mono/Stereo HiDPI Waveforms & 6400% Zoom**: Continuous anti-aliased vector waveforms with on-demand high-resolution bipolar `[min, max]` zoomed region streaming (up to 6400%), a dedicated non-overlapping `L`/`R`/`M` channel axis gutter, per-channel loudness & VU meters, resilient window-level drag-range selection, and crisp Retina repainting on DAW timeline zoom.
- **Native FFmpeg 8 Engine & Isolated VST3 Host**: Pinned FFmpeg 8.1.4 libraries decode WAV, MP3, FLAC, AIFF/AIF, Ogg, M4A, AAC, and WMA, resample cleanly, and compute EBU R128 loudness (`LUFS` / `True Peak` / `LRA`). VST3 effects run in an isolated `soundbot-vst-worker` with native macOS AppKit and Windows Win32 editor windows.
- **Empowered Universal MCP Hub (11 Tools · Read-Only Iron Rule)**: Connect **Claude**, **Cursor**, **Codex**, **Antigravity**, or any STDIO MCP client with a live green/gray presence indicator, folder scope control, zero-click `show_in_soundbot` auto-staging, non-destructive `organize_library` curation, and safe free WAV export outside registered source folders—while guaranteeing original audio files on disk are strictly read-only.
- **Wwise & AudioMesh Workbench**: Default **Wwise** Workbench supports both WAAPI **Add Audio** (`ak.wwise.core.audio.import`) and source WAV replacement with automatic backup recovery, alongside **AudioMesh Studio** (AAPI v1) direct delivery, DAW clip drag-out, and experimental FMOD Studio / CRI Atom Craft folder adapters.

---

## Download SoundBot

The current source version is **v2.1.0 (stable)**.

| Platform | v2.1.0 Installer | Runtime Bundle |
| --- | --- | --- |
| **Windows 10 / 11 (x64)** | [SoundBot-Setup-2.1.0.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-Setup-2.1.0.exe) | Native Rust backend + FFmpeg 8.1.4 DLLs + official SQLite 3.55.0 DLL |
| **macOS 14+ (Apple silicon)** | [SoundBot-2.1.0-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-2.1.0-arm64.dmg) | Native Rust backend + FFmpeg 8.1.4 dylibs (ad-hoc signed) |
| **Verification & Sources** | [SHA256SUMS.txt](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SHA256SUMS.txt) · [ffmpeg-8.1.4.tar.xz](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/ffmpeg-8.1.4.tar.xz) | Checksums & corresponding LGPL-2.1 FFmpeg source |

> Close SoundBot before updating, then install over the previous stable release. Existing schema v9 libraries open in place, schema v0–v8 libraries back up (`VACUUM INTO`) and migrate automatically, and original audio files on disk are never moved or modified. The macOS app is ad-hoc signed and the Windows installer ships unsigned. [Release v2.1.0](https://github.com/Huckrick/SoundBot/releases/tag/v2.1.0)

---

## What's New in v2.1.0

- **Infinite Virtual Catalog & Rust Performance Overhaul**: Removed hard page limits with smooth infinite scrolling, proactive lookahead preloading, and delayed off-screen unloading; added a bounded SQLite read pool, covering-index cursor pagination, versioned facet/folder caches, parallel waveform batch decoding, SHA-256 deduplicated artwork caching, and native WAV fast-path probing & odd-chunk RIFF padding support.
- **True Mono/Stereo HiDPI Waveforms, 6400% Zoom & Bulletproof Selection**: Replaced blocky zoomed bars with continuous vector envelopes and millisecond-fast zoomed bipolar `[min, max]` region streaming up to 6400%, moved `L`/`R`/`M` labels to a dedicated non-overlapping left gutter, added per-channel loudness/VU meters, fixed DAW clip zoom blur, and rebuilt drag-range selection with resilient `window` listeners.
- **Universal 11-Tool MCP & API Hub**: Redesigned the right-hand AI panel into a unified MCP & API Hub with live green/gray presence, clean client names, folder scope locking, zero-click `show_in_soundbot` auto-staging, non-destructive `organize_library` tagging/grouping, and safe free export while keeping original files strictly read-only.
- **Wwise Add Audio, Folder Name Search & OS Locale Detection**: Workbench defaults to **Wwise** with new WAAPI **Add Audio** import (`ak.wwise.core.audio.import`), instant workspace switching, full-depth left-rail folder name search replacing redundant "All Sounds" entries, and automatic OS language detection falling back to English (`en`).

---

## Workspace Walkthrough

### Multitrack Workbench & Middleware Delivery (Wwise & AudioMesh)
Switch effortlessly between the Library and the streamlined **Workbench**. Connect to **Wwise** over local WAAPI to replace existing `Originals` WAVs (with automatic backup recovery) or click **`＋`** to **Add Audio** directly into target containers and Work Units. Switch to [AudioMesh Studio](https://github.com/Huckrick/AudioMesh) over local AAPI v1 for bankless WorkUnit `＋` new-asset drafts and one-click replacement, or use experimental folder adapters for **FMOD Studio** and **CRI Atom Craft**.

![SoundBot connected to AudioMesh Studio with a three-track staggered layered mix, fade curves, and docked library](docs/images/rust-audiomesh-workspace.png)

### Universal MCP & API Hub
Toggle MCP on from the right-hand **AI & MCP Hub** (or **Settings → Automation & MCP**), pick a folder scope, and copy ready-to-use STDIO configurations for **Claude Code / Desktop**, **Cursor**, **Codex**, **Antigravity**, or generic JSON/CLI clients. Connected agents light up the topbar green status pill and autonomously run `get_context`, `browse_library`, `search_sounds`, `inspect_sounds`, `get_audio_previews`, `organize_library`, `show_in_soundbot`, `render_mix`, and `export_audio` while original source audio stays strictly read-only. [Tool contract & setup](docs/automation.md)

![SoundBot v2.1.0 Dark Liquid Obsidian Glass Universal MCP & API Hub showing live Claude connection, one-click JSON config, and stereo waveform](docs/images/rust-automation.png)

### Audition Mastering, Per-Channel Loudness & Dual Liquid Glass Themes
Inspect integrated **LUFS**, **True Peak (dBTP)**, **LRA**, and per-channel L/R meters right beside your waveform, engage built-in **Normalize**, **Parametric EQ**, **Compressor**, **Limiter**, **Reverb**, or third-party **VST3** plug-ins, drag any selected region straight into your DAW, and switch cleanly between Dark Liquid Obsidian Glass and Light Liquid Porcelain Glass.

![SoundBot Light Liquid Frost Glass theme showing source EBU R128 loudness analysis, Parametric EQ curve, and active waveform selection](docs/images/rust-light-theme.png)

---

## Architecture

| Layer | Technology & Responsibilities |
| --- | --- |
| **Desktop Shell** | **Electron 45** + HTML/CSS/JS renderer with a sandboxed context bridge for native dialogs, DAW drag-out, platform credentials, OS locale detection, and Chromium audio playback. |
| **Native Service** | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**, supervised by Electron over an authenticated `127.0.0.1` loopback IPC channel. |
| **Catalog & Search** | **SQLite** WAL & FTS5 via bounded native read pool (bundled official SQLite 3.55.0 DLL on Windows), covering-index cursor pagination, full-depth folder name search, bounded waveform & SHA-256 artwork caches, and UCS workbook parser (**quick-xml** + **miniz_oxide**). |
| **Audio & VST3** | Pinned **FFmpeg 8.1.4** dynamic libraries (LGPL-2.1-or-later), native WAV fast-path reader & bipolar region streamer, Rust multitrack mixing & DSP, **hound** WAV I/O, and isolated **`soundbot-vst-worker`** with vendored Steinberg VST3 ABI bindings. |
| **Integrations** | Rust **11-tool STDIO MCP JSON-RPC 2.0**, **WebSocket/WAMP** for Wwise WAAPI (replace & `audio.import`), local HTTP for **AudioMesh AAPI v1**, folder adapters for FMOD/CRI, and system `curl` for optional API chat providers. |

---

## Build from Source

Requires Node.js 24.22.3, Rust 1.100.1, Python 3.12 (verification tools), and pinned MiSans fonts. On Windows, compile `native-media` inside an MSYS2 UCRT64 shell (`make`, `mingw-w64-ucrt-x86_64-gcc`, `mingw-w64-ucrt-x86_64-winpthreads`).

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

[Build & verification workflow](.github/workflows/native-release.yml) · [Workbench & middleware guide](docs/middleware.md#english) · [Migration status](MIGRATION_STATUS.md) · [Credits](docs/credits.md)

---

## Languages & License

SoundBot automatically follows your operating system language on first launch (falling back to **English** for unadapted languages) and includes English, 简体中文, 繁體中文, 日本語, Português (Brasil), and Español (**Settings → General → Language**). Maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). [Report an issue](https://github.com/Huckrick/SoundBot/issues/new/choose)
