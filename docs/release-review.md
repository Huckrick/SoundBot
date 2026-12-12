# SoundBot release review / 发行审查

## User permissions and data / 用户权限与数据

| Boundary | Expected behavior |
| --- | --- |
| Installation / 安装 | Windows uses the current-user installer with elevation disabled. macOS uses a disk image. Choose an applications folder writable by your account. / Windows 使用当前用户安装，关闭提权选项。macOS 从镜像拖出应用，选择当前用户可写的位置。 |
| File access / 文件访问 | Read selected files and source directories. Write only to app data or an explicit delivery target. A macOS Files and Folders prompt can apply to a protected folder the user selects. / 读取用户选中的文件和来源目录。写入应用数据或用户明确选择的交付位置。选中受保护目录时，macOS 可能提示授权该目录。 |
| System credentials / 系统凭据 | Only explicit assistant actions can access the OS credential store. SoundBot asks for a service API key in the assistant settings. System passwords belong only in verified system dialogs. / 只有主动操作助手时才访问系统凭据存储。应用只在助手设置中接收服务 API 密钥。系统密码只应输入经过核实的系统对话框。 |
| Native code / 本机代码 | Loading a user-selected VST3 requires confirmation. The plug-in runs with the user's rights inside a worker that communicates over an inherited pipe. The macOS signing check restricts the legacy executable-memory entitlement to `soundbot-vst-worker`. / 加载用户选择的 VST3 前需要确认。插件在独立工作进程内以当前用户身份运行，通过继承的管道通信。macOS 打包检查仅向 `soundbot-vst-worker` 授予旧版可执行内存权限。 |
| Network / 网络 | The desktop API listens on loopback with a per-launch credential. MCP clients use separate scoped credentials. Search and rendering stay local; a connected client may forward requested metadata or audio through its own services or upload tools. / 桌面 API 监听本机回环地址，使用本次启动凭据；MCP 客户端使用独立的范围授权。搜索与渲染在本机完成，接入客户端可能通过自己的服务或上传工具转发所请求的元数据及音频。 |
| MCP / 自动化 | Grants are created and revoked in the app. The default workflow filters locally, sends short native audio for the client's model to verify, then exports new WAVs to approved folders. The app does not request an administrator password for this setup. / 在应用中创建或撤销授权，先本机筛选，再向接入模型提供真实短音频听辨，确认后向授权目录导出新 WAV，此流程不要求管理员密码。 |

Default data directories are `~/Library/Application Support/SoundBot` on macOS and `%APPDATA%\SoundBot` on Windows. Back up the library database and its backups before changing versions. Original audio, delivered DAW media, and Wwise source backups should be kept according to their project requirements.

macOS 默认数据目录为 `~/Library/Application Support/SoundBot`，Windows 为 `%APPDATA%\SoundBot`。更换版本前备份音效库数据库及其备份。音频原件、交付给 DAW 的媒体和 Wwise 源文件备份应按各自工程的要求留存。

Filename categories and tag folders upgrade the library to schema v7. To return to v1.0.8 after a schema v5 upgrade, quit SoundBot, preserve the current database, and restore `db/soundbot.db.pre-v5-to-v7.bak` as `db/soundbot.db` before opening the older app. The snapshot contains the catalog as it was before the upgrade. An upgrade from the schema v6 test build generates a `pre-v6-to-v7.bak` snapshot.

文件名分类和标签夹会将音效库升级到数据库架构 v7。若从 v5 升级后要退回 v1.0.8，先退出 SoundBot，保留当前数据库，再将 `db/soundbot.db.pre-v5-to-v7.bak` 恢复为 `db/soundbot.db`，之后打开旧版。快照记录的是升级前的音效库状态。从 v6 测试版升级会生成 `pre-v6-to-v7.bak` 快照。

Directory exclusions use schema v8. An upgrade from schema v7 creates `db/soundbot.db.pre-v7-to-v8.bak`. / 文件夹排除规则采用数据库架构 v8，从 v7 升级前会保存 `db/soundbot.db.pre-v7-to-v8.bak`。

