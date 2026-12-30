# Changelog / 更新日志

Release history for SoundBot. Download current Windows and macOS installers from the latest stable release. / SoundBot 版本记录。当前 Windows 和 macOS 安装包以最新稳定版发行页为准。 [最新稳定版 / Latest stable release](https://github.com/Huckrick/SoundBot/releases/latest)

## [Unreleased] / 未发布

## [2.1.3] - 2026-12-30

### Added / 新增

- Audition selected library assets directly over MCP, replay individual candidates and review a time range of the final mix as native WAV audio. / MCP 支持直接试听已选素材、单条复听候选和按区间回听混音成品，返回原生 WAV 音频。
- Apply built-in master effects and optionally keep their tails when rendering. / 混音支持内置总线效果，可选保留效果尾音。

### Changed / 优化

- Manage clients, library scope, copy formats and export preferences together in Automation & MCP. New Codex configurations distinguish read-only tools from changes. / 重整自动化与 MCP 设置，集中管理客户端、音效库范围、配置格式和导出目录。新生成的 Codex 配置区分只读与写入操作。
- Pass matching PCM16 samples through unchanged and check the remaining listening budget before sending a batch. / 匹配格式的 16 位 PCM 试听直接读取原采样，整批发送前检查剩余试听预算。

### Fixed / 修复

- Opening configuration no longer grants access. Restricted clients cannot see other libraries’ selections. Registered export destinations respect source protection and retain their order. / 查看配置不会自动授权。受限客户端无法读取其他库的选中信息，已登记的导出位置按顺序使用并检查来源目录保护。

## [2.1.2] - 2026-12-29

### Added / 新增

- Support deleting and renaming custom collections directly from the left sidebar (hover action and context menu) and the right-hand Collections panel, clearing active collection filters safely while preserving all sound assets and original audio files. / 支持在左侧分组视图（悬停删除按钮与右键菜单）及右侧分组面板中删除或重命名新建分组，删除时自动清理对应筛选且保留所有素材与原音频文件。

### Fixed / 修复

- Fix an intermittent issue where switching between the Folder, Tag, and Collection sidebar tabs could get stuck displaying the Folder tree by immediately clearing stale view DOM on tab changes, aborting superseded sidebar requests and pending folder expansions, avoiding redundant catalog reloads, and guarding `json_each(f.tags)` with `json_valid(f.tags)` in Rust facets queries. / 修复在左侧栏切换文件夹、标签、分组视图时有概率卡在文件夹显示的问题：切换视图时立即清理旧视图节点、取消过期的目录/标签请求与子目录展开、避免无筛选切换时重复重载列表，并在 Rust 统计查询中为 `json_each(f.tags)` 增加 `json_valid(f.tags)` 防护。
- Preserve `file_facets` and `root_folders` cache entries in the Rust backend when creating, renaming, or deleting custom collections. / 在 Rust 后端创建、重命名或删除分组时保留 `file_facets` 与 `root_folders` 缓存，避免不必要的全量统计重算。

## [2.1.1] - 2026-12-28

### Added / 新增

- Locate folders in the original tree, expand matching paths and move between matches with keyboard controls. / 在原目录树中定位文件夹，自动展开匹配路径，支持键盘切换结果。
- Filter tags and UCS categories, move tags by drag and drop, and rename tag folders. / 支持筛选标签和 UCS 分类、拖动标签归类和重命名标签夹。
- Adjust fade and crossfade curvature with draggable handles and preview presets. Use individual overlap settings or restore the default. / 支持直接拖动淡化与交叉淡化曲线、预览预设，并可单独调整重叠区域或恢复默认值。

### Changed / 改进

- Cache folder paths and file statistics, render long tag lists in batches and keep timeline curves consistent with Rust audio rendering. / 缓存目录路径与素材统计，分批显示长标签列表，时间线曲线与 Rust 音频渲染保持一致。
- Add per-platform license inventories, VST 3 interface and binding credits, and the matching FFmpeg source link. / 补齐各平台依赖许可清单、VST 3 接口与绑定来源，以及本版 FFmpeg 对应源码链接。

## [2.1.0] - 2026-12-16

### Added / 新增

- Add infinite lookahead virtual scrolling for the sound library with proactive waveform/artwork preloading and delayed off-screen row unloading, backed by a bounded SQLite read pool, covering-index cursor seeks across all sort modes, `PRAGMA data_version` facet/folder caching, parallel batch waveform decoding, and SHA-256 deduplicated cover-art caching. / 为音效库新增无限预加载虚拟滚动与移出窗口延迟卸载，底层配套有界 SQLite 读连接池、全排序覆盖索引游标翻页、`PRAGMA data_version` 缓存、并行批量波形解码与基于 SHA-256 内容哈希的封面去重缓存。
- Add true mono/stereo HiDPI vector waveform rendering, per-channel loudness & VU meters, a dedicated non-overlapping `L`/`R`/`M` channel axis gutter, and an on-demand high-resolution bipolar `[min, max]` zoomed waveform endpoint supporting crisp inspection up to 6400% zoom. / 新增真单声道/立体声高清矢量波形、分声道响度与电平表、独立不重叠的 `L`/`R`/`M` 声道轴槽，以及按可见时间窗毫秒级读取的局部高清双极性 `[min, max]` 波形接口，支持高达 6400% 的无马赛克缩放。
- Expand the universal STDIO MCP engine to 11 autonomous tools (`browse_library`, `organize_library`, `show_in_soundbot` zero-click auto-staging, direct safe `export_audio`, folder scope sync) and transform the right-hand AI panel into a unified MCP & API Hub with live green/gray presence status and universal client config templates for Claude, Cursor, Codex, and Antigravity while enforcing strictly read-only original audio files. / 将通用 STDIO MCP 引擎扩展至 11 项自主工具（含目录浏览、非破坏性标签/分组整理、零点击实时主界面展示、自由安全导出与检索目录范围同步），并将右侧 AI 面板升级为统一 MCP 与 API 交互中心，支持绿/灰实时连接状态指示与通用客户端一键配置，同时严守原始音频文件只读铁律。
- Add Wwise WAAPI **Add Audio** (`ak.wwise.core.audio.import`) to import new Sound SFX directly into target containers or Work Units, default the streamlined **Workbench** to Wwise alongside AudioMesh AAPI v1, and add full-depth left-rail folder name search (`/catalog/folders?q=...`). / 为工作台新增 Wwise WAAPI「新增音频」功能（通过 `ak.wwise.core.audio.import` 直接导入新 Sound SFX 至目标容器或工作单元），将精简后的「工作台」默认宿主设为 Wwise（同时完整支持 AudioMesh AAPI v1），并在左侧文件夹视图新增支持全层级子目录的文件夹名称搜索框。
- Auto-detect the operating system language at startup across Electron main, splash, and renderer windows, falling back to English (`en`) for unrecognized or unadapted system languages while preserving explicit user preferences. / 新增启动时自动跟随系统语言识别（覆盖 Electron 主进程、启动页与渲染界面），对未识别或未适配的系统语言默认回退英文（`en`），同时保留用户手动设置的语言偏好。

### Fixed / 修复

- Fix waveform drag-range selection failures caused by premature `lostpointercapture` rollbacks, native text-selection hijacking, and top/bottom strip dead zones by moving drag tracking to `window` `AbortController` listeners across the full `.wave-gesture` area. / 修复因 `lostpointercapture` 误回滚、原生文本选中劫持与上下操作条盲区导致的波形框选失效问题，改由覆盖整个 `.wave-gesture` 区域的 `window` `AbortController` 事件稳定跟踪并提交选区。
- Fix zoomed waveform mosaic artifacts in both the main waveform editor and multi-track Workbench clips (repainting DAW clip canvases at Retina resolution on zoom), fix odd-sized trailing RIFF chunk padding in native WAV parsing, add a native WAV header probe fast-path, release offscreen GPU canvas textures and reuse `OfflineAudioContext` instances to eliminate memory leaks, and fix MCP `libraries` listing and UTF-8 `output_directories[].name` serialization. / 修复主波形编辑器与工作台多轨剪辑放大后变马赛克的问题（时间线缩放时按 Retina 分辨率高清重绘剪辑画布），修复原生 WAV 解析对奇数尾块 RIFF 填充字节的兼容问题并新增 WAV 原生头探针快速路径，修复离屏 GPU 画布与 `OfflineAudioContext` 内存泄露，并修复 MCP `libraries` 列表为空与 `output_directories[].name` 非 UTF-8 序列化问题。

## [2.0.2] - 2026-12-14

### Changed / 变更

- Align SoundBot's AudioMesh AAPI v1 client with **AudioMesh Studio v0.4.1**: discover local sessions under `com.astresonic.audiomesh.studio/aapi` (override via `AUDIOMESH_AAPI_REGISTRY`), send `X-AudioMesh-Filename` for WAV uploads, and switch internal middleware host and delivery identifiers from legacy `audivren` to `audiomesh` while seamlessly migrating saved `localStorage` host preferences. / 将 SoundBot 的 AudioMesh AAPI v1 客户端全面对齐 **AudioMesh Studio v0.4.1**：从 `com.astresonic.audiomesh.studio/aapi`（支持 `AUDIOMESH_AAPI_REGISTRY` 覆盖）发现本机 Studio 会话、上传 WAV 时发送 `X-AudioMesh-Filename` 请求头，并将内部中间件宿主与交付标识从遗留 `audivren` 统一为 `audiomesh`（自动迁移既有 `localStorage` 宿主偏好）。

### Fixed / 修复

- Update Windows automation security checks to tolerate elevated `TokenOwner` SIDs when validating local credentials, and fix the AudioMesh repository link in `docs/credits.md`. / 修复 Windows 提权运行时自动化凭据校验遇到 `TokenOwner` SID 的兼容性问题，并修正 `docs/credits.md` 中的 AudioMesh 仓库链接。

## [2.0.1] - 2026-12-13

### Added / 新增

- Add a standalone Rust backend for the Electron desktop. Tokio and Hyper serve catalog, audio, middleware, and automation requests. SQLite and FTS5 maintain local libraries and indexes. / 新增独立 Rust 后端，以 Tokio、Hyper 提供目录、音频、中间件和自动化服务，使用 SQLite 与 FTS5 管理本机资料库和索引。
- Move audio processing to pinned FFmpeg 8.1.4 dynamic libraries and Rust, with an isolated VST3 worker. / 音频处理迁移至固定版本 FFmpeg 8.1.4 动态库与 Rust，VST3 采用独立工作进程。
- Streamline AudioMesh AAPI delivery with WorkUnit `＋` new-asset drafts, bankless delivery, automatic source-hash refresh, and Studio undo. / 优化 AudioMesh AAPI 交付流程：支持工作单元 `＋` 新建草稿、无 SoundBank 耦合交付、源哈希自动刷新与 Studio 撤销。
- Redesign the monochrome dark and light desktop interface in a unified Liquid Glass visual hierarchy with refined scrollbars, controls, and top-bar library count sync. / 以统一的黑白灰液态玻璃层次重塑深浅双主题界面，优化滚动条、控件圆角与顶栏音效库数量同步。

### Fixed / 修复

- Migrate the stable profile in place with verified SQLite backups for schemas v0–v8. Bundle the checksum-verified official SQLite 3.55.0 x64 DLL on Windows, resolving the native access violation previously triggered when opening databases with CPython's SQLite DLL. / 正式版沿用原资料库，迁移 v0–v8 时先校验备份；Windows 打包经核验的官方 SQLite 3.55.0 x64 DLL，修复 Rust 使用 Python 附带 SQLite DLL 打开与升级旧库时的访问冲突。
- Package only ABI-major FFmpeg 8.1.4 DLLs on Windows and normalize verbatim `\\?\` paths before `LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR`, fixing Windows native FFmpeg/SQLite/VST3 loading. / Windows 仅打包 FFmpeg 8.1.4 ABI 主版本 DLL，并在调用 `LoadLibraryExW`（带 `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR`）前剥离 `\\?\` 扩展前缀，修复 Windows 原生库加载失败。

## [2.0.0] - 2026-12-12

### Added / 新增

- Add a scoped local REST API and bundled STDIO MCP bridge: filter by local keywords and metadata, pass short native audio to the connected model for listening verification, then render and export WAV audio. / 新增按音效库和导出目录授权的本机 REST API 与 STDIO MCP：先本机关键词及元数据初筛，再向接入模型提供短音频听辨核对，最后渲染并导出 WAV。
- Add Automation & MCP settings in all six UI languages, revocable client credentials, bounded audio queues and budgets, task cancellation, cache recovery and explicit in-app review actions. / 六种界面语言均新增自动化设置，支持撤销凭据、音频队列与预算限制、任务取消、缓存恢复及主动查看结果。
- After listening-based selection, export the whole sound or chosen region as a new WAV for a DAW, local application or the connected client's file-upload workflow. / 根据听辨确定素材及区间后，将完整音效或选定片段导出为新 WAV，交给 DAW、本机应用或接入客户端的文件上传流程使用。

[Setup, API and limits / 接入、接口与限制](https://github.com/Huckrick/SoundBot/blob/v2.0.0/docs/automation.md)

### Packaging and migration / 打包与迁移

- Bundle the pinned official MCP Python SDK and current-user credential ACL support on Windows; clients launch the installed backend without a separate Python or model installation. / 打包固定版本的官方 MCP Python SDK 和 Windows 当前用户凭据访问控制，客户端直接启动安装包后端，无需另装 Python 或模型。
- Back up SQLite before the transactional schema v9 migration. Preserve existing library UUIDs, source paths, tags, folder exclusions and keyword indexes. / 数据库升级到架构 v9 前先备份，以事务迁移，并保留既有素材 UUID、来源路径、标签、目录排除项和关键词索引。
- Release SQLite handles opened by all backend threads at shutdown, including automation workers, so Windows can release the database file cleanly. / 后端退出时释放各线程（含自动化工作线程）的 SQLite 连接，避免 Windows 数据库文件持续被占用。
- Retry temporary failures when downloading the original MiSans archives; keep the pinned font and license verification required. / 下载 MiSans 官方字体时重试临时网络故障，继续强制校验字体与许可原文。

## [1.1.1] - 2026-12-06

### Fixed / 修复

- Leave the destination SoundBank unselected when a new Audivren delivery has one or more available banks. / 向已有 SoundBank 的 Audivren 工程交付新素材时，需手动选择目标 Bank，即使工程只有一个 Bank。
- In Audivren Studio v0.2.1, delivery to a project without SoundBanks leaves the new Event available for later assignment. / 在 Audivren Studio v0.2.1 中，向尚无 SoundBank 的工程交付后，可稍后将新 Event 加入 Bank。

## [1.1.0] - 2026-12-05

### Added / 新增

- Choose Audivren in the Middleware Workspace to connect automatically to Audivren Studio v0.2.0 running under the same desktop account. See permissions and revoke access in Studio’s Automation & AAPI settings. / 在中间件工作台选择 Audivren，即可自动连接同一系统账户下运行的 Audivren Studio v0.2.0。在 Studio 的「自动化与 AAPI」中查看权限或撤销授权。
- Select an Audivren Asset to load its original audio and waveform into the timeline. Audition it, edit its clips and effects, and deliver a replacement that keeps the Asset ID and references. / 选择已有 Audivren 素材，将原音频和波形载入时间线。试听并编辑剪辑和效果，然后交付替换音频，保留素材 ID 和引用。
- Choose Add asset under a WorkUnit, then deliver your mix with a SoundBank selection. Studio creates an Asset, a Sound, and a playable Event as a single undoable edit. / 在工作单元下选择「新增素材」，选定 SoundBank 并交付混音。Studio 在一次可撤销的编辑中创建素材、Sound 和可播放的 Event。

### Packaging / 打包

- Update the build-only tar and cross-spawn pins to address dependency advisories before producing installers. / 更新仅用于构建的 tar 和 cross-spawn 锁定版本，处理打包依赖安全公告。

### Verification / 验证

- The packaged macOS app loaded an original Studio WAV, drew its waveform, played non-silent audio, and rendered an edited replacement. Studio Undo restored the original source. / macOS 打包版实测加载 Studio 原始 WAV、绘制波形、试听有声信号并渲染替换音频。Studio 撤销可恢复原音频。

## [1.0.17] - 2026-11-29

### Fixed / 修复

- Keep database access for library browsing, search, waveform caches, and library management off the API event loop, so an active database writer does not stall unrelated requests. / 将音效库浏览、检索、波形缓存及库管理的数据库操作移出 API 主事件循环，避免数据库写入占用时其他请求一起停住。
- Prevent scrolling during search debounce from sending a cursor for the previous query. Ignore stale search responses and skip redundant searches for whitespace-only changes. / 输入新关键词等待检索时，滚动列表不会复用上一组结果的分页位置。过期结果不会覆盖当前检索，仅增减首尾空格时不重复查询。

### Changed / 变更

- Warm local keyword expansion at startup and bound its query cache to 512 entries. Starting a query clears the preceding folder, tag, group, or favorites selection. Choosing a sidebar filter after typing narrows the results. / 启动后预热本地关键词扩展，查询缓存最多保留 512 项。开始输入搜索词时清除先前的文件夹、标签、分组或收藏条件，输入后再选择侧栏条件可缩小结果范围。

### Verification / 验证

- Add a real SQLite writer-lock regression covering search, folders, facets, sources, jobs, index status, library lists, statistics, and waveform reads. Extend installed-app checks with debounce scrolling and deliberately delayed stale search responses. / 增加真实 SQLite 写锁竞争测试，覆盖检索、目录、分类、来源、任务、索引状态、库列表、统计及波形读取。安装态测试补充防抖期间滚动与故意延迟的过期检索响应。

## [1.0.16] - 2026-11-18

### Fixed / 修复

- Run keyword searches after IME composition ends or when Enter is pressed. Built-in aliases let queries such as 脚步声, 腳步聲 and 足音 find English-named audio offline. / 中文等输入法确认后自动检索，按回车可立即搜索。脚步声、腳步聲、足音等内置关键词可离线匹配英文命名的素材。
- Show assistant search results in the central catalog with the full result count and cursor pagination. Keyword fallback works without a model or API key. / 助手检索统一走中间列表，显示总数并支持翻页。关键词回退可在无模型、无 API 密钥的环境下使用。

### Changed / 变更

- The VST panel meters the processed audition signal before monitor volume, with Momentary, Integrated, LRA and True Peak. Readings remain for 60 seconds after playback stops. Red peak warnings clear on click or after the signal recovers. / VST 栏在监听音量控制前测量效果处理后的试听信号，显示瞬时响度、综合响度、LRA 和真峰值。停止后保留 60 秒读数，峰值超限标红，可点击清除或等信号恢复后自动消退。
- Keep source Integrated, LRA and True Peak visible in the sound library's VST panel. Mono playback retains its channel count when switching between original and processed audition. / 音效库 VST 栏常显原文件综合响度、LRA 和真峰值。单声道素材切换原音和处理后试听时保持正确的计量声道数。

### Packaging / 打包

- Pin the build tools to a dependency tree that removes the affected picomatch package and uses patched glob and minimatch versions. The release audit remains required. / 锁定打包工具依赖，移除受影响的 picomatch，并使用已修复的 glob 和 minimatch 版本。发布仍需通过依赖审计。

## [1.0.15] - 2026-11-18

### Release status / 发行状态

- The tag was retained for traceability. The packaging dependency audit stopped the build before any installers were published. The search and loudness changes reached the stable release in v1.0.16. / 保留标签供追溯。打包依赖审计拦截了构建，未发布安装包。检索和响度改动随 v1.0.16 交付。

## [1.0.14] - 2026-11-16

### Added / 新增

- Group third-party effects by developer or effect type. Skip declared instruments and generators, and keep plug-ins with missing type metadata under a collapsed section. / 第三方效果器可按厂商或效果类型分组。自动跳过声明为乐器或发生器的插件，缺少类型声明的插件集中在折叠区。

### Fixed / 修复

- Route audition through the VST3 instance that owns the open editor. Closing its window saves the effect state and lets the current audition finish on the same processor. / 试听直接经过打开小窗的 VST3 实例。关闭窗口时保存效果状态，正在播放的试听继续使用同一实例。
- Skip unused VST3 parameter range probing during load. Preserve the source channel layout in library audition and keep short rendered transients distinct from effect tails. / 加载时跳过用不到的 VST3 参数范围探测。音效库试听保持原素材声道布局，效果波形保留短瞬态和独立的尾音细节。
- On macOS, recreate the ValhallaFreqEcho VST3 processor after the host's reset probe and use a fixed 48 kHz processing rate. Audition and delivery retain their requested output rate. / macOS 上的 ValhallaFreqEcho VST3 在宿主重置探测后使用新实例，并固定在 48 kHz 处理。试听和交付仍按各自请求的采样率输出。
- Fix macOS loading for VST3 plug-ins that require the legacy executable-memory exception, including Dehumaniser Simple Monsters. A separately signed VST3 worker holds that exception. / 修复 Dehumaniser Simple Monsters 等需要旧版可执行内存机制的 VST3 在 macOS 上加载失败的问题。该签名例外仅授予独立的 VST3 工作进程。

### Host verification / 宿主验证

- On Apple Silicon, the packaged app opened the Dehumaniser Simple Monsters 1.3.0 editor and auditioned mono and stereo audio. The ValhallaFreqEcho check covered 44.1 and 48 kHz audition, saving settings and exporting a 24-bit WAV with the effect tail. / 在 Apple Silicon 打包版实测 Dehumaniser Simple Monsters 1.3.0 小窗和单声道、立体声试听。ValhallaFreqEcho 实测覆盖 44.1 和 48 kHz 试听、参数保存及带效果尾音的 24-bit WAV 导出。

## [1.0.13] - 2026-11-16

### Changed / 变更

- **Remove folder** hides the selected tree entry if another registered source covers it. For an exclusive folder, confirmation removes its catalog entries. Both actions leave the original audio files on disk. / 「移除文件夹」遇到共同来源时只隐藏点击的目录条目；无共同来源时，确认后解除导入。两种情况都保留磁盘原音频。
- **Settings → Library management** groups source checks, relocation, and restoration of hidden entries. It can refresh metadata from library audio and rebuild the current library's keyword index. Operations show progress in the bottom-right task tray. / 「设置 → 音效库管理」集中提供来源检查、重定位、恢复隐藏条目、刷新素材元数据和重建当前库的关键词索引。操作进度显示在右下角。

## [1.0.12] - 2026-11-16

### Changed / 变更

- Remember the clip export folder across restarts. At startup, keep the saved path or choose another folder. A disconnected drive leaves the saved preference available for later use. / 重启后记住剪辑存储目录，并提供「继续使用」和「更改目录」。外接盘暂时离线时保留原路径。
- Show a progress dialog from confirmation through catalog refresh when removing a library or folder. / 移除音效库或文件夹时，从确认到列表刷新完成全程显示处理状态。

### Fixed / 修复

- Parent scans skip excluded folders even when a scan was already probing audio or the folder contains newly added files. Explicitly importing the folder restores access. Original files stay on disk. / 父目录重扫会跳过已排除的文件夹，包括后台正在探测的文件和后来新增的文件。手动重新导入可恢复该目录，磁盘上的原音频会保留。

### Upgrade / 升级

- The library uses database schema v8 to store directory exclusions. SoundBot creates a local database backup before migration. / 音效库升级到数据库架构 v8 以保存目录排除规则，升级前自动备份本机数据库。

## [1.0.11] - 2026-11-16

### Fixed / 修复

- Prepare whole sounds and selections during the same held drag and hand the rendered WAV to the operating system when ready. Releasing early or returning to SoundBot cancels the handoff. / 在同一次拖动中准备整段或选区，就绪后交给系统。提前松手或拖回 SoundBot 会取消交付。
- Distinguish removing a source registration from removing a folder's contents from the library. Removing a nested folder also clears registrations within it. Original audio files stay on disk. / 分开「撤销来源目录的导入」和「从音效库移除文件夹」。移除子目录时也清理其中的来源登记，磁盘原音频保留。

### Documentation / 文档

- Document library management, Wwise writeback and recovery, and VST3 routing. FMOD Studio and CRI Atom Craft are experimental WAV export paths awaiting tests in the actual hosts. / 补充音效库、Wwise 写回与恢复、VST3 效果链说明。FMOD Studio 和 CRI Atom Craft 属于实验性 WAV 交付，等待真实宿主测试。

## [1.0.10] - 2026-11-16

### Added / 新增

- Open the folder context menu to remove cataloged sounds from subfolders and folders made up of individually imported files. Existing audio files stay on disk. / 子目录和由单独导入素材组成的目录均可通过右键菜单从当前音效库移除，原音频保留在磁盘。
- Fix WAV delivery on Windows by syncing the rendered file through a writable handle. The waveform editor also offers a native drag control for whole sounds and selections. / 使用可写句柄同步成品文件，修复 Windows 的 WAV 交付。波形编辑器增加整段和选区的原生拖出入口。
- Point the repository's main download link to the latest stable release. / 将仓库首页的下载入口指向最新稳定发行。

## [1.0.9] - 2026-11-15

### Added / 新增

- Browse filename categories such as footsteps, doors, and weather in Tags and the middleware library. Classification runs locally on existing and newly imported sounds and preserves manual tags and UCS metadata. / 在标签页和工作台音效库按文件名筛选脚步、门、天气等类别。现有和新导入的素材均在本机分类，保留手动标签与 UCS 元数据。
- Reorder, sort, and collapse tag sections. Create folders for custom tags and move tags between folders. Deleting a folder returns its tags to the main tag list. / 标签页支持调整分类顺序、分类内排序及折叠。可新建标签夹和移动标签，删除标签夹后标签回到主列表。

### Fixed / 修复

- Drag whole sounds and edited selections directly into the timeline. DAWs receive a prepared WAV from the chosen media directory. Returning an outgoing drag to SoundBot cancels it. / 整段音效或裁剪选区可直接拖入时间线。拖到 DAW 时从所选媒体目录交付已准备的 WAV。拖出后放回 SoundBot 会取消当次拖放。
- Keep the library filters synchronized across views. The middleware library uses one toolbar with filters on the left, search in the center, and expand and collapse controls on the right. Use the mouse wheel to browse the sound cards horizontally. / 主库和工作台音效库同步筛选。工作台底部工具栏保持一行，筛选靠左、搜索居中、展开和收起按钮靠右。可用鼠标滚轮左右浏览素材卡片。
- Reuse in-flight waveform decoding and bound thumbnail work to the visible area. / 合并正在进行的同源波形解码，缩略图任务限定在可见区域附近。
- Decode fallback playback in blocks to keep memory usage bounded for long sounds. / 需要转码试听时分块解码，控制长音频的内存占用。

### Upgrade / 升级

- The library upgrades to database schema v7 and saves a pre-upgrade snapshot. Keep this snapshot if you need to open the library in an earlier release. / 音效库会升级到数据库架构 v7，并在升级前保存快照。若要使用旧版 SoundBot 打开音效库，请保留并恢复该快照。

## [1.0.8] - 2026-11-14

### Fixed / 修复

- Remove an imported source folder from its context menu. Original files, individually imported sounds, and sounds still linked to another source stay in place. / 已导入的来源文件夹可通过右键菜单移除。磁盘原文件、单独导入的素材和仍关联其他来源的素材会保留。
- Keep library creation and file and folder import available after removing the last library. Starting an import from the empty state prompts for a new library name. / 移除最后一个音效库后，仍可新建库并导入文件或文件夹。空库状态下导入时可直接命名新库。
- Read playable WAV files with legacy metadata encodings during import, waveform generation, and preview. Failed imports can be retried from the task history. / 兼容带旧编码元数据的可播放 WAV，修复入库、波形和试听读取，已有失败项可从任务记录重试。
- Back up the local SQLite database before upgrading it to preserve the relationship between source folders and individual imports. / 升级前备份本地 SQLite 数据库，迁移后继续区分来源文件夹和单独导入的素材。

## [1.0.7] - 2026-11-13

### Fixed / 修复

- Load a selected VST3 and open its editor in one worker on macOS and Windows. Show loading progress until the editor is ready. / macOS 与 Windows 使用同一个工作进程完成 VST3 加载和首次打开编辑器，并显示加载提示。
- Place Windows plug-in editors beside the main window with a draggable title bar, minimize and close controls, and resizing where the native editor allows it. / Windows 插件编辑器在主窗口附近打开，可拖动标题栏、最小化和关闭，原生编辑器支持时可调整尺寸。
- Preserve audible reverb and VST3 tails in audition and WAV delivery. The library and middleware workspace show the waveform from rendered playback. / 试听与 WAV 交付保留混响及 VST3 可听尾音，音效库和中间件工作台显示实际渲染的播放波形。

## [1.0.6] - 2026-11-13

### Changed / 变更

- Updated the SoundBot mark across the application, installers, README, and native drag indicator. / 更新 SoundBot 标识，同步应用、安装包、README 与原生拖拽图标。

### Fixed / 修复

- Start isolated VST3 workers without a Windows console. Keep native editor windows attached to SoundBot and render audio while the editor is open. / Windows 的 VST3 进程在后台启动。原生插件小窗随 SoundBot 主窗口管理，打开时可继续试听。
- Reserve Space for playback and text entry. / 空格键用于播放和暂停，文本输入区照常输入空格。

## [1.0.5] - 2026-11-13

### Changed / 变更

- Use one library audition effects chain across assets and render it into selection exports. / 音效库跨素材共用试听效果链，并将效果渲染到选区导出文件。
- Keep independent middleware track effects and reset them after successful delivery. / 中间件各轨独立保存效果设置，交付成功后复位。
- Show SoundBot confirmations inside the app and apply the app theme to native VST3 window chrome. / SoundBot 确认提示使用应用内弹窗，VST3 原生窗口外框随应用主题显示。

### Fixed / 修复

- Adapt mono audio for stereo-only VST3 effects and continue audition with a warning when a plug-in cannot process audio. Delivery stops on a plug-in failure. / 为仅支持立体声的 VST3 适配单声道素材。插件处理失败时提示并继续试听，交付遇到该错误则停止。
- Pass native editor state updates to audition while playback continues. / 播放时同步 VST3 原生编辑器的状态更新。
- Allow native source playback from SoundBot's local audio service. / 允许播放器从 SoundBot 本地音频服务直接试听源文件。

## [1.0.4] - 2026-11-13

### Changed / 变更

- Browse and search the full Wwise project tree with viewport-based rendering. / Wwise 工程树支持完整浏览和搜索，界面只渲染可见行。
- Edit fades directly on clips, set individual crossfade shapes, and draw stereo pan automation on the waveform. / 在剪辑块上直接调整淡化，为单个交叉区设置曲线，在波形上编辑立体声声像。
- Open native VST3 editors, retain their state for audition and delivery, and reorder, bypass, or remove effects in the rack. / 打开 VST3 原生界面，保留插件状态用于试听和交付，并在效果链排序、旁通或移除。

### Fixed / 修复

- Reuse compact waveform previews when browsing and refreshing library results. / 浏览和刷新音效库时复用轻量波形预览。
- Report non-finite VST3 output as a render error. / VST3 返回非有限采样时报告渲染错误。

## [1.0.3] - 2026-11-13

### Changed / 变更

- Zoom the library waveform with the mouse wheel and drag a thumbnail to deliver the whole sound. Keep rendered thumbnails in a bounded cache as the list scrolls. / 波形支持滚轮缩放，从列表缩略波形拖出整条素材。列表滚动时复用有限数量的已渲染缩略图。
- Show Wwise object colors and type icons along the source hierarchy. Keep the browser's branch state and add indentation guides. / 在 Wwise 音频源层级中显示对象颜色和类型图标，保留展开状态并加入层级辅助线。
- Add five fade and crossfade shapes, editable stereo clip pan automation, and a dedicated clip editing bar below the timeline. / 新增五种淡化和交叉淡化曲线、可编辑的立体声剪辑声像曲线，以及时间线下方的剪辑编辑栏。
- Discover installed VST3 plug-ins in the standard folders. SoundBot asks for confirmation when loading a selected plug-in. / 自动发现标准安装目录中的 VST3 插件，选定后确认加载。

- Embedded the original MiSans, MiSans TC, and MiSans Latin variable fonts for all six interface languages. Expanded Settings → About with authorship, font licensing, component references, and community thanks. The installer includes the full credits and Xiaomi’s font agreement. / 六种界面语言均使用内嵌的原版 MiSans、MiSans TC 或 MiSans Latin 可变字体。设置 → 关于补全作者、字体许可、组件引用和社区致谢，安装包随附完整致谢及小米字体协议原文。

## [1.0.2] - 2026-11-12

### Added / 新增

- Added timeline zoom, draggable playhead, clip edge trimming, cross-track clip movement, and automatic crossfades where adjacent clips overlap on one track. Preview and delivery use the same mix. / 时间线支持缩放、拖动播放头、剪辑边缘裁剪、跨轨移动以及同轨相邻剪辑重叠时自动交叉淡化，试听与交付使用同一混音。
- Drag a full sound from the library list into the middleware timeline or use its DAW drag handle to deliver the full WAV. / 可从音效库列表拖动整条素材到中间件时间线，或用该行的 DAW 拖拽手柄交付整条 WAV。

### Fixed / 修复

- Allow removing any library, including the default or last library, while keeping the original audio files. Active imports show progress in the lower-right corner, and finished jobs remain available in Job history. / 可移除任意音效库，包括默认库和最后一个库，原始音频文件保留。右下角显示进行中的导入进度，已结束的任务可在任务记录中查看。
- Keep EQ bypassed by default and show live signal and loudness during source playback as well as processed previews. / 均衡器默认旁通，原文件试听和效果试听均显示实时信号与响度。
- Preserve expanded middleware tree branches during refreshes and show Wwise sound colors when WAAPI provides them. / 刷新时保留中间件素材树的展开状态，并显示 WAAPI 提供的 Wwise 音效颜色。

## [1.0.1] - 2026-11-12

### Security / 安全

- Updated the networking dependencies and packaging toolchain to address reported advisories. The tag build checks both dependency locks. / 更新网络依赖和打包工具以修复已报告的告警，标签构建会检查两套依赖锁。
- Restricted the desktop scan WebSocket to the same per-launch credential as other local data routes, and denied browser permission requests from the desktop UI. / 扫描 WebSocket 与其他本地数据接口共用每次启动的访问凭据，桌面界面拒绝浏览器权限申请。
- Moved access to the system credential store to explicit assistant actions and removed the full disk access shortcut. / 只有主动使用助手时才访问系统安全存储，移除全磁盘访问入口。

### Changed / 变更

- Configured the Windows installer for the current user and removed unused macOS runtime entitlements. The app asks before loading a selected VST3 plug-in and identifies that action as local code execution. / Windows 安装器按当前用户配置，精简 macOS 运行时权限。加载所选 VST3 前说明插件会执行本机代码并请用户确认。
- Included project, runtime, and codec license notices in the installers and expanded bilingual download, support, privacy, and release verification guidance. / 安装包附带项目、运行时和编解码器许可证说明，补齐双语下载、支持、隐私和发行验收指南。

## [1.0.0] - 2026-11-12

### Added / 新增

- Added a source-based sound library with incremental indexing, favorites, groups, and offline playback. / 新增基于素材来源的音效库，支持增量索引、收藏、分组与离线试听。
- Added waveform selection, DAW drag-out, and a multitrack middleware workspace with host-specific delivery. / 新增波形选区、拖出到 DAW 和支持不同宿主交付方式的多轨工作台。
- Added a parametric EQ, reverb, live loudness, and file metadata inspection. / 新增参数均衡器、混响、实时响度和文件元数据查看。
- Added six interface languages and a capsule drag icon. / 新增六种界面语言及胶囊拖拽图标。

### Changed / 变更

- Updated the desktop runtime and separated installer validation from release publication. / 更新桌面运行时，安装包验收和正式发布分开进行。
- Made external keyword workbooks optional and local. / 分类关键词表由用户自行在本地配置。

## [0.2.1-beta.3] - 2026-08-14 (Prerelease / 预发布)

This historical prerelease is available as a source tag. The public release listing carries current installers. / 此历史预发布保留源码标签，当前安装包请从官方稳定版下载。 [最新稳定版 / Latest stable release](https://github.com/Huckrick/SoundBot/releases/latest)

### Added / 新增

- Added a product-styled local startup window that waits for the production preload handshake and required backend audio capability before showing the main UI, preserves an actionable failure state, and avoids a mismatched system-console experience. / 新增与产品风格一致的本地启动窗口，仅在生产 preload 握手与必需的后端音频能力通过后显示主界面；启动失败会保留可操作的错误状态，避免出现风格割裂的系统控制台体验。
- Added persistent, size-rotated Electron main-process diagnostics for startup, preload, IPC, and frozen-backend output, with common credential forms redacted and a minimal IPC action for opening the actual log directory. / 新增 Electron 主进程持久诊断日志，覆盖启动、preload、IPC 与冻结后端输出，支持按大小轮换、常见凭据遮盖，并提供最小权限 IPC 操作打开实际日志目录。
- Added `GET /api/v1/runtime/capabilities` and extended health responses so a missing PyAV/FFmpeg runtime reports a path-free degraded capability instead of presenting an incomplete frozen backend as healthy. / 新增 `GET /api/v1/runtime/capabilities` 并扩展健康响应，使 PyAV/FFmpeg 运行时缺失时返回不含本地路径的降级能力，而不是把不完整的冻结后端误报为健康。

### Changed / 变更

- Windows and macOS v0.2.1-beta.3 installers embed the single configured CLAP model revision, its per-file SHA-256 manifest, and full Apache-2.0 source/license notice. Ordinary users no longer download `models.zip`; that exact-version archive remains a repair/build/development asset, and an explicit `SOUNDBOT_MODELS_PATH` is authoritative without silent fallback. / Windows 与 macOS v0.2.1-beta.3 安装包会内置唯一配置中固定 revision 的 CLAP 模型、逐文件 SHA-256 manifest 与完整 Apache-2.0 来源/许可说明。普通用户无需另行下载 `models.zip`；该精确版本压缩包仅作为修复、构建与开发资源，显式 `SOUNDBOT_MODELS_PATH` 为权威配置且不会静默回退。
- Release packaging now regenerates and verifies the pinned model before Electron packaging, repeats model identity, notice, and every manifest hash check inside the final application, loads the packaged macOS model offline, rejects any of the five release assets at or above 2 GiB, and performs a real silent NSIS installation under a path containing spaces and Chinese characters. / 发布打包现在会在 Electron 打包前重新生成并校验固定模型，在最终应用内再次核对模型身份、许可说明与 manifest 中每个文件哈希，以离线模式加载 macOS 应用内模型，拒绝五个 Release 资产中任何达到或超过 2 GiB 的文件，并在包含空格与中文的路径执行真实 NSIS 静默安装。
- Replaced the incomplete custom license summary with the official GNU GPLv3 text, aligned package metadata to `GPL-3.0-or-later`, and tightened the bilingual project presentation without changing the established README layout. / 使用 GNU GPLv3 官方全文替换不完整的自定义许可证摘要，将软件包元数据统一为 `GPL-3.0-or-later`，并在保持既有 README 排版的前提下完善双语项目介绍。
- Documented SoundBot as a public source and release mirror that does not accept external issues, pull requests, discussions, projects, support requests, private reports, code, or data submissions; removed the public support email from repository and release guidance. / 明确 SoundBot 是不接收外部 Issue、Pull Request、Discussion、Project、支持请求、私密报告、代码或数据提交的公开源码与发布镜像，并从仓库及发布说明中移除公开支持邮箱。

### Fixed / 修复

- Fixed Windows release helpers failing during Python interpreter shutdown: both the canonical build script and its imported model-download verifier now reconfigure existing `sys.stdout` and `sys.stderr` streams in place and never wrap their shared buffers, preventing `ValueError: write to closed file` after successful verification. / 修复 Windows 发布辅助程序在 Python 解释器退出阶段失败的问题：统一构建脚本及其导入的模型下载验证器现在都只原地重新配置现有 `sys.stdout` 与 `sys.stderr`，不再包装其共享 buffer，避免校验成功后触发 `ValueError: write to closed file`。
- Fixed cross-platform model-notice verification by pinning the controlled Apache-2.0 notice to LF in Git, preventing Windows checkout conversion from changing the byte-for-byte manifest input while retaining strict SHA-256 validation. / 通过在 Git 中将受控 Apache-2.0 说明固定为 LF，修复跨平台模型说明校验；避免 Windows 检出时转换换行导致逐字节 manifest 输入变化，同时继续保留严格 SHA-256 校验。
- Fixed the packaged Electron bridge disappearing on Windows because sandboxed preload code attempted a top-level local JSON `require`, which Electron does not expose in a sandbox preload. The preload now imports only Electron's supported API, obtains the shared audio capability table through IPC, signals a ready handshake, and causes startup to fail visibly on `preload-error` instead of opening a partly functional renderer. / 修复 Windows 打包版 Electron bridge 整体消失的问题：根因是沙箱化 preload 在顶层 `require` 本地 JSON，而 Electron 沙箱 preload 不提供该能力。preload 现在只导入 Electron 支持的 API，通过 IPC 获取共享音频能力表并发送就绪握手；发生 `preload-error` 时启动会明确失败，不再打开功能残缺的渲染界面。
- Fixed installed file import falling back to a browser picker without absolute paths, folder import returning before a native dialog could open, and import progress depending on a live WebSocket. Both native pickers now run through the production bridge with an immutable explicit project ID, while durable job polling remains available if the socket is unavailable. / 修复安装版文件导入回退到无法提供绝对路径的浏览器选择器、文件夹导入在原生窗口打开前直接返回，以及导入进度依赖实时 WebSocket 的问题。两个原生选择器现在都通过生产 bridge 运行并携带不可变的显式工程 ID；socket 不可用时仍可轮询持久化作业。
- Fixed the same preload failure being misreported as “waveform unavailable.” Waveform requests now use the verified production bridge, reject empty/non-finite data, and surface loading, retryable failure, and cancellation states instead of masking IPC errors. / 修复同一 preload 故障被误报为“波形不可用”的问题。波形请求现在使用经过验证的生产 bridge，拒绝空数组与非有限数据，并明确呈现加载、可重试失败与取消状态，不再掩盖 IPC 错误。
- Made frozen-backend child-process creation explicitly hidden on Windows while retaining the authoritative `BOUND_PORT` startup handshake and persistent diagnostic capture. / 将 Windows 上的冻结后端子进程显式设为隐藏创建，同时保留权威的 `BOUND_PORT` 启动握手与持久诊断捕获。
- Expanded the Windows installed-state release gate beyond archive inspection: CI now launches the NSIS-installed Electron application, proves both real native pickers appear, imports WAV and WMA through production IPC, checks SQLite plus three exact 2,000-point waveforms and WMA playback transcoding, then requires bundled CLAP preload, both indexes, and semantic search. / 将 Windows 安装态发布门禁从压缩包检查扩展为真实功能验证：CI 现在启动由 NSIS 安装的 Electron 应用，证明两个真实原生选择器均会弹出，经生产 IPC 导入 WAV 与 WMA，检查 SQLite、三份精确 2,000 点波形及 WMA 播放转码，并要求内置 CLAP 预加载、双索引与语义搜索全部通过。

### Removed / 移除

- Removed tracked macOS metadata, an empty user-specific runtime configuration, an obsolete one-off copyright script, and an unused audio-import test stub from the public source tree. Local user files remain ignored and are not deleted. / 从公开源码树移除已跟踪的 macOS 元数据、空的用户运行时配置、过时的一次性版权脚本与无用音频导入测试说明；本地用户文件仅被忽略，不会被删除。

### Security / 安全

- Added repository-hygiene CI gates that reject ignored runtime files, databases, temporary audio, user configuration, and non-empty default API keys; expanded ignore rules to prevent these artifacts from being committed again without hiding `backend/models` source files. / 新增仓库卫生 CI 门禁，拒绝被忽略的运行时文件、数据库、临时音频、用户配置与非空默认 API 密钥；同时扩充忽略规则以防止这些内容再次提交，并避免误隐藏 `backend/models` 源码。
- Added a reusable current-tree privacy scanner for credentials, private keys, credential-bearing URLs, personal absolute paths, sensitive JSON fields, and runtime artifacts, and made both main validation and tag releases run it before testing or packaging. / 新增可复用的当前源码树隐私扫描器，检查凭据、私钥、带认证信息的 URL、个人绝对路径、敏感 JSON 字段与运行时产物，并要求 main 验证及标签发布都在测试或打包前执行。

## [0.2.1-beta.2] - 2026-08-14 (Unpublished build tag / 未发布构建标签)

### Build status / 构建状态

- No GitHub Release was published from this immutable tag. The LF-pinned model-notice fix worked and the Windows build passed that gate, but the canonical build helper and its imported download verifier both replaced process-owned console streams with wrappers over shared buffers. During Python interpreter shutdown a duplicate wrapper attempted to flush an already closed stream and raised `ValueError: write to closed file`. The Windows job therefore failed and release creation was skipped; both helpers use in-place stream reconfiguration in v0.2.1-beta.3. / 该不可变标签未发布 GitHub Release。模型说明固定 LF 的修复已经生效，Windows 构建也通过了该门禁，但统一构建辅助程序及其导入的下载验证器都用共享 buffer 包装器替换了进程拥有的控制台流；Python 解释器退出时重复包装器尝试刷新已经关闭的流，触发 `ValueError: write to closed file`。因此 Windows 作业失败且未创建 Release；v0.2.1-beta.3 已让两个辅助程序都改用原地流配置。

## [0.2.1-beta.1] - 2026-08-14 (Unpublished build tag / 未发布构建标签)

### Build status / 构建状态

- No GitHub Release was published from this immutable tag. Its strict Windows model-notice gate exposed a checkout-only LF-to-CRLF conversion before packaging; release creation was skipped, and the cross-platform fix is included in v0.2.1-beta.2. / 该不可变标签未发布 GitHub Release。严格的 Windows 模型说明门禁在打包前发现仅发生于检出阶段的 LF 到 CRLF 转换，因此发布创建被跳过；跨平台修复已纳入 v0.2.1-beta.2。

## [0.2.0] - 2026-08-12 (Prerelease / 预发布)

### Added / 新增

- Added versioned SQLite schema v3 migration with one immutable pre-migration snapshot, transactional rollback, integrity checking, incremental v2 artifact preservation, and safe merging of POSIX physical-path aliases. / 新增版本化 SQLite v3 迁移，包含一次性不可变迁移前快照、事务回滚、完整性检查、v2 artifact 增量保留，以及 POSIX 物理路径别名的安全合并。
- Added project-scoped file UUIDs, Windows-aware canonical path keys, source fingerprints, and safe legacy project-ID mapping. / 新增工程内文件 UUID、Windows 感知的规范化路径键、源文件指纹与安全的旧工程 ID 映射。
- Added durable `file_artifacts`, `index_manifests`, and `jobs` tables to track waveform, audio-vector, and text-vector state as `pending`, `processing`, `ready`, `failed`, or `stale`, including engine fingerprints and last errors. / 新增持久化 `file_artifacts`、`index_manifests` 与 `jobs` 表，分别以 `pending`、`processing`、`ready`、`failed`、`stale` 跟踪波形、音频向量和文本向量，并记录引擎指纹与最后错误。
- Added a unified audio capability table for WAV, MP3, FLAC, AIFF, AIF, OGG, M4A, AAC, and WMA across the picker, scanner, decoder, waveform service, indexer, and documentation. / 新增统一音频能力表，在选择器、扫描器、解码器、波形服务、索引器与文档中共同支持 WAV、MP3、FLAC、AIFF、AIF、OGG、M4A、AAC 和 WMA。
- Added a pinned PyAV decoder with wheel-bundled FFmpeg libraries and explicit PyInstaller collection of native libraries and third-party license notices. / 新增固定版本 PyAV 解码器及 wheel 内置 FFmpeg 动态库，并由 PyInstaller 显式收集原生库与第三方许可证说明。
- Added deterministic, bounded-memory waveform generation that always returns exactly 2,000 finite non-negative peaks in `[0,1]`, invalidated by size, `mtime_ns`, and waveform version. / 新增确定性、有界内存的波形生成，固定返回 2,000 个位于 `[0,1]` 的有限非负峰值，并按文件大小、`mtime_ns` 与波形版本自动失效。
- Added explicit waveform loading, cancellation, failure-reason, and retry states, plus DPR-aware Canvas sizing, `ResizeObserver`, and offscreen static waveform layers. / 新增明确的波形加载、取消、失败原因与重试状态，以及高 DPI Canvas、`ResizeObserver` 和离屏静态波形图层。
- Added fingerprinted, size-limited LRU playback-WAV generation for containers Chromium cannot reliably play directly. / 新增带源文件指纹、容量限制和 LRU 清理的播放 WAV，为 Chromium 无法可靠直放的容器提供回退。
- Added separate cosine Chroma collections for CLAP audio embeddings and text-metadata embeddings generated from filenames, logical folders, tags, UCS categories, and descriptions. / 新增相互独立的 cosine Chroma collection，分别存放 CLAP 音频向量与由文件名、逻辑目录、标签、UCS 分类和描述生成的文本元数据向量。
- Added CLAP text embeddings by default and LM Studio, Ollama, or OpenAI-compatible alternatives for the text-metadata branch only. / 文本元数据分支新增默认 CLAP 文本编码器，并支持 LM Studio、Ollama 或 OpenAI-compatible 替代方案。
- Added project-level index status, non-destructive reconciliation, and verified shadow-collection rebuild APIs and UI controls. / 新增工程级索引状态、非破坏性修复以及经过验证的影子 collection 重建 API 与界面控制。
- Added atomic activation of verified shadow manifests so failed or cancelled rebuilds retain the previous searchable collections. / 新增已验证影子 manifest 的原子激活，重建失败或取消时继续保留原有可搜索 collection。
- Added cursor-paginated metadata-only file listing, per-file and batch waveform endpoints, project-explicit import jobs, persistent job status, and cancellation APIs. / 新增游标分页的纯元数据文件列表、单文件与批量波形接口、显式工程导入作业、持久化作业状态及取消 API。
- Added per-result `audio_score`, `text_score`, `keyword_score`, and effective branch weights for explainable hybrid ranking. / 新增每条结果的 `audio_score`、`text_score`、`keyword_score` 与实际分支权重，使混合排序可诊断。
- Added asynchronous LLM support for LM Studio, Ollama, OpenAI, Kimi, DeepSeek, SiliconFlow, and custom OpenAI-compatible endpoints, including streaming, cancellation, timeouts, and bounded retries. / 新增 LM Studio、Ollama、OpenAI、Kimi、DeepSeek、SiliconFlow 与自定义 OpenAI-compatible 端点的异步 LLM 支持，包含流式响应、取消、超时和有限重试。
- Added OS-backed Electron `safeStorage` credential persistence with explicit `keep`, `set`, and `clear` intent and in-memory-only backend hydration. / 新增基于操作系统的 Electron `safeStorage` 凭据持久化，通过明确的 `keep`、`set`、`clear` 意图操作，并仅在后端内存中注入密钥。
- Added atomic migration of legacy plaintext AI keys into secure storage, with secure-store precedence, rollback, and original-file preservation on failure. / 新增旧版明文 AI 密钥到安全存储的原子迁移，遵循安全存储值优先，并在失败时回滚且保留原文件。
- Added committed audio fixtures for every supported extension and Windows path cases containing spaces, Chinese characters, `%`, `_`, `#`, `+`, and parentheses. / 新增覆盖全部支持扩展名的音频样本，以及包含空格、中文、`%`、`_`、`#`、`+` 和括号的 Windows 路径样例。
- Added migration, artifact-state, path, waveform, cosine ranking, cache invalidation, project isolation, LLM/Embedding mock, secret-storage, renderer-contract, and frozen-runtime tests. / 新增迁移、artifact 状态、路径、波形、cosine 排序、缓存失效、工程隔离、LLM/Embedding 模拟、密钥存储、渲染层契约和冻结运行时测试。
- Added complete Chinese and English README mirrors and synchronized bilingual release notes. / 新增完整的中英文 README 镜像与同步的双语发布说明。

### Changed / 变更

- Hardened GitHub release automation by allowing only pushed annotated `v*` tags to trigger it, binding every job to that tag commit, pinning official Actions to immutable SHAs, building both platforms through the same native-host script, separating model-free and CLAP-ready smoke gates, publishing only after draft asset verification, and adding checksums plus provenance attestations. / 加固 GitHub 发布自动化：仅允许推送 annotated `v*` tag 触发，所有作业绑定该 tag 的同一提交，官方 Actions 固定到不可变 SHA，双平台统一使用原生宿主构建脚本，拆分无模型与 CLAP 就绪冒烟门禁，仅在草稿资产核验后发布，并新增全资产校验和与 provenance 证明。
- Added an atomic version-bump command, strict release-channel/tag validation, exact-version model downloads, complete model-manifest verification, and official npm registry locks to keep future version updates and uploads reproducible. / 新增原子版本升级命令、严格发布渠道/tag 校验、精确版本模型下载、完整模型 manifest 验证与官方 npm registry 锁定，使后续版本更新和上传可复现。
- SQLite is now the single source of truth; files are persisted before waveform or vector work begins, and a failed artifact remains retryable instead of being counted as indexed. / SQLite 现在是唯一真相源；文件先持久化再生成波形或向量，失败 artifact 保持可重试而不再计为已索引。
- Import, repair, rebuild, search, AI chat, and cache state now carry an explicit immutable `project_id` and index revision to prevent cross-project leakage during project switches. / 导入、修复、重建、搜索、AI 对话和缓存状态现在携带显式且不可变的 `project_id` 与索引 revision，防止切换工程期间串库。
- CLAP audio embedding now uses deterministic processor-sized windows, aggregation, and normalization instead of random truncation. / CLAP 音频向量改为按处理器窗口确定性分窗、聚合与归一化，不再随机截断。
- New indexes use cosine distance and `similarity = 1 - distance`; legacy squared-L2 collections are rebuilt instead of being interpreted with an incorrect formula. / 新索引使用 cosine 距离与 `similarity = 1 - distance`；旧平方 L2 collection 会重建，不再套用错误公式。
- Hybrid search now defaults to audio CLAP 0.55, text metadata 0.30, and keyword/UCS 0.15, proportionally renormalizing only the available branches. / 混合搜索默认权重调整为音频 CLAP 0.55、文本元数据 0.30、关键词/UCS 0.15，并只对可用分支按比例重新归一化。
- Search filters now use legal `$and` combinations, and cache identity includes project, query, filters, index revision, model fingerprint, and pagination. / 搜索过滤改为合法 `$and` 组合，缓存标识包含工程、查询、过滤、索引 revision、模型指纹和分页参数。
- Changing an Embedding provider, model, or dimension now invalidates only the text-metadata index and preserves the CLAP audio index. / 切换 Embedding provider、模型或维度时仅使文本元数据索引失效，并保留 CLAP 音频索引。
- Heavy audio decoding and scanning now run in a bounded worker pool, while CLAP inference is serialized through a single model worker so FastAPI's event loop remains responsive. / 重型音频解码和扫描改在有界 worker 池运行，CLAP 推理由单一模型 worker 串行调度，使 FastAPI 事件循环保持响应。
- The renderer is split into plain-JavaScript API, state, audio, waveform, search, project, and settings modules without introducing a new frontend framework. / 渲染层拆分为原生 JavaScript 的 API、状态、音频、波形、搜索、工程和设置模块，未引入新前端框架。
- Individual imports now send paths to backend jobs instead of converting complete audio files into renderer-side `number[]` payloads. / 单文件导入改为向后端作业提交路径，不再把完整音频转换为渲染层 `number[]` 载荷。
- Model absence is now a degraded capability rather than a reason to clear data; base file management, playback, waveform, and keyword search remain available while vectors stay pending. / 模型缺失现在只表示能力降级而不是清理数据；基础文件管理、播放、波形和关键词搜索继续可用，相关向量保持 pending。
- A newly installed or replaced local CLAP package is now detected without restarting the backend; preload retries only after the package changes, then durable reconcile jobs automatically backfill recoverable vector artifacts for every project. / 现在无需重启后端即可检测新安装或替换的本地 CLAP 包；只有模型包发生变化才会重试预加载，成功后会为每个工程自动创建持久化 reconcile 作业并补算可恢复的向量 artifact。
- Model releases now use an immutable CLAP commit revision, per-file SHA-256 manifest, deterministic archive metadata, archive SHA-256, staged validation, and atomic replacement. / 模型发布改用不可变 CLAP commit revision、逐文件 SHA-256 manifest、确定性压缩包元数据、压缩包 SHA-256、暂存校验和原子替换。
- The official packaging matrix is limited to native Windows x64 and macOS arm64; cross-OS builds, Linux, and Intel macOS fail before mutation. / 正式打包矩阵收敛为原生 Windows x64 与 macOS arm64；跨系统构建、Linux 和 Intel macOS 会在修改构建目录前失败。
- The audio runtime is pinned to PyAV 18.0.0 with FFmpeg 8.1.2 binary wheels; the official macOS arm64 package therefore requires macOS 14 or later, while Windows keeps the complete `av.libs` closure. / 音频运行时固定为内置 FFmpeg 8.1.2 的 PyAV 18.0.0 二进制 wheel；因此正式 macOS arm64 包要求 macOS 14 或更高版本，Windows 则完整保留 `av.libs` 依赖闭包。
- Release notes are generated from the matching changelog version only after package, lockfile, backend, tag, and bilingual entry synchronization checks pass. / 发布说明改为在 package、lockfile、后端、tag 与双语条目版本同步检查通过后，从对应 changelog 版本自动生成。

### Fixed / 修复

- Fixed GitHub Release upload-name normalization by publishing the Windows installer as the stable `SoundBot-Setup-<version>.exe` asset, keeping the local filename, checksum manifest, provenance subject, and remote inventory identical. / 修复 GitHub Release 上传时对安装包名称的自动规范化问题，Windows 安装包现统一发布为稳定的 `SoundBot-Setup-<版本>.exe`，确保本地文件名、校验清单、provenance 对象与远端资产清单完全一致。
- Fixed empty arrays being accepted as valid waveform data, the primary renderer condition behind blank waveform areas in packaged Windows builds. / 修复空数组被当作有效波形数据的问题，该条件是 Windows 打包版波形区域空白的主要渲染层原因。
- Fixed packaged Windows decoding for compressed containers by removing the dependency on a system FFmpeg executable and collecting the complete PyAV runtime. / 通过移除系统 FFmpeg 可执行文件依赖并收集完整 PyAV 运行时，修复 Windows 打包版压缩容器解码。
- Fixed waveform cache reuse after a source file changed by validating both source and waveform-engine fingerprints before serving stored peaks. / 通过在返回缓存峰值前同时验证源文件与波形引擎指纹，修复源文件变化后继续复用旧波形的问题。
- Fixed IPC failures being converted into successful-looking empty payloads; errors now reject renderer promises with structured context. / 修复 IPC 失败被转换成看似成功的空载荷；错误现在携带结构化上下文并正确拒绝渲染层 Promise。
- Fixed import failures being permanently skipped on later runs and fixed failed files being included in indexed counts. / 修复导入失败后被后续运行永久跳过，以及失败文件被计入已索引数量的问题。
- Fixed SQLite/Chroma drift during add, update, delete, move, and tag changes through upsert, reconciliation, revision bumps, and cache invalidation. / 通过 upsert、对账、revision 递增和缓存失效，修复新增、更新、删除、移动与标签变更时的 SQLite/Chroma 状态失步。
- Fixed active collections accepting vectors from a changed model/provider and fixed search returning Chroma rows whose SQLite artifact is pending, failed, or stale; mixed or unknown engine fingerprints now require a verified shadow rebuild. / 修复 active collection 接受已变化模型/provider 的向量，以及搜索返回 SQLite artifact 为 pending、failed 或 stale 的 Chroma 记录；混合或未知引擎指纹现在必须经过验证的影子重建。
- Fixed supported but corrupt audio files disappearing during import: their stable file records and structured artifact failures now remain in SQLite for diagnosis and retry. / 修复格式受支持但内容损坏的音频在导入时消失；其稳定文件记录和结构化 artifact 失败状态现在保留在 SQLite 中，便于诊断与重试。
- Fixed project switches reusing indexers, searchers, AI services, or cache entries from another project or collection revision. / 修复切换工程后复用其他工程或 collection revision 的索引器、搜索器、AI 服务或缓存项。
- Fixed Windows drive-letter, slash, case, `%`/`_` wildcard, duplicate URL-decoding, and unsafe index-directory handling. / 修复 Windows 盘符、斜杠、大小写、`%`/`_` 通配、重复 URL 解码与不安全索引目录处理。
- Fixed tag keyword matching when SQLite stores tags as JSON arrays and fixed invalid Chroma filter combinations. / 修复 SQLite 以 JSON 数组保存标签时的关键词匹配，以及无效的 Chroma 过滤组合。
- Fixed SSE events split across transport chunks, duplicate user messages, missing assistant history, and stale AI searchers after a project switch. / 修复 SSE 事件跨传输 chunk 拆分、用户消息重复、assistant 历史缺失，以及工程切换后 AI 搜索器未重置的问题。
- Fixed synchronous provider calls blocking the FastAPI event loop and removed duplicate availability probes before normal LLM calls. / 修复同步 provider 调用阻塞 FastAPI 事件循环，并移除正常 LLM 调用前的重复可用性探测。
- Fixed high-DPI Canvas blur, interaction-coordinate drift, and unnecessary full waveform redraws while the playhead moves. / 修复高 DPI Canvas 模糊、交互坐标偏差，以及播放头移动时不必要的整幅波形重绘。
- Fixed backend startup races by treating the frozen process's `BOUND_PORT` handshake as authoritative and by applying a finite, identity-checked health timeout even when another HTTP service occupies the originally probed port. / 通过以后端冻结进程的 `BOUND_PORT` 握手为端口权威，并在原探测端口被其他 HTTP 服务占用时仍执行有限且带身份校验的健康超时，修复后端启动竞态。
- Fixed Windows project-index deletion by explicitly closing Chroma's shared client before removing its directory and performing the filesystem work outside the FastAPI event loop. / 通过在删除目录前显式关闭 Chroma 共享 client，并把文件系统操作移出 FastAPI 事件循环，修复 Windows 工程索引目录无法删除的问题。
- Fixed interrupted artifact and job states remaining permanently stuck after a process restart. / 修复进程重启后 artifact 与作业状态永久卡在处理中状态的问题。
- Fixed folder imports creating duplicate UUIDs and search results when macOS exposed the same file through `/tmp` and `/private/tmp`; scanner roots, SQLite keys, Chroma path keys, and imported-folder mappings now share physical-path identity without changing Windows drive or UNC semantics. / 修复 macOS 通过 `/tmp` 与 `/private/tmp` 暴露同一文件时，文件夹导入产生重复 UUID 和搜索结果的问题；扫描根目录、SQLite 路径键、Chroma 路径键与导入目录映射现在统一使用物理路径身份，同时保持 Windows 盘符与 UNC 语义。

### Removed / 移除

- Removed `indexed_files_meta.json` as an index-state authority and removed destructive collection resets from the normal repair path. / 移除 `indexed_files_meta.json` 的索引状态权威角色，并移除正常修复路径中的破坏性 collection reset。
- Removed generated fake waveform data, WaveSurfer scripts and regions code, and duplicate waveform rendering paths. / 移除生成的假波形数据、WaveSurfer 脚本与 regions 代码，以及重复波形渲染链路。
- Removed renderer and backend paths that converted a complete audio file into `number[]`, used backend PortAudio playback, or depended on an unused playback WebSocket/cache API. / 移除将完整音频转换为 `number[]`、使用后端 PortAudio 播放或依赖未使用播放 WebSocket/缓存 API 的前后端链路。
- Removed obsolete reindex/reset utilities, duplicate build helpers, personal hard-coded paths, stale AI/build-fix documents, and unused dependencies. / 移除过时的重索引/重置工具、重复构建辅助脚本、个人硬编码路径、失效的 AI/构建修复文档与无用依赖。
- Hid Azure OpenAI, Google Gemini, Anthropic, and Kimi Coding entries until their adapters are validated, while preserving legacy configuration for migration. / 在对应适配器验证前隐藏 Azure OpenAI、Google Gemini、Anthropic 与 Kimi Coding 入口，同时保留旧配置供未来迁移。

### Security / 安全

- API keys are encrypted by OS-backed `safeStorage`, never returned to the renderer, never persisted by the Python backend, and never included in logs or exported configuration. / API 密钥由操作系统支持的 `safeStorage` 加密，不回传渲染层、不由 Python 后端持久化，也不会进入日志或导出配置。
- Secret saves are transactional across secure storage and backend metadata; failed saves restore the previous encrypted store, while connection tests never persist temporary credentials. / 密钥保存横跨安全存储与后端元数据并具有事务语义；保存失败会恢复先前密文，连接测试不会持久化临时凭据。
- Project and collection paths are normalized and constrained to their configured root before creation or deletion, preventing unsafe IDs from escaping the project index directory. / 工程和 collection 路径在创建或删除前会规范化并限制在配置根目录内，防止不安全 ID 逃逸工程索引目录。
- Model extraction rejects absolute paths, traversal, symlinks, Zip Slip, missing checksums, mutable revisions, malformed manifests, and per-file hash mismatches before atomic installation. / 模型解压会在原子安装前拒绝绝对路径、目录穿越、符号链接、Zip Slip、缺失校验、可变 revision、异常 manifest 和逐文件哈希不匹配。
- Packaging verifies the native executable architecture, collects PyAV/FFmpeg licenses, and excludes `.DS_Store`, the development `SoundBot.png`, WaveSurfer, models, caches, and source-only backend files. / 打包会验证原生可执行文件架构、收集 PyAV/FFmpeg 许可证，并排除 `.DS_Store`、开发用 `SoundBot.png`、WaveSurfer、模型、缓存和仅源码后端文件。
- The Windows release gate starts the frozen backend with a clean `PATH` and no system FFmpeg, then requires the complete format matrix, exact waveforms, CLAP, Chroma, hybrid search, `win-unpacked`, and NSIS installer integrity checks to pass before publishing. / Windows 发布门禁会在干净 `PATH`、无系统 FFmpeg 下启动冻结后端，并要求全格式矩阵、精确波形、CLAP、Chroma、混合搜索、`win-unpacked` 与 NSIS 安装包完整性检查全部通过后才允许发布。
- CI builds Windows x64 and macOS arm64 only on native runners and blocks release creation if any functional smoke test, model check, metadata check, package check, or installer check fails. / CI 仅在原生 runner 构建 Windows x64 与 macOS arm64，并在任一功能冒烟、模型、元数据、应用包或安装包检查失败时阻止创建 Release。

[Unreleased]: https://github.com/Huckrick/SoundBot/compare/v2.1.2...HEAD
[2.1.2]: https://github.com/Huckrick/SoundBot/compare/v2.1.1...v2.1.2
[2.1.1]: https://github.com/Huckrick/SoundBot/compare/v2.1.0...v2.1.1
[2.1.0]: https://github.com/Huckrick/SoundBot/compare/v2.0.2...v2.1.0
[2.0.2]: https://github.com/Huckrick/SoundBot/compare/v2.0.1...v2.0.2
[2.0.1]: https://github.com/Huckrick/SoundBot/compare/v2.0.0...v2.0.1
[2.0.0]: https://github.com/Huckrick/SoundBot/compare/v1.1.1...v2.0.0
[1.1.1]: https://github.com/Huckrick/SoundBot/compare/v1.1.0...v1.1.1
[1.1.0]: https://github.com/Huckrick/SoundBot/compare/v1.0.17...v1.1.0
[1.0.17]: https://github.com/Huckrick/SoundBot/compare/v1.0.16...v1.0.17
[1.0.16]: https://github.com/Huckrick/SoundBot/compare/v1.0.15...v1.0.16
[1.0.15]: https://github.com/Huckrick/SoundBot/compare/v1.0.14...v1.0.15
[1.0.14]: https://github.com/Huckrick/SoundBot/compare/v1.0.13...v1.0.14
[1.0.13]: https://github.com/Huckrick/SoundBot/compare/v1.0.12...v1.0.13
[1.0.12]: https://github.com/Huckrick/SoundBot/compare/v1.0.11...v1.0.12
[1.0.11]: https://github.com/Huckrick/SoundBot/compare/v1.0.10...v1.0.11
[1.0.10]: https://github.com/Huckrick/SoundBot/compare/v1.0.9...v1.0.10
[1.0.9]: https://github.com/Huckrick/SoundBot/compare/v1.0.8...v1.0.9
[1.0.8]: https://github.com/Huckrick/SoundBot/compare/v1.0.7...v1.0.8
[1.0.7]: https://github.com/Huckrick/SoundBot/compare/v1.0.6...v1.0.7
[1.0.6]: https://github.com/Huckrick/SoundBot/compare/v1.0.5...v1.0.6
[1.0.5]: https://github.com/Huckrick/SoundBot/compare/v1.0.4...v1.0.5
[1.0.4]: https://github.com/Huckrick/SoundBot/compare/v1.0.3...v1.0.4
[1.0.3]: https://github.com/Huckrick/SoundBot/compare/v1.0.2...v1.0.3
[1.0.2]: https://github.com/Huckrick/SoundBot/compare/v1.0.1...v1.0.2
[1.0.1]: https://github.com/Huckrick/SoundBot/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/Huckrick/SoundBot/compare/v0.2.1-beta.3...v1.0.0
[0.2.1-beta.3]: ../../compare/v0.2.1-beta.2...v0.2.1-beta.3
[0.2.1-beta.2]: ../../compare/v0.2.1-beta.1...v0.2.1-beta.2
[0.2.1-beta.1]: ../../compare/v0.2.0...v0.2.1-beta.1
[0.2.0]: ../../compare/v0.1.4...v0.2.0
