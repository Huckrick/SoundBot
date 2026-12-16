# SoundBot

**Version / 版本:** 2.1.0<br>
**Status / 状态:** Stable / 稳定版<br>

## SoundBot v2.1.0

SoundBot v2.1.0 delivers a major leap in catalog responsiveness, waveform fidelity, universal MCP autonomy, and Wwise workflow speed—built on the native Rust 2024 + FFmpeg 8 backend with strictly read-only protection for original audio files.

- **Infinite Virtualized Catalog & Rust Speed Overhaul.** Replaces hard page limits with smooth infinite scrolling, lookahead waveform/artwork preloading, and delayed off-screen unloading. Backed by a bounded SQLite read pool, covering-index cursor seeks across all sort modes, `PRAGMA data_version`-cached facets/folders, parallel batch waveform decoding, SHA-256 deduplicated artwork caching, and native WAV fast-path probing.
- **True Mono/Stereo HiDPI Waveforms & 6400% Zoomed Bipolar Detail.** Continuous anti-aliased vector waveforms with on-demand high-resolution bipolar `[min, max]` zoomed region streaming (up to 6400%), a dedicated non-overlapping `L`/`R`/`M` channel axis gutter, per-channel loudness meters, DAW clip zoom repainting, and resilient window-level drag-range selection.
- **Empowered Universal MCP & AI Hub (11 Tools).** Works with Claude, Cursor, Codex, Antigravity, or any STDIO MCP client with a live green/gray presence indicator, folder scope control, zero-click `show_in_soundbot` auto-staging, non-destructive `organize_library` curation, and safe free export outside source folders—while keeping original files strictly read-only.
- **Wwise Add Audio, Folder Name Search & OS Locale Detection.** Workbench defaults to **Wwise** with new WAAPI **Add Audio** import (`ak.wwise.core.audio.import`) alongside **AudioMesh** AAPI v1 delivery; adds full-depth left-rail folder name search, instant workspace switching, and automatic OS language detection falling back to English (`en`).

### Downloads / 下载

- **Windows 10/11 x64:** `SoundBot-Setup-2.1.0.exe`
- **macOS 14+ Apple silicon:** `SoundBot-2.1.0-arm64.dmg`
- **Checksums / 校验清单:** `SHA256SUMS.txt`
- **Corresponding FFmpeg source / FFmpeg 源码:** `ffmpeg-8.1.4.tar.xz` (LGPL-2.1-or-later; license and build configuration are included inside the installation).

The macOS application is ad-hoc signed. The Windows installer ships unsigned.

[README](https://github.com/Huckrick/SoundBot/tree/v2.1.0) · [Automation & MCP](https://github.com/Huckrick/SoundBot/blob/v2.1.0/docs/automation.md) · [Native build workflow](https://github.com/Huckrick/SoundBot/blob/v2.1.0/.github/workflows/native-release.yml) · [GNU GPL v3 or later](https://github.com/Huckrick/SoundBot/blob/v2.1.0/LICENSE)
