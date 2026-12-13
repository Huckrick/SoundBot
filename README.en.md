<p align="center"><img src="assets/soundbot.svg" alt="SoundBot logo" width="112"></p>

<h1 align="center">SoundBot</h1>

<p align="center"><strong>Local-first sound effects library, multitrack editor, and game audio middleware workspace.</strong><br>Find sounds on disk, audition and edit them in a multitrack timeline, and deliver rendered WAVs to your DAW or game audio middleware.</p>

<p align="center"><a href="README.md#简体中文">简体中文</a> · <a href="README.ja.md">日本語</a> · <a href="https://github.com/Huckrick/SoundBot/releases/latest">Downloads</a> · <a href="docs/middleware.md#english">Middleware</a> · <a href="docs/automation.md">Automation &amp; MCP</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">GPL-3.0-or-later</a></p>

![SoundBot v2.0.1 Dark Liquid Glass library with folder hierarchy, tags, waveforms, and details inspector](docs/images/rust-library.png)

## Downloads and library upgrades

The current source version is **v2.0.1 (stable)**.

| Platform | Installer |
| --- | --- |
| Windows 10 / 11 (x64) | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) |
| macOS 14+ (Apple silicon) | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) |

Close SoundBot before updating, then install over the previous stable release. v2.0.1 reuses the stable desktop profile and opens existing schema v9 libraries in place. For schema v0–v8 libraries, the first launch creates and verifies a `VACUUM INTO` SQLite backup (`soundbot.db.pre-v<N>-to-v9.bak`) before upgrading, preserving asset UUIDs, source paths, tags, folder exclusions, and import checkpoints. Original audio files on disk are never moved or modified.

