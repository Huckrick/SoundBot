# SoundBot 2.0.0 code review and release preparation / 代码审核与发布准备

Date: 2026-12-12. Scope: MCP communication, library filtering, audio extraction and final WAV handoff. This preparation uses code review and static metadata checks; no model-specific or complex integration tests are required for this step.

本记录对应代码审核阶段；实际提交、构建和发布状态以对应的 GitHub 记录为准。默认工作流已恢复为本机初筛、6.3 通过真实音频听辨核对、确定区间后处理与导出。发版前不调用模型做专项听辨测试，不代表使用流程省略听辨；原有中间件改动保留。

## Current code review / 本轮代码审核

| Area / 范围 | Reviewed behavior / 核对结果 |
| --- | --- |
| STDIO | The bundled backend dispatches `--mcp-stdio` before normal backend initialization. Protocol output stays on stdout and logs use stderr. / 冻结后端优先处理 STDIO 入口，协议与日志输出分开。 |
| Connection | Generated command/args/env use the current installation. Private instance discovery and challenge verification precede credentials. / 配置对应当前安装路径，先发现并验证实例身份再发送客户端凭据。 |
| Search | FTS5/UCS and database filters remain local; cursors bind to their query and are not limited to 20 total records. / 本机索引和筛选按工作流分页，默认每页 20 条而非总上限 20 条。 |
| Listening | Native `AudioContent` carries real candidate excerpts for GPT-6.3 in the client to verify before choosing the sound and region. No model-specific listening benchmark is part of this release. / 通过真实候选音频供接入客户端的 6.3 听辨后选材、定区间；本次发行不跑模型专项听辨测试。 |
| Extraction | Selected source UUIDs and offsets feed the existing renderer. One unchanged clip extracts a whole sound; optional edits make a region or mix. / 通过素材 UUID 与区间调用现有渲染管线，可提取整条或片段。 |
| Handoff | Only a completed export returns the final durable WAV path. The local client can use it or upload it through its own integration. / 以导出完成后的 WAV 路径交付，由本机客户端使用或上传。 |
| Permissions | Readable libraries and writable output folders are granted per client. Administrative actions require the desktop credential. / 库与目录独立授权，管理接口仅接受桌面凭据。 |
| Source files | MCP accepts library references, not arbitrary source paths or middleware tokens; exported files use the no-overwrite publication path. / MCP 仅接受库内引用，导出沿用不覆盖源文件的原子发布流程。 |
| Version | Package, lockfile, backend, README declarations and release template target 2.0.0; migration is schema v9. / 各版本声明统一为 2.0.0，数据库架构为 v9。 |
| Distribution | README distinguishes release preparation from published downloads. Existing annotated-tag, native-build, asset and checksum gates remain. / 下载页区分准备状态与已发布资产，保留既有标签、双平台构建、资产和校验门禁。 |

Static checks for this preparation passed: 22 changed/new Python files parsed, modified JavaScript syntax checked, 850 UI messages checked across six languages, release metadata synchronized to 2.0.0, local documentation links resolved and `git diff --check` clean. No model calls, audio playback, application launch, full test suite or installer build was run in this preparation.

本轮静态核对通过：22 个修改或新增 Python 文件可解析，修改的 JavaScript 语法正常，850 条界面文案的六语言映射完整，2.0.0 版本元数据一致，本地文档链接可定位，差异无格式错误。本轮没有调用模型、播放音频、启动应用、跑完整测试套件或构建安装包。

## Implemented / 已实现

- Local keyword/metadata search with query-bound pagination; no 20-result total limit and no audio decode during search.
- Native MCP audio previews, scoped workflows and transfer budgets, typed trim/mix/effects requests and idempotent WAV export.
- Per-client library/output scopes, private credentials, revocation, current-app challenge verification and separate desktop administration.
- Bounded workers/queues, cooperative cancellation, registered staging recovery, cache leases and Cleanup Center integration.
- Six-language settings and errors, generated configuration for the actual backend executable, explicit result review and read-only rendered-waveform preview.
- Pinned SDK/dependency packaging and a frozen-MCP gate in the native build script; grant/configuration/revocation checks in installed Electron validation.

The detailed contract and setup are in [automation.md](automation.md).

## Earlier implementation checks / 前一轮实现检查记录

