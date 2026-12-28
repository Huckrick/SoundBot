# SoundBot 迁移状态

## 2.1.1 发行检查

[2.1.0 双平台正式构建](https://github.com/Huckrick/SoundBot/actions/runs/49857729454) 已使用 Rust 生产后端。2.1.1 保留原应用 ID 与用户目录，新增目录树规范路径对照、标签夹重命名与淡化曲线回归。打包时生成各平台的依赖许可清单，安装后逐个验证许可正文和 Steinberg 接口来源。发布结果见[本版发行页](https://github.com/Huckrick/SoundBot/releases/tag/v2.1.1)关联的构建记录。

## 历史迁移记录（2.0.1 切换前）

以下各项反映当时的验证进度。独立 macOS Rust 验证包和正式发行使用不同的应用 ID 与数据目录。

| 范围 | 原运行时依赖 | Rust 替代与验收 | 当前结果 |
| --- | --- | --- | --- |
| 启动、鉴权与 HTTP | Python/PyInstaller、FastAPI、Starlette、Pydantic、Uvicorn、h11、httptools、AnyIO、uvloop、watchfiles、click、colorama、python-dotenv 与类型依赖 | Hyper、Tokio、Serde、Electron 私有父进程管道、桌面令牌。编译后运行 `check_rust_backend.py --loopback --cargo cargo`，并用安装包验启动、退出与进程跟踪。 | macOS 后端真实回环、鉴权和父管道退出均通过。完整 Electron 启动仍待验。 |
| 目录、旧库、中文索引 | sqlite3、Python 导入／刷新作业、Jieba、用户 UCS 工作簿 | SQLite FTS5、Rust 导入事务、Unicode 规范化与中文单字／双字索引。测试覆盖 v0–v8 升级、原始备份、UUID、别名、权限、文件迁移、导入恢复。 | v0–v8 fixture 通过。用户 UCS 表的首工作表、共享字符串、同义词扩展和 CatID 导入已验。真实工作簿和 Jieba 查询排序的全表比对尚缺。 |
| 九格式、处理、文件详情 | PyAV、NumPy、Mutagen、Pillow、Pedalboard 内置混响 | FFmpeg 8 原生库、Rust WAV 与 DSP、嵌入图像转码。用 `check_rust_backend.py` 对比九种扩展名、响度、效果链、前置封面、缺失封面和缓存。 | 九格式对照矩阵通过，场景已覆盖 WAV ID3 自定义字段、BWF 和标记。分块试听使用有限队列，持续型尾音和固定长 WAV 各有用例。其余容器的专属标签和环绕声布局仍需对照。 |
| VST3 | Pedalboard、Python multiprocessing、PyObjC／pywin32 窗口 | Rust VST3 ABI 绑定、独立 worker、AppKit／Win32、IBStream 状态。打开界面时，同一个实例处理试听并回传计量参数。 | macOS ValhallaFreqEcho 从 Rust 服务完成扫描、加载、无界面渲染、界面实例渲染及窗口开关。测试同时验证了窗口实例的累计帧数。第三方表头的视觉结果、完整 Electron 操作和 Windows 安装后运行仍需验收。 |
| MCP 与自动化 | mcp、mcp-types、HTTPX2、httpcore2、pywin32、jsonschema、jsonschema-specifications、referencing、attrs、rpds-py、PyJWT、sse-starlette、opentelemetry-api | Rust stdio、Hyper 认证回环、SQLite 作业、细粒度授权和离线音频。集成测试客户端独立使用官方 SDK。 | 九项工具的合同和新旧握手通过。实际 stdio 与 Rust 服务经 TCP 完成搜索、试听、渲染和导出。进程内回看与撤销通过。 |
| AI 助手 | HTTPX、httpcore、certifi、truststore、idna、Python AI SSE 路由 | Rust 配置、意图、SSE、目录搜索，平台自带 curl 处理 HTTP/TLS，Electron 仍负责系统密钥。 | 脱敏、离线搜索、上游 SSE 和 JSON 解析通过。真实回环下的合成模型服务完成模型发现和聊天。真实模型与中断仍待系统验收。旧正式版的模型音频向量本来就未启用，历史向量记录升级可保留。 |
| FMOD、CRI、Wwise、AudioMesh | websockets、HTTPX、cryptography/cffi、pycparser、json5、PyYAML 与平台宿主目录 | Rust 文件夹端点、AudioMesh AAPI、Wwise WAAPI/WAMP、可回滚写回和清理。 | AudioMesh 真机连接通过工作单元、挂载素材和试听。独立工程使用真实 AAPI 与 Studio 作者模型验证新增素材、Sound、播放事件、SoundBank 注册、重名、即时刷新和撤销。FMOD/CRI 合成工程回归通过，实际 Wwise 工程仍待验。 |
| 构建、安装与旧代码 | `build.py`、`main.spec`、PyInstaller、测试环境、正式双平台工作流 | Cargo、Node 构建 `pack:rust` 与最终验收、Electron Builder 与原生 DLL/dylib、独立 VST3 worker 签名。 | 独立验证包与正式入口分离。现有工作流仍发行兼容后端，生产切换后才清理该入口和仅旧后端使用的依赖。 |

## 复现条件

- 上次执行时回环绑定失败。当前执行权限下已经重跑，macOS 的 Rust 服务、独立 MCP 客户端、合成 AI 服务和实际 AudioMesh 均可经回环通信。
- 本机从执行环境直接运行 Electron 预加载烟测仍返回退出码 134。已通过 macOS 桌面打开新版 Electron 应用并验证 AudioMesh 工作单元、独立新增素材按钮和草稿。Nuendo 拖入和干净安装尚无通过结果。
- Cargo 访问 crates.io 返回 `Could not resolve host: crates.io`。现有依赖可离线编译。VST3 绑定已从上游取回并按 Git blob 校验，来源与许可证见 `rust-backend/vendor/vst3/SOURCE.md`。
- 当前可运行目标为 `aarch64-apple-darwin`。Windows x64 编译、干净安装和第三方插件窗口没有本机执行证据。
- macOS 已有本地 ad-hoc 签名验证和显式公证构建入口。当前钥匙串的可用签名身份为零，Developer ID 公证与干净系统 Gatekeeper 验收待跑。
- 现有验证包内的 FFmpeg dylib 取自固定版本 PyAV wheel 的原生库目录。包内无 Python，但正式发行仍需在制品流程固定独立原生库来源、哈希和再分发清单。
- 最终门禁 `node scripts/verify_rust_release.mjs INSTALLED_APP TEST_EVIDENCE_JSON` 扫描制品与 ASAR 格式目录，核对安装树和每份实际测试日志的哈希，并拒绝验证包。见 [PLANS.md](PLANS.md)。

## v2.0.1 本机验证

2026-12-13 从 2.0.1 源码重新生成 macOS arm64 Rust 候选包，核对应用版本和签名。通过真实 Electron 界面验证合成素材入库、波形试听、自动化设置和 AudioMesh 测试工程连接，原音源显示在时间线上。新截图均来自该候选包。Windows 清洁安装、原生依赖分发来源与双平台正式切换仍待验证。

- GitHub Actions 的 macOS arm64 Rust 回归已通过。Windows x64 上修复 VST3 模块加载的类型推断后已编译成功；旧库迁移测试 `migration_keeps_v8_backup_and_pending_import_checkpoint` 仍发生 `STATUS_ACCESS_VIOLATION`，单线程复跑也复现。Windows 的后续合同测试和安装验收尚未运行。 [双平台验证](https://github.com/Huckrick/SoundBot/actions/runs/49090851352)
- 本地 macOS 候选已验证 14 项 Rust 测试、126 项兼容测试，以及真实回环的库搜索、MCP 音频、WAV 渲染导出和原生格式矩阵。Windows 正式安装包仍保留在原有发行通道。
