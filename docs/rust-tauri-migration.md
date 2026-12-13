# SoundBot Rust + Tauri 2 重构审计与实施方案

审计日期 **2026-12-12**。基线提交 `36239e2418f506b05af97baf924647a26d26de67`，源码版本 **2.0.0**。本文是实施计划。现有 UI、业务代码、用户数据和发布配置本轮均未改动。

完成此方案后另查了 [Rust + Electron 路线](rust-electron-migration.md)。若优先保住现有桌面体验并尽早让 Rust 接管核心，建议优先采用该路线。本页继续提供换壳评估及两条路线共用的业务审计。

## 1. 决策

**建议重构，按完整工作流逐段切换。最终发行采用 Tauri 2 桌面壳和 Rust 后端，先保留现有 HTML/CSS、六语界面和操作方式。** Tauri 接管窗口、菜单、文件选择和系统集成，前端通过类型化桥接调用 Rust。Electron、Python、FastAPI、PyInstaller 在最终安装包中退役。VST3 和兼容解码可使用经验证的原生库或独立进程，由 Rust 管理。暂定将功能等价的正式版作为 3.0 候选，版本号待发布前确认。

第一条走通的产品链路应是 **导入音效库 → 关键词检索 → MCP 提供真实候选音频 → 选择区间 → 渲染并导出 WAV**。这条链路已经有明确用户价值，把移植的性能、数据兼容性和模型接入结果放在同一个用例里验证。第一批技术原型还要并行验证原生 DAW 拖出、VST3 窗口和旧库迁移，避免在主体写完后才发现发布阻塞。

现有 2.x 维护线继续承接修复和发布。Tauri 预览在独立分支与隔离数据目录运行。保持 macOS Apple Silicon（最低配置 macOS 14）及 Windows 10/11 x64 的发行目标。双平台能力对齐后再替换默认安装包。React/Vue 改版、Linux、云索引、自带音频模型和 DAW 级功能扩张均留到这次迁移完成之后再评估。

## 2. 审计结果