[Release notes, SHA256SUMS, and FFmpeg 8.1.4 source](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1) · [All releases](https://github.com/Huckrick/SoundBot/releases)

## Highlights in v2.0.1

- **Native Rust backend in production.** The standalone Rust 2024 service (`Tokio` + `Hyper`) owns catalog search, indexing, metadata, waveform caching, multitrack PCM mixing, WAV export, middleware delivery, and local MCP automation. Electron 45 remains the desktop shell for UI, native dialogs, DAW drag-out, system credentials, and audio output.
- **Reliable SQLite WAL + FTS5 search and verified Windows upgrades.** Instant local search supports UCS categories, Unicode normalization, CJK unigram/bigram indexing, and explicit filter chips that stay under your control. Windows installers bundle the checksum-verified official SQLite 3.55.0 x64 DLL (resolving the native open crash previously seen with CPython's bundled SQLite DLL) and pinned FFmpeg 8.1.4 libraries.
- **Refreshed monochrome Liquid Glass interface.** Redesigned dark and light themes preserve SoundBot's pure monochrome palette with layered glass surfaces, unified pill controls, subtle scrollbars, and consistent inspector spacing across Library, Middleware Workspace, and Settings.
- **Streamlined AudioMesh AAPI v1 workflow.** Click **`＋`** on any WorkUnit to start a new asset draft, or select an existing asset to load its original source onto the timeline, layer tracks from the docked library, and deliver rendered WAV directly to AudioMesh Studio — no SoundBank picker required in SoundBot, with automatic revision refresh and Studio undo.
- **Native media engine & isolated VST3 hosting.** Pinned FFmpeg 8.1.4 libraries handle decoding (WAV, MP3, FLAC, AIFF/AIF, Ogg, M4A, AAC, WMA), resampling, and EBU R128 loudness metering; Rust handles mixing, fade curves, crossfades, pan envelopes, multichannel downmix, and PCM WAV export; VST3 plugins run in an isolated worker (`soundbot-vst-worker`) with native macOS AppKit and Windows Win32 editor windows.

## Search, audition, and edit

1. **Import without copying.** Add files or folders; SoundBot indexes original paths and keeps your source audio untouched.
2. **Filter precisely.** Search by filename, title, description, tags, or UCS category, and combine folder, format, channel, and duration filters using removable filter chips.
3. **Audition and shape.** Inspect waveforms, drag a region selection, tune gain or fades, apply master effects or VST3 plugins, and drag rendered 16-bit or 24-bit PCM WAVs straight into your DAW.

## Middleware multitrack workspace

![SoundBot v2.0.1 connected to AudioMesh Studio with a three-track layered mix and docked library](docs/images/rust-audiomesh-workspace.png)

| Target | Workflow |
| --- | --- |
| **AudioMesh Studio** | Connect over local AAPI v1. Click **`＋`** on a WorkUnit to draft a new asset, or pick an existing asset to load its original WAV on the **Original source** track. Layer sounds from the docked library, shape fades/crossfades/pan curves, and click **Deliver to AudioMesh**. SoundBank assignment stays in Studio, and every delivery can be undone there. |
| **Wwise** | Connect to local WAAPI to browse editable Sound SFX sources. Fingerprint-checked mono/stereo PCM WAV writeback keeps a restorable backup. |
| **FMOD Studio & CRI Atom Craft** | Experimental folder-based adapters render WAV files into a chosen target folder for manual import. |

[AudioMesh](https://github.com/Huckrick/AudioMesh) · [Middleware connection & recovery guide](docs/middleware.md#english)

## Local Automation & MCP

![SoundBot v2.0.1 Light Liquid Glass Automation & MCP settings with an authorized client](docs/images/rust-automation.png)

In **Settings → Automation & MCP**, enable automation access, choose which libraries and output folders a client may use, authorize the client, and copy its STDIO MCP configuration. Keep SoundBot running while the client connects over local STDIO (`get_context` → `search_sounds` → `get_audio_previews` → `render_mix` → `export_audio`, with `get_job` for async render/export tasks). Local library search works completely offline without MCP or external AI providers.

[Automation & MCP contract and setup](docs/automation.md)

## Architecture

| Layer | Implementation |
| --- | --- |
| Desktop shell | **Electron 45** + HTML/CSS/JS renderer with a sandboxed preload bridge for native dialogs, DAW drag-out, credentials, and Chromium audio playback. |
| Native service | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**, supervised by Electron over an authenticated loopback IPC channel. |
| Catalog & search | **SQLite** WAL & FTS5 via native SQLite bindings (bundled official SQLite 3.55.0 DLL on Windows), bounded waveform caching, and UCS workbook parsing (**quick-xml** + **miniz_oxide**). |
| Audio & plugins | Pinned **FFmpeg 8.1.4** dynamic libraries (LGPL-2.1-or-later), Rust multitrack DSP/mixing, **hound** WAV I/O, and an isolated **VST3** worker using vendored Steinberg VST3 ABI bindings. |
| Integrations | Rust **MCP JSON-RPC over STDIO**, local HTTP for **AudioMesh AAPI v1**, **WebSocket/WAMP** for Wwise WAAPI, folder adapters for FMOD/CRI, and system `curl` for optional external assistant APIs. |

## Build from source

Requires Node.js 24.22.3, Rust 1.100.1, Python 3.12 (for verification scripts), and pinned MiSans fonts. On Windows, compile the native media bundle inside an MSYS2 UCRT64 shell (`make` + `mingw-w64-ucrt-x86_64-gcc`).

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

`prepare_native_media.sh` verifies the official FFmpeg 8.1.4 tarball (and SQLite 3.55.0 x64 ZIP on Windows) by SHA-256 before building. The macOS app is ad-hoc signed and the Windows installer is unsigned; [native-release.yml](.github/workflows/native-release.yml) installs both packages on matching macOS and Windows runners, tests empty-`PATH` execution, and runs installed-app + old-library upgrade verification.

## Languages & license

SoundBot supports English, 简体中文, 繁體中文, 日本語, Português (Brasil), and Español (**Settings → General → Language**). Maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). [Credits & notices](docs/credits.md) · [Migration status](MIGRATION_STATUS.md) · [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose)
