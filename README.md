<p align="center"><img src="assets/soundbot.svg" alt="SoundBot logo" width="112"></p>

<h1 align="center">SoundBot</h1>

<p align="center"><a href="README.ja.md">日本語</a> · <a href="#简体中文">简体中文</a> · <a href="#english">English</a></p>

<p align="center"><strong>Open-source sound library and middleware workspace for game audio.</strong><br>Find and audition local effects, edit waveforms or multitrack mixes, and deliver WAV audio to a DAW or middleware.</p>

<p align="center"><strong><a href="https://github.com/Huckrick/SoundBot/releases/latest">Download SoundBot</a></strong> · <a href="docs/middleware.md#english">Middleware guide</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">GPL-3.0-or-later license</a></p>

![SoundBot's English middleware workspace with its project browser, multitrack timeline, and effects inspector](docs/images/workspace-en-light.png)

## English

## Download SoundBot

The current source version is **v2.0.0 (stable)**.

Download installers and checksums from the [v2.0.0 release page](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.0). Availability is determined by the published release; if it is not public yet, the release workflow is still preparing it. [All official releases](https://github.com/Huckrick/SoundBot/releases)

| Platform | v2.0.0 asset |
| --- | --- |
| Windows 10 or 11, x64 | [SoundBot-Setup-2.0.0.exe](https://github.com/Huckrick/SoundBot/releases/download/v2.0.0/SoundBot-Setup-2.0.0.exe) |
| macOS 14 or later, Apple silicon | [SoundBot-2.0.0-arm64.dmg](https://github.com/Huckrick/SoundBot/releases/download/v2.0.0/SoundBot-2.0.0-arm64.dmg) |

On Windows, run the setup executable. On macOS, open the disk image and drag SoundBot into Applications. The release includes a SHA-256 checksum file and records the signing status. [Latest release](https://github.com/Huckrick/SoundBot/releases/latest) · [Previous releases](docs/release-history.md)

## What's new in v2.0.0

- **Local MCP and API access.** Let an authorized client filter your sound library and prepare audio for another application.
- **Whole sounds or selected regions.** Render a clean copy or a mix with gain, fades, pan and built-in effects, then export a WAV to an approved folder.
- **Audio verification after filtering.** Send a few short native audio previews to GPT-6.3 in the connected client. It listens to verify the sound and useful source region before SoundBot renders and exports it.
- **Scoped access.** Select each client's libraries and output folders, revoke it in Settings, and review its results in SoundBot.

[Changelog](CHANGELOG.md)

## Edit and deliver to Audivren

1. **Open a project** in [Audivren Studio](https://github.com/Huckrick/Audivren/releases/latest).
2. **Select Audivren** in SoundBot's Middleware Workspace and confirm the displayed project name.
3. **Choose your target.** An existing Asset opens its source audio on the **Original source** track. **Add asset** opens a new timeline for material from your library.
4. **Edit and audition.** Trim clips, adjust gain and fades, layer tracks, or add effects. Select a SoundBank when adding a new Asset to a project that has banks.
5. **Deliver to Audivren.** SoundBot renders a WAV and sends the edit to Studio. Review it there, undo it, or save the project.

For permissions and read-only connections, see Studio's **Settings → Automation & AAPI**. [Audivren AAPI guide](https://github.com/Huckrick/Audivren/blob/v0.2.0/docs/public/AAPI.md)

## Manage a sound library

- **Import files or folders.** SoundBot indexes original paths. Browse results while the import continues.
- **Find and organize sounds offline.** Search names, descriptions, tags, and UCS categories. Filter by folder, format, duration, or channels, and collect sounds in groups or favorites.
- **Audition and prepare a WAV.** Select a range on the waveform, adjust gain or fades, then drag **Drag to DAW** to your DAW. SoundBot writes the WAV to the media folder you selected.
- **Maintain your library.** In **Settings → Library management**, locate missing files, refresh metadata, restore hidden folder entries, or rebuild the keyword index.

## Other middleware workflows

| Host | Workflow |
| --- | --- |
| Wwise | Connect to local WAAPI. Browse Sound SFX sources and write back eligible mono or stereo 16/24-bit PCM WAVs. SoundBot verifies the source and keeps a backup. |
| FMOD Studio and CRI Atom Craft | Browse a source folder and export a new WAV for import into the host. These workflows are experimental and await validation in the actual hosts. |

The multitrack editor supports trim, snap, gain, fades, crossfades, stereo pan curves, mute, solo, and per-track effects. [Middleware setup, supported targets, and recovery](docs/middleware.md#english)

## Built-in effects and VST3

Use parametric EQ, compression, reverb, loudness normalization, and real-time loudness meters. SoundBot discovers installed VST3 effects and opens their native editors. Library auditions share a master chain. Middleware tracks have separate effect chains that are applied to the delivered mix. [Effects and routing guide](docs/middleware.md#english)

## Connect an MCP client

These instructions apply to a v2.0.0 build. Older published installers may not have the Automation & MCP settings page.

1. Open SoundBot and import or select your sound library.
2. Go to **Settings → Automation & MCP**. Enter a client name, select the libraries it may read and add folders where it may export WAVs. Choose **Authorize client**.
3. Choose **Copy Codex configuration** on the new client's card. Merge it into the local Codex MCP configuration, normally `~/.codex/config.toml`, then restart/reconnect MCP in the client. [Official configuration guide](https://developers.openai.com/codex/mcp/)
4. Keep SoundBot running. Ask the client to use `get_context` first, then search the libraries returned by that tool.

The copied configuration uses the installed backend's actual path and a client ID. It does not contain an API key or client token. The following is its structure; use the generated values in place of the placeholders:

```toml
[mcp_servers.soundbot]
command = "<installed SoundBot backend executable>"
args = ["--mcp-stdio", "--client-id", "<authorized client ID>"]

[mcp_servers.soundbot.env]
SOUNDBOT_USER_DATA_DIR = "<SoundBot user data directory>"
```

**Other local MCP clients:** choose **STDIO / local command**, using the same command, arguments and environment variables. The app's HTTP address is a REST API, not an MCP Streamable HTTP endpoint. A web-only or cloud-hosted client cannot directly launch this local server or read a local exported path. [Generic JSON configuration and full API guide](docs/automation.md#connect-other-local-clients)

### Find and extract a sound

Use this workflow with the connected client:

```text
get_context → search_sounds → get_audio_previews
→ GPT-6.3 listens and selects the sound / region
→ render_mix → get_job → export_audio → get_job → final WAV path
```

- **Filter first.** Use keywords, folder, tag, group, UCS, format, duration or channels. A page contains 20 results by default; follow `next_cursor` with the same query and `workflow_id` for more results. There is no 20-result total limit.
- **Listen before choosing.** Request short excerpts from the promising candidates, initially up to three six-second clips. GPT-6.3 uses the real audio content to verify the match and choose the source region. Narrow the local search before requesting more audio. A filename, metadata entry or waveform is not listening evidence. If the client/model cannot receive native audio, report that limitation instead of silently skipping verification.
- **Extract the whole sound.** Use one clip with `offset=0` and the source's duration. Preserve its sample rate and mono/stereo channel count, and leave gain, fades and effects at their defaults.
- **Extract a region or mix.** Supply an offset and duration, or combine clips with gain, fades, pan and built-in effects. Poll `get_job` until the render is `completed`.
- **Deliver the file.** Call `export_audio` with the render result and an authorized `directory_id`. Poll its job until `completed`; the returned `result.path` is the final WAV to import into a DAW, use locally, or pass to the client's normal upload tool. A local path is not a public download URL, and SoundBot does not upload files automatically.
- **Review results.** `show_in_soundbot` offers an in-app review action. Request a short preview of the processed mix when its sound needs another check before delivery.

For example: “Use SoundBot to find stereo metal impacts under five seconds. Filter locally first, listen to short previews of the best candidates, choose one with a solid low end and a clean ending, then export the useful region to the approved media folder.”

The model is selected in the MCP client; SoundBot supplies real audio through `AudioContent` and performs local file operations. It does not select or download a model. This release's workflow requires listening for sound-content selection; release preparation does not run a model-specific listening benchmark.

MCP rendering supports mono/stereo 16/24-bit WAVs, up to 10 minutes and an estimated 256 MiB per mix. Split longer material into regions. Output files are new copies; library originals stay in place. Third-party VST hosting and middleware writeback remain in the app's normal workspace. [Tool arguments, examples, permissions and troubleshooting](docs/automation.md)

## Interface languages

Choose Simplified Chinese, Traditional Chinese, Japanese, English, Brazilian Portuguese, or Spanish in **Settings → General → Language**. **Settings → About** lists MiSans use and licensing, contributors, and component credits. [Full credits](docs/credits.md)

## Build from source

SoundBot uses Python 3.12, Node.js 24, PyInstaller, and Electron. The repository's GitHub Actions workflow builds and verifies both native release installers, then stages a release draft with checksums and provenance. [Local build and release instructions](docs/build-and-retrieval.md)

## Support

Use **Settings → About → Open logs** for local diagnostics. Remove personal paths, credentials, or private material before sharing excerpts. [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose) · [Discussions](https://github.com/Huckrick/SoundBot/discussions) · [Security policy](.github/SECURITY.md)

Issues and discussions are welcome, handled as time allows. Pull requests and code submissions are not accepted, to keep the release pipeline safe. Do not attach keys, audio, databases, raw logs, or private paths in public. [Repository policy](.github/CONTRIBUTING.md)

## License

SoundBot is created and maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). Fonts and third-party components retain their respective terms. [Credits](docs/credits.md) · [Third-party audio notices](tests/build/licenses/THIRD_PARTY_AUDIO_NOTICES.txt)

## 简体中文

SoundBot 是由 **Huckrick** 开发的免费开源音效库管理软件，面向游戏音频工作。它将本地素材管理、关键词检索、试听、波形剪辑、效果处理和中间件快速工作台放在一起，并提供 MCP 与本机 API，方便其他工具检索和提取音效。

当前源码版本为 **v2.0.0（稳定版）**。

从 [v2.0.0 官方发行页](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.0) 获取安装包与校验文件；若该条目尚未公开，请等待对应构建完成。Windows 支持 Windows 10/11 x64，macOS 支持 macOS 14 及以上的 Apple Silicon。发行资产包含安装包、`SHA256SUMS.txt` 与签名状态说明。旧版安装包不包含本次新增的 MCP 工作流。

### 音效库、工作台与效果器

- **音效库管理：** 按原路径导入文件或来源目录，支持增量更新、关键词和元数据筛选、标签、UCS、分组、收藏及封面查看。右键移除共享目录时只隐藏对应入口；没有其他导入来源的目录会解除库内导入，原文件保留。来源维护、重定位、元数据刷新和关键词索引重建集中在设置中。
- **试听和交付：** 波形按需读取，可选区、缩放、调增益和淡变。列表波形可拖出整段，编辑器可拖出选区；交付的 WAV 写入所选工程媒体目录，避免改变音效库原件。
- **Wwise 工作台：** 本机 WAAPI 读取当前工程和音源。将库内素材拖入多轨时间线，完成叠加、对齐、裁剪、交叉淡化、声像与轨道效果处理后试听。支持的目标为工程 `Originals` 中可写的单/双声道 16/24-bit PCM WAV。写回前核对目标和源指纹，备份后原位替换并检查对象引用；写回后在 Wwise 中确认试听、转换与 SoundBank 状态。[连接、写回与恢复](docs/middleware.md)
- **其他中间件：** Audivren 沿用当前工作台的工程连接与交付流程。FMOD Studio 和 CRI Atom Craft 为**实验性、真实宿主未测试**的素材目录 WAV 交付，欢迎反馈实际工程结果。
- **效果器：** 内置参数均衡器、压缩器、混响和响度工具；自动发现本机 VST3 效果器并打开其原生界面。音效库使用共用试听主效果链，工作台按轨保存效果设置。MCP 当前开放内置效果，第三方 VST 仍在软件内使用。

### MCP 最新连接方式

以下步骤适用于 v2.0.0 构建；旧安装包可能没有「自动化与 MCP」设置页。

1. 保持 SoundBot 开启，在 **设置 → 自动化与 MCP** 填写客户端名称。
2. 勾选允许读取的音效库，添加允许导出的目录，再点击 **授权客户端**。
3. 点击该客户端卡片上的 **复制 Codex 配置**，把完整 TOML 合并到 Codex 的 MCP 配置中；默认位置为 `~/.codex/config.toml`。重启或重新连接 MCP 后即可使用。
4. 其他支持本机 MCP 的工具选择 **STDIO / 本地命令**，填写复制内容中的 `command`、`args` 和 `env`。不要把本机 HTTP API 地址填进 MCP URL 输入框。[其他客户端的 JSON 配置示例](docs/automation.md#connect-other-local-clients)

配置按当前安装位置生成，不包含客户端令牌；应用启动端口会自动发现。移动安装位置后重新复制配置。可以在设置中单独撤销客户端，或关闭全部自动化访问。

### 通过 MCP 筛选、提取和使用音效

默认流程为 **`get_context` → `search_sounds` → `get_audio_previews` → 6.3 听辨并确定素材、区间 → `render_mix` → `get_job` → `export_audio` → `get_job`**。先以本机检索减少候选，再让 6.3 使用真实音频能力核对，不靠文件名或波形直接判定声音是否符合需求。

- 先检索名称、描述、标签或 UCS，并通过目录、格式、时长、声道等条件缩小范围。每页默认 20 条，使用 `next_cursor` 和相同工作流继续翻页，不是最多只能找到 20 条。
- 对少量候选调用 `get_audio_previews`，首轮建议最多 3 条、每条 6 秒。MCP 返回真实音频内容，6.3 听辨后判断是否符合需求，以及截取哪一段；不合适时先调整检索再补听。若客户端无法将音频交给模型，必须说明限制，不能悄悄跳过听辨。
- 导出整条时，单个剪辑设置 `offset=0`、`duration=素材时长`，沿用采样率和单/双声道，保持增益、淡变及效果默认值。提取片段时填写起点与时长；需要叠加时使用多个剪辑或轨道。
- 等待渲染任务 `completed`，再将 `result_id` 和已授权的 `directory_id` 交给 `export_audio`。导出任务完成后，`result.path` 才是可交付的最终 WAV 路径。
- 同一台电脑上的 DAW 或应用可直接使用该 WAV；第三方在线平台由接入客户端通过自己的文件上传工具提交。**本地路径不是公网下载链接，SoundBot 不会自行把文件上传到第三方。**
- 可用 `show_in_soundbot` 在软件中查看选定结果；处理后的混音有需要时再补听一次。预览、缓存和最终导出分开管理，清理缓存不会删除已经交付的 WAV。

示例指令：“用 SoundBot 筛选五秒以内的双声道金属撞击声，先本机检索，再听少量候选，选出低频扎实、结尾干净的一条，将合适片段导出到授权的工程素材目录。”

模型在接入客户端中选择，SoundBot 负责提供音频与执行本机处理，不内置或下载 6.3。**不做 6.3 的发版前专项测试，不代表工作流取消听辨。**

MCP 混音输出支持单/双声道、16/24-bit WAV，单次上限为 10 分钟及估算 256 MiB，超出时分段提取。MCP 不直接改写中间件工程；需要写回时使用软件内工作台。[完整工具参数、示例与故障排查](docs/automation.md)

### 语言、权限与支持

界面支持 **简体中文、繁体中文、日语、英语、巴西葡萄牙语、西班牙语**，在 **设置 → 常规 → 语言** 切换。素材名称、原始元数据和第三方插件界面保留其原有语言。

MCP 授权限定可读库与可写目录。只有请求的元数据和音频会交给接入客户端；客户端使用在线服务时，请自行确认素材适合向该服务提供。普通使用不要求管理员密码或完全磁盘访问权限。原音频继续保留在来源路径；升级前应用会备份数据库并迁移到架构 v9。[权限与发行说明](docs/release-review.md)

欢迎在 [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose) 和 [Discussions](https://github.com/Huckrick/SoundBot/discussions) 交流，随维护时间处理。本仓库不接收 Pull Request 与代码提交。公开反馈请勿附密钥、素材、数据库、日志原文或私人路径。[作者、MiSans 与第三方组件致谢](docs/credits.md) · [GPL-3.0-or-later](LICENSE) · [构建与发布](docs/build-and-retrieval.md)