| 功能域 | 当前实现与用户依赖 | 迁移判断 |
| --- | --- | --- |
| 桌面壳、界面和本地化 | `main.js` 1,980 行，承担窗口、启动冻结后端、凭据、HTTP 代理、文件操作、拖出等。`preload.js` 暴露桌面桥；`index.html` 1,364 行，`workspace.js` 2,922 行，`timeline.js` 1,724 行。界面已有模块，但大量状态和 DOM 行为集中于这两处。 | **高。** 优先抽出宿主桥接与 UI 状态边界。先搬外观和交互，再逐个移除与 Electron、HTTP 和 WebSocket 绑定的调用。 |
| 素材库、任务与索引 | `database.py` 2,683 行，schema v9；`catalog.py` 管 FTS5、来源、分组、排除、导入/重扫/元数据刷新。身份依赖项目、规范路径及素材 UUID；数据库每线程持有连接，当前为 DELETE 日志模式。 | **高。** 整库兼容优先。保留 UUID 和外部引用、来源所有权、用户改写元数据、取消/恢复。只有实测写锁竞争后才单独评估 WAL。 |
| 检索与元数据 | FTS5 的排序/Paging 结合 BM25、游标及筛选；索引触发器和表达式索引调用 Python 注册的自定义 SQLite 函数。检索涉及 NFKC/casefold、CJK 单字/双字、UCS 查询扩展、文件名分类。原始元数据含 WAV BWF/iXML、封面、原生标签等。 | **高。** 固定排序与查询结果作为兼容合同。移植并注册等价 SQLite 函数，确认触发器、表达式索引和回填正常。按扩展名、容器、编码三个层面核对转换和探测。 |
| 试听、波形、混音、响度 | `audio_service.py` 用 PyAV/FFmpeg 做探测、解码、波形及部分格式转码。`editing.py` 分块读取、混音、淡入淡出、声像、交叉淡化及 PCM 输出。`effects.py` 用 FFmpeg 滤镜。前端用 HTML Audio、AudioContext、AudioWorklet 与 HTTP PCM 流做试听/电平/频谱。 | **高。** 复用成熟编解码和 DSP，并使桌面和 MCP 共用一套 Rust 渲染入口。重点对照非零 seek、时间基、重采样、预览/导出一致性与效果尾音。 |
| DAW 导出和系统拖拽 | `delivery.py` 实现暂存、恢复和不覆盖发布；Electron 使用 `event.sender.startDrag` 提供外部文件拖出。`preload.js` 也处理外部文件拖入和本应用拖回的区别。 | **高。** WKWebView、WebView2 都要做各自的原生拖出验证。保留「先生成最终媒体文件 → 再把文件交给 DAW」和目录重用/失效提示。只做 HTML 拖拽无法验证这条链路。 |
| VST3 | `vst.py` 用 Pedalboard 管效果器加载、渲染、参数、原生编辑器及有界 worker 通道；`vst_window.py` 对两平台处理原生窗口行为。当前效果架识别并区分乐器。 | **最高。** 分别验证扫描、效果分类、参数回读、状态、原生 UI、崩溃隔离与安装签名后的加载。第三方插件维持在独立 worker。 |
| Audivren、Wwise、FMOD、CRI | Audivren AAPI v1 有本机发现、读权限、原素材轨、替换和新增/SoundBank；Wwise WAAPI 核对工程和原路径，支持确认转换、备份和恢复；FMOD/CRI 为已有实验性的素材目录 WAV 交付。 | **高。** 四个适配器独立移植，共用渲染和文件发布。Audivren 和 Wwise 做实际宿主验收；FMOD/CRI 延续已实现范围，有条件再做真实宿主验证。 |
| Automation REST / MCP | 外部客户端以 STDIO 启动安装包内 helper；helper 验证运行实例后连接本机 REST。后端按库和目录授权，返回原生 MCP `AudioContent`，支持预算、排队、取消、幂等导出、撤销及应用内审阅。 | **最高。** 保留现有九个工具的合同。Rust 化后桌面内不再绕经 REST，已公开的本机 Automation REST 仍由同一 Rust 服务提供。 |
| 现有内置 AI 助手与向量研发路径 | 助手包括意图校验、流式输出、Provider 或本机服务的配置、超时及 OS 加密密钥。可选向量代码在 `backend/vector/`，模型资源不属于当前核心安装包。 | **中高。** 迁移稳定版实际暴露的助手能力，保留独立的内置助手和 MCP 工作流。向量索引列为可重建派生数据，现有模型目录保留；其后续评估单开任务。 |
| 打包、测试与发布 | Electron Builder + PyInstaller，锁定 Python/Node，macOS DMG、Windows 当前用户 NSIS。字体走原厂下载和 SHA-256 校验。已有双平台、附注标签、安装包检查、安装后冒烟和 Release 草稿流程。 | **高。** 延续发布验收，替换构建入口。用干净机器验证 WebView2 安装策略、macOS 签名/公证、Windows 签名、安装包资源和 helper 可执行路径。 |

### 2.1 已测基线和结论边界

| 检查 | 本轮结果 |
| --- | --- |
| Python 主回归 | 125 项中 124 项通过。真实 STDIO MCP 音频测试在绑定 `127.0.0.1` 时被当前执行环境拒绝，未走到协议或音频断言。 |
| 构建与发布测试 | `tests/build` 95 项通过。这是脚本及合同测试；本轮未出新安装包。 |
| 前端检查 | Electron 主进程和 preload 语法检查通过，renderer 合同通过，校验 6 种语言共 850 条消息。 |
| 10 万条合成元数据 | 脚本记录导入 11.288 s、首批可见 22 ms、SQLite 写入阶段 10.857 s。查询 24 次，含命中总数统计，P50 54.48 ms、P95 63.57 ms。进程峰值约 78.4 MiB。 |

基准用模拟探测，未测真实文件遍历、解码、界面或整机内存。11.288 秒中大部分耗时落在数据库写入阶段，优先检查事务、语句重用和 FTS 维护的成本。当前搜索已采用结构化过滤和排序游标，语言切换本身的收益留给对照数据判断。

本轮未启动安装后的 Audio Worklet、真实 VST/DAW/中间件、Windows、Rust/Tauri 原型或模型客户端，也未跑可选向量测试。模型能收到音频、模型实际具备听辨能力、听辨效果达到质量目标，分别验收。对外发行状态以对应 tag 和双平台构建为准。

## 3. 目标结构和接口

```mermaid
flowchart TD
    UI["现有界面"] --> T["Tauri 桌面桥接"]
    M["MCP STDIO helper"] --> A["本机自动化 REST"]
    T --> S["Rust 应用服务"]
    A --> S
    S --> D["SQLite 和素材检索"]
    S --> E["音频渲染和任务"]
    S --> H["DAW 与中间件交付"]
    E --> V["VST3 独立进程"]
```

