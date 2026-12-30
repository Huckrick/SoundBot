# SoundBot automation and MCP / 自动化与 MCP

The current Rust backend connects local MCP clients to the running app. The default sound-selection workflow is local filtering, short native audio previews for GPT-6.3 to verify content and source regions, then local rendering and WAV delivery. The connected client runs the model. SoundBot supplies audio and performs file operations.

先在本机初筛，再通过 MCP 把少量候选片段交给支持音频输入的模型听辨。选好素材和区间后，由 SoundBot 渲染，回听确认后再导出。模型由客户端调用，SoundBot 提供音频和本机文件处理能力，不自行下载或运行模型。

## Workflow / 工作流程

```mermaid
flowchart LR
    A[Keyword and metadata search] --> B[Filter and paginate locally]
    B --> C[Inspect promising candidates]
    C --> D[Short native audio previews]
    D --> V[GPT-6.3 listens and verifies sound / source region]
    V --> E[Select a whole sound or edit a region / mix]
    E --> F[Render a new WAV]
    F --> G[Audition the rendered mix]
    G --> H[Export outside library sources]
    H --> I[Final WAV path for direct use or client upload]
```

**Filter locally, then listen to real audio.** Search uses the existing SQLite FTS5/UCS index. It returns lightweight metadata, 20 records per page by default, with a maximum page size of 100. Follow `next_cursor` with the same query and filters to fetch further matches; there is no 20-result total limit. A cursor belongs to its query. Continue using the returned `workflow_id` for inspection, previews, render and export. Verify a few candidates through native audio before deciding which sound and region match the request. If the client cannot deliver audio to the model, report that limitation instead of silently skipping listening.

**先本机初筛，再听辨核对。** 关键词、目录、标签、分组、收藏、UCS、格式、声道与时长过滤均在本机完成。然后取得少量候选的真实音频，让 6.3 判断内容、是否符合需求以及合适区间，再执行处理和导出。文件名、元数据或波形不能代替听辨；若客户端无法给模型传递音频，应说明限制。

The suggested first audition is three candidates, six seconds each. Narrow the query before asking for more audio. The guidance recommends at most three review rounds / nine candidates. The server enforces the workflow's audio-duration budget: 120 seconds by default. Replaying a cached preview still sends audio to the client and spends that budget. Search can set `audio_budget_seconds` between 1 and 3,600 for an explicitly larger task. This is a local transfer budget, not a provider billing limit.

首轮建议 3 条候选、每条 6 秒；不足时先缩小关键词范围，再补充试听。建议最多 3 轮、9 个候选，每个工作流默认可发送 120 秒，新搜索可通过 `audio_budget_seconds` 设置为 1–3600 秒。缓存命中节省本机解码，但再次发送音频仍计入预算。预算只计算 SoundBot 的传输，不等于模型的计费额度或对话历史用量。

<a id="agent-listening"></a>

## Verify agent listening / 验证模型收到声音

These instructions describe the current source tree. Check `get_context.capabilities.render_audition` before using the new shortcuts. Older installations can still preview a finished render using its `result_id` in `get_audio_previews`. The server returns PCM WAV blocks. The model provider handles audio tokenization. Both the client and model must support audio input.

先看 `get_context.capabilities.render_audition`。旧安装包没有这个字段时，可以把混音的 `result_id` 交给 `get_audio_previews` 回听。连接亮绿灯、拿到任务 ID 或桌面播放成功都不能证明模型收到了声音。SoundBot 只统计交付给客户端的秒数和字节数，模型端的音频 token 数由推理服务决定。

1. Search locally with `search_sounds`. Keep the workflow ID. If the user has already picked sounds, use `active_focus.library_id` and `active_focus.selected_ids` directly without a workflow. / 先用关键词筛选。已明确选中的素材也可以直接按库和素材 ID 试听或混音。已有工作流中新增候选可用 `inspect_sounds`。
2. Request a short excerpt with `get_audio_previews`. Use either `asset_id` or `result_id` in each clip. / 每条只填一个来源，起点和长度的单位是秒。

