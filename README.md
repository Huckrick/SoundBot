<p align="center">
  <img src="assets/soundbot.svg" alt="SoundBot logo" width="112">
</p>

<h1 align="center">SoundBot</h1>

<p align="center">
  <strong>Local-first sound library, HiDPI waveform &amp; multitrack editor, universal MCP hub, and game audio workbench.</strong><br>
  本地优先的高速音效库、高清波形与多轨编辑器、通用 MCP 自动化中枢与游戏音频工作台。
</p>

<p align="center">
  <a href="https://github.com/Huckrick/SoundBot/releases/latest"><img src="https://img.shields.io/badge/release-v2.1.0-18181b?style=flat-square&labelColor=09090b" alt="Release v2.1.0"></a>
  <a href="https://github.com/Huckrick/SoundBot/actions/workflows/validate.yml"><img src="https://img.shields.io/github/actions/workflow/status/Huckrick/SoundBot/validate.yml?branch=main&style=flat-square&label=CI&labelColor=09090b" alt="CI status"></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/backend-Rust%202024%20%C2%B7%20FFmpeg%208-27272a?style=flat-square&labelColor=09090b" alt="Rust 2024 and FFmpeg 8"></a>
  <a href="docs/automation.md"><img src="https://img.shields.io/badge/MCP-11%20Tools%20%C2%B7%20STDIO-27272a?style=flat-square&labelColor=09090b" alt="Universal MCP Server"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-3f3f46?style=flat-square&labelColor=09090b" alt="GPL-3.0-or-later License"></a>
</p>

<p align="center">
  <a href="#english">English</a> ·
  <a href="#简体中文">简体中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="#download-soundbot">Downloads</a> ·
  <a href="#workspace-walkthrough">Screenshots</a> ·
  <a href="docs/middleware.md#english">Workbench</a> ·
  <a href="docs/automation.md">MCP</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

![SoundBot v2.1.0 Dark Liquid Obsidian Glass library with folder hierarchy, tags, waveforms, region selection, and details inspector](docs/images/rust-library.png)

---

## English

### Why SoundBot

SoundBot brings instant offline sound search, true mono/stereo HiDPI waveform & multitrack editing, autonomous universal MCP collaboration, and direct game-audio middleware delivery together in one pure monochrome desktop workspace:

- **Native Rust 2024 Engine & Infinite Virtual Catalog**: Standalone Tokio + Hyper service with a bounded SQLite WAL/FTS5 read pool, covering-index cursor seeks across all sort modes, `PRAGMA data_version` caching, parallel batch waveform decoding, SHA-256 deduplicated cover-art caching, and infinite lookahead virtual scrolling with delayed off-screen unloading—built for smooth browsing across 10,000+ sounds with zero Python runtime required.
- **True Mono/Stereo HiDPI Waveforms & 6400% Zoom**: Continuous anti-aliased vector waveforms with on-demand high-resolution bipolar `[min, max]` zoomed region streaming (up to 6400%), a dedicated non-overlapping `L`/`R`/`M` channel axis gutter, per-channel loudness & VU meters, resilient window-level drag-range selection, and crisp Retina repainting when zooming DAW timeline clips.
- **Native FFmpeg 8 Engine & Isolated VST3 Host**: Pinned FFmpeg 8.1.4 libraries decode WAV, MP3, FLAC, AIFF/AIF, Ogg, M4A, AAC, and WMA, resample cleanly, and compute EBU R128 loudness (`LUFS` / `True Peak` / `LRA`). VST3 effects run in an isolated `soundbot-vst-worker` with native macOS AppKit and Windows Win32 editor windows.
- **Empowered Universal MCP Hub (11 Tools · Read-Only Iron Rule)**: Connect **Claude**, **Cursor**, **Codex**, **Antigravity**, or any STDIO MCP client with a live green/gray presence indicator, folder scope control, zero-click `show_in_soundbot` auto-staging, non-destructive `organize_library` curation, and safe free WAV export outside registered source folders—while guaranteeing original audio files on disk are strictly read-only.
- **Wwise & AudioMesh Workbench**: Default **Wwise** Workbench supports both WAAPI **Add Audio** (`ak.wwise.core.audio.import`) and source WAV replacement with automatic backup recovery, alongside **AudioMesh Studio** (AAPI v1) direct delivery, DAW clip drag-out, and experimental FMOD Studio / CRI Atom Craft folder adapters.

