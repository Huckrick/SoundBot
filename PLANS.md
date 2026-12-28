# SoundBot Rust 重构计划

目标是在 macOS arm64 和 Windows x64 正式发行中，由 Rust 提供全部后台业务。Electron 保留现有工作台、浏览器音频输出、原生对话框、拖拽和系统密钥。旧版 Python 可以生成对照数据。在切换正式包后，删除生产启动路径、冻结配置和仅供旧后端使用的依赖。

## 2.1.1 发行检查

正式包使用 `scripts/prepare_native_media.sh` 和 `scripts/pack_rust.mjs --release --native-media DIRECTORY --out NEW_DIRECTORY`。每次升级核对 Cargo 锁定依赖、VST 3 接口来源、原生库与字体许可、FFmpeg 源码下载地址。通过 [双平台工作流](.github/workflows/native-release.yml) 检查安装后的许可清单、Electron 启动与 Rust 回环，再发布安装包、源码归档和 SHA-256 清单。

## 原迁移计划与扩展验收

1. 以 [MIGRATION_STATUS.md](MIGRATION_STATUS.md) 清点依赖、进程与接口。每项先固定当前行为，包含失败、取消、权限、数据升级和异常退出。
2. 将自动化作业、MCP、AI 请求、文件交付、宿主适配、VST3 和历史库升级接到同一 Rust 服务。音频业务复用已有原生探测、渲染与 SQLite。平台特有 API 放在低层适配器。
3. 每个模块运行 Cargo 编译与回归，再从 Electron、MCP 或宿主对应的真实入口跑集成。将测试路径和未解决的证据记录在 [DEV_LOG.md](DEV_LOG.md)。
4. 用 `npm run pack:rust -- --ffmpeg DIRECTORY --out NEW_DIRECTORY` 构建原生验证包，Windows 另传独立 SQLite DLL 的 `--sqlite`。命令校验固定的字体，把 Cargo 的依赖许可随包保存，且验证随包后端可在空 PATH 初始化。正式制品仍要固定独立 FFmpeg 与 SQLite 的来源及哈希，并验证双平台签名和升级回滚。
5. 在没有 Python 的干净系统安装、首次启动、导入旧库，并运行真实宿主矩阵。用 `node scripts/verify_rust_release.mjs INSTALLED_APP --fingerprint` 为这次安装计算制品指纹。证据 JSON 包含 `platform`、`arch`、`artifact`、`sha256`，以及 `tests` 中每项的 `passed`、`log` 相对路径和日志的 SHA-256。用该证据运行 [最终验收脚本](scripts/verify_rust_release.mjs)。通过正式验收后，删除旧生产入口和只供它使用的依赖。

macOS 的本机构建默认做 ad-hoc 签名。对外测试包使用钥匙串中的 Developer ID Application 和 `--notarize`。打包器在生成 ZIP 前验证签名、公证票据和 Gatekeeper 评估。签名与公证通过后，仍按正式验收步骤检查 Rust 制品。

## 选型边界

Rust 处理授权、任务、SQLite、协议和音频数据流。FFmpeg 负责解码、重采样及响度滤镜。VST3 采用 Steinberg SDK 的 Rust ABI 绑定，插件在独立进程加载并打开宿主窗口。MCP 使用两个已验证版本的 JSON-RPC stdio，测试覆盖旧握手及新版发现。用户 UCS 表格使用 quick-xml 与 miniz_oxide，保留原类目代码和同义词顺序。AI 请求使用系统 curl 处理 TLS，Audivren 使用本机 HTTP，WAAPI 使用 WebSocket/WAMP。最终验收会额外核查这些功能的实际进程和正式安装包。

参考候选与规范见 [Rust 和 Electron 迁移方案](docs/rust-electron-migration.md)、[MCP STDIO](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) 和 [VST3 SDK](https://github.com/steinbergmedia/vst3sdk)。
