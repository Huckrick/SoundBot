# SoundBot

**Version / 版本:** 2.0.1<br>
**Status / 状态:** Stable / 稳定版<br>

## SoundBot v2.0.1

The Windows x64 and macOS Apple silicon installers now run the native Rust backend under the existing SoundBot desktop application ID (`com.soundbot.app`), paired with a refreshed monochrome Liquid Glass interface.

- **Verified old-library upgrades.** Schema v9 opens in place. For schemas v0–v8, first launch writes and verifies a `VACUUM INTO` SQLite backup before upgrading. Windows bundles the checksum-verified official SQLite 3.55.0 x64 DLL (fixing the native open crash seen with CPython's SQLite DLL) and pinned FFmpeg 8.1.4 ABI-major DLLs.
- **Native audio, catalog & VST3.** Rust handles FTS5 search, indexing, metadata, waveforms, multitrack mixing, rendering, and WAV export; FFmpeg 8.1.4 supplies native decoding, resampling, and loudness analysis; VST3 runs in an isolated worker.
- **AudioMesh & Automation / MCP.** Click `＋` on a WorkUnit to draft a new asset or edit an existing source without SoundBank coupling in SoundBot, and authorize scoped local MCP clients in Settings.

### Downloads / 下载

- **Windows 10/11 x64:** `SoundBot-Setup-2.0.1.exe`
- **macOS 14+ Apple silicon:** `SoundBot-2.0.1-arm64.dmg`
- **Checksums / 校验清单:** `SHA256SUMS.txt`
- **Corresponding FFmpeg source / FFmpeg 源码:** `ffmpeg-8.1.4.tar.xz` (LGPL-2.1-or-later; license and build configuration are included inside the installation).

The macOS application is ad-hoc signed. The Windows installer ships unsigned.

[README](https://github.com/Huckrick/SoundBot/tree/v2.0.1) · [Automation & MCP](https://github.com/Huckrick/SoundBot/blob/v2.0.1/docs/automation.md) · [Native build workflow](https://github.com/Huckrick/SoundBot/blob/v2.0.1/.github/workflows/native-release.yml) · [GNU GPL v3 or later](https://github.com/Huckrick/SoundBot/blob/v2.0.1/LICENSE)
