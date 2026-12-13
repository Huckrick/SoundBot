<p align="center"><img src="assets/soundbot.svg" alt="SoundBot logo" width="112"></p>

<h1 align="center">SoundBot</h1>

<p align="center"><strong>Local-first sound effects library, multitrack editor, and game audio middleware workspace.</strong><br>本地优先的音效库、多轨音频编辑器与游戏音频中间件工作台。</p>

<p align="center"><a href="#english">English</a> · <a href="#简体中文">简体中文</a> · <a href="README.ja.md">日本語</a> · <a href="https://github.com/Huckrick/SoundBot/releases/latest">Downloads / 下载</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">GPL-3.0-or-later</a></p>

![SoundBot v2.0.1 Dark Liquid Glass library with folder hierarchy, tags, waveforms, and details inspector](docs/images/rust-library.png)

---

## English

### Downloads and library upgrades

The current source version is **v2.0.1 (stable)**.

| Platform | Installer |
| --- | --- |
| Windows 10 / 11 (x64) | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) |
| macOS 14+ (Apple silicon) | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) |

Close SoundBot before updating, then install over the previous stable release. v2.0.1 reuses the stable desktop profile and opens existing schema v9 libraries in place. For schema v0–v8 libraries, the first launch creates and verifies a `VACUUM INTO` SQLite backup (`soundbot.db.pre-v<N>-to-v9.bak`) before upgrading, preserving asset UUIDs, source paths, tags, folder exclusions, and import checkpoints. Original audio files on disk are never moved or modified.

