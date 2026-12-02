# Migration progress

Repository: `C:\Users\asnir\OneDrive\Документы\ChatGPT\APPLE_RUST` (Sulfurite/JuniperMusic).
Untracked user files (zips, `apple-music-*`, `review-next/`) must stay untouched.

## Done
- [x] Audit of engine/core/desktop UI (see bugfixes.md for findings).
- [x] P0 freeze root-caused with live stack captures and fixed (branch `fix/ui-thread-hang`).

## Next
- [ ] User confirmation of the freeze fix in the WebView2 build.
- [ ] Translation provider (blocked on user's choice of service/API key).
- [ ] YouTube music videos (needs YouTube Data API key decision).
- [ ] Branch `feature/blitz-native`: research pinned Dioxus/Blitz versions, add `blitz-ui` feature.
- [ ] Port JS (events.js, sidebar.js, cosmic-sky.js, lyrics-timing.js) to Rust.
- [ ] CSS audit against Blitz support matrix → docs/migration/blitz-audit.md.

## Tooling notes
- WinDbg installed via winget; `cdb.exe` at
  `C:\Program Files\WindowsApps\Microsoft.WinDbg_1.2611.4001.0_x64__8wekyb3d8bbwe\amd64\cdb.exe`.
  `cdb -pv -p <pid> -c "~*kn 25; qd"` dumps stacks non-invasively.
- Running build: `dist\dioxus-current\Juniper Music\Juniper Music.exe` (portable settings beside it).
