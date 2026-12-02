# Migration progress

Repository: `C:\Users\asnir\OneDrive\Документы\ChatGPT\APPLE_RUST` (Sulfurite/JuniperMusic).
Untracked user files (zips, `apple-music-*`, `review-next/`) must stay untouched.

## Done
- [x] Audit of engine/core/desktop UI (see bugfixes.md for findings).
- [x] P0 freeze root-caused with live stack captures and fixed (branch `fix/ui-thread-hang`).

- [x] Branch `feature/blitz-native`: features `dioxus-app`/`dioxus-ui`/`blitz-ui`/`youtube-video`; `image` pinned to 0.25.6 (blitz-dom 0.2.4 requires it).
- [x] Window operations behind `src/desktop/shell` (webview impl done, native impl pending).
- [x] JS → Rust: cover tone (art::cover_tone), sidebar resize (sidebar.js deleted), lyric timing (lyric_sync.rs; lyrics-timing.js deleted), context menus/popovers (controls::ContextMenu/Popover/Submenu, MenuScope for right-click).
- [x] Popover stacking bug (switches closed the panel): user-confirmed fixed.

## Next
- [ ] User confirmation of the freeze fix in the WebView2 build.
- [ ] Translation provider: postponed by the user.
- [ ] Full Spicy Lyrics adaptation + optional Spicy API key setting with keyless fallback (research: docs/migration/spicy-lyrics.md).
- [ ] YouTube API key field in Settings → Connections.
- [ ] Remaining events.js: img error hide, Apple video preview (→ YouTube), card-strip scroll buttons, animated covers (video).
- [ ] cosmic-sky.js → native GPU starfield.
- [ ] Blitz shell impl (`src/desktop/shell/native.rs`), resource loading without the custom protocol.
- [ ] YouTube music videos (needs YouTube Data API key decision).
- [ ] Branch `feature/blitz-native`: research pinned Dioxus/Blitz versions, add `blitz-ui` feature.
- [ ] Port JS (events.js, sidebar.js, cosmic-sky.js, lyrics-timing.js) to Rust.
- [ ] CSS audit against Blitz support matrix → docs/migration/blitz-audit.md.

## Tooling notes
- WinDbg installed via winget; `cdb.exe` at
  `C:\Program Files\WindowsApps\Microsoft.WinDbg_1.2611.4001.0_x64__8wekyb3d8bbwe\amd64\cdb.exe`.
  `cdb -pv -p <pid> -c "~*kn 25; qd"` dumps stacks non-invasively.
- Running build: `dist\dioxus-current\Juniper Music\Juniper Music.exe` (portable settings beside it).