```json
{"request":{"workflow_id":"<workflow ID>","clips":[{"asset_id":"<asset ID>","start":0.25,"duration":2}]}}
```

3. Inspect the entire `content` array. The first text block carries job metadata. Each audio block follows its label. In Codex Code Mode, forward the returned blocks with the runtime's audio helper when available. Other clients must pass them through their own audio input channel. Never log the Base64 payload. / 第一段文字是任务状态，按顺序把每个音频块交给模型。不要把整份结果打印成文字。

```js
// reply is the result of the MCP tool call in Codex Code Mode.
for (const block of reply.content) {
  if (block.type === "text") text(block.text)
  if (block.type === "audio") audio(block)
}
```

4. For a blind check, import a neutrally named test sound with a known rising or falling sweep. Ask for the order of events before revealing the answer. If only text arrives, report that limitation. [Codex checks the model's audio modality](https://github.com/openai/codex/blob/main/codex-rs/core/src/mcp_tool_call.rs). / 用文件名不透露内容的已知测试音，核对滑音方向、事件先后和混响尾音。若看到音频省略提示，检查客户端和模型的音频输入支持。提高文字上限无法恢复被省略的音频。

| Operation / 操作 | MCP arguments and behavior / 参数与结果 |
| --- | --- |
| Queue only / 只准备 | Set `request.include_audio=false` on `get_audio_previews`. Poll without audio at no transfer cost. |
| Replay one / 单条复听 | `get_job` with `{"job_id":"<preview job ID>","include_audio":true,"preview_index":0}`. Index starts at zero. |
| Check a mix / 回听成品 | `get_job` with `{"job_id":"<render job ID>","include_audio":true,"audio_start":0.5,"audio_duration":3}`. Keep the original render's `result.result_id` for export. |
| Slow response / 仍在处理 | Follow `poll.job_id` with `get_job` and `include_audio=true`. During mix review this is the preview job, distinct from the completed render. |
| Partial delivery / 部分返回 | Check `audio_count`, `audio_error` and `resume_preview_index`. Verify actual audio blocks. If a batch exceeds the remaining budget, select a single index or request a shorter excerpt. |

## Connect Codex / 连接 Codex

1. Open SoundBot and import or select a library. / 打开 SoundBot，导入或选择音效库。
2. Open **Settings → Automation & MCP**. Select the libraries the client may read, add existing output folders, enter a client name and choose **Authorize client**. / 在 **设置 → 自动化与 MCP** 中勾选可读音效库、添加允许导出的目录，填写名称并授权。
3. Choose **Copy Codex configuration** on that client's card. It generates a `mcp_servers.soundbot` TOML entry with the actual bundled backend path and client ID. Merge it into the Codex MCP configuration; do not replace unrelated entries. / 点击客户端的 **复制 Codex 配置**，把生成的 TOML 合并到 Codex 配置中。不要覆盖其他 MCP 设置。
4. Reconnect MCP in Codex and keep SoundBot running. Call `get_context`, search the authorized library, request a few candidate previews, then listen and select. / 重新连接 MCP，保持 SoundBot 开启，先调用 `get_context` 和关键词检索，再取少量候选音频听辨、选择。

Codex's default local configuration file is `~/.codex/config.toml`. Preserve unrelated entries when merging. [Current official setup guide](https://developers.openai.com/codex/mcp/)

The generated configuration follows this shape; placeholders are not executable paths:

```toml
[mcp_servers.soundbot]
command = "<installed soundbot-backend executable>"
args = ["--mcp-stdio", "--client-id", "<client ID>"]
default_tools_approval_mode = "writes"

[mcp_servers.soundbot.env]
SOUNDBOT_USER_DATA_DIR = "<SoundBot user data directory>"
```

[Codex approval settings](https://developers.openai.com/codex/mcp/) apply to this server only. The generated `writes` policy lets Codex distinguish catalog reads, listening and polling from render, export, cancellation, UI and metadata actions. Managed client policies still apply. Choose `prompt` to review each request.

一键启用会授权全部现有和新建音效库。需要限定素材范围时，请在设置里单独授权指定库。文件夹筛选只影响搜索结果。新复制的 Codex 配置只针对 SoundBot 设置 `writes`，检索、查看、试听和查询状态标为只读，渲染、导出、取消、更新界面与整理库仍交给客户端确认。原有配置不会自动改变。试听片段可能被发送到云端模型，敏感素材可改用 `prompt` 逐次确认。

<a id="connect-other-local-clients"></a>

## Connect other local clients / 连接其他本机客户端

Choose **STDIO / local command**, not an HTTP URL. Copy the executable path, argument array and environment from SoundBot's generated configuration. Some clients use the following JSON format; use the schema required by your client and replace every placeholder with the generated value:

```json
{
  "mcpServers": {
    "soundbot": {
      "command": "<installed SoundBot backend executable>",
      "args": ["--mcp-stdio", "--client-id", "<authorized client ID>"],
      "env": {
        "SOUNDBOT_USER_DATA_DIR": "<SoundBot user data directory>"
      }
    }
  }
}
```

The backend command is bundled with the installed app. Do not substitute a system Python interpreter or a guessed path. Windows paths must retain the escaping generated by the app. Keep the application open so the helper can discover and authenticate the current local API instance. The loopback REST API is not a Streamable HTTP MCP endpoint.

选择 **STDIO / 本地命令**，使用软件生成的实际路径、参数数组和环境变量，不要改成系统 Python 或猜测端口。支持上述 `mcpServers` 格式的客户端可按示例转换为 JSON；其余客户端按各自格式填写相同三项。Windows 路径保留生成配置中的反斜杠转义。纯网页或云端客户端无法直接启动本机进程或读取本地导出路径。

The client credential is kept in a current-user private file, never copied into the TOML or returned to the model. The server stores its hash. Each call rediscovers the running app's loopback port, so restarting the app does not require editing the configuration. Moving or reinstalling the application at another location may require copying its configuration again. Revoking a client removes its credential and cancels its queued/running audio jobs; disabling automation suspends all clients.

Before sending a credential, the bundled bridge verifies a fresh challenge against the running app's private per-instance secret. A stale port taken by another application does not receive the client's token. Direct REST clients should perform the same `/identity?challenge=...` HMAC-SHA256 check using the private instance registration.

凭据只存于当前系统用户的私有文件中，数据库保留摘要，TOML 和工具结果不包含令牌。客户端按授权范围读库、导出，无法借此调用桌面管理接口。撤销会删除凭据并取消该客户端任务；关闭自动化访问会暂停全部客户端。首次版本要求应用运行，不会另开一份后台数据库进程。

**Audio privacy:** requested preview audio goes to the connected MCP client. An AI client may send it to its inference provider. Only authorize material you may share with that service. Searches return names and selected metadata; exported results include their final output path. Local keyword search remains usable without MCP or a network connection.

**音频隐私：** 请求的试听片段会传给 MCP 客户端；AI 客户端可能继续将其发给模型服务。请只授权适合向该服务提供的素材。搜索会返回名称与必要元数据，导出结果会返回成品路径。本机关键词检索仍可独立离线使用。

## Tools and REST API / 工具与 API

The Rust bridge publishes [the tool schemas](../config/automation_contract.json). Payload tools use an MCP `request` argument; REST receives that object directly. The API base is the loopback URL recorded in the private `automation/instance.json` file. External requests use a client Bearer credential. The app's separate desktop IPC credential is required for `/admin/*` and is never supplied to an external client.

| MCP tool | REST route under `/api/v1/automation` | Result |
| --- | --- | --- |
| `get_context` | `GET /context` | Authorized libraries, output directory IDs, limits and defaults |
| `browse_library` | `POST /browse` | Authorized folders, tags, groups, UCS and focus |
| `organize_library` | `POST /organize` | Edit catalog metadata, favorites, tag folders and groups or create a library |
| `search_sounds` | `POST /search` | Lightweight records, workflow ID, query-bound cursor |
| `inspect_sounds` | `POST /assets/details` | Metadata for up to 50 assets |
| `get_audio_previews` | `POST /previews` | Up to 3 short excerpts; MCP returns native `AudioContent` |
| `render_mix` | `POST /renders` | Asynchronous WAV render job |
| `get_job` | `GET /jobs/{job_id}` | Status, progress, result/error and usage |
| `cancel_job` | `POST /jobs/{job_id}/cancel` | Cooperative cancellation |
| `export_audio` | `POST /exports` | Atomic delivery outside registered source folders |
| `show_in_soundbot` | `POST /presentation` | Stage candidates or a render in the UI when auto-stage is enabled |

`GET /media/{result_id}?workflow_id=...` reads a prepared preview using the same authorization and audio budget. Full renders cannot be downloaded through this preview endpoint; request a bounded excerpt first. `get_audio_previews` waits briefly for a job. If it returns a pending job, poll `get_job`; pass `include_audio=true` to receive the completed preview's native audio. Metadata-only polling spends no audio budget.

Example search tool arguments:

```json
{"request":{"library_id":"<authorized library ID>","query":"metal impact","channels":2,"max_duration":12}}
```

## Extract and hand off audio / 提取与交付音效

1. Call `get_context` and choose a returned library and output directory. Prefer directory IDs for recurring destinations. / 固定交付位置优先用目录 ID。
2. Call `search_sounds`, optionally `inspect_sounds`, then request a few candidates through `get_audio_previews`. GPT-6.3 listens to the returned `AudioContent` to choose a matching file UUID and useful source region. Keep the returned `workflow_id`. / 初筛、查看元数据，再取少量真实音频交给 6.3 听辨，确定素材 UUID 与区间，保留工作流 ID。
3. Render a single clip for a whole sound or region. Use the source's rate and mono/stereo channels when no conversion is wanted. For example, this describes a 2.4-second mono source or region; replace the IDs and audio specifications with the selected asset's values:

```json
{
  "request": {
    "workflow_id": "<workflow ID>",
    "idempotency_key": "extract-render-001",
    "name": "Selected impact",
    "rate": 48000,
    "channels": 1,
    "bits": 24,
    "tracks": [{
      "clips": [{"file_id": "<selected asset UUID>", "offset": 0, "duration": 2.4}]
    }]
  }
}
```

4. Call `get_job` with the render's `job_id` until its state is `completed`. Take `result.result_id` from that response. A `failed` or `cancelled` job is not a completed extraction. / 等待渲染完成，失败或取消的任务不能交付。
5. Audition the render with `get_job` and `include_audio=true`. Call `export_audio` with the following shape, then poll its job in the same way:

```json
{
  "request": {
    "workflow_id": "<same workflow ID>",
    "result_id": "<completed render result ID>",
    "directory_id": "<authorized output directory ID>",
    "idempotency_key": "extract-export-001",
    "name": "Selected impact"
  }
}
```

6. Use `result.path` from the **completed export job**. This is the durable delivered WAV, not a preview/cache path. Whole-sound extraction uses `offset=0` and the source's full duration, within the render limits below; region extraction uses the desired source offset and length. No gain, fade or effect is applied unless specified. / 导出任务完成后的 `result.path` 才是最终 WAV。整条提取使用零起点和源时长，片段提取使用所需起点和长度，不填写效果时不主动添加效果。

Local applications can import or reference this file directly. For an online third-party platform, a local client with file access uses its own upload tool to send the exported file. SoundBot does not upload on its own, expose a public file URL, or automatically modify a middleware project through MCP. The normal app workspace still provides its existing host delivery and writeback actions.

本机应用或 DAW 可以直接导入、引用最终 WAV。在线平台由能读取本地文件的接入客户端使用自己的上传工具提交；本地路径不是公网下载地址。MCP 不自行上传，也不直接改写中间件工程，软件内工作台的既有交付与写回功能继续保留。

Use `render_mix` with tracks and clips referencing the selected `file_id` UUIDs. Each clip supports source `offset`, timeline `start`, `duration`, gain, fades and curves, pan points and built-in EQ/compression/reverb/normalization. A track supports gain, mute/solo, effects and automatic crossfades. Use `master_effects` on the render request to process the sum. Set `include_tail=true` to retain effect decay. Provide a fresh `idempotency_key` for each edit and reuse it only for retries. A direct export takes an `asset_id` for an unmodified copy. A mix export takes the finished render's `result_id`.

导出可选 `directory_id` 或绝对路径 `output_dir`。省略时优先使用客户端首个可用的已登记目录，否则使用工作台导出目录或本机数据目录下的 exports。登记目录便于复用，客户端也可以写入其他可写的非素材目录。所有路径均检查来源目录保护，重名不会覆盖。选择要共享的库时请同时考虑这一导出能力。

`get_context.builtin_effect_parameters` gives the required parameter names and numeric bounds from the same definitions used by the DSP validator. Supply all parameters for that effect. Parametric EQ instead accepts up to eight typed `bands` with an empty `values` object. Normalization must be first in its effect chain.

剪辑用原素材 UUID 和源区间，不会先生成一堆临时裁剪。可叠轨、对齐、调增益、淡变、交叉淡化与声像，使用内置效果；第三方 VST、向量检索和中间件写回尚未开放给此接口。导出重试复用同一任务，同内容成品复用，同名异内容生成其他名称，原音频不会被覆盖。

`show_in_soundbot` stages a shortlist, selection or rendered result according to the desktop auto-stage setting. Desktop autoplay does not send audio to the model.

## Limits, recovery and packaging / 边界、恢复与打包

| Item | Rust backend |
| --- | --- |
| Preview | 1–3 excerpts/request, each up to 30 seconds; source mono/stereo retained, multichannel downmixed to stereo; at most 48 kHz, 16-bit WAV |
| Render | 32 tracks, 128 clips total; mono/stereo 16/24-bit WAV; up to 10 minutes and an estimated 256 MiB before effect tails |
| Worker queues | Up to 18 queued or running audio jobs. Retry after `automation_busy` (HTTP 503). |
| Cache | Registered app-owned WAVs, 512 MiB / 24 hours; in-use files are protected; final exported files are not cache files |
| Cancellation | Checked between audio blocks and export copy blocks; an in-progress native DSP call must return before cancellation completes |
| Validation | Source size/mtime fingerprints checked before and after rendering and before export; changed or removed sources require a new search |
| Recovery | Check job state after a restart before retrying an interrupted delivery |
| Client integration | Local STDIO with native MCP audio reception; an audio-capable model in the client verifies sound content before selection and delivery |

Cache cleanup runs at app startup and after audio jobs. Completed results can expire; request their preview/render again when `artifact_expired` is returned. A task interrupted by restart is not silently replayed, including export. After cancellation or failure, submit a new idempotency key if you intend a fresh render/export.

The bundled backend accepts `--mcp-stdio --client-id ...` before initializing the normal server or its stdout logger. MCP logs use stderr. Packaged clients use the bundled Rust executable. No Python installation or local model is required.

## Protocol references / 协议参考

- [Codex MCP configuration](https://developers.openai.com/codex/mcp)
- [MCP Python SDK media](https://py.sdk.modelcontextprotocol.io/servers/media/)
- [MCP tool content specification](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

Audio capability depends on the chosen client and model. SoundBot supplies audio content; it does not infer support from a model's display name, call a speech transcription service, or turn a filename into an alleged listening result.
