# SoundBot Rust + Electron 架构研究与迁移方案

基线为 SoundBot 2.0.0 源码提交 `36239e2`。本文补充 [Rust + Tauri 审计](rust-tauri-migration.md)，重点比较桌面壳与 Rust 核心之间的接法。现阶段建议 **Electron + Rust 独立服务**作为 SoundBot 的正式重构目标。把素材库、音频处理、中间件适配和 MCP 迁入 Rust，保留已经有安装后验收的桌面壳和操作流程。现有 GPL-3.0-or-later 发行基线和 macOS 14+ Apple Silicon / Windows 10/11 x64 支持范围纳入验收。

## 为什么这条路线适合当前版本

SoundBot 已经是 Electron 启动独立后端的架构。`main.js` 启动安装包资源目录里的 `soundbot-backend`，用启动握手与健康检查定位它，桌面走 REST/流式响应及 WebSocket。外部 MCP 客户端也能启动该可执行文件，通过 `--mcp-stdio` 接入运行中的应用。Rust 可以接管这个边界，逐步替换核心。

Electron 当前实际承载了原生文件拖进和拖出、Web Audio/AudioWorklet 播放、菜单窗口、系统密钥、安装位置与本地化。将这些跟 Rust 后端同时移到 Tauri，会新增 WKWebView/WebView2 的媒体、原生拖拽、设置存储转换、打包及宿主窗口验证。继续使用 Electron 可沿用这些路径并复测，VST3 宿主迁移、九格式音频、SQLite、MCP 和真实宿主测试仍是工作量大头。Electron 原生拖出和 Tauri 系统 WebView 行为已核对官方文档。[Electron 原生文件拖出](https://www.electronjs.org/docs/latest/tutorial/native-file-drag-drop) · [Tauri WebView](https://v2.tauri.app/reference/webview-versions/)

| 方案 | 能保住什么 | 要承担什么 | 建议 |
| --- | --- | --- | --- |
| **Electron + Rust 独立进程** | 现有 UI、Chromium 播放、DAW 拖出、安装身份、数据目录与 secure storage 的最短兼容路径。Rust 可独立测试，后端崩溃可由桌面壳报告和受控恢复。 | Chromium 仍占包体和系统资源。要管理跨进程生命周期、认证、兼容合同和流的背压。 | **推荐。** 沿现有桌面/核心边界换掉 Python。 |
| Electron + Rust NAPI-RS 原生模块 | 调用和缓冲传输可以更直接，适合需要 Node 直接调用的窄接口。Node-API 的 ABI 稳定性有其明确边界。 | 仍需目标平台产物、原生依赖和签名。加载进 Electron 主进程时，原生崩溃会打断应用；放在 utility process 则仍有跨进程协议。MCP 还需要能独立启动的入口。 | 保留为已测到序列化或拷贝瓶颈后的选项。 |
| Tauri + Rust | 壳用系统 WebView，可省去随应用打包的 Chromium。应用核心仍可共用。 | macOS 和 Windows 分别验证媒体、拖拽和 WebView 行为，涉及旧设置、凭据和发行切换。 | 核心 Rust 化以后，用同一个核心做双平台小样再评估。 |

[Electron 原生模块](https://www.electronjs.org/docs/latest/tutorial/using-native-node-modules) · [Node-API ABI](https://nodejs.org/api/n-api.html) · [Electron utilityProcess](https://www.electronjs.org/docs/latest/api/utility-process) · [NAPI-RS](https://napi.rs/docs/introduction/getting-started)

这里建议使用 Node 的 `child_process.spawn` 启动 Rust 二进制。Electron 的 `utilityProcess.fork` 面向以模块路径启动的 Node 运行时，适合 Node 子进程加载原生模块的备选设计。[Node child_process](https://nodejs.org/api/child_process.html) · [Electron utilityProcess](https://www.electronjs.org/docs/latest/api/utility-process)

## 目标结构与取舍

| 所属进程 | 职责 |
| --- | --- |
| Electron renderer / preload | 现有 HTML/CSS/JS、界面状态与六语、波形显示、Web Audio 输出与表计。保留窄桌面桥，播放端继续使用分块流。将来如需低延迟设备控制，再用对照数据评估 Rust 原生输出。 |
| Electron main | 应用与窗口生命周期、原生对话框/菜单/拖拽、系统凭据、应用目录、Rust 运行时的启动和监督。保留桌面授权边界。把现有混在 main 的业务访问集中到类型或 schema 约束的桥层。 |
| Rust 核心和桌面服务 | SQLite/FTS5/UCS、元数据、导入/重扫和任务、音频探测/解码/波形/渲染与导出、DAW 文件交付、AAPI/WAAPI 和目录适配、内置助手、Automation REST。Tokio/Axum 只做传输和工作调度。应用核心不绑定 Electron 或 Axum，可开发 CLI、测试或以后接 Tauri。 |
| Rust MCP 入口及 VST3 worker | `soundbot-backend --mcp-stdio` 使用官方 Rust SDK，与运行中的 Rust 服务交互，STDOUT 保留给协议。VST3 保持独立 worker 和原生窗口。Rust 管理 worker 生命周期，允许经验证的 VST3 SDK 薄桥以及兼容解码库。 |

### 运行合同

1. **保留现有调用形状。** 过渡第一期复用当前 API 请求/错误、已公开的 Automation REST、WebSocket 事件、PCM/WAV/SSE 的响应契约。固定 `health`、应用版本、解码能力与就绪规则，保留桌面/外部 MCP 两套权限。用原 Python 版产出 fixture 对照，减少在同一次提交里改前端和音频逻辑。
2. **减少启动和恢复的不确定性。** 现状 Electron 探测端口后释放，冻结后端再绑定并回报。Rust 可直接绑定 `127.0.0.1:0` 并持有监听 socket，完成初始化后通过私有启动管道回报端口与协议版本。桌面等待可用的服务。准备和测试优雅退出、强制退出后的子进程清理、有界重启、作业中断恢复和 Windows SQLite 句柄释放。已有显式端口或自动化连接方式视作兼容合同单独核验。[Tokio TcpListener](https://docs.rs/tokio/latest/tokio/net/struct.TcpListener.html) · [Axum serve](https://docs.rs/axum/latest/axum/fn.serve.html)
3. **媒体继续分块传输。** IPC 适合命令、进度和小数据，大音频从受控的流或媒体协议传输。先保留 PCM 流、seek、取消、采样率/声道头和 Chromium 试听行为。当前 Electron 自定义媒体协议按绝对路径、扩展名和存在性定位文件，重构时逐步切换为绑定已授权素材或预览会话的短期句柄，验证 Range、取消、流租约和请求来源。桌面会话凭据继续由 main 管理，渲染层仅通过已有桥接入口访问。[Electron protocol](https://www.electronjs.org/docs/latest/api/protocol) · [Electron 安全指南](https://www.electronjs.org/docs/latest/tutorial/security)
4. **保留安装入口，换掉冻结格式假设。** 优先在同一安装位置复用 `resources/backend/soundbot-backend/soundbot-backend[.exe]` 和 `--mcp-stdio --client-id`，验证已复制的客户端配置。当前 `verifyBackendIntegrity` 明确要求 PyInstaller 目录布局，换成按平台的 Rust 产物/依赖清单与实际健康检查。Electron Builder 的 `extraResources` 继续把相应二进制和库放在 ASAR 外。macOS 签名脚本当前复制后端作为冻结 VST worker；新包直接构建、签名和检查独立 worker，只给它实际需要的宿主权限。[Electron Builder 配置](https://www.electron.build/configuration.html)
5. **一次只有一个数据库写入者。** 开发期开关在启动前选 Python 或 Rust，分别配隔离数据目录。发布切换前做 SQLite 快照、UUID/来源/FTS 验证、备份与回滚演练。相同 Electron 产品身份及数据目录有利于保留主题、偏好、`safeStorage` 和 MCP 客户端设置，须实际验证升级签名身份和旧密钥可解密。已开始写入新版数据后，回退按迁移报告处理差异。VST 过渡 worker 可隔离运行，避免启动第二套数据库服务。[Electron safeStorage](https://www.electronjs.org/docs/latest/api/safe-storage)

## 先交付什么

| 阶段 | 验收结果 |
| --- | --- |
| **0　两平台原型与合同** | 在临时分支用 Rust 后端接通 Electron 启动、一个 SQLite/FTS5 查询、一个二进制音频流和一个外部 STDIO 工具。从安装后的真实应用启动，检查非 ASCII 路径、Windows 进程退出和录入的 MCP 路径是否仍有效。保留 Python 参照和基线。 |
| **1　最小 Rust 闭环** | 导入 → 搜索 → 原生 MCP AudioContent → 选区 → WAV 导出。接入已有 Electron 文件选择和原生拖出，在 Finder/Explorer 及 REAPER 验证，条件允许时用 Nuendo 对照。这个版本可先在隔离数据上试用。 |
| **2　业务对齐** | 移植库管理、内置助手、试听、时间线完整渲染及内置效果，再移植 Audivren/Wwise 与实验性目录适配。VST3 双平台原型提前做，签名包验收插件原生窗口、参数回读、崩溃隔离。 |
| **3　安装后切换** | Rust 接管默认运行时。在两个平台做清洁安装与 2.x 数据升级，关闭后可移动/删除测试库，验证旧 MCP 配置、源文件安全、签名/公证、完整解码矩阵和实际宿主。功能对齐后随包退役 Python/FastAPI/PyInstaller 与临时 Python worker。 |

粗估单人全职 **3–5 周**做到可试用闭环、**7–12 人周**做到双平台等价发行。范围比 Tauri 路线少了一轮换壳与数据环境切换，共有的 VST3、滤镜等价、SQLite 和宿主验证仍主导进度。工期在原型后重估。

## 性能和包体怎么判定

- **冷启动和包体。** 本机历史产物中，Electron 45.3.1 的 macOS `.app` 目录占用约 **253 MiB**，另一个旧快照的冻结 Python 后端目录约 **172 MiB**。它们来自不同快照，只能说明两部分都有可见成本。Rust 可能缩减后端和启动时间，Chromium 仍随 Electron 发行。使用本次同一提交构建的成对安装包，分别看 DMG/NSIS 体积、安装后磁盘、WebView/系统组件代价、首个界面和首个可播放素材的耗时。
- **搜库。** 上一轮 10 万条合成记录导入 11.29 秒，其中 SQLite 写入约 10.86 秒，含总数计算的查询 P95 约 63.6 ms。Rust 实现用同一 SQLite/FTS5 合同对照，额外实测真实库扫描、首声延迟和并发导入时的响应。以整棵进程树内存和指标变化判断收益。
- **换壳门槛。** 只有在保留 Electron 的发布版已实测、且 Chromium 的独立开销成为明确产品问题时，再用同一 Rust 核心对比 Tauri。与音频工作最相关的可替代条件是相同的拖出、seek、播放和 VST 插件窗口体验，以及确实改善安装体积/总资源。

## 开发预览

第一个 Rust 切片支持 schema v9 快照的只读搜库、WAV Range 播放、波形和短片段。Electron 在开发模式显式选用 Rust 时创建临时用户数据目录。播放器仍使用原 Electron 播放器。稳定版和安装流程继续使用当前后端。SQLite 适配采用本机库验证第一段读路径，Rust 的 Windows 本机环境仍需验证。

先按现有构建说明安装 Python 开发依赖及 Electron 依赖，再从仓库根目录运行。下列命令用合成素材生成独立快照。

```sh
cargo build --locked --manifest-path rust-backend/Cargo.toml
fixture_root=$(mktemp -d)
python tests/build/check_rust_backend.py rust-backend/target/debug/soundbot-backend \
  --cargo cargo --fixture-dir "$fixture_root/fixture"
SOUNDBOT_BACKEND=rust-preview \
SOUNDBOT_RUST_SNAPSHOT="$fixture_root/fixture/snapshot.sqlite" \
SOUNDBOT_RUST_AUDIO_ROOT="$fixture_root/fixture/测试 音源" npm start
```

测试脚本可加 `--loopback` 在允许绑定本机端口的环境执行启动、授权、分页和音频请求。Windows 对应的 Rust 可执行文件名带 `.exe`。STDIO 验证使用测试适配器接入 Rust 音频，用户已有的九个 MCP 工具仍由当前发行后端提供。摄取、渲染导出、正式 MCP helper、VST3 和中间件待逐步迁入 Rust。 [开发日志](../DEV_LOG.md)

## 集成预览

`rust-integrated` 使用独立 Electron 配置目录，通过正式应用入口运行。原后端继续管理 SQLite 写入、导入任务、音频路由、宿主连接和 MCP 权限。Rust 工作进程在同一数据库上执行已提交的检索、来源、目录树和分组查询。音频侧统一解析 RIFF、RF64 和 BW64，支持原采样率下常规整数 PCM、浮点 WAV 和标准单声道、立体声 WAVEFORMATEXTENSIBLE 布局。Rust 可生成单声道波形，读取 RIFF INFO、BWF、iXML、标记和循环信息。带 ID3、非标准声道映射或标签冲突的探测继续使用完整兼容解码器。

目录导入由 Rust 分批枚举文件、子目录和文件状态，支持递归导入和平铺导入。导入和元数据刷新共用 Rust 批量 WAV 探测，每批最多 256 个文件。现有任务按 SQLite 事务记录导入进度、素材 ID 和来源归属。暂停时保留尚未完成的目录，扫描不完整时保留原有素材的失联状态。

时间线试听、MCP 渲染、DAW 和中间件交付共用渲染入口。符合条件的干声混音由 Rust 逐块处理，支持剪辑与轨道增益、裁剪与定位、淡入淡出、交叉淡化、声像和最终限幅。导出时 Rust 可直接生成 16 位或 24 位 PCM，现有发布逻辑封装 WAV 并管理输出文件及取消。涉及重采样、其他编解码格式、非标准声道布局或效果器的混音继续使用兼容处理链。

工作进程版本由启动健康检查确认。SQLite 调用只读，分页计数和结果共用同一读事务。工作进程可在返回首块音频前拒绝不支持的输入，流式输出结束前会检查退出状态。退出桌面应用会关闭父进程管道，给后端释放数据库和工作进程的时间。

在仓库根目录构建后，用已安装项目开发依赖的 Python 运行集成预览。

```sh
cargo build --locked --manifest-path rust-backend/Cargo.toml
SOUNDBOT_BACKEND=rust-integrated SOUNDBOT_DEV_PYTHON="$(command -v python)" npm start
python tests/build/check_rust_backend.py rust-backend/target/debug/soundbot-backend --cargo cargo
```

可使用 `python scripts/build.py --with-rust-worker` 在目标平台构建包含 Rust 工作进程的预览安装包，再以 `SOUNDBOT_BACKEND=rust-integrated` 启动。macOS 使用系统 SQLite，Windows 集成预览使用后端随附的 SQLite DLL，源码预览使用 Python 安装目录下的 SQLite DLL。Rust 默认运行时切换仍待完成。剩余项目包括数据库写入与摄取任务调度、通用解码与重采样、DSP 与 VST3 宿主、MCP helper、助手和中间件协议，以及双平台安装与真实宿主验收。

## 独立 Rust 内测

`rust-native-preview` 直接启动 Rust 服务。内测使用独立的应用标识、输出目录和数据目录，可以通过 `SOUNDBOT_RUST_NATIVE_DATA` 指向供验证使用的库副本。Rust 创建 v9 库，读取或写入已有 v9 库，升级 v8 前生成 SQLite 备份。启动会识别上次中断的导入，允许继续未完成的任务。

已接入目录和逐文件导入、搜索、任务续跑、标签与元数据编辑、分组、关键词重建、元数据刷新和素材重定位。移除来源或隐藏目录时只更新素材库记录。重定位保留素材 UUID 与用户编辑，移动来源后重扫新位置。

配套 FFmpeg 8 原生库可读 WAV、MP3、FLAC、AIFF、AIF、OGG、M4A、AAC、WMA，提供试听、波形、源文件信息、EBU R128 响度及重采样。Chromium 需要转码的格式会生成带源文件指纹的 PCM WAV 缓存。内置 EQ、压缩、响度归一化和混响接入片段、轨道和主控，支持 16/24 位 PCM 导出。导出校验源文件指纹，目标已有同名文件时保留原文件。

```sh
cargo build --locked --manifest-path rust-backend/Cargo.toml
SOUNDBOT_NATIVE_FFMPEG_LIBS=/absolute/path/to/ffmpeg8-libs SOUNDBOT_BACKEND=rust-native-preview npm start
python scripts/build.py --rust-native-preview --native-ffmpeg-libs /absolute/path/to/ffmpeg8-libs
```

开发机上的构建和对照测试仍用 Python。Rust 内测安装包的运行时包括 Electron、Rust 后端及指定的 FFmpeg 原生库。Windows 还需通过 `--native-sqlite-dll` 指定支持 FTS5 的 SQLite DLL。构建校验原生库架构并用临时库检测后端初始化。macOS 使用系统 SQLite，含 FFmpeg 的内测包输出到 `dist-rust-native-media/installer`。无 FFmpeg 的 WAV 内测输出到 `dist-rust-native/installer`。

当前程序内回归覆盖九种扩展名、文件详情、波形、桌面试听缓存、片段/轨道/主控效果处理及 v8/v9 库。正式切换仍需完成 MCP、助手、封面、VST3 和中间件协议，以及更早的库升级、Windows 安装和实际宿主验收。

### macOS 签名和公证

`npm run pack:rust` 默认使用 ad-hoc 签名供本机测试，可直接打开构建输出中的应用。带下载隔离属性的分发包要经过 Apple Developer ID 签名和公证。将 Developer ID Application 证书及对应私钥导入构建机钥匙串，配置 `notarytool` 钥匙串凭证后执行以下命令。

```sh
APPLE_KEYCHAIN_PROFILE=soundbot-notary npm run pack:rust -- \
  --ffmpeg /absolute/path/to/ffmpeg8-libs --out dist-rust-notarized --notarize
```

有多张可用 Developer ID Application 证书时，用 `CSC_NAME` 指定证书指纹。公证模式要求签名检查、公证票据检查及 Gatekeeper 评估均通过，随后才生成 ZIP。

## 正式安装包目标

正式应用的后台服务、渲染入口和 MCP STDIO helper 由 Rust 提供。CPython、PyAV、NumPy 和 PyInstaller 从正式安装包移除，Python 可用于对照测试与构建工具。FFmpeg 和第三方 VST3 SDK 作为原生依赖保留其编解码与宿主兼容能力，分别由 Rust 音频服务和独立宿主进程管理。切换前需在两平台验证九种音频扩展名、旧 MCP 配置、旧库升级和真实插件窗口。

| Python 运行时职责 | Rust 实现候选与切换验收 |
| --- | --- |
| FastAPI、Pydantic、Uvicorn 和 WebSocket | Axum/Tokio 配合 Serde，核心服务直接处理用例。逐项对照现有 REST、SSE、WebSocket 消息、取消和错误。截图、音频分块和大文件下载走现有传输合同。 [Axum](https://github.com/tokio-rs/axum) |
| SQLite、目录扫描、导入和任务 | `rusqlite` 的 bundled SQLite 固定各平台版本，注册等价的 FTS5 辅助函数。将素材路径归一化、文件 UUID、来源所有权和任务中断恢复作为整库升级用例，完成后由 Rust 服务独占数据库写入。 [rusqlite](https://github.com/rusqlite/rusqlite) |
| UCS 和中文分词 | `calamine` 读取用户 XLSX，`jieba-rs` 读取经对照的分词词典。Rust 复现表格先后顺序、精确词表、NFKC/casefold、汉字单字与双字和 BM25 游标。采用真实查询固定跨进程结果。 [calamine](https://github.com/tafia/calamine) · [jieba-rs](https://github.com/messense/jieba-rs) |
| PyAV 与 NumPy | 独立内测通过固定大版本的 FFmpeg 原生接口解码、重采样并计算响度。Rust 维护分块混音和 WAV 写出。当前覆盖 WMA、真峰值、滤镜顺序和混响尾音。跨平台发布前继续用不同声道布局与实际素材验证。 |
| Mutagen 与 Pillow | 现有 Rust WAV 路径读取生产元数据。验证 `lofty` 和 FFmpeg 的容器标签及封面覆盖后，用 `image` 生成限尺寸的预览图。验证损坏封面的回退和 WMA 附件。 [Lofty](https://github.com/Serial-ATA/lofty-rs) · [image](https://github.com/image-rs/image) |
| Pedalboard | 独立宿主基于 Steinberg VST3 SDK。以真实插件验收原生窗口、参数、第三方插件崩溃、速率适配及签名权限。内建混响单独做前版本的脉冲响应与尾音对照。 [VST3 SDK](https://github.com/steinbergmedia/vst3sdk) |
| MCP 和授权任务 | 使用官方 `rmcp` 提供 STDIO，既有九个工具与 `AudioContent` 作为合同。让 Rust 在既有安装路径管理工具和本地权限。工具业务逐步迁到同一 Rust 服务。 [Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk) |
| 助手、Audivren、Wwise 和文件夹宿主 | HTTP 和 SSE 使用 `reqwest`，WAAPI 保留原 WAMP 消息与工程绑定，WebSocket 可用 `tokio-tungstenite`。保留系统密钥、写回前校验、生成文件和恢复路径。 [reqwest](https://github.com/seanmonstar/reqwest) · [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite) |
| PyInstaller | Electron Builder 随包分发经过签名的 Rust 后端和独立宿主。完成兼容验证后，将安装包检查切换到 Rust 能力报告和实际调用，并检查安装包内容不含 Python 运行时。 |

## 源码入口

- [Electron 后端启动、媒体和交付](../main.js) · [渲染层桥](../preload.js) · [播放器](../assets/renderer/playback.js)
- [当前 Electron 打包](../package.json) · [macOS 签名](../scripts/sign_macos.cjs) · [安装后验证](../tests/build/check_installed_electron.py)
- [Automation/MCP 合同](automation.md) · [数据库与音频迁移基线](rust-tauri-migration.md) · [现有目录基准](../tests/build/benchmark_catalog.py)
