# Changelog

All notable changes to Juniper Music are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/). A release is a `v*` tag matching `version` in
`Cargo.toml`; `.github/workflows/release.yml` builds it.

## [Unreleased]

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

[Unreleased]: https://github.com/Sulfurite/JuniperMusic/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Sulfurite/JuniperMusic/compare/7af6a00...v0.2.0
[0.1.0]: https://github.com/Sulfurite/JuniperMusic/tree/7af6a00
