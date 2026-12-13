<p align="center">
  <img src="assets/soundbot.svg" alt="SoundBot logo" width="112">
</p>

<h1 align="center">SoundBot</h1>

<p align="center">
  <strong>Local-first sound library, multitrack editor, and game audio middleware workspace.</strong><br>
  本地优先的音效库、多轨音频编辑器与游戏音频中间件工作台。
</p>

<p align="center">
  <a href="https://github.com/Huckrick/SoundBot/releases/latest"><img src="https://img.shields.io/badge/release-v2.0.1-18181b?style=flat-square&labelColor=09090b" alt="Release v2.0.1"></a>
  <a href="https://github.com/Huckrick/SoundBot/actions/workflows/validate.yml"><img src="https://img.shields.io/github/actions/workflow/status/Huckrick/SoundBot/validate.yml?branch=main&style=flat-square&label=CI&labelColor=09090b" alt="CI status"></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/backend-Rust%202024%20%C2%B7%20FFmpeg%208-27272a?style=flat-square&labelColor=09090b" alt="Rust 2024 and FFmpeg 8"></a>
  <a href="docs/automation.md"><img src="https://img.shields.io/badge/MCP-stdio%20JSON--RPC%202.0-27272a?style=flat-square&labelColor=09090b" alt="MCP Server"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-3f3f46?style=flat-square&labelColor=09090b" alt="GPL-3.0-or-later License"></a>
</p>

<p align="center">
  <a href="#english">English</a> ·
  <a href="#简体中文">简体中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="#download-soundbot">Downloads</a> ·
  <a href="#workspace-walkthrough">Screenshots</a> ·
  <a href="docs/middleware.md#english">Middleware</a> ·
  <a href="docs/automation.md">MCP</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

![SoundBot v2.0.1 Dark Liquid Obsidian Glass library with folder hierarchy, tags, waveforms, region selection, and details inspector](docs/images/rust-library.png)

---

## English

### Why SoundBot

SoundBot brings instant offline sound search, nondestructive waveform & multitrack editing, and direct game-audio middleware delivery together in one pure monochrome desktop workspace:

- **Native Rust 2024 Backend**: Standalone Tokio + Hyper service owns SQLite WAL & FTS5 indexing, metadata, bounded waveform caching, multitrack PCM mixing, WAV rendering, middleware integration, and local MCP automation—zero Python runtime required in production installers.
- **Instant Local Search & Safe Upgrades**: Search across filenames, descriptions, tags, folders, and UCS categories with Unicode normalization, CJK unigram/bigram indexing, and removable filter chips. Upgrading from schema v0–v8 creates and verifies a `VACUUM INTO` SQLite backup (`soundbot.db.pre-v<N>-to-v9.bak`) before migrating in place.
- **Native FFmpeg 8 Engine & Isolated VST3 Host**: Pinned FFmpeg 8.1.4 libraries decode WAV, MP3, FLAC, AIFF/AIF, Ogg, M4A, AAC, and WMA, resample cleanly, and compute EBU R128 loudness (`LUFS` / `True Peak` / `LRA`). VST3 effects run in an isolated `soundbot-vst-worker` with native macOS AppKit and Windows Win32 editor windows.
- **Direct AudioMesh & Wwise Delivery + Scoped MCP**: Layer tracks and send rendered WAVs straight to **AudioMesh Studio** (AAPI v1) or **Wwise** (WAAPI), drag clips directly into any DAW, or authorize AI coding agents over local **STDIO MCP** with per-library and per-folder access control.

---

### Download SoundBot

The current source version is **v2.0.1 (stable)**.

| Platform | v2.0.1 Installer | Runtime Bundle |
| --- | --- | --- |
| **Windows 10 / 11 (x64)** | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) | Native Rust backend + FFmpeg 8.1.4 DLLs + official SQLite 3.55.0 DLL |
| **macOS 14+ (Apple silicon)** | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) | Native Rust backend + FFmpeg 8.1.4 dylibs (ad-hoc signed) |
| **Verification & Sources** | [SHA256SUMS.txt](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SHA256SUMS.txt) · [ffmpeg-8.1.4.tar.xz](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/ffmpeg-8.1.4.tar.xz) | Checksums & corresponding LGPL-2.1 FFmpeg source |

