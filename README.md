<p align="center"><img src="assets/soundbot.svg" alt="SoundBot logo" width="112"></p>

<h1 align="center">SoundBot</h1>

<p align="center"><strong>Open-source sound library and middleware workspace for game audio.</strong><br>Find and audition local effects, edit waveforms or multitrack mixes, and deliver WAV audio to a DAW or middleware.</p>

<p align="center"><strong><a href="https://github.com/Huckrick/SoundBot/releases/latest">Download SoundBot</a></strong> · <a href="docs/middleware.md#english">Middleware guide</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">GPL-3.0-or-later license</a></p>

![SoundBot's English middleware workspace with its project browser, multitrack timeline, and effects inspector](docs/images/workspace-en-light.png)

## Download SoundBot

The current source version is **v1.1.0 (stable)**.

| Platform | v1.1.0 installer |
| --- | --- |
| Windows 10 or 11, x64 | [Setup executable](https://github.com/Huckrick/SoundBot/releases/download/v1.1.0/SoundBot-Setup-1.1.0.exe) |
| macOS 14 or later, Apple silicon | [Disk image](https://github.com/Huckrick/SoundBot/releases/download/v1.1.0/SoundBot-1.1.0-arm64.dmg) |

On Windows, run the setup executable. On macOS, open the disk image and drag SoundBot into Applications. The release includes a SHA-256 checksum file and records the signing status. [Latest release](https://github.com/Huckrick/SoundBot/releases/latest) · [Previous releases](docs/release-history.md)

## What's new in v1.1.0

- **Automatic Audivren connection.** Choose Audivren in the Middleware Workspace while Audivren Studio v0.2.0 is open under the same desktop account. Review permissions and revoke access in Studio.
- **Original audio in the timeline.** Select an existing Audivren Asset to load its original waveform and audition or edit it. A replacement preserves the Asset ID and Event references.
- **New audio delivery.** Choose **Add asset** in a WorkUnit and select a SoundBank. SoundBot sends your rendered mix to Studio, where the Asset, Sound, and playable Event appear together as one undoable edit.

## Edit and deliver to Audivren

1. **Open a project** in [Audivren Studio v0.2.0](https://github.com/Huckrick/Audivren/releases/tag/v0.2.0).
2. **Select Audivren** in SoundBot's Middleware Workspace and confirm the displayed project name.
3. **Choose your target.** An existing Asset opens its source audio on the **Original source** track. **Add asset** opens a new timeline for material from your library.
4. **Edit and audition.** Trim clips, adjust gain and fades, layer tracks, or add effects. Select a SoundBank when adding a new Asset.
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

## Interface languages

Choose Simplified Chinese, Traditional Chinese, Japanese, English, Brazilian Portuguese, or Spanish in **Settings → General → Language**. **Settings → About** lists MiSans use and licensing, contributors, and component credits. [Full credits](docs/credits.md)

## Build from source

SoundBot uses Python 3.12, Node.js 24, PyInstaller, and Electron. The repository's GitHub Actions workflow builds and verifies both native release installers, then stages a release draft with checksums and provenance. [Local build and release instructions](docs/build-and-retrieval.md)

## Support

Use **Settings → About → Open logs** for local diagnostics. Remove personal paths, credentials, or private material before sharing excerpts. [Issues](https://github.com/Huckrick/SoundBot/issues/new/choose) · [Discussions](https://github.com/Huckrick/SoundBot/discussions) · [Security policy](.github/SECURITY.md)

## License

SoundBot is created and maintained by [Huckrick](https://github.com/Huckrick) under [GPL-3.0-or-later](LICENSE). Fonts and third-party components retain their respective terms. [Credits](docs/credits.md) · [Third-party audio notices](tests/build/licenses/THIRD_PARTY_AUDIO_NOTICES.txt)
