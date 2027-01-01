# Changelog

All notable changes to Juniper Music are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/). A release is a `v*` tag matching `version` in
`Cargo.toml`; `.github/workflows/release.yml` builds it.

## [Unreleased]

## [0.3.2] - 2027-01-01

### Added
- Weekly listening time and day-by-day favorites in Statistics. New entries use played output frames, and older estimates are labeled.
- Undo and redo for queue changes, including repeated copies of the same song. Use Ctrl+Z and Ctrl+Y while the queue has focus.
- A manual check for unavailable songs in the queue, with a choice of replacement editions and an option to undo a match.
- Album and playlist groups in Downloads, with shared storage, a missing-track retry and a preview of the space a removal would free.
- Optional Night Mode, a shortcut from Signal Path to playback settings, and a preview and undo for resetting a settings section.

### Changed
- AutoMix (beta) prepares transitions in the background using FFT spectral-flux beat and kick detection, compares beat and phrase boundaries, uses a zero-phase 24 dB/oct bass crossover with outgoing high-frequency roll-off and volume-dip fallback, and preserves consecutive tracks on the same release. Signal Path shows preparation, transition length and fallback reasons.
- Search and Quick Search can return local matches from the active account's saved library before the catalog replies.
- The player reuses a short window of decoded audio for compatible seeks. Lyrics backgrounds limit brightness behind the text.

### Fixed
- Count overlapping playback once and exclude time skipped by seeking, pauses and stalled output.
- Keep the original library identity when playing a reissue, and protect newer song edits from stale replies.
- Require a confirmed exclusive output format and an unprocessed signal before showing Bit-Perfect.

## [0.3.1] - 2026-12-31

### Added
- Dual-deck Native Core playback with true gapless transitions, overlapping equal-power crossfades (2–12 s) and beat-aligned AutoMix (beta) using Signalsmith Stretch, with standby status in Signal Path.
- Animated 1080p album artwork on full-screen lyrics, duet-aligned instrumental break dots and one-click Play in Saved TTML Lyrics.
- Automatic catalog song relinking on `404`/`410` across both the active and standby AutoMix decks, with persistent per-storefront ID replacements.
- Privacy-safe multi-provider Discord cover lookup (iTunes, Deezer, MusicBrainz/Cover Art Archive) and custom per-song/album cover overrides by HTTPS image or page link (`og:image`).
- Full Russian/English localization and a pending scrobble queue in the bundled Last.fm plugin.
- Automatic similar-track continuation (`Wave`) after playing a single song from search.

### Changed
- Track time stays visible on the header song card while keeping click-to-toggle remaining duration.
- Settings search matches both Russian and English labels, including offline cache options.
- Pooled PCM buffer reuse in the Native Core hot path reduces allocations during playback and transitions.
- Music Pins UI is temporarily hidden while preserving saved pins, folders and settings.

### Fixed
- Routed all eight borderless window resize drags through Win32 with DPI/zoom-independent resize cursors.
- Rejected spurious beat grids on steady tones and verified AutoMix fallbacks before playback.
- Hardened offline cache limits so an oversized track cannot evict existing downloads, serialized offline index writes and prevented corrupted cache files from resetting the playback session.
- Discarded pending Apple Music play-activity retries immediately on opt-out or account switch.
- Fixed the `Q` queue shortcut handling outside text inputs and polished Nord Dark / Catppuccin Mocha sidebar and queue-tab contrast.

## [0.3.0] - 2026-12-29

### Changed
- Redesigned Settings and extension cards, improved navigation in smaller windows and expanded settings search.
- Improved search ranking for artists and albums. Home now loads new releases in the background.
- Click the track duration to switch between total and remaining time. Clicking a lyric starts playback slightly before the line.
- Show song titles for saved TTML lyrics and reject incomplete files.
- Look up public album artwork for uploaded songs in Discord Rich Presence.

### Fixed
- Download tracks while listening without starting a second Apple Music session. The queue now distinguishes active downloads from waiting tracks.
- Fixed a crash when playing a cached track with another song queued, including MP3 uploads from iCloud.
- Fixed playback across 24-bit audio block boundaries and handling of padding at the end of Lossless tracks.
- Prevented playlist reordering while a search filter is active and restored generated cover colors in custom themes.
- Improved artist blocking in automatic playback and limited how long Autoplay waits for recommendations.
- Aligned track badges and fixed the background behind Up Next in fullscreen lyrics.

## [0.2.3] - 2026-12-28

### Added
- Listen to downloaded songs offline, upload local audio to your cloud library and edit song details.
- Browse playlist folders, set custom artwork and drag songs into playlists.
- Manage Apple ID devices and see your account in the sidebar.
- Adjust interface scale from 75% to 150%, use Auto Crossfade and customize Discord status.
- Scrobble with the optional ListenBrainz plugin. See personalized mixes and stations on Home.
- Search by title, artist or album inside playlists and next to the Songs heading in the library.
- See recent releases from your library artists on Home.
- Block artists from automatic playback and manage the list in Settings.
- Open a local TTML file for one play or save it for a song. Manage saved lyrics from the lyrics panel.
- Copy public Apple Music links from song, album and playlist menus.

