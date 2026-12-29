# SoundBot 致谢与许可 / Credits and licenses

## 作者 / Authorship

SoundBot 由 **Huckrick** 发起、开发和维护。© 2026 Huckrick 与 SoundBot 贡献者。源码采用 GPL-3.0-or-later 许可。 [项目源码](https://github.com/Huckrick/SoundBot) · [许可证](https://github.com/Huckrick/SoundBot/blob/main/LICENSE)

**Huckrick** created, develops, and maintains SoundBot. © 2026 Huckrick and SoundBot contributors. The source code is licensed under GPL-3.0-or-later. [Source repository](https://github.com/Huckrick/SoundBot) · [License](https://github.com/Huckrick/SoundBot/blob/main/LICENSE)

## MiSans

SoundBot 的启动窗口和主界面使用原版 **MiSans Global** 可变字体。简体中文与日语使用 MiSans，繁体中文使用 MiSans TC，英语、巴西葡萄牙语与西班牙语使用 MiSans Latin。三套字体嵌入应用并离线加载。素材名称中的罕见字形由系统补齐。 [官方介绍](https://hyperos.mi.com/font/en/about/)

The splash screen and workspace use the original **MiSans Global** variable fonts. SoundBot uses MiSans for Simplified Chinese and Japanese, MiSans TC for Traditional Chinese, and MiSans Latin for English, Brazilian Portuguese, and Spanish. The three fonts are embedded in the application and load offline. The system supplies rare glyphs that may occur in asset names. [Official information](https://hyperos.mi.com/font/en/about/)

MiSans Global 由小米主导，联合 Monotype 和汉仪制作。字体保留原版权声明，适用小米的 MiSans 字体知识产权许可协议，许可原文随安装包提供。小米允许免费商用及在软件中嵌入，并对修改和单独分发设有限制。SoundBot 源码的 GPL 许可与字体许可各自适用。 [官方许可协议](https://hyperos.mi.com/font/en/download/) · [官方常见问题](https://hyperos.mi.com/font/faq)

Xiaomi led MiSans Global and produced it with Monotype and Hanyi. The embedded fonts retain their original copyright notices and are governed by Xiaomi’s MiSans Font Intellectual Property License Agreement, which ships with the app. Xiaomi permits free commercial use and embedding in software under terms that restrict modification and standalone distribution. SoundBot’s GPL license covers its source code. [Official license agreement](https://hyperos.mi.com/font/en/download/) · [Official FAQ](https://hyperos.mi.com/font/en/faq/)

## 组件与引用 / Components and references

| 组件 / Component | 用途 / Role | 来源 / Source |
| --- | --- | --- |
| Electron (MIT), Chromium, Node.js | 桌面窗口、界面渲染及运行环境 / Desktop windows, rendering and runtime | [Electron](https://github.com/electron/electron) · [Chromium](https://www.chromium.org/) · [Node.js](https://github.com/nodejs/node) |
| Rust, Tokio (MIT), Hyper (MIT) | 原生本机后端运行时、异步调度与 HTTP 服务 / Native local backend runtime, async runtime and HTTP service | [Rust](https://www.rust-lang.org/) · [Tokio](https://github.com/tokio-rs/tokio) · [Hyper](https://github.com/hyperium/hyper) |
| SQLite (public domain), ICU4X (Unicode-3.0) | 本地数据库、高速全文索引与 Unicode 规范化 / Local database, full-text indexing and Unicode normalization | [SQLite FTS5](https://www.sqlite.org/fts5.html) · [ICU4X](https://github.com/unicode-org/icu4x) |
| hound (Apache-2.0), FFmpeg (LGPL-2.1-or-later) | 原生 PCM/WAV 读写、压缩格式解码、重采样与混音渲染 / Native PCM/WAV I/O, compressed decoding, resampling and mix rendering | [hound](https://github.com/ruuda/hound) · [FFmpeg](https://ffmpeg.org/legal.html) |
| quick-xml (MIT), png (MIT OR Apache-2.0) | 音频元数据（BWF/iXML）解析与内嵌封面处理 / Audio metadata (BWF/iXML) parsing and embedded artwork handling | [quick-xml](https://github.com/tafia/quick-xml) · [image-rs/image-png](https://github.com/image-rs/image-png) |
| vst3, objc2, windows-sys | 原生 VST3 效果器宿主及 macOS / Windows 插件窗口集成 / Native VST3 effect host and macOS / Windows plugin editor embedding | [vst3](https://github.com/coupler-rs/vst3-rs) · [objc2](https://github.com/madsmtm/objc2) · [windows-rs](https://github.com/microsoft/windows-rs) |
| libebur128 | 实时响度表改编了 K 加权滤波系数计算 / K-weighting filter coefficient calculation adapted for live loudness metering | [Source](https://github.com/jiixyj/libebur128) · [MIT license, © 2011 Jan Kokemüller](https://github.com/jiixyj/libebur128/blob/master/COPYING) |
| Universal Category System (UCS, public domain) | 音效分类字段参考 / Category fields by Tim Nielsen, Justin Drury, Kai Paquin and other UCS contributors | [Official UCS reference](https://universalcategorysystem.com/) |

## VST 3

VST 是 Steinberg Media Technologies GmbH 的商标。SoundBot 使用 Steinberg 的 VST 3.8.0 Build 66 接口（MIT）。独立宿主进程通过 Micah Johnston 的 `vst3 0.3.0` 和 `com-scrape-types 0.1.1` 调用这些接口。两个 Rust 包均可选 MIT 或 Apache-2.0。效果器由用户安装，按插件厂商条款授权。

VST is a trademark of Steinberg Media Technologies GmbH. The isolated host uses Steinberg's VST 3.8.0 build 66 interfaces (MIT) through Micah Johnston's `vst3 0.3.0` and `com-scrape-types 0.1.1` (MIT OR Apache-2.0). Third-party plug-ins are installed separately and carry their own licenses. [Interface license](https://github.com/steinbergmedia/vst3_pluginterfaces/blob/v3.8.0_build_66/LICENSE.txt) · [Binding sources and revisions](https://github.com/Huckrick/SoundBot/blob/v2.1.2/rust-backend/vendor/vst3/SOURCE.md)

## 随包许可与对应源码 / Installed notices and source

SoundBot 2.1.2 动态加载未经修改的 FFmpeg 8.1.4（LGPL-2.1-or-later）。Windows 版本使用官方 SQLite 3.55.0 DLL，并附上构建使用的 MinGW-w64 winpthreads 许可。macOS 使用系统 SQLite。音频解码库、编译选项和许可与本版源码包对应。

SoundBot 2.1.2 dynamically loads FFmpeg 8.1.4 built from unmodified sources under LGPL-2.1-or-later. Windows ships the official SQLite 3.55.0 DLL and the MinGW-w64 winpthreads notice. macOS uses system SQLite. [FFmpeg source archive](https://github.com/Huckrick/SoundBot/releases/download/v2.1.2/ffmpeg-8.1.4.tar.xz) · [Build instructions](https://github.com/Huckrick/SoundBot/blob/v2.1.2/scripts/prepare_native_media.sh) · [Audio notices](https://github.com/Huckrick/SoundBot/blob/v2.1.2/tests/build/licenses/RUST_AUDIO_NOTICES.txt)

| 应用资源内的路径 / Path within application resources | 内容 / Contents |
| --- | --- |
| `licenses/` | SoundBot GPL-3.0-or-later, MiSans, Electron and Chromium notices, including bundled runtime components and libebur128 attribution |
| `licenses/native-media/` | FFmpeg license and build flags, Windows SQLite and winpthreads notices |
| `backend/soundbot-backend/licenses/rust-worker.json` | 各平台 Rust 依赖、版本、来源及许可证 / Platform-specific Rust dependency inventory with versions, source URLs and license expressions |
| `backend/soundbot-backend/licenses/rust-worker/` | 每个依赖的许可原文与声明 / Per-crate license texts and notices including Steinberg, vst3-rs, objc2, windows-sys and Unicode data as applicable |

## 中间件 / Middleware

工作台支持 AudioMesh AAPI、Wwise WAAPI、FMOD Studio 和 CRI Atom Craft 工程联动。AudioMesh 通过本机 AAPI 直接读取和交付音频，Wwise 使用 WAAPI 连接当前工程，FMOD Studio 和 CRI Atom Craft 通过素材目录交付。用户自行安装宿主，产品名称和商标归各权利人所有。 [工作台支持范围](https://github.com/Huckrick/SoundBot/blob/main/docs/middleware.md)

The workspace integrates with AudioMesh AAPI, Wwise WAAPI, FMOD Studio, and CRI Atom Craft. AudioMesh connects directly over local AAPI for audio import and replacement, Wwise connects to the current project through WAAPI, and FMOD Studio and CRI Atom Craft receive files through their asset folders. Users install the host applications separately. Product names and trademarks belong to their respective owners. [AudioMesh Studio](https://github.com/Huckrick/AudioMesh) · [Wwise Authoring API](https://www.audiokinetic.com/en/library/edge/?source=SDK&id=waapi.html) · [FMOD Studio asset management](https://www.fmod.com/docs/2.04/studio/managing-assets.html) · [CRI Atom Craft materials](https://game.criware.jp/manual/adx2_tool_en/latest/criatom_tools_atomcraft_material_create.html)

## 社区 / Community

感谢参与测试和反馈的用户，也感谢维护上游组件、标准与文档的开发者。感谢 DiamondsF 提供启动和导入问题的反馈，感谢 glitch-vova 提供 FLAC 音效显示空白的复现和调查。 [Issue #4](https://github.com/Huckrick/SoundBot/issues/4) · [Issue #5](https://github.com/Huckrick/SoundBot/issues/5)

Thanks to the users who tested SoundBot and shared feedback, and to the developers maintaining its upstream components, standards, and documentation. Thanks to DiamondsF for reporting startup and import problems, and to glitch-vova for reproducing and investigating the blank FLAC waveform issue. [Issue #4](https://github.com/Huckrick/SoundBot/issues/4) · [Issue #5](https://github.com/Huckrick/SoundBot/issues/5)
