# SoundBot

[日本語](README.ja.md) · [简体中文](README.md#简体中文) · [English](README.md#english)

Huckrick’s free, open-source sound library manager for game audio, with offline keyword search, waveform editing, Wwise writeback, and WAV export.

The current source version is **v2.0.0 (stable)**. The latest stable release lists the published Windows and macOS installers and their SHA-256 checksums. [Download the latest stable release](https://github.com/Huckrick/SoundBot/releases/latest) · [Historical releases](docs/release-history.md)

Find this version's installers and checksums on the [v2.0.0 release page](https://github.com/Huckrick/SoundBot/releases/tag/v2.0.0). If the release is not public yet, its build is still being prepared; published release assets are the authority for download availability.

SoundBot is a local sound library, waveform editor, and middleware workspace for macOS Apple Silicon and Windows x64. The main README covers installation, workflow, permissions, and troubleshooting in English. [English user guide](README.md) · [Changelog](CHANGELOG.md)

The interface supports Simplified Chinese, Traditional Chinese, Japanese, English, Brazilian Portuguese, and Spanish. Change the language in **Settings → General → Language**. [Interface language details](README.md#interface-languages)

## Library management

Import files or source folders in place. Look up audio by filename, description, tags, or UCS category and narrow the results by folder, format, length, or channel count. Use groups and favorites for project selections, and use the inspector to check audio properties, file tags, and artwork. Right-click **Remove folder** to hide a shared folder entry or unimport an exclusive folder. The original media stays on disk. In **Settings → Library management**, restore hidden entries, check or relocate sources, refresh metadata, or rebuild the current keyword index. [Full library guide](README.md#manage-a-sound-library)

Starting a query clears the preceding sidebar selection and searches the current library. Select a folder, tag, group, or favorites after entering the query to narrow it. Format, duration, and channel filters apply throughout. Searches run after typing pauses or immediately on Enter, and wait for IME composition to finish.

In the waveform editor, drag **Drag to DAW** to deliver a whole sound or selection. Keep holding the mouse button if the WAV takes a moment to render. SoundBot remembers the media folder and asks whether to change it at startup. [Release history](CHANGELOG.md)

## Audivren workspace

Choose **Audivren** in the Middleware Workspace to connect automatically to Audivren Studio v0.2.0. Select an existing Asset to load its original waveform, or choose **Add asset** under a WorkUnit. Audition and edit the mix before delivering it. Studio makes each delivery a single undoable edit. [Audivren workflow](README.md#edit-and-deliver-to-audivren)

## Wwise workspace

Connect to an open Wwise project over local WAAPI, select an AudioFileSource under Sound SFX, and check its target format in the inspector. Drag a sound or selection from the library dock to another track to layer it with the source. Use trim, snapping, gain, fades, crossfades, stereo pan, and per-track effects, then compare the result with mute or solo. Supported targets are writable mono or stereo 16/24-bit PCM WAVs in the project's `Originals` folder. SoundBot backs up the original, replaces it at the same path, and verifies the Wwise binding. Confirm playback and conversion in Wwise. Use the Cleanup Center to restore a backup. [Connection, writeback checks, and recovery](docs/middleware.md#english)

**FMOD Studio and CRI Atom Craft are experimental and untested in the actual hosts.** The implemented path browses an asset folder and exports a new WAV. Import or registration in the host awaits real-project feedback. Please include your OS, host version, and the step you tested. [Experimental workflows](docs/middleware.md#english) · [Discussions](https://github.com/Huckrick/SoundBot/discussions)

## Effects and VST3

The VST panel measures the processed audition before monitor volume. It shows Momentary, Integrated, LRA and True Peak for 60 seconds after playback stops. Click the red peak warning to clear it, or let it clear when the signal recovers. The library also shows the selected source file's Integrated, LRA and True Peak for comparison.

Use the built-in parametric EQ, compressor, reverb, and loudness tools, or select a plug-in discovered in your system's VST3 folders. Group the picker by developer or effect type. SoundBot skips declared instruments and generators and lists plug-ins without type metadata under Unclassified plug-ins. Open the plug-in's editor by clicking its name. Reorder, bypass, or remove it in the rack. The library shares a master chain across sounds and renders it into DAW delivery. In the workspace, settings belong to individual tracks and reset after successful delivery. SoundBot shows the rendered waveform and preview tails. An effect error during audition can bypass the affected plug-in. A render error stops delivery and keeps your edits. [Effects guide](README.md#built-in-effects-and-vst3)

## Connect and use MCP

SoundBot 2.0.0 adds scoped local library search and audio extraction through MCP. The intended workflow first filters locally, then sends short real audio previews to GPT-6.3 in the connected client to verify the sound and choose a source region before rendering and export.

1. Keep SoundBot open. In **Settings → Automation & MCP**, name the client, choose its readable libraries and add its output folders, then authorize it.
2. Choose **Copy Codex configuration**, merge the TOML into the local MCP configuration, and restart/reconnect the client. It contains the installed backend's command, `--mcp-stdio --client-id …` arguments and user-data environment; it does not contain the client token.
3. Other local clients use those same values with **STDIO / local command**. The loopback REST URL is not an MCP HTTP server URL. [TOML and generic JSON examples](docs/automation.md)
4. Call `get_context` → `search_sounds` → `get_audio_previews`. Let GPT-6.3 listen to the native audio and select the sound/region, then call `render_mix` → `get_job` → `export_audio` → `get_job`. The last completed job returns the final WAV path.

Start with up to three six-second candidate clips. Use keywords and filters to narrow results before asking for more audio. If the client/model cannot receive native audio, say so; do not replace listening with assumptions from filenames, metadata or waveforms. SoundBot does not choose or download the model; configure the audio-capable model in your MCP client.

For a whole sound, render one clip with offset zero and its full duration, preserving its sample rate and mono/stereo channel count. For a region, provide its offset and duration. Poll each job until `completed`; do not treat queued work or a cache path as a delivered file. Export uses an approved `directory_id` and creates a new WAV, leaving the source intact.

Use the final file in a DAW or another local app. A third-party online service needs the local client's normal file-upload tool; a local path is not a public URL, and SoundBot does not upload files automatically. `get_audio_previews` supplies the listening stage; `show_in_soundbot` offers in-app review. Rendering supports mono/stereo 16/24-bit WAVs up to 10 minutes and an estimated 256 MiB per mix. A model-specific listening benchmark is not required to prepare this release. [Full arguments, examples, privacy and troubleshooting](docs/automation.md)

## Support and feedback

Issues and discussions are welcome, handled as time allows. Pull requests and code submissions are not accepted, to keep the release pipeline safe. Do not attach keys, audio, databases, raw logs, or private paths in public. [Open an issue](https://github.com/Huckrick/SoundBot/issues/new/choose) · [Discussions](https://github.com/Huckrick/SoundBot/discussions) · [Repository policy](.github/CONTRIBUTING.md)

Maintained by **Huckrick** under GPL-3.0-or-later. [Credits and sources](docs/credits.md) · [License](LICENSE) · [Build and release](docs/build-and-retrieval.md) · [Security policy](.github/SECURITY.md)