---

### Download SoundBot

The current source version is **v2.1.0 (stable)**.

| Platform | v2.1.0 Installer | Runtime Bundle |
| --- | --- | --- |
| **Windows 10 / 11 (x64)** | [SoundBot-Setup-2.1.0.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-Setup-2.1.0.exe) | Native Rust backend + FFmpeg 8.1.4 DLLs + official SQLite 3.55.0 DLL |
| **macOS 14+ (Apple silicon)** | [SoundBot-2.1.0-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-2.1.0-arm64.dmg) | Native Rust backend + FFmpeg 8.1.4 dylibs (ad-hoc signed) |
| **Verification & Sources** | [SHA256SUMS.txt](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SHA256SUMS.txt) · [ffmpeg-8.1.4.tar.xz](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/ffmpeg-8.1.4.tar.xz) | Checksums & corresponding LGPL-2.1 FFmpeg source |

> Close SoundBot before updating, then install over the previous stable release. Existing schema v9 libraries open in place, schema v0–v8 libraries back up (`VACUUM INTO`) and migrate automatically, and original audio files on disk are never moved or modified. The macOS app is ad-hoc signed and the Windows installer ships unsigned. [Release v2.1.0](https://github.com/Huckrick/SoundBot/releases/tag/v2.1.0)

---

### What's New in v2.1.0

- **Infinite Virtual Catalog & Rust Performance Overhaul**: Removed hard page limits with smooth infinite scrolling, proactive lookahead preloading, and delayed off-screen unloading; added a bounded SQLite read pool, covering-index cursor pagination, versioned facet/folder caches, parallel waveform batch decoding, SHA-256 deduplicated artwork caching, and native WAV fast-path probing & odd-chunk RIFF padding support.
- **True Mono/Stereo HiDPI Waveforms, 6400% Zoom & Bulletproof Selection**: Replaced blocky zoomed bars with continuous vector envelopes and millisecond-fast zoomed bipolar `[min, max]` region streaming up to 6400%, moved `L`/`R`/`M` labels to a dedicated non-overlapping left gutter, added per-channel loudness/VU meters, fixed DAW clip zoom blur, and rebuilt drag-range selection with resilient `window` listeners.
- **Universal 11-Tool MCP & API Hub**: Redesigned the right-hand AI panel into a unified MCP & API Hub with live green/gray presence, clean client names, folder scope locking, zero-click `show_in_soundbot` auto-staging, non-destructive `organize_library` tagging/grouping, and safe free export while keeping original files strictly read-only.
- **Wwise Add Audio, Folder Name Search & OS Locale Detection**: Workbench defaults to **Wwise** with new WAAPI **Add Audio** import (`ak.wwise.core.audio.import`), instant workspace switching, full-depth left-rail folder name search replacing redundant "All Sounds" entries, and automatic OS language detection falling back to English (`en`).

---

### Workspace Walkthrough

#### Multitrack Workbench & Middleware Delivery (Wwise & AudioMesh)
Switch effortlessly between the Library and the streamlined **Workbench**. Connect to **Wwise** over local WAAPI to replace existing `Originals` WAVs (with automatic backup recovery) or click **`＋`** to **Add Audio** directly into target containers and Work Units. Switch to [AudioMesh Studio](https://github.com/Huckrick/AudioMesh) over local AAPI v1 for bankless WorkUnit `＋` new-asset drafts and one-click replacement, or use experimental folder adapters for **FMOD Studio** and **CRI Atom Craft**.

![SoundBot connected to AudioMesh Studio with a three-track staggered layered mix, fade curves, and docked library](docs/images/rust-audiomesh-workspace.png)

#### Universal MCP & API Hub
Toggle MCP on from the right-hand **AI & MCP Hub** (or **Settings → Automation & MCP**), pick a folder scope, and copy ready-to-use STDIO configurations for **Claude Code / Desktop**, **Cursor**, **Codex**, **Antigravity**, or generic JSON/CLI clients. Connected agents light up the topbar green status pill and autonomously run `get_context`, `browse_library`, `search_sounds`, `inspect_sounds`, `get_audio_previews`, `organize_library`, `show_in_soundbot`, `render_mix`, and `export_audio` while original source audio stays strictly read-only. [Tool contract & setup](docs/automation.md)

![SoundBot v2.1.0 Dark Liquid Obsidian Glass Universal MCP & API Hub showing live Claude connection, one-click JSON config, and stereo waveform](docs/images/rust-automation.png)

#### Audition Mastering, Per-Channel Loudness & Dual Liquid Glass Themes
Inspect integrated **LUFS**, **True Peak (dBTP)**, **LRA**, and per-channel L/R meters right beside your waveform, engage built-in **Normalize**, **Parametric EQ**, **Compressor**, **Limiter**, **Reverb**, or third-party **VST3** plug-ins, drag any selected region straight into your DAW, and switch cleanly between Dark Liquid Obsidian Glass and Light Liquid Porcelain Glass.

![SoundBot Light Liquid Frost Glass theme showing source EBU R128 loudness analysis, Parametric EQ curve, and active waveform selection](docs/images/rust-light-theme.png)

---

### Architecture

| Layer | Technology & Responsibilities |
| --- | --- |
| **Desktop Shell** | **Electron 45** + HTML/CSS/JS renderer with a sandboxed context bridge for native dialogs, DAW drag-out, platform credentials, OS locale detection, and Chromium audio playback. |
| **Native Service** | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**, supervised by Electron over an authenticated `127.0.0.1` loopback IPC channel. |
| **Catalog & Search** | **SQLite** WAL & FTS5 via bounded native read pool (bundled official SQLite 3.55.0 DLL on Windows), covering-index cursor pagination, full-depth folder name search, bounded waveform & SHA-256 artwork caches, and UCS workbook parser (**quick-xml** + **miniz_oxide**). |
| **Audio & VST3** | Pinned **FFmpeg 8.1.4** dynamic libraries (LGPL-2.1-or-later), native WAV fast-path reader & bipolar region streamer, Rust multitrack mixing & DSP, **hound** WAV I/O, and isolated **`soundbot-vst-worker`** with vendored Steinberg VST3 ABI bindings. |
| **Integrations** | Rust **11-tool STDIO MCP JSON-RPC 2.0**, **WebSocket/WAMP** for Wwise WAAPI (replace & `audio.import`), local HTTP for **AudioMesh AAPI v1**, folder adapters for FMOD/CRI, and system `curl` for optional API chat providers. |

---

### Build from Source

Requires Node.js 24.22.3, Rust 1.100.1, Python 3.12 (verification tools), and pinned MiSans fonts. On Windows, compile `native-media` inside an MSYS2 UCRT64 shell (`make`, `mingw-w64-ucrt-x86_64-gcc`, `mingw-w64-ucrt-x86_64-winpthreads`).

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

[Build & verification workflow](.github/workflows/native-release.yml) · [Workbench & middleware guide](docs/middleware.md#english) · [Migration status](MIGRATION_STATUS.md) · [Credits](docs/credits.md)

---

### Languages & License

SoundBot automatically follows your operating system language on first launch (falling back to **English** for unadapted languages) and includes English, 简体中文, 繁體中文, 日本語, Português (Brasil), and Español (**Settings → General → Language**). Maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). [Report an issue](https://github.com/Huckrick/SoundBot/issues/new/choose)

---

## 简体中文

### 为什么选择 SoundBot

SoundBot 将极速本机无限流检索、真单/立体声高清波形与多轨混音编辑、全权通用 MCP 自动化中枢，以及游戏音频中间件直连交付整合在一套纯粹的黑白灰桌面工作台中：

- **原生 Rust 2024 引擎与无限流虚拟音效库**：独立 Tokio + Hyper 服务搭载有界 SQLite WAL/FTS5 读连接池、全排序覆盖索引游标翻页、`PRAGMA data_version` 缓存、并行批量波形解码与 SHA-256 去重封面缓存；前端取消页数限制，支持顺滑无限滚动预加载与离屏延迟卸载，万级音效库依然丝滑且零 Python 运行时依赖。
- **真单/立体声高清波形与 6400% 无马赛克缩放**：采用连续抗锯齿矢量包络与按需局部双极性 `[min, max]` 波形流（最高 6400% 缩放直视正负波形震荡），独立左侧 `L`/`R`/`M` 声道轴槽绝不遮挡波形，配套分声道响度与电平表、防丢焦稳定框选与工作台剪辑缩放高清重绘。
- **固定版本 FFmpeg 8 与独立 VST3 进程**：内置 FFmpeg 8.1.4 动态库解码 WAV、MP3、FLAC、AIFF/AIF、Ogg、M4A、AAC、WMA 并执行重采样与 EBU R128 响度分析（`LUFS` / `True Peak` / `LRA`）；VST3 插件运行在隔离工作进程 `soundbot-vst-worker` 中，原生支持 macOS AppKit 与 Windows Win32 界面。
- **全权通用 MCP 交互中枢（11 项工具 · 原样本只读铁律）**：支持 **Claude**、**Cursor**、**Codex**、**Antigravity** 等任意 STDIO MCP 客户端，顶栏与右侧面板实时展示绿/灰连接态与客户端名，支持锁定检索目录、零点击 `show_in_soundbot` 自动主界面展示、非破坏性标签/分组整理与源目录外自由安全导出，严守原始音频文件只读不改的铁律。
- **Wwise 与 AudioMesh 工作台**：默认连接 **Wwise**（WAAPI）支持「新增音频」直接导入新 Sound SFX 与替换源 WAV（含自动备份恢复），同时完整支持 **AudioMesh Studio**（AAPI v1）直连交付、选区拖入任意 DAW 及 FMOD / CRI 实验性目录导出。

---

### 下载与升级

当前源码版本为 **v2.1.0（稳定版）**。

| 平台 | v2.1.0 安装包 | 运行时内容 |
| --- | --- | --- |
| **Windows 10 / 11（x64）** | [SoundBot-Setup-2.1.0.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-Setup-2.1.0.exe) | 原生 Rust 后端 + FFmpeg 8.1.4 DLL + 官方 SQLite 3.55.0 DLL |
| **macOS 14+（Apple Silicon）** | [SoundBot-2.1.0-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SoundBot-2.1.0-arm64.dmg) | 原生 Rust 后端 + FFmpeg 8.1.4 dylib（ad-hoc 签名） |
| **校验与对应源码** | [SHA256SUMS.txt](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/SHA256SUMS.txt) · [ffmpeg-8.1.4.tar.xz](https://github.com/Huckrick/SoundBot/releases/download/v2.1.0/ffmpeg-8.1.4.tar.xz) | SHA-256 校验清单与 LGPL-2.1 FFmpeg 源码包 |

> 升级前请先关闭旧版 SoundBot 再直接覆盖安装。schema v9 音效库可直接读取，schema v0–v8 旧库会自动执行 `VACUUM INTO` 备份后事务升级。macOS 安装包使用 ad-hoc 签名，Windows 安装包未签名。[查看 v2.1.0 发行页](https://github.com/Huckrick/SoundBot/releases/tag/v2.1.0)

---

### v2.1.0 核心更新

- **无限滚动虚拟列表与 Rust 内存/读取提速**：移除硬页数上限，支持滚动提前预加载波形/封面与离屏延迟卸载；底层重构为有界 SQLite 读连接池、全排序覆盖索引游标翻页、版本化缓存、并行批量波形解码、SHA-256 封面去重缓存，并修复奇数尾块 RIFF WAV 解析与原生头快速探针，彻底消除离屏画布与 `OfflineAudioContext` 内存泄露。
- **真单/立体声高清波形、6400% 缩放与稳固框选**：升级为连续抗锯齿矢量包络 + 毫秒级局部高清双极性 `[min, max]` 波形接口，彻底消除放大马赛克（含工作台多轨剪辑缩放重绘）；`L`/`R`/`M` 声道标独立外置至左侧轴槽不再重叠波形；重构为全局 `window` 事件追踪，彻底修复快速拖拽框选丢失。
- **通用 11 工具 MCP 与 API 交互中枢**：右侧 AI 面板升级为通用 MCP/API 中枢，提供绿/灰实时连接灯（仅显示客户端名）、文件夹检索范围锁定、AI 选音自动主界面展示、标签/分组自动整理与安全自由导出，同时严格保护原始音效样本只读。
- **Wwise 新增音频、文件夹搜索与系统语言自适应**：工作台默认显示 **Wwise** 并新增 WAAPI「新增音频」导入；音效库/工作台瞬间切换；左侧栏移除冗余「全部素材/全部收藏」并新增全层级文件夹名称搜索；首次启动自动跟随系统语言，未适配语言默认显示英文。

---

### 核心工作台一览

- **Wwise & AudioMesh 多轨工作台**：默认连接 **Wwise**（WAAPI）可直接对目标容器/工作单元点击「＋」导入新 Sound SFX 或替换源 WAV（自动备份可恢复）；亦可随时切换至 [AudioMesh Studio](https://github.com/Huckrick/AudioMesh)（AAPI v1）进行多轨错位叠层、淡入淡出曲线、交叉淡化与声像包络编辑并一键交付，或使用 FMOD / CRI 实验性目录导出。[中间件指南](docs/middleware.md)
- **通用 MCP 与 API 交互中枢**：在右侧面板一键启用 MCP 并一键复制适配 **Claude Code / Desktop**、**Cursor**、**Codex**、**Antigravity** 等客户端的 STDIO 配置，本地检索完全离线运行，AI 可在严守原文件只读的前提下自主浏览、挑音、分类整理、实时展示与导出。[协议与配置文档](docs/automation.md)
- **母带试听、分声道响度分析与双主题**：实时查看原素材 **LUFS / True Peak / LRA** 与分声道电平，启用内置 **标准化**、**参数均衡器（EQ）**、**压缩**、**限制**、**混响** 及第三方 **VST3** 插件，拖动选区即可直接拖入 DAW，并随时在深色与浅色液态玻璃主题间切换。

---

### 从源码构建

需要 Node.js 24.22.3、Rust 1.100.1、Python 3.12（校验脚本）及固定版本 MiSans 字体；Windows 请在 MSYS2 UCRT64 环境安装 `make`、`mingw-w64-ucrt-x86_64-gcc` 与 `mingw-w64-ucrt-x86_64-winpthreads` 后执行：

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

首次启动自动跟随系统语言（未适配语言默认英文），内置简体中文、繁體中文、日本語、English、Português (Brasil) 与 Español 六种语言（**设置 → 常规 → 语言**）。遵循 [GPL-3.0-or-later](LICENSE) 协议，由 [Huckrick](https://github.com/Huckrick) 维护。[致谢与第三方声明](docs/credits.md) · [问题反馈](https://github.com/Huckrick/SoundBot/issues/new/choose)
