# SoundBot

**Version / 版本:** 2.0.2<br>
**Status / 状态:** Stable / 稳定版<br>

## SoundBot v2.0.2

SoundBot v2.0.2 aligns local middleware discovery and WAV delivery with **AudioMesh Studio v0.4.1**'s pure AudioMesh AAPI v1 protocol and carries forward the native Rust backend and elevated Windows automation security fix.

- **AudioMesh v0.4.1 AAPI v1 Alignment.** Automatically discovers running AudioMesh Studio sessions under `com.astresonic.audiomesh.studio/aapi` (`AUDIOMESH_AAPI_REGISTRY`), uploads rendered WAVs with `X-AudioMesh-Filename`, and unifies internal middleware host identifiers to `audiomesh` (while seamlessly migrating saved host preferences).
- **Windows Elevated Automation Security Fix.** Handles elevated Windows `TokenOwner` SIDs cleanly during local automation and MCP security checks.
- **Native Rust Backend, FFmpeg 8 & Verified Upgrades.** Standalone Rust service with verified official SQLite 3.55.0 x64 DLL on Windows, pinned FFmpeg 8.1.4 ABI-major libraries, isolated VST3 worker, and automatic verified `VACUUM INTO` backups for schema v0–v8 library upgrades.

### Downloads / 下载

- **Windows 10/11 x64:** `SoundBot-Setup-2.0.2.exe`
- **macOS 14+ Apple silicon:** `SoundBot-2.0.2-arm64.dmg`
- **Checksums / 校验清单:** `SHA256SUMS.txt`
- **Corresponding FFmpeg source / FFmpeg 源码:** `ffmpeg-8.1.4.tar.xz` (LGPL-2.1-or-later; license and build configuration are included inside the installation).

The macOS application is ad-hoc signed. The Windows installer ships unsigned.

[README](https://github.com/Huckrick/SoundBot/tree/v2.0.2) · [Automation & MCP](https://github.com/Huckrick/SoundBot/blob/v2.0.2/docs/automation.md) · [Native build workflow](https://github.com/Huckrick/SoundBot/blob/v2.0.2/.github/workflows/native-release.yml) · [GNU GPL v3 or later](https://github.com/Huckrick/SoundBot/blob/v2.0.2/LICENSE)
