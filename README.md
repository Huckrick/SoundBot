<p align="center"><img src="assets/soundbot.svg" alt="SoundBot logo" width="112"></p>
<h1 align="center">SoundBot</h1>
<p align="center"><strong>A local sound library, multitrack editor, and middleware workspace for game audio.</strong><br>Find sounds on disk, audition and edit them, then send a rendered WAV to a DAW or game audio project.</p>
<p align="center"><a href="https://github.com/Huckrick/SoundBot/releases/latest">Latest stable installers</a> · <a href="docs/middleware.md#english">Middleware</a> · <a href="docs/automation.md">Automation &amp; MCP</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">GPL-3.0-or-later</a></p>

![SoundBot's library with indexed demo audio, waveform audition, and delivery controls](docs/images/rust-library.png)

## Downloads and library upgrades

The current source version is **v2.0.1 (stable)**.

| Platform | Installer |
| --- | --- |
| Windows 10/11 x64 | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) |
| macOS 14+ Apple silicon | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) |

Close SoundBot before updating, then install over the previous stable app. v2.0.1 keeps the stable profile and reads existing schema v9 libraries. For schema v0–v8, the first launch creates a verified SQLite backup before upgrading the library. Original audio files stay where they are. [Release checksums and FFmpeg sources](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1)

## What changed in v2.0.1

- **A native backend for the desktop, audio and automation workflows.** The Rust service owns the library database and import jobs, streams previews, reads metadata, renders mixes, exports WAV, and serves the MCP helper and host integrations. The installation runs with the Rust service and native runtime libraries. Python remains available in the source repository for comparison tests and legacy builds.
- **Search and migration.** SQLite WAL and FTS5 back local search, with UCS categories, Unicode normalization, and Chinese single-character and bigram indexes. Library upgrades preserve source paths and IDs and back up the database. Windows packages include the pinned SQLite 3.55.0 x64 library used in regression testing.
- **Native media and effects.** FFmpeg 8 libraries handle decoding, resampling, and loudness filters. Rust handles waveform and metadata processing, PCM WAV export, and timeline mix processing. VST3 effects run in an isolated worker, with macOS AppKit and Windows Win32 adapters for plugin windows.
- **AudioMesh delivery.** AAPI connects to the current Studio project. Choose a WorkUnit, add clips to a new asset draft, or open an existing asset on the Original source track. Delivery shows the resulting asset in Studio and can be undone there.
- **Local automation.** The Rust MCP helper reuses the desktop's search, audio preview, render and export services. Grant access only to selected libraries and output folders, and review or revoke clients in Settings.

## Find and edit audio

1. Import files or folders. SoundBot indexes their original paths and keeps the originals in place.
2. Filter by name, description, UCS category, tag, folder, format, duration, or channels. Organize results into groups and favorites.
3. Audition the waveform, select a region, and adjust gain or fades. Use the master audition effects chain or open the multitrack workspace for trim, overlap, crossfades, pan curves, mute, solo, and track effects.
4. Render a new 16-bit or 24-bit PCM WAV, drag it to your DAW, or deliver it through the active middleware connection.

The native decoder covers WAV, MP3, FLAC, AIFF and AIF, Ogg, M4A, AAC, and WMA. Formats that need browser conversion use a PCM preview cache keyed by the source fingerprint.

## Deliver to game audio middleware

![SoundBot connected to AudioMesh Studio and editing the original source of an existing asset](docs/images/rust-audiomesh-workspace.png)

| Target | Workflow |
| --- | --- |
| **AudioMesh Studio** | Connect over AAPI v1. Choose a WorkUnit and **Add asset**, or select an existing asset to load its original waveform. New deliveries create an Asset, linked Sound and Play Event. Choose a Bank when the project has several, accept the single available Bank, or deliver to a project with no Bank. Review or undo the change in Studio. |
| **Wwise** | Connect to local WAAPI to browse editable Sound SFX sources. Eligible mono or stereo PCM WAV writeback checks the original fingerprint and keeps a backup. |
| **FMOD Studio and CRI Atom Craft** | Use the experimental folder adapters to render WAV for manual import. Real host-project verification remains pending. |

[AudioMesh](https://github.com/Huckrick/AudioMesh) · [Connection, format and recovery guide](docs/middleware.md#english)

## Connect an MCP client

![Automation & MCP settings in SoundBot v2.0.1](docs/images/rust-automation.png)

In **Settings → Automation & MCP**, authorize a client for specific libraries and export folders, then copy the installed configuration. Keep SoundBot open while the client uses the local STDIO helper. A typical workflow is `get_context` → `search_sounds` → `get_audio_previews` → `render_mix` → `export_audio`. Use `get_job` to wait for render and export jobs. Preview audio goes to the connected client, whose model hosting and data policy determine how it is handled. Local search works independently of MCP and external AI providers. [Tool contract and setup](docs/automation.md)

## Architecture

| Layer | Implementation |
| --- | --- |
| Desktop shell | **Electron 45** and a JavaScript/HTML/CSS renderer, with a sandboxed context bridge. Electron handles native dialogs, drag-out, platform credentials, and Chromium playback. |
| Native service | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**. The Electron parent starts and supervises the authenticated loopback service. |
| Catalog | **SQLite** WAL and FTS5 through native SQLite bindings. Rust performs imports, source reconciliation, library upgrades, and bounded waveform caching. UCS workbooks are parsed using **quick-xml** and **miniz_oxide**. |
| Audio | **FFmpeg 8** dynamic libraries, Rust mixing and built-in effect processing, and **hound** for WAV. The VST3 worker uses the vendored **Steinberg VST3** ABI bindings. |
| Automation and integrations | Rust **MCP JSON-RPC over STDIO**, local HTTP for **AudioMesh AAPI**, **WebSocket/WAMP** for Wwise WAAPI, and folder-based delivery for FMOD and CRI. The optional assistant uses the system curl for provider HTTPS while keeping library search local. |

## Build the Rust installers

Use Node.js 24.22.3, Rust 1.100.1, Python 3 for the verification tools, and the pinned MiSans assets. On Windows, build the media libraries in an MSYS2 UCRT64 shell with GCC. The pinned FFmpeg 8.1.4 source is verified before compilation, and the verified Windows SQLite DLL is bundled with the application.

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

The macOS package is ad-hoc signed and the Windows installer is unsigned. The release workflow installs each package on its matching runner, checks the Rust backend with an empty `PATH`, and runs the desktop and catalog migration tests. [Build and verification workflow](.github/workflows/native-release.yml) · [Migration details](MIGRATION_STATUS.md)

## Languages and license

The interface supports English, Simplified Chinese, Traditional Chinese, Japanese, Brazilian Portuguese, and Spanish. **Settings → About** includes MiSans attribution and the component credits.

SoundBot is maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). Fonts, audio fixtures, and third-party components retain their respective terms. [Credits](docs/credits.md) · [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose)
