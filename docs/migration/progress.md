# Migration progress

Repository: `C:\Users\asnir\OneDrive\Документы\ChatGPT\APPLE_RUST` (Sulfurite/JuniperMusic).
Untracked user files (zips, `apple-music-*`, `review-next/`) must stay untouched.

## Done
- [x] Audit of engine/core/desktop UI (see bugfixes.md for findings).
- [x] P0 WebView2 freeze resolved and confirmed by the user. Closed in [bugfixes.md](bugfixes.md).

- [x] Branch `feature/blitz-native`: features `dioxus-app`/`dioxus-ui`/`blitz-ui`/`youtube-video`; `image` pinned to 0.25.6 (blitz-dom 0.2.4 requires it).
- [x] Window operations behind `src/desktop/shell` for both renderers.
- [x] JS → Rust: cover tone (art::cover_tone), sidebar resize (sidebar.js deleted), lyric timing (lyric_sync.rs; lyrics-timing.js deleted), context menus/popovers (controls::ContextMenu/Popover/Submenu, MenuScope for right-click).
- [x] Popover stacking bug (switches closed the panel): user-confirmed fixed.

## Native candidate

- The Blitz launcher enters the existing Tokio runtime, bridges Winit events, loads embedded Inter and validated Apple artwork, and handles measurements and programmatic scrolling through the event loop. Pure Blitz excludes Wry and WebView2.
- The native UI includes Rust sliders, dropdowns, switches, overlay menus, titlebar actions, and carousel navigation. The shared stylesheet preserves the existing theme tokens. Native Liquid Glass uses tinted translucent surfaces with Vello-compatible shadows.
- Black Cosmic Sky renders through WGPU. Native motion artwork uses a bounded Media Foundation worker and reusable textures. The [AnyRender patch](../../patches/anyrender_vello/README.md) handles custom texture lifetime and recovers from common surface errors.
- Lyrics support TTML agents, multiple background vocal groups, timed words and interludes, Spring and Bloom, native glyph painting, and a WGPU artwork background. Spicy Developer API is optional. Its provider, songwriters and community contributors are credited in the view. Apple TTML and LRCLIB remain the fallback.
- YouTube uses optional Data API search and the IFrame player in a child process. The video module asks Native Core to pause and waits for confirmation before opening the player. The browser remains available when embedded playback fails.

## Remaining verification and differences

- Validate window rendering and layout, input, Apple playback, motion artwork, lyrics and video on the release build. Provider-backed scenarios require the relevant account or API key.
- Measure full-app CPU, GPU, private working set, VRAM and frame timings under matched configurations. Probe measurements in the original audit concern different binaries.
- Native Liquid Glass has no backdrop blur. Lyrics retain the document rows for exact text layout and clicks, with GPU effects limited to nearby rows. Full list virtualization, Bloom cascade scrolling, and a kanji dictionary remain open. Native motion artwork uses Media Foundation with hardware acceleration when available and uploads decoded frames through system memory.
- The universal translation provider remains deferred. Existing Apple and Spicy translations stay available when supplied.
- The existing Spicy CSS/timing adaptations carry AGPL-3.0 notices. Resolve the project's distribution obligations and the Spicy Developer Portal template before publishing the build.

## December 3, 2026 Windows QA