SoundBot 2.0.0 adds automation grants, workflows and artifact records in schema v9. An upgrade from schema v8 creates `db/soundbot.db.pre-v8-to-v9.bak`; earlier schemas receive their corresponding `pre-v<old>-to-v9.bak` snapshot. To downgrade, quit the app, preserve the current database and restore the snapshot appropriate to the older app. Audio originals and delivered WAVs remain in their original locations. / SoundBot 2.0.0 将授权、工作流和缓存记录加入架构 v9。从 v8 升级前生成 `db/soundbot.db.pre-v8-to-v9.bak`，更早架构则生成对应的 `pre-v<旧版本>-to-v9.bak`。回退时先退出应用，保存当前数据库，再恢复适合旧版的升级前快照。音频原件与已交付 WAV 保持原位置。

## Advisory triage / 依赖告警

The v1.0.1 runtime lock updates AnyIO, certifi, IDNA, and Starlette. ChromaDB and the legacy model stack are absent from the runtime lock and frozen package. Old alerts should be reassessed against the current default branch as GitHub refreshes its dependency graph. The npm audit checks the full build lock, including the packaging tools. Its remaining moderate alerts come from the build-time minimatch dependency chain. Installer inputs are the reviewed source and fixed build configuration.

v1.0.1 的运行时锁更新 AnyIO、certifi、IDNA 和 Starlette。旧模型和 ChromaDB 不在运行时锁或冻结安装包中。GitHub 刷新依赖图后，按当前默认分支复核历史告警。npm 审计覆盖完整构建锁。剩余中危告警来自构建时的 minimatch 依赖链，安装包使用已审查的源码及固定构建配置。

CodeQL also reports paths used for imports, delivery, and VST3 loading. Review those separately from dependency advisories. Check that each file operation is bound to the selected source, delivery target, or managed record before marking a finding resolved. / CodeQL 也标记了导入、交付和加载 VST3 的文件路径。与依赖告警分开复核。逐项核对文件操作是否绑定用户选定的来源、交付目标或受管理记录，再确认是否解决。 [Code scanning / 代码扫描](https://github.com/Huckrick/SoundBot/security/code-scanning)

## Distribution evidence / 分发证据

- **Tagged source / 对应源码。** Check that the version, annotated tag, build run, and generated release notes all identify the same commit. Link the source archive and build instructions next to the installer downloads. / 核对版本号、附注标签、构建记录和发行说明均对应同一提交。在安装包下载区同时提供源码归档和构建说明。
- **Third-party inventory / 第三方清单。** The installers carry SoundBot's GPL license, Electron and Chromium notices, the audio notices and FFmpeg license texts. The frozen backend carries the platform's Python wheel metadata and accompanying licenses. PyAV 18.0.0 uses FFmpeg 8.1.2 from the pinned wheel recipe. Confirm the exact native libraries, auxiliary codec notices, and corresponding source availability on each platform before public binary distribution. / 安装包附带 SoundBot 的 GPL 许可证、Electron 和 Chromium 声明、音频声明与 FFmpeg 许可证。冻结后端附带目标平台的 Python wheel 元数据和随附许可证。PyAV 18.0.0 使用固定配方中的 FFmpeg 8.1.2。公开分发前逐平台核对实际原生库、附属编解码器声明及对应源码的可取得性。 [Audio notices / 音频声明](../tests/build/licenses/THIRD_PARTY_AUDIO_NOTICES.txt) · [FFmpeg distribution guidance](https://ffmpeg.org/legal.html)
- **Authenticity / 来源与签名。** Compare each installer against `SHA256SUMS.txt` and the GitHub artifact attestation. Record Developer ID and notarization status on macOS and Authenticode status on Windows. The standard CI build currently makes review installers without publisher signing credentials. / 比对安装包的 SHA-256 与 GitHub 产物证明。记录 macOS 的 Developer ID 签名及公证状态，以及 Windows 的 Authenticode 签名状态。标准 CI 当前生成待审安装包，未配置发布者签名凭据。
- **Installation and privacy / 安装与隐私。** Test as a standard account on a clean machine. Confirm startup, migration, import, search, playback, and DAW or host delivery where claimed. Review the committed files and package contents for personal paths, credentials, test media, caches, and databases. / 在干净系统以标准账户验证安装。核对启动、迁移、导入、搜索、试听和发行说明中声称已验证的 DAW 或宿主交付。检查提交和包内容中的私人路径、凭据、测试素材、缓存及数据库。
- **Approval / 发布确认。** The tag workflow creates a draft. Enter the observed platform results, remaining advisory and signing status, and source links in the draft before the maintainer publishes it. / 标签工作流创建草稿。维护者发布前，在草稿中填写两平台实测结果、剩余告警及签名状态，并补齐源码链接。

[构建与发布 / Build and release](build-and-retrieval.md)