[Release notes, SHA256SUMS, and FFmpeg 8.1.4 source](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1) · [All releases](https://github.com/Huckrick/SoundBot/releases)

### Highlights in v2.0.1

- **Native Rust backend in production.** The standalone Rust 2024 service (`Tokio` + `Hyper`) owns catalog search, indexing, metadata, waveform caching, multitrack PCM mixing, WAV export, middleware delivery, and local MCP automation. Electron 45 remains the desktop shell for UI, native dialogs, DAW drag-out, system credentials, and audio output.
- **Reliable SQLite WAL + FTS5 search and verified Windows upgrades.** Instant local search supports UCS categories, Unicode normalization, CJK unigram/bigram indexing, and explicit filter chips that stay under your control. Windows installers bundle the checksum-verified official SQLite 3.55.0 x64 DLL (resolving the native open crash previously seen with CPython's bundled SQLite DLL) and pinned FFmpeg 8.1.4 libraries.
- **Refreshed monochrome Liquid Glass interface.** Redesigned dark and light themes preserve SoundBot's pure monochrome palette with layered glass surfaces, unified pill controls, subtle scrollbars, and consistent inspector spacing across Library, Middleware Workspace, and Settings.
- **Streamlined AudioMesh AAPI v1 workflow.** Click **`＋`** on any WorkUnit to start a new asset draft, or select an existing asset to load its original source onto the timeline, layer tracks from the docked library, and deliver rendered WAV directly to AudioMesh Studio — no SoundBank picker required in SoundBot, with automatic revision refresh and Studio undo.
- **Native media engine & isolated VST3 hosting.** Pinned FFmpeg 8.1.4 libraries handle decoding (WAV, MP3, FLAC, AIFF/AIF, Ogg, M4A, AAC, WMA), resampling, and EBU R128 loudness metering; Rust handles mixing, fade curves, crossfades, pan envelopes, multichannel downmix, and PCM WAV export; VST3 plugins run in an isolated worker (`soundbot-vst-worker`) with native macOS AppKit and Windows Win32 editor windows.

### Search, audition, and edit

1. **Import without copying.** Add files or folders; SoundBot indexes original paths and keeps your source audio untouched.
2. **Filter precisely.** Search by filename, title, description, tags, or UCS category, and combine folder, format, channel, and duration filters using removable filter chips.
3. **Audition and shape.** Inspect waveforms, drag a region selection, tune gain or fades, apply master effects or VST3 plugins, and drag rendered 16-bit or 24-bit PCM WAVs straight into your DAW.

### Middleware multitrack workspace

![SoundBot v2.0.1 connected to AudioMesh Studio with a three-track layered mix and docked library](docs/images/rust-audiomesh-workspace.png)

| Target | Workflow |
| --- | --- |
| **AudioMesh Studio** | Connect over local AAPI v1. Click **`＋`** on a WorkUnit to draft a new asset, or pick an existing asset to load its original WAV on the **Original source** track. Layer sounds from the docked library, shape fades/crossfades/pan curves, and click **Deliver to AudioMesh**. SoundBank assignment stays in Studio, and every delivery can be undone there. |
| **Wwise** | Connect to local WAAPI to browse editable Sound SFX sources. Fingerprint-checked mono/stereo PCM WAV writeback keeps a restorable backup. |
| **FMOD Studio & CRI Atom Craft** | Experimental folder-based adapters render WAV files into a chosen target folder for manual import. |

[AudioMesh](https://github.com/Huckrick/AudioMesh) · [Middleware connection & recovery guide](docs/middleware.md#english)

### Local Automation & MCP

![SoundBot v2.0.1 Light Liquid Glass Automation & MCP settings with an authorized client](docs/images/rust-automation.png)

In **Settings → Automation & MCP**, enable automation access, choose which libraries and output folders a client may use, authorize the client, and copy its STDIO MCP configuration. Keep SoundBot running while the client connects over local STDIO (`get_context` → `search_sounds` → `get_audio_previews` → `render_mix` → `export_audio`, with `get_job` for async render/export tasks). Local library search works completely offline without MCP or external AI providers.

[Automation & MCP contract and setup](docs/automation.md)

### Architecture

| Layer | Implementation |
| --- | --- |
| Desktop shell | **Electron 45** + HTML/CSS/JS renderer with a sandboxed preload bridge for native dialogs, DAW drag-out, credentials, and Chromium audio playback. |
| Native service | **Rust 2024**, **Tokio**, **Hyper HTTP/1**, and **Serde**, supervised by Electron over an authenticated loopback IPC channel. |
| Catalog & search | **SQLite** WAL & FTS5 via native SQLite bindings (bundled official SQLite 3.55.0 DLL on Windows), bounded waveform caching, and UCS workbook parsing (**quick-xml** + **miniz_oxide**). |
| Audio & plugins | Pinned **FFmpeg 8.1.4** dynamic libraries (LGPL-2.1-or-later), Rust multitrack DSP/mixing, **hound** WAV I/O, and an isolated **VST3** worker using vendored Steinberg VST3 ABI bindings. |
| Integrations | Rust **MCP JSON-RPC over STDIO**, local HTTP for **AudioMesh AAPI v1**, **WebSocket/WAMP** for Wwise WAAPI, folder adapters for FMOD/CRI, and system `curl` for optional external assistant APIs. |

### Build from source

Requires Node.js 24.22.3, Rust 1.100.1, Python 3.12 (for verification scripts), and pinned MiSans fonts. On Windows, compile the native media bundle inside an MSYS2 UCRT64 shell (`make` + `mingw-w64-ucrt-x86_64-gcc`).

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

`prepare_native_media.sh` verifies the official FFmpeg 8.1.4 tarball (and SQLite 3.55.0 x64 ZIP on Windows) by SHA-256 before building. The macOS app is ad-hoc signed and the Windows installer is unsigned; [native-release.yml](.github/workflows/native-release.yml) installs both packages on matching macOS and Windows runners, tests empty-`PATH` execution, and runs installed-app + old-library upgrade verification.

### Languages & license

SoundBot supports English, 简体中文, 繁體中文, 日本語, Português (Brasil), and Español (**Settings → General → Language**). Maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). [Credits & notices](docs/credits.md) · [Migration status](MIGRATION_STATUS.md) · [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose)

---

## 简体中文

### 下载与旧库升级

当前源码版本为 **v2.0.1（稳定版）**。

| 平台 | 安装包 |
| --- | --- |
| Windows 10 / 11（x64） | [SoundBot-Setup-2.0.1.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-Setup-2.0.1.exe) |
| macOS 14+（Apple Silicon） | [SoundBot-2.0.1-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.1/SoundBot-2.0.1-arm64.dmg) |

升级前请先关闭旧版 SoundBot，再直接覆盖安装。v2.0.1 沿用正式版配置目录：schema v9 音效库可直接读取；对于 schema v0–v8 旧库，首次启动会先通过 `VACUUM INTO` 生成并校验备份文件（`soundbot.db.pre-v<N>-to-v9.bak`）再执行事务升级，完整保留素材 UUID、来源路径、标签、目录排除项与导入断点，磁盘上的原始音频文件不会被移动或修改。

[发行说明、SHA256 校验与 FFmpeg 8.1.4 源码](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.1) · [全部版本](https://github.com/Huckrick/SoundBot/releases)

### v2.0.1 核心更新

- **正式切换原生 Rust 后端**：独立的 Rust 2024 服务（`Tokio` + `Hyper`）全面接管目录检索、导入索引、元数据、波形缓存、多轨 PCM 混音、WAV 导出、中间件交付与本机 MCP 自动化。Electron 45 继续负责桌面壳层、原生文件对话框、DAW 拖拽导出、系统凭据与音频输出。
- **稳健的 SQLite WAL + FTS5 检索与 Windows 旧库升级修复**：本机检索支持 UCS 分类、Unicode 归一化、中文单字与双字索引，以及由用户自主管理增删的筛选标签条。Windows 安装包内置经 SHA-256 校验的官方 SQLite 3.55.0 x64 DLL（彻底解决此前 Python 附带 SQLite DLL 在 Rust 打开/升级旧库时的访问冲突崩溃）以及固定版本的 FFmpeg 8.1.4 动态库。
- **全新黑白灰液态玻璃 UI（深浅双主题）**：保留 SoundBot 纯粹的单色黑白灰配色，全面重塑深色与浅色液态玻璃层次、统一圆角胶囊控件、克制细滚动条以及清晰的信息层级，覆盖音效库、中间件多轨工作台与设置中心。
- **更直观的 AudioMesh AAPI v1 交付流程**：在左侧工程树任意工作单元点击 **`＋`** 即可起草新素材，或点选已有素材将其原始 WAV 载入「主源」轨道，从下方停靠音效库叠加多层素材后一键「交付到 AudioMesh」。SoundBot 只专注音频制作，不再要求在 SoundBot 内选择 SoundBank（Bank 归属留给 AudioMesh Studio 管理），支持源哈希过期自动刷新并在 Studio 一键撤销。
- **原生媒体引擎与独立 VST3 进程**：固定版本的 FFmpeg 8.1.4 提供解码（WAV、MP3、FLAC、AIFF/AIF、Ogg、M4A、AAC、WMA）、重采样与 EBU R128 响度分析；Rust 实现多轨混音、淡入淡出曲线、重叠交叉淡化、声像包络、多声道下混与 16/24-bit PCM WAV 导出；VST3 插件运行在隔离工作进程（`soundbot-vst-worker`），并原生支持 macOS AppKit 与 Windows Win32 插件界面。

### 音效检索、试听与多轨编辑

1. **原位索引不搬移**：导入文件或文件夹时仅记录原路径，原始素材保持原样。
2. **组合精准筛选**：支持按名称、标题、描述、标签、UCS 分类检索，并与文件夹、格式、声道、时长条件组合，随时按需移除单个筛选标签。
3. **试听与快速交付**：拖动波形选区、调节增益与淡入淡出、挂载内置效果或 VST3 插件，渲染 16-bit / 24-bit PCM WAV 并直接拖入 DAW。

### 游戏音频中间件工作台

| 目标宿主 | 使用方式 |
| --- | --- |
| **AudioMesh Studio** | 通过本机 AAPI v1 自动连接当前工程。点击工作单元旁的 **`＋`** 新建素材草稿，或选择已有素材加载原音到「主源」轨道，叠加多轨并点击「交付到 AudioMesh」，交付结果可在 Studio 中直接检查或撤销。 |
| **Wwise** | 连接本机 WAAPI 浏览可编辑 Sound SFX 源音频，写回单/立体声 PCM WAV 前校验原文件指纹并自动留存可恢复备份。 |
| **FMOD Studio / CRI Atom Craft** | 实验性目录适配器，将混音渲染为 WAV 输出到目标目录供手动导入。 |

[AudioMesh 项目](https://github.com/Huckrick/AudioMesh) · [中间件连接、格式与恢复指南](docs/middleware.md)

### 本机自动化与 MCP 接入

在 **设置 → 自动化与 MCP** 中启用自动化访问，按需勾选允许访问的音效库与导出目录，授权客户端后复制 STDIO MCP 配置即可接入。使用时保持 SoundBot 开启，典型调用链为 `get_context` → `search_sounds` → `get_audio_previews` → `render_mix` → `export_audio`（异步渲染/导出通过 `get_job` 轮询）。本机音效库检索完全独立运行，不依赖 MCP 或任何外部 AI 服务。

[自动化与 MCP 协议及配置文档](docs/automation.md)

### 从源码构建

需要 Node.js 24.22.3、Rust 1.100.1、Python 3.12（校验脚本）及固定版本的 MiSans 字体；Windows 需在 MSYS2 UCRT64 环境（`make` + `mingw-w64-ucrt-x86_64-gcc`）编译原生媒体库：

```sh
npm ci --ignore-scripts
python scripts/prepare_misans.py --download
bash scripts/prepare_native_media.sh native-media
npm run pack:rust -- --release --native-media native-media --out native-package
```

macOS 安装包使用 ad-hoc 签名，Windows 安装包未签名。每次发布均通过 [native-release.yml](.github/workflows/native-release.yml) 在对应的 macOS 与 Windows runner 上实际安装并完成空 `PATH` 启动、桌面冒烟及旧库升级回归验收。

### 界面语言与许可协议

内置简体中文、繁體中文、日本語、English、Português (Brasil) 与 Español 六种界面语言（**设置 → 常规 → 语言**）。本项目由 [Huckrick](https://github.com/Huckrick) 维护，遵循 [GPL-3.0-or-later](LICENSE) 许可协议。[致谢与第三方声明](docs/credits.md) · [迁移状态](MIGRATION_STATUS.md) · [问题反馈](https://github.com/Huckrick/SoundBot/issues/new/choose)