- The prior LyricsFix build added `COPY_SRC` to the glyph and background textures. AnyRender now rejects textures outside Vello's atlas format, usage and sample-count requirements at registration. The Lyrics effects handle GPU errors independently. Glyph rows keep readable DOM text until the paint succeeds, and the panel keeps its base background if the shader or artwork pass fails.
- At 1,192 px Terra reproduced the clipped empty track label, collapsed settings cards and cropped select controls in LyricsFix. The isolated copy of the old WebView build showed full settings rows and a centered track label at the same width. Terra also opened the public Apple Music New page as a navigation and proportion reference.
- In the first new release Terra confirmed that the empty track label was centered, the settings rows and hints were visible, and the startup page select opened and saved a choice. In the follow-up release Terra confirmed the Lyrics header and empty message at the top, complete controls in both mini-player sizes (520 × 92 and 520 × 390), and opaque menus. At 700 × 520 the settings category “Воспроизведение” was still clipped. The next update gives the settings navigation more width and lets its labels wrap.
- All three release configurations built with `--release --locked` and the real Python 3.14 executable in `PYTHON3`. Tests passed for Blitz + YouTube (62 passed, 3 ignored), Blitz (60 passed, 3 ignored) and Dioxus WebView (51 passed, 2 ignored). Both local HTTP fixtures ran successfully. The DPI regression checks the titlebar, metadata column, dropdown and settings card containment at 100%, 125%, 150% and 200%. Clippy completed all three runs with warnings. The additional `-D warnings` run flagged existing lints.
- Terra ran the interactive `desktop::qa::lyrics_window_fixture` for 131 seconds. Plain text, LRC, Apple-format word timing, Spring and Bloom, dynamic artwork, seeking, pause, track changes and reopening the panel passed. The test exited normally with empty stderr. Run it with `cargo test --locked --no-default-features --features blitz-ui,youtube-video desktop::qa::lyrics_window_fixture -- --ignored --nocapture` and an isolated `JUNIPER_APP_DATA`.
- A separate keyless LRCLIB HTTPS check for Coldplay's “Yellow” exercised a cache miss followed by a search result containing plain and synchronized lyrics. The Apple-format fixture uses the same TTML parser as catalog lyrics. Live Apple catalog, playback, TTML and personalized views still require a connected Apple Music profile. Live Spicy and YouTube Data API checks require their own keys.
- At 700 × 520 Terra confirmed that the wider settings navigation shows “Воспроизведение” in full. The final update increases the minimum width of standard settings dropdowns from 166 to 190 px and keeps their height at 36 px. Terra confirmed that “По региону аккаунта” fits on one line, the startup page choice applies, and the quality menu shows all options. Selecting an account region remains unverified.
- Without credentials Terra could open the home and search views, browse and library categories (songs, artists, albums and playlists), local favorites, the empty queue and YouTube connection settings. The YouTube settings show the browser search fallback and open the key entry dialog. Populated album and artist pages, personalized lists, video lookup and embedded playback still need live data.
- The first Windows QA bundle was `dist/JuniperMusic-Blitz-20261203-r3/JuniperMusic.exe` with `blitz-ui,youtube-video`. Its ZIP was verified against all 72 staged file hashes.

## Signed-in catalog comparison

- Terra compared the populated Home and Browse screens with the prior WebView release at roughly 1192 × 740. The old Home posters used a rounded `clip-path`, which Blitz ignores. The native stylesheet restores the 10 px corners with rounded overflow clipping and keeps the 4:5 poster aspect ratio. Terra confirmed all four corners, hover controls and opening an album.
- Nested grids were collapsing caption height below the Browse banners and album shelf covers. The native card and caption now stack their children in columns. Terra confirmed the titles and descriptions under both Browse banners. Home poster titles are fitted to one line in Blitz using the measured caption width.
- Tests cover poster geometry, corner clipping, caption placement and title truncation at grapheme boundaries. Blitz + YouTube passed 65 tests with three ignored. Dioxus WebView passed 51 with two ignored.
- The live r5 verification covered signed-in Home and Browse. The final recommendations did not include a long title at the comparison width, and window input interrupted the additional narrow-width, search and album shelf checks.
- Latest local bundle is `dist/JuniperMusic-Blitz-20261203-r5/JuniperMusic.exe` with `blitz-ui,youtube-video`. Its ZIP was verified against all 72 staged file hashes. The bundle includes the existing Native Core 0.2.0 and the AnyRender patch source and license.

## Tooling notes
- WinDbg installed via winget; `cdb.exe` at
  `C:\Program Files\WindowsApps\Microsoft.WinDbg_1.2611.4001.0_x64__8wekyb3d8bbwe\amd64\cdb.exe`.
  `cdb -pv -p <pid> -c "~*kn 25; qd"` dumps stacks non-invasively.
- Running build: `dist\dioxus-current\Juniper Music\Juniper Music.exe` (portable settings beside it).
