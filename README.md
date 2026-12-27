# Juniper Music

[![Release](https://img.shields.io/github/v/release/Sulfurite/JuniperMusic?style=flat-square)](https://github.com/Sulfurite/JuniperMusic/releases/latest)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2011%20x64-0078D6?style=flat-square)](https://github.com/Sulfurite/JuniperMusic/releases/latest)

Juniper Music is an independent native Apple Music desktop player for Windows 11 x64. The interface is built with Rust, Dioxus Native, Blitz, and Vello (wgpu), with no Electron or WebView shell for the player UI. Audio uses Juniper's build of Apple Music Native Core 0.2.0, whose source lives in [`native-core/`](native-core).

<p align="center">
  <img src="docs/media/lyrics-demo.gif" alt="Juniper Music full-window synced lyrics with Bloom and Spring animations" width="860">
</p>

## Screenshots

| Black Cosmic Sky (WGSL starfield) | Full-window Lyrics Stage (Lossless 48 kHz) |
| --- | --- |
| ![Black Cosmic Sky theme](docs/media/theme-cosmic-sky.png) | ![Full-window lyrics stage with Bloom highlighting](docs/media/lyrics-stage.png) |

| Catppuccin Mocha — Album view | Nord Dark — Extensions & Themes |
| --- | --- |
| ![Catppuccin Mocha theme](docs/media/theme-catppuccin.png) | ![Nord Dark theme and Extensions catalogue](docs/media/theme-nord-extensions.png) |

| Browse — Liquid Glass | Always-on-top Mini-Player (`Ctrl+Shift+M`) |
| --- | --- |
| ![Browse view with Liquid Glass](docs/media/browse-liquid-glass.png) | ![Always-on-top Mini-Player](docs/media/mini-player.png) |

## Getting started

1. Download **`JuniperMusic-windows-x64.zip`** from the [latest GitHub Release](https://github.com/Sulfurite/JuniperMusic/releases/latest), extract it, and open **`Juniper Music.exe`**. Keep the `native-core` directory beside the executable.
2. Select **Sign in to Apple Music** on Home or open **Settings → Account**. Juniper reuses the saved session on the next launch.
3. Use an active Apple Music subscription for full-track playback. The core downloads its required runtime files during the first setup.

Session storage requires a Windows installation and NTFS volume that support EFS. Juniper creates and protects the session directory during setup.

Launching Juniper again restores the existing window. If Native Core stops, Juniper reconnects automatically. A song that was playing resumes at its previous position after a short interruption (up to 30 seconds). Paused tracks stay paused. A temporary catalog outage is retried separately, without restarting audio.

## Features

| Area | What Juniper provides |
| --- | --- |
| Home and Browse | Personalized recommendations, recently played music, editorial collections, storefront charts, and animated covers when the catalog provides them. |
| Search and artist pages | Open the floating search window to find music in Apple Music or your library. Artist profiles include popular songs, releases, similar artists, music videos, and upcoming releases when data is available. |
| Albums and playlists | Track lists, album credits with links to each performer, more releases by the lead artist, and related recommendations. |
| Library | Browse artists, songs, albums, and playlists. Sort songs by name, artist, album, duration, date added, genre, or play count. Selecting a library song queues the following songs in the current order. |
| Favorites | Songs, albums, artists, and playlists are added to your Apple Music favorites, so they sync with your account. Play counts use catalog data where available and Juniper's local count otherwise. |
| Playback | Play, pause, seek, volume, crossfade (2–12 s), sleep timer, previous and next, shuffle, repeat, persistent queue, and listening history (with JSON export/import). Audio supports Lossless, Hi-Res Lossless, and AAC where the core provides it. |
| Lyrics | Apple Music TTML and LRCLIB work without a key. An optional Spicy Lyrics Developer API key adds community synchronization and credits. Click a timed line to seek or adjust global and individual timing. |
| Lyrics presets | Beautiful Lyrics and an unofficial Spicy-style adaptation with Spring and Bloom animations, a full-window view, transliteration, and supplied translations. Source data controls timing and language availability. |
| Full-window lyrics | The artwork on the left, a full-height poster that dissolves into the blurred background, or no artwork. Separate options choose the playback controls (buttons, a progress bar, or none), blur for distant lines, film grain, the title corner, and Up Next. |
| Radio | Apple Music's live stations play through the core's AAC decoder. Personal, artist, and genre stations play through the queue and keep adding songs as they go. |
| Listen Together | Synchronized playback rooms over WebRTC data channels so friends hear the same track at the same timestamp, while preserving each guest's own queue on exit. |
| Themes and extensions | System, dark, and light themes, Nord Dark, Catppuccin Mocha, Sleek Cherry, Sleek Deep, and SharkBlue. Optional Black Cosmic Sky (WGSL starfield), Liquid Glass, Loopy Loop markers, release date, queue duration, Last.fm scrobbling, and Smart Wave continuation. |
| Third-party plugins | Extensions and themes from other developers install as folders under `%LOCALAPPDATA%\JuniperMusic\plugins` and appear in **Settings → Extensions**. Logic runs inside a sandboxed `wasmi` WebAssembly runtime with declared permissions and no access to your Apple Music account. See the [plugin developer guide](docs/plugins.md). |
| Window controls | Resizable sidebar with a compact mode, an always-on-top mini-player, customizable keyboard shortcuts, screen-reader ARIA support (`accesskit`), and mouse navigation. |
| Discord | Optional Rich Presence through the local Discord desktop client. Enter a Discord Application ID under **Settings → Connections** to show the current track and listening progress. |
| Background loading | Cached catalog pages can open while Juniper refreshes them. Artwork uses a bounded disk cache and GPU texture cache. Native Core can warm the playback SDK and prepare the first or next track in memory. |

### Apple Music playlists

Open **Playlists** in the sidebar to browse, search, and sort your Apple Music playlists. When Apple Music provides no artwork, Juniper shows a music note for an empty playlist and a gradient with the playlist name once it has songs. The cover stays in Juniper and is never uploaded to Apple Music.

The grid and the **Add to playlist** menu reuse the same list for five minutes. Right-click **Playlists** and choose **Refresh list** to see changes made on another device sooner.

- **Create a playlist.** Right-click **Playlists** or focus the button and press `Shift+F10`. Choose **New playlist** to create a private playlist in your Apple Music account.
- **Add songs.** Click **+** in a playlist to search and select several songs, or choose **Add to playlist** from a song, album, or playlist menu. **Add queue to playlist** adds the songs in **Up Next**. Juniper asks before adding duplicates to an existing playlist.
- **Reorder or remove songs.** Drag a song in the list and release the mouse to save its position. The song menu also has **Move up**, **Move down**, and **Remove from playlist**. Removing one copy leaves the others in the playlist and keeps the song in your library.
- **Edit the details.** Click the pencil or choose **Edit…** from the playlist menu to change the name or description.
- **Delete a playlist.** Choose **Remove playlist from library…** from its **…** menu. Check the name before confirming **Delete playlist**. This removes the playlist from your Apple Music library on all devices.

To look for a missing playlist, right-click **Playlists** or press `Shift+F10` with that button focused, then choose **Restore playlist**. Recovery is available only if Juniper still has a usable track list from a previous visit on this PC with the same account. Select the playlist and choose **Restore** to create a **new private copy** in Apple Music with the songs in their saved order. The original link and followers cannot be restored.

Apple Music decides which playlists you can edit. Renaming, changing descriptions, reordering, and removing songs use undocumented Apple Music web endpoints that may change. Juniper checks the current list before moving or removing a song and stops if the list has changed or contains unsupported items such as videos or unlinked imports. If Apple Music doesn't confirm a change, refresh the playlist before trying again.

### Loudness normalization

Under **Settings → Playback → Loudness normalization**, choose **Quiet** (−19 LUFS), **Normal** (−14 LUFS), or **Loud** (−11 LUFS). The default is **Off**. This feature requires the updated Native Core from the full ZIP and leaves the volume slider and live radio unchanged.

The level adjusts during the first play. Native Core caches up to 4,096 full-track measurements by song ID and audio quality in `loudness-v1.json` in the local profile. Peak limiting and a 12 dB gain cap can leave some songs below the target.

### Shortcuts

All shortcuts can be customized, disabled, or reset under **Settings → General → Keyboard shortcuts**.

| Action | Default shortcut |
| --- | --- |
| Play or pause | `Space` |
| Previous or next track | `Ctrl+Left` or `Ctrl+Right` |
| Adjust volume | `Ctrl+Up` or `Ctrl+Down` |
| Search | `Ctrl+K` or `Ctrl+F` |
| Search over other windows (Windows) | `Ctrl+Alt+K` opens a separate song search with quick actions and recently played songs. `Ctrl+Tab` switches catalog/library, arrows select a song, `Enter` plays, `Ctrl+Enter` queues it next, `Esc` dismisses. |
| Switch between Apple Music and library search | `Ctrl+Tab` in search |
| Queue the selected song or collection next | `Ctrl+Enter` in search |
| Move between controls / dismiss a dialog | `Tab`, `Shift+Tab` / `Esc` |
| Open the current track's album | `Ctrl+L` |
| Open settings | `Ctrl+,` |
| Toggle mini-player | `Ctrl+Shift+M` |
| Toggle window fullscreen | `Ctrl+Shift+F` |
| Navigate back or forward | `Mouse 4` or `Mouse 5` |

## Security, privacy, and local data

- **Local-only Apple Music session**: Juniper relays Apple Music sign-in fields directly to the bundled Native Core over its standard input. No Apple Music credentials, cookies, or session tokens are ever sent to third-party servers. The session stays on your PC in an NTFS directory protected with Windows EFS.
- **Sandboxed third-party plugins**: Plugin logic runs in a [`wasmi`](https://github.com/wasmi-labs/wasmi) WebAssembly interpreter with no WASI, no filesystem access, a 16 MB memory cap, and a per-event instruction fuel limit. Plugins declare their permissions in `plugin.json` and can never read Apple Music tokens, cookies, credentials, your library, or your queue. External CSS URLs and `@import` are blocked to prevent data exfiltration; the `network` permission restricts HTTPS (port 443 only) to explicitly listed public hosts with no app cookies or tokens attached.
- **Optional external services**:
  - **Spicy Lyrics** (optional): API keys are stored in Windows Credential Manager.
  - **LRCLIB** (fallback): Track metadata is queried only when Apple Music TTML lyrics are unavailable.
  - **Artist data enrichment** (optional): Monthly listener counts and upcoming releases via Yandex Music or Spotify are **completely optional** and can be toggled individually under **Settings → Extensions → Artist data**.
  - **Updates** (optional): Under **Settings → General → Updates**, manage daily GitHub release checks or choose **Check now**. For a compatible release, **Update and restart** downloads the ZIP, verifies its SHA-256 checksum, replaces program files, and restarts Juniper. The app folder must be writable. Juniper attempts to restore the previous version if file replacement or startup fails. Other releases link to the release page for manual installation.
- **Storage locations**: Settings, the saved queue, and caches use `%LOCALAPPDATA%\JuniperMusic` by default. Placing an existing `juniper-settings.json` beside the executable enables portable settings. For isolated testing, set `JUNIPER_APP_DATA` to a separate directory.

## Build from source

Install Rust (`1.88+`) for `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools, the Windows SDK, and Python 3 for Stylo. Set `PYTHON3` to the real Python executable if the Windows Store alias takes precedence on PATH.

```powershell
cargo build --release --locked
```

The executable is `target\release\juniper-music.exe`. To use an existing portable installation, place the executable in its app directory beside `native-core`.

### Package with Native Core

Install Go 1.26 or later, Python 3.9 or later, Git, and MinGW-w64 UCRT with `gcc`, `g++`, and `ar` on `PATH`. The packager downloads and verifies the Windows x64 distribution of Apple Music Native Core 0.2.0 for its native helper and runtime. To reuse an extracted copy, pass `-CoreDirectory` with the folder containing `build-info.json`.

```powershell
.\scripts\package.ps1 -OutputDirectory '.\dist'
```

The script builds the player, tests and builds Juniper's core from `native-core/` (`amcore-juniper.exe`, with AAC), and writes `dist\JuniperMusic-windows-x64.zip` and its `.sha256` file. The ZIP includes both executables, runtime libraries, the core's source, and third-party notices. The release workflow attaches both files to a draft GitHub release.

To build only the core, run in `native-core`:

```powershell
python scripts/build_aac.py
go build -tags amcore_aac -trimpath '-ldflags=-s -w' -o amcore-juniper.exe ./cmd/amcore
```

Put `amcore-juniper.exe` beside `amcore.exe` in the app's `native-core` directory.

`native-core/` is Native Core 0.2.0 by InkCitrus (MIT; see its `LICENSE` and `THIRD_PARTY.md`) with Juniper's changes: sign-in through the app, a native helper that starts once and is shared, a clear `sessionRefresh` error, no crash when Windows has no audio output, recovery from a stalled output, and retries for dropped media downloads.

## License

Juniper Music is licensed under the **GNU Affero General Public License v3.0 or later** ([`LICENSE`](LICENSE)), compatible with the AGPL-3.0 Spicy Lyrics adaptations documented in [`assets/third-party/SOURCES.md`](assets/third-party/SOURCES.md).

- [`native-core/`](native-core) is derived from Apple Music Native Core 0.2.0 by InkCitrus under the MIT license (see [`native-core/LICENSE`](native-core/LICENSE) and [`native-core/THIRD_PARTY.md`](native-core/THIRD_PARTY.md)).
- Third-party themes, extensions, patches, and font licenses are listed in [`assets/third-party/SOURCES.md`](assets/third-party/SOURCES.md) and [`assets/Inter-OFL.txt`](assets/Inter-OFL.txt).

[Latest release](https://github.com/Sulfurite/JuniperMusic/releases/latest) · [Changelog](CHANGELOG.md) · [Plugin developer guide](docs/plugins.md) · [Native Core release](https://github.com/InkCitrus/apple-music-native-core/releases/tag/v0.2.0) · [Native Core protocol](native-core/docs/PROTOCOL.md) · [Third-party sources and licenses](assets/third-party/SOURCES.md) · [Inter license](assets/Inter-OFL.txt)