> Close SoundBot before updating, then install over the previous stable release. Existing schema v9 libraries open in place, schema v0–v8 libraries back up and migrate automatically, and original audio files on disk are never moved or modified. The macOS app is ad-hoc signed and the Windows installer ships unsigned. [Release v2.0.1](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1)

---

### What's New in v2.0.1

- **Production Rust Desktop Service**: Switched both Windows x64 and macOS arm64 installers to the standalone Rust backend under `com.soundbot.app`, preserving existing profiles and verified on both platforms with empty-`PATH` and installed-app smoke checks.
- **Verified Windows Old-Library Migration**: Bundled the SHA-256 verified official SQLite 3.55.0 x64 DLL (resolving the native open access violation seen with CPython's SQLite DLL), static-winpthread FFmpeg 8.1.4 ABI-major DLLs, safe Win32 DLL path loading, and canonical Windows folder filtering.
- **Refreshed Monochrome Liquid Glass UI**: Rebuilt dark (*Liquid Obsidian Glass*) and light (*Liquid Frost Glass*) themes with layered glass depth, unified pill controls, restrained scrollbars, and consistent inspector hierarchy.
- **Bankless AudioMesh AAPI v1 Workflow**: Click **`＋`** on any WorkUnit to draft a new asset or pick an existing asset to replace its original WAV—without SoundBank coupling inside SoundBot—with automatic source-hash refresh and single-step Undo in Studio.

---

### Workspace Walkthrough

#### AudioMesh Multitrack Workspace & Middleware Delivery
Connect directly to running [AudioMesh Studio](https://github.com/Huckrick/AudioMesh) over local AAPI v1. Click **`＋`** on a WorkUnit to draft a new asset or select an existing asset to load its source WAV onto **Original source**, layer clips from the docked library with fade handles, crossfades, and pan curves, and click **Deliver to AudioMesh**. Also supports **Wwise** WAAPI writeback (with automatic backup recovery) and experimental folder adapters for **FMOD Studio** and **CRI Atom Craft**.

![SoundBot connected to AudioMesh Studio with a three-track staggered layered mix, fade curves, and docked library](docs/images/rust-audiomesh-workspace.png)

#### Scoped Local Automation & MCP Server
In **Settings → Automation & MCP**, enable local automation, choose exact libraries and export directories for each client, and copy the STDIO MCP snippet. Connected clients (`Codex`, `Claude Desktop`, `Antigravity`, `Cursor`) run `get_context` → `search_sounds` → `get_audio_previews` → `render_mix` → `export_audio` (polling async tasks via `get_job`) while keeping local library search 100% offline. [Tool contract & setup](docs/automation.md)

![SoundBot Dark Liquid Obsidian Glass Automation & MCP settings showing an authorized Codex client](docs/images/rust-automation.png)

#### Audition Mastering, Loudness Analysis & Light Theme
Inspect integrated **LUFS**, **True Peak (dBTP)**, and **LRA** right beside your waveform, engage the built-in **Normalize**, **Parametric EQ**, **Compressor**, **Limiter**, **Reverb**, or third-party **VST3** plug-ins, drag any selected region straight into your DAW, and switch effortlessly between Dark Obsidian Glass and Light Frost Glass.

![SoundBot Light Liquid Frost Glass theme showing source EBU R128 loudness analysis, Parametric EQ curve, and active waveform selection](docs/images/rust-light-theme.png)

---

### Architecture

| Layer | Technology & Responsibilities |
| --- | --- |
| **Desktop Shell** | **Electron 45** + HTML/CSS/JS renderer with a sandboxed context bridge for native dialogs, DAW drag-out, platform credentials, and Chromium audio playback. |
| **Native Service** | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**, supervised by Electron over an authenticated `127.0.0.1` loopback IPC channel. |
| **Catalog & Search** | **SQLite** WAL & FTS5 via native SQLite bindings (bundled official SQLite 3.55.0 DLL on Windows), bounded waveform cache, and UCS workbook parser (**quick-xml** + **miniz_oxide**). |
| **Audio & VST3** | Pinned **FFmpeg 8.1.4** dynamic libraries (LGPL-2.1-or-later), Rust multitrack mixing & DSP, **hound** WAV I/O, and isolated **`soundbot-vst-worker`** with vendored Steinberg VST3 ABI bindings. |
| **Integrations** | Rust **MCP JSON-RPC over STDIO**, local HTTP for **AudioMesh AAPI v1**, **WebSocket/WAMP** for Wwise WAAPI, folder adapters for FMOD/CRI, and system `curl` for optional assistant providers. |

---

### Build from Source

Requires Node.js 24.22.3, Rust 1.100.1, Python 3.12 (verification tools), and pinned MiSans fonts. On Windows, compile `native-media` inside an MSYS2 UCRT64 shell (`make`, `mingw-w64-ucrt-x86_64-gcc`, `mingw-w64-ucrt-x86_64-winpthreads`).

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

[Build & verification workflow](.github/workflows/native-release.yml) · [Middleware guide](docs/middleware.md#english) · [Migration status](MIGRATION_STATUS.md) · [Credits](docs/credits.md)

---

### Languages & License

SoundBot includes English, 简体中文, 繁體中文, 日本語, Português (Brasil), and Español (**Settings → General → Language**). Maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). [Report an issue](https://github.com/Huckrick/SoundBot/issues/new/choose)

---

## 简体中文

### 为什么选择 SoundBot

SoundBot 将极速本机音效检索、无损波形与多轨混音编辑，以及游戏音频中间件直连交付整合在一套纯粹的黑白灰桌面工作台中：

- **原生 Rust 2024 后端**：独立 Tokio + Hyper 服务全面负责 SQLite WAL 与 FTS5 检索、元数据、波形缓存、多轨 PCM 混音、WAV 渲染、中间件交付与本机 MCP 自动化，正式安装包无需 Python 运行时。
- **极速本地检索与安全旧库升级**：支持文件名、描述、标签、文件夹与 UCS 分类组合检索，内置 Unicode 归一化、中文单字/双字索引与可自主删减的筛选标签条。v0–v8 旧库首次升级前自动执行 `VACUUM INTO` 备份并校验（`soundbot.db.pre-v<N>-to-v9.bak`），原盘音频文件不会被移动或改动。
- **固定版本 FFmpeg 8 与独立 VST3 进程**：内置 FFmpeg 8.1.4 动态库解码 WAV、MP3、FLAC、AIFF/AIF、Ogg、M4A、AAC、WMA 并执行重采样与 EBU R128 响度分析（`LUFS` / `True Peak` / `LRA`）；VST3 插件运行在隔离工作进程 `soundbot-vst-worker` 中，原生支持 macOS AppKit 与 Windows Win32 界面。
- **AudioMesh / Wwise 直连与作用域 MCP**：在多轨时间线叠层混音后直接交付到 **AudioMesh Studio**（AAPI v1）或 **Wwise**（WAAPI），支持选区拖拽到任意 DAW，也可通过本机 **STDIO MCP** 按音效库与导出目录粒度授权 AI 客户端协作。

---

### 下载与升级

当前源码版本为 **v2.0.1（稳定版）**。

| 平台 | v2.0.1 安装包 | 运行时内容 |
| --- | --- | --- |
| **Windows 10 / 11（x64）** | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) | 原生 Rust 后端 + FFmpeg 8.1.4 DLL + 官方 SQLite 3.55.0 DLL |
| **macOS 14+（Apple Silicon）** | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) | 原生 Rust 后端 + FFmpeg 8.1.4 dylib（ad-hoc 签名） |
| **校验与对应源码** | [SHA256SUMS.txt](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SHA256SUMS.txt) · [ffmpeg-8.1.4.tar.xz](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/ffmpeg-8.1.4.tar.xz) | SHA-256 校验清单与 LGPL-2.1 FFmpeg 源码包 |

> 升级前请先关闭旧版 SoundBot 再直接覆盖安装。schema v9 音效库可直接读取，schema v0–v8 旧库会自动备份后事务升级。macOS 安装包使用 ad-hoc 签名，Windows 安装包未签名。[查看 v2.0.1 发行页](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1)

---

### v2.0.1 核心更新

- **正式切换生产级 Rust 后端**：Windows x64 与 macOS arm64 正式安装包全面切换至原生 Rust 服务（沿用 `com.soundbot.app` 与既有配置目录），并在双端完成空 `PATH` 与实装应用全流程冒烟验收。
- **彻底修复 Windows 旧库升级与原生库加载**：Windows 内置经 SHA-256 校验的官方 SQLite 3.55.0 x64 DLL（解决此前 Python 附带 SQLite DLL 打开旧库时的访问冲突崩溃）、静态链接 `winpthread` 的 FFmpeg 8.1.4 ABI 主版本 DLL、安全 Win32 DLL 路径加载与 Windows 目录筛选归一化。
- **全新黑白灰液态玻璃双主题 UI**：保留 SoundBot 纯粹的单色审美，重塑深色（曜黑液态玻璃）与浅色（霜白液态玻璃）双主题层次、统一胶囊控件、克制细滚动条与清晰信息排版。
- **无 Bank 耦合的 AudioMesh AAPI v1 工作流**：在左侧工程树任意工作单元点击 **`＋`** 即可起草新素材，或点选已有素材替换原音；SoundBank 归属留给 AudioMesh Studio 管理，支持源哈希过期自动刷新并在 Studio 一键撤销。

---

### 核心工作台一览

- **AudioMesh 多轨与中间件工作台**：连接本机 [AudioMesh Studio](https://github.com/Huckrick/AudioMesh) 后，在多轨时间线对主源与停靠音效库素材进行错位叠层、淡入淡出曲线、重叠交叉淡化与声像包络编辑，一键「交付到 AudioMesh」；同时支持 Wwise WAAPI 写回（含备份恢复）与 FMOD / CRI 实验性目录导出。[中间件指南](docs/middleware.md)
- **本机自动化与 MCP 服务**：在 **设置 → 自动化与 MCP** 启用访问并勾选允许的音效库与导出目录，复制 STDIO 配置即可接入 `Codex`、`Claude Desktop`、`Antigravity` 等客户端，本地检索完全离线运行。[协议与配置文档](docs/automation.md)
- **母带试听、响度分析与浅色主题**：实时查看原素材 **LUFS / True Peak / LRA**，启用内置 **标准化**、**参数均衡器（EQ）**、**压缩**、**限制**、**混响** 及第三方 **VST3** 插件，拖动选区即可直接拖入 DAW，并随时在深色与浅色液态玻璃主题间切换。

---

### 从源码构建

需要 Node.js 24.22.3、Rust 1.100.1、Python 3.12（校验脚本）及固定版本 MiSans 字体；Windows 请在 MSYS2 UCRT64 环境安装 `make`、`mingw-w64-ucrt-x86_64-gcc` 与 `mingw-w64-ucrt-x86_64-winpthreads` 后执行：

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

内置简体中文、繁體中文、日本語、English、Português (Brasil) 与 Español 六种语言（**设置 → 常规 → 语言**）。遵循 [GPL-3.0-or-later](LICENSE) 协议，由 [Huckrick](https://github.com/Huckrick) 维护。[致谢与第三方声明](docs/credits.md) · [问题反馈](https://github.com/Huckrick/SoundBot/issues/new/choose)
