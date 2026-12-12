# SoundBot

**Version / 版本:** 2.0.0<br>
**Status / 状态:** Stable / 稳定版<br>

## v2.0.0

- Connect a local MCP client in **Settings → Automation & MCP**, authorize libraries and output folders, and copy the installed backend's configuration. / 在 **设置 → 自动化与 MCP** 授权音效库与导出目录，并复制当前安装路径对应的连接配置。
- Filter the library with keywords and metadata, then extract a whole sound or selected region to a new WAV for direct use, a DAW or a third-party client's upload workflow. / 先用关键词和元数据筛选，再将完整音效或片段提取为新 WAV，供直接使用、DAW 或第三方客户端上传。
- Short native audio lets GPT-6.3 in the connected client verify candidate sounds and source regions after local filtering. SoundBot then handles rendering and export. / 本机初筛后，通过短音频让接入客户端的 6.3 听辨核对候选与区间，再由 SoundBot 处理并导出。

## 功能 / Features

- 来源目录、增量导入、本地关键词检索、文件名分类与自定义标签夹。 / Source folders, incremental imports, local keyword search, filename categories, and custom tag folders.
- 可恢复的共享目录隐藏，以及设置中的来源维护、元数据刷新和关键词索引重建。 / Reversible hiding for shared folders, plus source maintenance, metadata refresh, and keyword index rebuilding in Settings.
- 源文件试听、按需波形、音效库试听主效果链，以及整段或选区交付。 / Source playback, on-demand waveforms, a library master effects chain, and delivery of whole sounds or selections.
- 中间件多轨编辑和独立轨道效果链，以及 Wwise 源 WAV 写回与备份恢复。 / Middleware multitrack editing with independent track effects, plus Wwise source WAV writeback and recovery.
- FMOD Studio 和 CRI Atom Craft 的实验性 WAV 交付尚待真实宿主测试，欢迎反馈。 / Experimental WAV export for FMOD Studio and CRI Atom Craft awaits testing in the actual hosts. Feedback is welcome.

## 安装与迁移 / Install and migrate

| 平台 / Platform | 文件 / Asset |
| --- | --- |
| macOS 14+ arm64 | DMG |
| Windows 10/11 x64 | NSIS EXE |

发布资产附带 `SHA256SUMS.txt`。升级时应用先备份 SQLite，再迁移到 v9。音频原件不移动、不覆盖。 / Releases include `SHA256SUMS.txt`. Upgrades back up SQLite before migrating to schema v9. Original audio is neither moved nor overwritten.

## MCP 使用 / MCP usage

1. 保持 SoundBot 开启，选择允许客户端读取的库与允许写入的导出目录。 / Keep SoundBot open and select the permitted libraries and output folders.
2. 复制 Codex 配置，或在支持本机 STDIO 的客户端填写相同的 executable、args 和 env。 / Copy the Codex configuration, or use the same executable, args and env in a local STDIO client.
3. 调用 `get_context` → `search_sounds` → `get_audio_previews`，经 6.3 听辨确定素材及区间后，再调用 `render_mix` → `get_job` → `export_audio` → `get_job`。最后一步返回可交付的 WAV 路径。 / Filter locally, request native previews for GPT-6.3 to verify, then render and export; the final job returns the delivered WAV path.

听辨使用 MCP 返回的真实音频，不以文件名或波形代替。纯网页客户端不能直接访问本机 STDIO 或本地文件；上传由支持本地文件的接入客户端完成。MCP 不会自动写回 Wwise、FMOD 或 CRI 工程，软件内工作台沿用既有交付流程。 / Listening uses real MCP audio. Web-only clients cannot directly access local STDIO or files; a local client handles uploads. MCP does not automatically write back to middleware projects; the in-app workspace retains its existing delivery workflow.

## 验收 / Verification

按现有发布流程核对两平台构建、安装包、SHA-256、签名状态、对应源码及第三方许可，再由维护者确认是否发布草稿。特定模型的听辨能力不作为本版本发行前置条件。 / Review both native builds, installers, SHA-256, signing status, source and licenses under the existing release process before publishing the draft. Listening through a specific model is not a release prerequisite.

[用户指南 / User guide](../README.md) · [发行审查 / Release review](../docs/release-review.md) · [GNU GPL v3 or later](../LICENSE)