These are retained records from the preceding implementation stage, not tests rerun for the 2.0.0 preparation below. Environment: macOS Apple Silicon, Python 3.12, Electron 45.3.1. All audio was synthetic and all databases, grants, caches and exports were in isolated temporary directories.

| Check | Result |
| --- | --- |
| Backend regression suite | 121 tests passed, including 12 automation tests |
| Build/release contract suite | 95 tests passed |
| Renderer contract | Passed |
| Localization | 850 messages validated across zh-CN, zh-TW, ja, en, pt-BR and es |
| Sandboxed Electron preload | Actual hidden-window smoke passed |
| Real MCP stdio client | Official SDK client received native `AudioContent`; decoded WAV frame count and stereo format checked |
| Frozen backend | macOS PyInstaller build and real helper/native-audio smoke checked |
| Actual isolated app | Grant display/revocation and executable configuration verified; settings checked for horizontal overflow |
| Generated result | Rendered audio loaded 2,000 waveform peaks into the bottom editor; read-only controls and preview playback verified |
| Source protection | Source bytes unchanged after preview, effects render, export, cancellation and managed-file recovery tests |
| Failure cases | Wrong scope/directory, changed source, full queue, exhausted audio budget, stale instance proof, unstarted download and interrupted publication checked |

The local build Python has an extra CA-file requirement. That runtime's own CA file was added only to the temporary frozen test bundle to preserve its TLS behavior. It was not added to the project or release configuration. The official native CI builds use their configured Python runtime and must pass the same MCP gate.

## Release preparation status / 发布准备状态

- **Ready source metadata:** v2.0.0, bilingual changelog, release template, Chinese/English/Japanese README and detailed MCP connection/usage guide.
- **Existing build flow:** an annotated `v2.0.0` tag must match the source version and default-branch history. Both native build jobs then prepare the installer assets and checksums; the final job creates a draft rather than publishing it automatically.
- **Not yet executed:** no v2.0.0 remote build, installer upload or release publication has been performed in this preparation. Platform results and signing status must be taken from that actual build, not inferred from this code review.
- **Model scope:** the intended client workflow includes GPT-6.3 listening to native MCP audio after local filtering. No model-specific listening benchmark is run as part of this release's preparation.

本轮只完成代码及发布材料准备，不宣称已生成或发布两平台安装包。模型听辨不再列为阻塞项；实际平台构建结果以后续构建记录为准。

## Existing optional developer checks / 既有开发检查

### First remote build and corrective checks / 首次远端构建与修正检查

The first v2.0.0 source validation passed. Native packaging stopped before publication: macOS received HTTP 504 from Xiaomi's font download server; Windows completed the automation assertions but failed while removing test directories because SQLite handles opened on other threads were still live. The corrective change closes tracked connections after worker shutdown and adds bounded retries for transient official-font download failures. It retains checksum/license verification and all native build gates.

首次 v2.0.0 源码验证通过，但安装包尚未发布：macOS 被小米字体服务器的 HTTP 504 中断；Windows 的自动化断言完成后，清理测试目录时因其他线程的 SQLite 连接尚未关闭而失败。修正采用退出时统一释放连接、字体临时下载错误限次重试，保留字体及许可校验和既有构建门禁。

Corrective checks on isolated synthetic fixtures: 13 automation/MCP tests, 16 database tests and 3 font-download tests passed. No AI model was invoked. Windows and macOS installer results still require a successful remote rebuild.

修正后在隔离的合成素材环境中通过 13 项自动化/MCP、16 项数据库和 3 项字体下载检查，未调用 AI 模型。两平台安装包仍需以修正后的远端构建结果为准。

Install the pinned backend runtime/build requirements, then run:

```bash
python -m unittest discover -s tests -p 'test_*.py' -v
python -m unittest discover -s tests/build -p 'test_*.py' -v
node tests/frontend/check_renderer_contract.js
node tests/frontend/check_localization.js
```

Run the preload check with the installed development Electron executable. For frozen-helper acceptance, set `SOUNDBOT_TEST_MCP_EXECUTABLE` to that platform's bundled backend and run `test_automation.py`. The unified build script now does this automatically for both the freshly frozen runtime and the runtime copied into the application.

The tests need localhost socket permission and do not contact an AI provider. They remain available to maintainers and the native build flow; this preparation does not rerun them or add a model benchmark.
