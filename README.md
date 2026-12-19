# Juniper Music

Juniper Music is an independent Apple Music desktop player for Windows 11 x64. The native interface uses Rust, Dioxus Native, Blitz, and Vello. Audio uses Juniper's build of Apple Music Native Core 0.2.0, whose source lives in [`native-core/`](native-core).

## Getting started

1. Extract `JuniperMusic-windows-x64.zip` and open `Juniper Music.exe`. Keep the `native-core` directory beside the executable.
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
| Playback | Play, pause, seek, volume, previous and next, shuffle, repeat, persistent queue, and listening history. Audio supports Lossless, Hi-Res Lossless, and AAC where the core provides it. |
| Lyrics | Apple Music TTML and LRCLIB work without a key. An optional Spicy Lyrics Developer API key adds community synchronization and credits. Click a timed line to seek or adjust global and individual timing. |
| Lyrics presets | Beautiful Lyrics and an unofficial Spicy-style adaptation with Spring and Bloom an­imations, a full-window view, transliteration, and supplied translations. Source data controls timing and language availability. |
| Full-window lyrics | The artwork on the left, a full-height poster that dissolves into the blurred background, or no artwork. Separate options choose the playback controls (buttons, a progress bar, or none), blur for distant lines, film grain, the title corner, and Up Next. |
| Radio | Apple Music's live stations play through the core's AAC decoder. Personal, artist, and genre stations play through the queue and keep adding songs as they go. |
| Themes and extensions | System, dark, and light themes, Nord Dark, Catppuccin Mocha, Sleek Cherry, Sleek Deep, and SharkBlue. Optional Black Cosmic Sky, Liquid Glass, release date, queue duration, and Smart Wave continuation. |
| Third-party plugins | Extensions and themes from other developers install as folders under `%LOCALAPPDATA%\JuniperMusic\plugins` and appear in **Settings → Extensions**. They see only what their declared permissions allow and never your Apple Music account. See the [plugin developer guide](docs/plugins.md). |
| Window controls | Resizable sidebar with a compact mode, an always-on-top mini-player, and keyboard and mouse navigation. |
| Discord | Optional Rich Presence through the local Discord desktop client. Enter a Discord Application ID under **Settings → Connections** to show the current track and listening progress. |
| Background loading | Cached catalog pages can open while Juniper refreshes them. Artwork uses a bounded disk cache. Native Core can warm the playback SDK and prepare the first or next track in memory. |

### Shortcuts

| Action | Shortcut |
| --- | --- |
| Play or pause | `Space` |
| Previous or next track | `Ctrl+Left` or `Ctrl+Right` |
| Adjust volume | `Ctrl+Up` or `Ctrl+Down` |
| Search | `Ctrl+K` or `Ctrl+F` |
| Switch between Apple Music and library search | `Ctrl+Tab` in search |
| Queue the selected song or collection next | `Ctrl+Enter` in search |
| Move between controls / dismiss a dialog | `Tab`, `Shift+Tab` / `Esc` |
| Open the current track's album | `Ctrl+L` |
| Open settings | `Ctrl+,` |
| Toggle mini-player | `Ctrl+Shift+M` |
| Toggle window fullscreen | `Ctrl+Shift+F` |
| Navigate back or forward | `Mouse 4` or `Mouse 5` |

## Build from source

Install Rust for `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools, the Windows SDK, and Python 3 for Stylo. Set `PYTHON3` to the real Python executable if the Windows Store alias takes precedence on PATH.

```powershell
cargo build --release --locked
```

The executable is `target\release\juniper-music.exe`. To use an existing portable installation, place the executable in its app directory beside `native-core`.

### Package with Native Core

Install Go, Python, Git, and MinGW-w64 UCRT with `gcc`, `g++`, and `ar` on `PATH`. Pass the extracted Windows x64 distribution of Apple Music Native Core 0.2.0 to the packager: it supplies the native helper and its runtime.

```powershell
.\scripts\package.ps1 -CoreDirectory 'C:\path\to\apple-music-native-core' -OutputDirectory '.\dist\package'
```

The script builds the player and Juniper's core from `native-core/` (`amcore-juniper.exe`, with AAC). It creates `dist\JuniperMusic-windows-x64.zip` with both executables, runtime libraries, the core's source, and third-party notices.

To build only the core, run in `native-core`:

```powershell
python scripts/build_aac.py
go build -tags amcore_aac -trimpath '-ldflags=-s -w' -o amcore-juniper.exe ./cmd/amcore
```

Put `amcore-juniper.exe` beside `amcore.exe` in the app's `native-core` directory.

`native-core/` is Native Core 0.2.0 by InkCitrus (MIT; see its `LICENSE` and `THIRD_PARTY.md`) with Juniper's changes: sign-in through the app, a native helper that starts once and is shared, a clear `sessionRefresh` error, no crash when Windows has no audio output, recovery from a stalled output, and retries for dropped media downloads.

## Local data and services

Settings, the saved queue, and caches use `%LOCALAPPDATA%\JuniperMusic` by default. An existing `juniper-settings.json` beside the executable selects portable settings. For isolated testing, set the process variable `JUNIPER_APP_DATA` to a separate data directory. Playback resumes when you choose a track or press Play.

Juniper relays Apple Music sign-in fields to the bundled core over its standard input. The core session stays on the PC in an EFS-protected directory. The optional Spicy Lyrics key is stored in Windows Credential Manager. Song metadata goes to LRCLIB when other lyrics sources are unavailable. The optional artist data extension uses Yandex Music for monthly listener counts and upcoming releases.

[Native Core release](https://github.com/InkCitrus/apple-music-native-core/releases/tag/v0.2.0) · [Native Core protocol](https://github.com/InkCitrus/apple-music-native-core/blob/v0.2.0/docs/PROTOCOL.md) · [Third-party sources and licenses](assets/third-party/SOURCES.md) · [Inter license](assets/Inter-OFL.txt)
