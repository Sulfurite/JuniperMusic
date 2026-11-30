# Juniper Music

Juniper Music is an independent, native Apple Music player for Windows 11 x64. Its interface runs in Rust and egui. Audio playback runs in the bundled Apple Music Native Core 0.2.0 process.

## Run the Windows build

1. Extract JuniperMusic-windows-x64.zip.
2. Open Juniper Music.exe from the extracted folder. Keep native-core beside it.
3. Open Settings and sign in if this installation has no reusable session. An active Apple Music subscription is required for full-track playback.

On a fresh installation, Native Core downloads its required runtime files on first launch. You can point Juniper to an existing runtime and session under Settings → Native Core paths. Relative paths are resolved from the executable folder. Juniper reuses a selected session in place. Windows EFS encrypts the session folder automatically on supported NTFS volumes.

## Features

| Area | What Juniper provides |
| --- | --- |
| Catalog | Search songs, albums, and artists. Open artist profiles from songs and albums. Browse storefront charts independently of the account storefront. |
| Home | Personalized recommendations, recent listening, adaptive artwork grids, and motion on the featured cover. |
| Library | Songs, albums, and playlists. The songs table opens from its encrypted local cache and refreshes in the background. |
| Favorites | Add songs to Apple Music favorites with confirmation from the service, or keep a local list on this PC. |
| Playback | Play, pause, seek, volume, previous and next track, shuffle, repeat, and a persistent queue. Double-click a track or press Enter to play it. |
| Audio | Lossless by default, with Hi-Res Lossless and explicit AAC options. The quality popover shows the measured source format and output sample rate. |
| Lyrics | Read timed or plain text from LRCLIB. Timed lyrics highlight the current line and support seeking by clicking a line. |
| Appearance | System, light, and dark themes, manual or cover-derived accents, compact rows, a collapsible sidebar, translucent panels, and a separate mini-player. |
| Performance | Background catalog and artwork requests, virtualized rows, a bounded artwork cache, proactive SDK startup, and in-memory buffering for the first or next track. |

Ctrl+L opens search. Right-click a track or use its ellipsis button for playback, queue, artist, and favorites actions.

Juniper uses documented Apple Music endpoints for catalog and library requests. Apple's public API provides favorite additions. Favorite removal and deleting songs from the Apple Music library are available in the official Apple Music app. Motion on Juniper's featured artwork uses images returned by the catalog. It does not use Apple's editorial video streams. Lyrics availability varies by recording.

## Build from source

Install Rust for x86_64-pc-windows-msvc, Visual Studio C++ Build Tools, and the Windows SDK.

~~~powershell
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked
.\target\release\juniper-music.exe
~~~

To build a portable ZIP, install Go, Python, Git, and MinGW-w64 UCRT with gcc, g++, and ar on PATH. Then pass the extracted official Native Core 0.2.0 Windows x64 distribution to the packaging script.

~~~powershell
.\scripts\package.ps1 -CoreDirectory 'C:\path\to\apple-music-native-core'
~~~

The packaging script builds the Native Core extension from the release's corresponding-source archive. The ZIP includes the app, core executables, DLLs, native helper, licenses, and corresponding source. Runtime downloads, account sessions, caches, and local user settings are outside the ZIP.

The repository includes patches for the in-app authorization prompt and background SDK startup. To build just the extended core, run:

~~~powershell
.\core-auth\build.ps1 -CoreDirectory 'C:\path\to\apple-music-native-core'
~~~

## Local data

Settings and the restored queue live in %LOCALAPPDATA%\JuniperMusic. Playback waits for a user action after restart. Artwork uses a bounded disk cache. The core can hold up to 8 MiB of encrypted startup media for one track in memory. The session and its reusable tokens stay on the machine. Juniper briefly relays sign-in fields to the native core over private stdio and only sends Apple Music tokens to the documented Apple Music API.

[Native Core 0.2.0](https://github.com/InkCitrus/apple-music-native-core/releases/tag/v0.2.0) · [Stdio protocol](https://github.com/InkCitrus/apple-music-native-core/blob/v0.2.0/docs/PROTOCOL.md) · [LRCLIB](https://lrclib.net/docs) · [Inter license](assets/Inter-OFL.txt)
