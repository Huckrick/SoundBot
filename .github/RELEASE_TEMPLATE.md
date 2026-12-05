# SoundBot

**Version / 版本:** 1.1.1<br>
**Status / 状态:** Stable / 稳定版<br>

## v1.1.1

- SoundBot requires an explicit SoundBank selection when a new Audivren delivery has available banks. / Audivren 工程已有 SoundBank 时，新素材交付需手动选择 Bank。
- Audivren Studio v0.2.1 can receive new material before a SoundBank is created. / Audivren Studio v0.2.1 支持先交付素材，再创建 SoundBank。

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

发布资产附带 `SHA256SUMS.txt`。升级时应用先备份 SQLite，再迁移到 v8。 / Releases include `SHA256SUMS.txt`. Upgrades back up SQLite before migrating to schema v8.

## 验收 / Verification

记录两平台的安装、音频格式、试听和宿主验收结果。确认 SHA-256、签名状态、对应源码及第三方许可，再由维护者确认是否发布草稿。 / Record installer, audio format, playback, and host results. Check SHA-256, signing status, corresponding source, and third-party notices before the maintainer publishes the draft.

[用户指南 / User guide](../README.md) · [发行审查 / Release review](../docs/release-review.md) · [GNU GPL v3 or later](../LICENSE)