- **桌面桥接。** 把散落的 `window.electronAPI`、`fetch`、WebSocket、助手流与媒体 URL 调用收进前端宿主适配层。保留现有组件接口，新桥接优先按 `catalog`、`playback`、`render`、`delivery`、`settings` 划分 Tauri 命令。请求使用可校验的 Rust/前端类型，错误统一为 `code/message/retryable/details` 并由现有翻译映射显示。导入进度、响度数据和聊天流采用有界、可解绑的订阅。取消显式按任务 ID 传到 Rust。第一阶段保留原生 HTML/CSS/JS，TypeScript 先覆盖新桥和约定。
- **应用服务。** 桌面、自动化 REST 共享 Catalog、Audio、Delivery 和 Job 的用例与验证。请求边界用 Tokio 管 I/O，并给解码、数据库写入、扫描等阻塞工作配置独立的有界执行路径。基线保持预览和渲染分池，限制并发、音频时长、体积、排队；退出停止接收请求、取消/收尾、关闭所有句柄。API 调用者各自使用桌面权限或受限客户端权限。
- **媒体传输。** `invoke` 用于查询与控制，通道用来传进度和小数据，波形可在必要时使用二进制响应。大音频保持分块和背压。若暂用 Web Audio 过渡，验证受控 WAV 流或媒体协议的 `Range`、seek、CSP、MIME、WKWebView 和 WebView2；媒体句柄绑定库/会话和有效期，Rust 校验源路径与缓存租约。原生播放就绪后，Tauri 只接收播放时钟、状态和节流后的表计数据。[Tauri 的命令、通道及二进制响应](https://v2.tauri.app/develop/calling-rust/)
- **组织代码。** 用一个 Cargo workspace 起步。 `src-tauri` 放桌面启动和系统集成，应用核心按模块划分领域和存储；MCP helper 与 VST worker 有独立可执行入口和最小依赖。只有确需共享且有稳定约定时才拆 crate。Rust 命令、自动化工具及 REST 使用同一批业务校验。
- **权限边界。** WebView 执行本地打包页面，按窗口分最小权限。桌面命令接收素材 UUID、已选择目录的句柄或任务 ID；通过 Rust 层解析并重新核对文件归属。外部 MCP 保持库和目录独立授权、实例校验、可撤销凭据及审阅权限。插件确认在桌面完成，保存的是系统凭据和最少必要状态。临时音频、原文件、模型和供应商凭据均按当前用户范围管理；日志保留诊断代码并遮蔽敏感字段。[Tauri capabilities](https://v2.tauri.app/security/capabilities/)

### 3.1 技术选型与取舍

| 层 | 建议 | 放行条件 |
| --- | --- | --- |
| 桌面及系统集成 | Tauri 2。macOS WKWebView、Windows WebView2；Rust 提供文件对话框、菜单、窗口、剪贴板、打开文件位置、单实例与安装路径查询。 | 两平台打包后的首帧、键盘和输入法、布局、拖入/拖出、媒体播放等价。用 CJK 输入、混合 DPI、深色/浅色验证。 |
| 存储与搜索 | `rusqlite`（固定 SQLite 构建，FTS5、备份、自定义函数可用），单写者，短批次可见。保留 UCS 数据与检索兼容，Jieba Rust 库等候选先做分词/排序对照。 | 等价索引可读取及维护，跨库和筛选游标准确。UUID、标签/收藏、分组、来源/排除和自定义元数据一致。 |
| 解码与元数据 | 用 Rust 端统一 `probe/decode/seek/read_metadata`。首个兼容版建议先用固定构建的 libav 适配保住旧格式和 seek；再比较 Symphonia 对 WAV、FLAC、AIFF、MP3、Vorbis 等格式的收益。兼容路径保住 WMA/ASF 及 AAC/M4A 变体，缺失扩展名/损坏文件给明确信息。 | 九个扩展名的实际素材样例全部通过，额外覆盖 16/24-bit、浮点、BWF/iXML、封面、非零起点、变码率、单/双/多声道和截断。Symphonia 已发布矩阵及实际样本均纳入判断。[Symphonia 格式表](https://docs.rs/crate/symphonia/latest/source/README.md) |
| 音频引擎 | Rust 实现分块混音、时基、声道映射、片段/轨/主效果链和 WAV。过渡先复用原滤镜行为。原生试听目标采用 CPAL 的 CoreAudio/WASAPI；重采样可比较 libswresample 和 Rubato，响度/true peak 对照现有结果与参考样本。 | 离线渲染和试听共用核心得到一致结果；设备切换、取消、seek、暂停恢复可靠。预览可回退到已验证的受控 Web Audio 路径，正式的默认播放路线在原型阶段以数据确定。 |
| VST3 宿主 | Rust 管理扫描/调度/隔离，评估 Steinberg VST3 SDK 3.8+ 薄桥。worker 负责宿主总线/参数/状态/编辑器和有界 PCM 传输，GUI 在宿主要求的线程运行。保留插件实例与进程关联及可见警告；备选用已跑通的兼容 worker 保护过渡预览。 | 验证插件发现、选择、拒绝、重开回读、处理延迟、尾音、不同采样率/声道、退出释放、真实签名后第三方加载、崩溃只影响当前插件或渲染。 |
| 互操作 | Rust 异步 HTTP/WebSocket 客户端适配 AAPI/WAAPI，Axum 承载本机 Automation REST，官方 Rust MCP SDK `rmcp` 建立 STDIO helper。 | 生成的配置在两平台安装包可用，已有 REST 合同和 MCP 工具参数可兼容，标准客户端接收可解码的原生音轨。 |
| DAW 拖放 | 优先验证 `drag-rs` 的原生拖出，再视真实 DAW 结果用 AppKit/Windows OLE 原生适配补足。拖出传递实际成品路径，处理取消、拖回本应用和媒体文件存在时间。 | Finder/Explorer 分别用作烟测靶点，Windows 与 macOS 至少验证 REAPER；实际可用时再验 Nuendo。仅凭 Finder 或 Explorer 通过不算 DAW 交付通过。 |

安装包的大小以两平台正式产物为准，分开报告安装包、安装后应用占用及 WebView2 部署代价。GPL-3.0-or-later 以当前仓库为基线。VST3 SDK 3.8+ 的 MIT 许可、FFmpeg 实际构建选项及分发义务、字体原许可和现有 notices 在出包前逐项核对。运行时资源、helper、编解码库及签名各自纳入产物清单。将来共享 SoundBot/Audivren 代码时单独审查许可，集成继续优先走 AAPI。[Tauri WebView](https://v2.tauri.app/reference/webview-versions/) · [Windows 安装包](https://v2.tauri.app/distribute/windows-installer/) · [CPAL](https://github.com/RustAudio/cpal) · [VST3 SDK 许可](https://steinbergmedia.github.io/vst3_dev_portal/pages/VST%2B3%2BLicensing/Index.html) · [FFmpeg 许可](https://ffmpeg.org/legal.html)

## 4. 用户数据、迁移与回滚

| 数据 | 迁移措施和验收 |
| --- | --- |
| SQLite 主库 | 先遵守 `SOUNDBOT_USER_DATA_DIR`，再识别当前系统的 SoundBot 数据目录。检查 `db/soundbot.db` 与旧版 `db/soundmind.db`，按 2.x 的选择规则。用 SQLite Backup API 拍快照，使用独立目标目录和迁移锁，在目标副本按事务升级，记录来源版本与生成时间。保留原库与至少一份迁移点备份。测试 V2.0 schema v9、仓库能提供的早期 schema、损坏或未来版本和首次运行。 |
| 素材、路径、FS 写入 | UUID、已有路径、标签、收藏、改写标题/说明、文件夹/排除、分组、来源关系及缺失项全部保留。迁移前后按库比计数、外键、关键样本及 UUID 映射。独立验证中文和 Unicode 等价字符、Windows 盘符/UNC/保留名、符号链接/目录联接、移动盘断开后挂回。旧库中的既有 UUID 优先原样复制，新增文件才按相同身份规则生成。音源继续原地引用，迁移不移动媒体。 |
| FTS5、派生波形/封面缓存、模型/向量 | 先复用同 schema 效果可验证的索引；变更 tokenizer 或索引结构时，在副本构建影子索引，对照通过后切换。缓存按路径/指纹/版本校验，失败可重建；旧 Chroma/模型目录保留原路径，引导后续选择。 |
| 用户偏好与 UI 状态 | 读取原接口语言、DAW 目录、非敏感助手配置；旧 Electron WebView 的 localStorage 含主题、库选择、栏宽、隐藏目录、中间件设置等，Tauri 不会自动共享。建议在 2.x 增加一次用户可见的白名单偏好导出，或在可用时通过受控旧版读取。不能可靠读取的字段回到默认并报告，移植后的偏好集中在 Rust 管理的设置存储。 |
| API 密钥、MCP 客户端 | 区分 Electron `safeStorage` 密钥、MCP 客户端凭据和实例登记。密钥由旧应用按需桥接到系统凭据存储，迁移失败则重新输入。MCP 保留有验证条件的客户端 ID、权限、撤销状态、授权目录；受保护凭据由同账户验证后重建 ACL，或向用户明确要求重签。启动时重建实例登记，不能导入旧运行实例。客户端旧执行路径如无法在正式包保留同路径兼容入口，提供一键复制新配置并在升级页明确提示。 |
| 历史交付和未完成作业 | 备份记录、校验和、持久成品及 DAW 媒体引用按既有路径保留，检查 Wwise 恢复仍有效。临时工件/活跃任务/旧会话不直接续跑。对未完成的原子替换先用旧版恢复逻辑核对磁盘现场，再导入；待处理作业标为中断并提示重做。缓存清理由注册记录和租约约束。 |

正式升级先关闭 2.x 及已启动的 worker，记录状态并接管锁，然后备份、检查 `quick_check` 和外键、生成迁移报告，最后切换 Rust 版数据目录。获取锁失败、磁盘不足、版本高于已知范围或核对不一致时中止切换。中断重启允许从未提交阶段重做。预览仅写自己的副本，可以和 2.x 同机用；验证时避开对真实中间件项目同时写入。回滚使用未改动的 2.x 和原数据。迁移后在 Rust 版新增的标签、库和设置不会自动同步回 2.x，回退前提示这一差异并可先导出新结果。[SQLite Backup API](https://www.sqlite.org/backup.html)

上线前加入三类升级演练，分别测试首次升级、迁移中断后重开、升级后显式降级。保留原安装包或旧版下载入口和源码提交标识。安装器的产品身份、卸载项和 bundle identifier 做升级实测；内部预览使用独立身份及独立路径。迁移报告只记版本、计数、缺失项及失败类别，具体文件路径由用户按需查看。

## 5. MCP 等价迁移

保持当前顺序 **关键词初筛 → 小批真实试听 → 选择素材和区间 → 有界 WAV 渲染 → 发布到授权路径**。桌面可以无网完成本机关键词和渲染；接入 AI 客户端的试听内容可能由客户端送往推理服务。Rust 版延续当前可见的音频使用说明。

- 固定 `get_context`、`search_sounds`、`inspect_sounds`、`get_audio_previews`、`render_mix`、`get_job`、`cancel_job`、`export_audio`、`show_in_soundbot` 九个名字、参数、错误码表现及文档用法。分页游标绑定查询和库，默认每页 20 条并可继续。搜索阶段保持解码 0 秒。
- 保持当前客户端的 `command/args/env` 格式。helper 使用官方 SDK 与客户端协商兼容协议版本；STDOUT 仅作 MCP，日志写 STDERR。本机 REST 继续监听回环地址，保留实例挑战、工作流归属、授权库/导出目录、预算、撤销和关闭；桌面命令有独立权限。配置复制与安装后的实际路径统一。
- 取原生 `AudioContent` 验证短 WAV 可解码、声道/采样率和时间区间正确。保持单批最多 3 条、单段最多 30 s、渲染最多 600 s/256 MiB、32 轨/128 段，以及单/双声道的 16/24-bit WAV。保留幂等键、取消后文件状态、原子且不覆盖发布。导出完成才暴露持久成品路径；工具识别授权库的素材 ID。
- 用官方 SDK 客户端和实际安装包测试正向用例、授权变化、重启和 stale 实例处理，随后用实际目标客户端确认它把 `AudioContent` 传给具备音频能力的模型。建立一组难靠文件名区分的合成或可分发音效，审核试听后选择的候选及区间，同时记录关键词召回、取样数量、试听秒数、交付耗时及成功率。模型专项用于验证产品价值，协议兼容测试独立通过。[MCP 工具和音频内容](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) · [STDIO 传输](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) · [官方 Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)

后续本地语义检索可以替换候选生成层。现有研发代码含 CLAP/Torch、Chroma 音频和元数据文本集合、索引版本指纹及影子切换，先保留用来做质量对照。重启该任务时以音效库、素材 UUID、源指纹和模型/预处理版本标识派生数据，用同一套查询比较关键词、向量、混合检索的 Recall@K、试听耗时、索引可恢复性和增量更新代价。

## 6. 实施顺序

| 阶段 | 交付 | 进入下一阶段之前 |
| --- | --- | --- |
| 0 · 基线与原型（3–5 个工作日） | 独立重构分支。冻结 2.x 样例、测试数据、行为记录和安装脚本。验证 Tauri 的九格式代表样本、WebView 声音、原生 DAW 拖出、签名后 VST worker 打开真实插件、Rust MCP AudioContent 与 SQLite 副本读写。 | 两平台风险单、采用路线和可复现实验。若 VST3 原型未完成，主体可推进，但 VST 等价工作列为正式版阻断。 |
| 1 · 桌面与数据（1–2 周） | Tauri 使用原界面打开，接管本机命令、菜单、对话框及偏好；Rust 副本迁移器、目录扫描、导入与离线检索；设置页显示迁移诊断。 | 多来源、排除、标签/UCS、收藏、排序/游标搜索、拖入、取消/恢复验证；旧库核对和故障回退可复现。 |
| 2 · 音频最小纵切（2–3 周） | 分块解码/波形、试听、源区间读取、内置效果最小集、合成 WAV 导出、MCP/REST 接入、应用内审阅。将 `source → render → exported path` 跑通。 | 隔离白名单旧库上跑通导入到导出，Rust MCP 真正返回可听 WAV、旧工具输入兼容、拒绝越权、重复导出无覆盖，安装后运行。 |
| 3 · 编辑与桌面交付（1–2 周） | 补足内置效果、响度/频谱、时间线编辑与分轨、DAW 原生拖出、恢复和文件生命周期、内置助手流与密钥。 | 真实包试听/seek/快速切换、长文件、响度和实际拖入 DAW 达标；前端六语、输入法、缩放和主题通过。 |
| 4 · 中间件工作台（1–2 周） | 优先 Audivren，随后 Wwise，再接 FMOD/CRI 实验性目录适配器。 | Audivren 现存 Asset 替换 ID 保持且可 Undo，新增按 SoundBank 和无 Bank 两种场景；Wwise 转换确认、哈希备份、回滚、冲突中止；FMOD/CRI 导出规格和真实宿主未测范围写清。 |
| 5 · VST3 对齐（2–4 周，可提前并行验证） | Rust 管理的隔离宿主、编辑器、参数/状态传递和有界 PCM；支持已发布的效果链用法。 | 在两平台签名后正式结构运行一组带编辑器及不同 I/O 的真实插件；插件卡死/崩溃、清理、关闭和重开可靠。过渡 Python worker 只用于内部或明确标识的兼容预览。 |
| 6 · 发布切换（1–2 周） | 双平台清洁安装、从 2.x 升级回滚、性能表、DMG/NSIS、校验文件、签名公证和第三方许可。 | 功能面等价，稳定安装包移除 Electron/Python/FastAPI/PyInstaller。保持附注 tag、草稿发布门禁及安装后冒烟。默认使用手动发行；如增加 Tauri 更新器，另验其更新签名和升级路径。 |

以上为单人开发估算，完整等价 **约 10–16 人周**，包括跨平台回归，厂商宿主调试或证书等待可能拉长日历周期。每周投入两天约 25–40 周。导入到 MCP 导出这一可试用闭环约 **4–6 个全职开发周**。两个节点分开验收，提前收集真实用户的音效挑选和交付反馈。

## 7. 可执行验收矩阵

| 对象 | 验收办法 |
| --- | --- |
| 旧库等价 | 现有 Python 实现作为迁移期间的参考运行时。输出固定 JSON 合同并保留合成 SQLite 快照，在 Rust 侧做相同场景。按库比较 UUID、来源、缺失状态、标签、收藏、目录/排除、查询 top-k 和稳定分页；覆盖重扫期间编辑、导入取消、线程退出、崩溃恢复、策略升级和重复迁移。错误时原库完整，任一生效阶段均可指出已迁移数据及剩余动作。 |
| 音频等价 | 在现有 `tests/build/fixtures/` 基础上做两平台黄金样例。无处理、无重采样 PCM 测试检查样本帧和量化边界；片段起始点建议 PCM 控在 1 帧，压缩格式须包含编码 delay/padding 对齐样例。DSP 对照零输入、脉冲响应、扫频、语音、体感尾音与过载，响度初始建议 0.2 LU、true peak 0.2 dBTP（同测法的定点样例，阶段 0 校正）。快切音效、设备断开、任务取消时检查残音和句柄释放。纯剪切、批量短预览和长多轨渲染分别测峰值内存。 |
| 检索和体验 | 按同一设备、版本、素材和查询分别记录冷/暖首批、查询 P50/P95、真实库扫描速度、首声延迟、seek 延迟、UI 和整机峰值 RSS。阈值初拟 10 万条合成同场景含 count 的暖搜索 P95 ≤75 ms，50 万/100 万规模同比观察；首次稳定候选适用场景中 P95、冷启动和安装后内存以不回退为门槛，高载数据由阶段 0 校准。导入采用真文件和合成分开测。 |
| 桌面与宿主 | 覆盖 macOS 14 与当前常用 macOS，以及 Windows 10/11 x64。各平台清洁安装、旧版升级和卸载；验证 REAPER/可用的 Nuendo 原生拖出、Audivren AAPI、Wwise WAAPI、VST3 原生窗。使用工程副本验证替换、撤销、并发变更导致的拒绝；关闭后可在 Windows 移动或删除测试库。 |
| 分发与故障 | 非管理员安装、特殊字符路径、断网/代理、WebView2 缺失处理、字体镜像或离线验哈希、安装位置变化、签名/公证、许可证、产物哈希与原生 helper。CI 继续源码/前端合同、双平台 native、安装后冒烟三层分开记录。正式切换按签名产物记录，临时签名仅用于开发验证。 |

建议 CI 随每段迁移添加该段的对照验收，并复用基线 fixtures。对已标记 experimental 的能力，至少达到既有行为；新宿主验证结果单独记录。给发布决定留出可独立审阅的迁移报告、音频等价结果和双平台真机记录。

## 8. 首批可执行事项

1. 固定 2.x 行为样本，记录安装后启动、选库、播放、处理、交付的时序及资源基线，把本轮受环境限制的 STDIO 测试在可绑定回环的本机或 CI 补跑。
2. 建 Tauri 2 双平台小样，复用现有音效库页与波形控件，独立命令验证媒体 Range/seek、原生拖入和向 REAPER 拖出本地 WAV。
3. 给 schema v9 建合成快照。用 Rust SQLite Backup + FTS5 自定义函数验证读写、更新与回滚，先迁移一个中文片段搜索例和旧库身份用例。
4. 将现有九个工具的 schema 固定为对照，验证 Rust helper 返回原生音频；建立安装路径与旧配置兼容试验。用独立音频样例跑全链路至导出。
5. 在两个实际平台做 VST3 worker 小样，先跑一个带编辑器的效果器和一个会主动退出的测试 worker，再决定 SDK 桥接、权限和发布策略。

## 审计入口与参考

- [桌面入口](../main.js) · [桌面桥接](../preload.js) · [前端请求](../assets/renderer/api.js) · [前端试听](../assets/renderer/playback.js)
- [SQLite](../backend/core/database.py) · [素材目录与 FTS](../backend/core/catalog.py) · [元数据](../backend/core/source_metadata.py) · [现有测试基准](../tests/build/benchmark_catalog.py)
- [音频服务](../backend/core/audio_service.py) · [混音](../backend/core/editing.py) · [效果器](../backend/core/effects.py) · [文件交付](../backend/core/delivery.py) · [VST 宿主](../backend/core/vst.py)
- [MCP 合同](automation.md) · [自动化权限存储](../backend/core/automation_security.py) · [中间件](middleware.md) · [构建和检索](build-and-retrieval.md) · [双平台发布流程](../.github/workflows/build.yml)
- [原生拖出候选](https://github.com/crabnebula-dev/drag-rs) · [Tauri 打包 helper](https://v2.tauri.app/develop/sidecar/) · [SQLite FTS5](https://www.sqlite.org/fts5.html) · [VST3 宿主要求](https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical%2BDocumentation/Host%2BRequirements/Index.html)