### Changed
- Songs added by hand have their own section above the rest of the queue.
  Press `Q` in a song menu to add it. Keep or replace these songs when starting another list.
- Catalog search promotes familiar songs using cached library and recent results.
- Smart Wave can use a song's station to pick related tracks.
- Sync play activity with Apple Music and use Suggest Less to tune recommendations.

### Fixed
- Reduce memory growth during extended playback and speed up sorting and filtering large libraries.
- Fix playback races when switching tracks and improve recovery after interrupted saves.
- Keep playlist cover gradients across themes and remove the bright patch behind the SharkBlue window controls.
- Picking a song in a sorted or filtered list continues in the full list's order.
  Repeat All returns to the start of the list even when playback began in the middle.

The queue, search, discovery and lyrics changes adapt work from [the JuniperMusic fork](https://github.com/vpzbftrht8-glitch/JuniperMusic/commit/331e1a9d8bf668b67ab61b55c2ba4777bee16e59).

## [0.2.2] - 2026-12-27

### Added
- Press `Ctrl+Alt+K` to search Apple Music or your library over other windows.
  The popup includes playback controls and recently played songs.
- Desktop lyrics with animated line transitions and word highlighting.
  Use `Ctrl+Shift+L` to show lyrics and `Ctrl+Shift+K` to lock their position.
- Windows tray controls, optional launch at sign-in and pause on device disconnect.
- WASAPI output selection, exclusive mode, signal path details and an equalizer with AutoEQ.
- Listening statistics, smarter shuffle, multi-selection, duplicate removal and enlarged artwork.
- Resume playback from the saved track position.
- Watchdog automatically restarts Juniper if the main window stops responding for 30 seconds
  (with at least 1 GB of free memory), writing a hang minidump beside `crash.log`, flushing
  `juniper.log`, and enforcing a 3-restart / 10-minute cooldown to avoid restart loops.
- Last.fm adds optional toggles (off by default) to send only the primary artist and strip
  ` - EP` / ` - Single` suffixes from album names.
- Native Core is assigned to a Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so
  child processes exit cleanly even after a crash or forced restart.

### Changed
- The player card keeps the title centered and the track menu in place while the stream
  loads. Select the quality icon to see the signal path.
- Last.fm has a separate scrobbling icon and can use Apple Music primary artist information.
- Background rendering uses fewer redraws.
- Last.fm clears "now playing" on pause or stop (ignoring unsupported-method errors quietly),
  sends remaining track duration, and scrobbles when a song finishes, loops, or is skipped
  (persisting pending scrobbles across restarts).
- Playback failure notifications now report concise, specific causes (network, rate limit,
  Apple Music server outage, audio output, DRM, codec/stream decode, or unsupported quality)
  while Native Core logs the sanitized underlying error to `juniper.log`.
- Native Core buffers encrypted segments ahead up to 8 segments / 16 MiB for smoother playback
  on slow connections without excessive Hi-Res memory usage.
- The release workflow uploads artifacts to an existing GitHub release for the tag if one
  was already created manually.

### Fixed
- Opening Juniper manually shows the window even when startup to the tray is enabled.
- Desktop lyrics stay in place while dragging. Busy global shortcuts are retried.
- Tab navigation skips the sidebar divider. Use the arrow keys on the sidebar toggle to resize it.

## [0.2.1] - 2026-12-23

### Added
- A dedicated Playlists button in the sidebar opens a searchable, sortable list of
  Apple Music playlists. For playlists without artwork, Juniper shows a music
  note until the first song is added, then a gradient with the playlist name.
- Right-click Playlists or press Shift+F10 to choose New playlist or Restore playlist.
  When a saved track list is available for the current account, Restore playlist creates
  a private Apple Music copy in the saved order. The copy does not inherit the original
  link or followers.
- Edit playlist names and descriptions, add selected songs, albums, playlists, or
  the queue, and confirm duplicate additions.
- Drag songs directly in an editable playlist to save their order. The song menu can also
  move a song up or down or remove a single copy without removing it from the library.
- Settings → Playback → Loudness normalization offers Quiet (−19 LUFS), Normal (−14 LUFS),
  and Loud (−11 LUFS). It is off by default, uses the bundled Native Core, and skips live radio.

### Changed
- Playlists and the song picker share a five-minute cache of playlist names and
  covers. Right-click Playlists and choose Refresh list to sync immediately.
- Removing a playlist from the Apple Music library now requires an explicit menu
  action and confirmation showing the playlist name. The checkmark shortcut is gone.
- Settings → General → Updates now offers a manual check alongside daily checks. Choose
  Update and restart to download a compatible release and verify its SHA-256 checksum.
  Juniper attempts to roll back if installation or startup fails.
- The release workflow packages the player and AAC-enabled Native Core together and
  attaches the full Windows ZIP and its SHA-256 checksum to the draft release.

## [0.2.0] - 2026-12-20

### Added
- A settings file that does not parse is kept as `settings.corrupt-<time>.json` instead of
  being overwritten by defaults, and the window says so once.
- `docs/plugin-manifest.schema.json`, a JSON Schema of `plugin.json` for editors and CI.
- Continuous integration on Windows and Linux, and a release workflow for `v*` tags.
- Settings → General → Updates: once a day Juniper asks GitHub whether a newer release is out
  and links to its page. Nothing is downloaded or installed. On by default; the switch turns it off.
- Settings → Extensions → Artist data: a switch for each service (Yandex Music, Spotify).
- Settings → Playback → Crossfade (off by default, 2–12 s): the end of a song fades out and
  the next one fades in, also after a skip during the fade or when a Listen Together host
  moves on. Native Core plays one song at a time, so the two do not overlap.
- A sleep timer in the player's menu: stop at the end of the song, or pause after 15 to
  90 minutes. It lasts until it fires or the app closes.
- Settings → General → Keyboard shortcuts: each hotkey can be changed, turned off or reset.
  A new one must use Ctrl or Alt (or be F1–F12 or Space), may not be one text fields edit
  with, and may not belong to another action. Ctrl+F still opens search unless it is given to
  something else.
- Settings → General → Queue and history: export the queue, recent listening and play counts
  as JSON (song details only, no audio) to a file or the clipboard, and import such an export
  from the clipboard: its songs go to Up Next and its history joins this one.
- Screen readers hear the names, roles and states the interface gives its controls
  (`aria-label`, `role`, slider values, pressed, selected, expanded, disabled).

### Changed
- Home has a dedicated sign-in screen. Search uses Ctrl+Tab to switch sources; Tab and
  Shift+Tab move through controls. Extension cards distinguish enabling from deleting files.
- Native Core and the catalog recover automatically from temporary connection failures.
  An interrupted song resumes after a short outage; paused tracks stay paused.
- External package rescans run off the UI thread, notice changes in nested assets and reuse
  unchanged versions. Active playback no longer copies the entire extension settings map.
- Settings carry a `schema_version`; every migration of older files is in one place.
- A settings file from a newer version of Juniper is left untouched for the session.
- The plugin developer guide and the packaging script are part of the repository again.
- An artist data service that fails rests for a while, longer after each failure; one whose
  answers stop reading as expected three times in a row is off until restart.

### Fixed
- Opening Juniper twice during startup now queues activation until the window is ready.
- Listen Together protects the guest's own Up Next during autosave and on exit.
- Escape dismisses extension details, sign-in and confirmation dialogs. Tab stays in the dialog.
- Ctrl+Enter on a radio result no longer interrupts playback. Plugin Play/Pause commands
  handle buffering consistently with the Windows media controls.
- Tab reaches every control with a `tabindex` (the seek and volume sliders, list rows) and
  passes over hidden ones; Shift+Tab goes back; Enter and Space activate focused options,
  menu items and tabs as they do buttons.
- Video covers and the moving starfield stop when Windows' "Animation effects" are off, as
  the rest of the interface already did; before, only the Animations switch stopped them.
- A page scrolled to its end keeps its bottom padding: the names under the last home shelf
  sat on the window's bottom edge, half cut off.
- No thin line under the cards of a home shelf: the cards that do not fit its row started
  right at its clipped edge, and the edge's anti-aliasing showed the top of their covers.
- No strip of another colour along the top (or left) edge of covers and pictures between
  pixels, as after a touchpad scroll or at 125 % or 150 % scaling: the GPU filled that pixel
  row from the picture's opposite edge.

### Removed
- An unused English entry («Пароль») and two unused methods of the artist favourites.

## [0.1.0]

The state of `main` up to commit `7af6a00`: the native Blitz player for Windows 11 x64 with
Apple Music playback through Native Core, the library, search, artist pages, synchronized lyrics
(Apple Music TTML, Spicy Lyrics, LRCLIB) with the Beautiful Lyrics and Spicy presets, the
full-window lyrics stage, radio, themes, Liquid Glass, the plugin API with its catalogue,
Listen Together, Discord Rich Presence, and the Russian and English interface.

[Unreleased]: https://github.com/Sulfurite/JuniperMusic/compare/v0.3.2...HEAD
[0.3.2]: https://github.com/Sulfurite/JuniperMusic/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/Sulfurite/JuniperMusic/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Sulfurite/JuniperMusic/compare/v0.2.3...v0.3.0
[0.2.3]: https://github.com/Sulfurite/JuniperMusic/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/Sulfurite/JuniperMusic/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/Sulfurite/JuniperMusic/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/Sulfurite/JuniperMusic/compare/7af6a00...v0.2.0
[0.1.0]: https://github.com/Sulfurite/JuniperMusic/tree/7af6a00
