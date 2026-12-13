# SoundBot

**Version / 版本:** 2.0.1<br>
**Status / 状态:** Stable / 稳定版<br>

## SoundBot v2.0.1

The Windows x64 and macOS Apple silicon installers now run the native Rust backend under the existing SoundBot desktop application ID. Electron continues to provide the library, waveform editor and middleware workspace.

- **Existing libraries.** Schema v9 is read in place. For schemas v0–v8, the upgrade writes and checks an SQLite backup before applying changes. Windows ships the official SQLite 3.55.0 DLL, replacing the DLL that caused a native crash on database open during upgrade testing.
- **Native audio and catalog.** Rust handles indexing, metadata, waveforms, PCM processing, rendering and export. FFmpeg 8.1.4 supplies native decoding and resampling. VST3 runs in a separate worker.
- **Automation and middleware.** Scoped MCP can search, audition, render and export audio. AudioMesh AAPI supports selecting an original source or sending a new asset and reviewing it in Studio.

### Downloads

- **Windows x64:** `SoundBot-Setup-2.0.1.exe`
- **macOS Apple silicon:** `SoundBot-2.0.1-arm64.dmg`
- **Checksums:** `SHA256SUMS.txt`
- **Corresponding FFmpeg source:** `ffmpeg-8.1.4.tar.xz`. The shared libraries use LGPL-2.1-or-later. The installation includes the license and build configuration.

The macOS application is ad-hoc signed. The Windows installer ships unsigned.

[README](https://github.com/Huckrick/SoundBot/tree/v2.0.1) · [Automation](https://github.com/Huckrick/SoundBot/blob/v2.0.1/docs/automation.md) · [Native build](https://github.com/Huckrick/SoundBot/blob/v2.0.1/.github/workflows/native-release.yml) · [GNU GPL v3 or later](https://github.com/Huckrick/SoundBot/blob/v2.0.1/LICENSE)
