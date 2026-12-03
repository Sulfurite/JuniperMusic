# Spicy Lyrics: full-adaptation research for Juniper

Research snapshot: 2026-12-03. Juniper now contains the optional public API integration, provider attribution, extended TTML model and the native Spring and Bloom rendering paths. Use [migration progress](progress.md) for current implementation and verification status.

Sources examined (cloned with `--depth 1` into the session scratchpad, read as data, nothing executed):

| Repo | Commit | Notes |
|---|---|---|
| `Spikerko/spicy-lyrics` (upstream, the original) | `710ce3fdce6954acb14423b613cbd900e567ecf8` (2026-12-02) | Canonical source. All `upstream:` citations below point here. |
| `GamerNation12/spicetify-extensions/spicy-lyrics` (the fork the user linked) | `8ee3121b60203beed4481e36e3dc34d995d66276` (2026-11-27) | An older snapshot of upstream. It lacks Bloom, Kawarp motion, motion artwork, Legal and Experiments. Same API and auth. Juniper's `assets/third-party/SOURCES.md` already pins this revision. |
| developers.spicylyrics.org | fetched 2026-12-03 | `llms.txt`, `llms-full.txt` (the full API docs), `/terms` (developer ToS, last updated 2026-11-05) |

Citation format: `upstream:path:line`, `juniper:path:line`, or a URL.

---

## TL;DR

1. **There are two different Spicy Lyrics backends, and only one is open to Juniper.**
   * The extension's own backend (`POST https://api.spicylyrics.org/query`, operation `lyrics`) needs a **Spotify track id plus the user's Spotify desktop-session access token** (`SpicyLyrics-WebAuth: Bearer <spotify token>`). Its ToS forbids use "from another app, a fork or a modified build without permission". **Juniper cannot use it.**
   * The **public developer API** (`GET https://api.spicylyrics.org/v1/lyrics/{id}`) takes a **Spotify id, an ISRC or an Apple Music track id**. Juniper already has the Apple id (`Track.id`), so the API works for us. It **always requires a key** (`Authorization: Bearer sl_sk_…` or `sl_pk_…`). A keyless request returns `401 missing_authorization`; I checked this live. The ToS also forbids using the signed-out demo instead of a key.
2. **So, keyless means Apple TTML, then LRCLIB, which is what Juniper does today.** With a key, add the Spicy API. Call it in parallel with Apple TTML. Prefer it when `source == "spicy_lyrics"`, which marks a community sync. Displaying attribution is mandatory. Cached copies have a hard 30-day limit. Exporting or downloading the lyrics is prohibited.
3. **License.** The extension code is **AGPL-3.0**. Porting CSS or logic makes those parts AGPL. Juniper already ships an AGPL notice for the existing adaptation, but it has no top-level license, so this needs a decision (see §5). Two of the dependencies can be used directly under MIT: the spring solver is a port of MIT `Fraktality/spr`, and the WebGL background is MIT `@kawarp/core`.
4. **Biggest visual gaps.** Juniper has none of the following: per-word spring scale, lift and glow; per-letter emphasis on held words; distance-based blur of inactive lines; duet (opposite-aligned) lines; background vocals as their own line; animated interlude dots built from gaps; the Kawarp animated background; provider and songwriter credits.

---

## 1. Feature inventory of Spicy Lyrics

The extension has **two renderers**, picked in settings as "Renderer Visual Style": **Spring** (the default, the classic look) and **Bloom** (the newer "refreshed" look). `upstream:src/utils/stores.ts:90-94,155-156`. Most numbers below differ between them, and both are given.

### 1.1 Lyrics types and data model

* Three types: `Syllable` (word or syllable timing), `Line` and `Static`. This is the same shape the developer API returns (§2.2).
* Syllable line: `{ Type:"Vocal", OppositeAligned, Lead:{Syllables[{Text,StartTime,EndTime,IsPartOfWord,TransliteratedText?}],StartTime,EndTime}, Background?:[VocalGroup] }`.
* TTML parser: `upstream:src/utils/Lyrics/ttml/parser.ts` (1434 lines).
  * Agents: `v1` is main. `v2` and `v2000` are **OppositeAligned** (`parser.ts:690-708`).
  * `ttm:role="x-bg"` marks background vocals (`:180,408,928`).
  * `<transliterations>` and `<translations>` with `<text for>`, plus inline `x-roman` and `x-translation` (`:381-405,721-726`).
  * Songwriters come from `iTunesMetadata/songwriters` (`:1181-1200`).

### 1.2 Syllable/word sync: Spring renderer

File: `upstream:src/utils/Lyrics/Animator/Lyrics/LyricsAnimator.ts`. Per frame, each word gets three **spring-smoothed** values. Targets are sampled from natural cubic splines (npm `cubic-spline`) at the word's progress `p` (0 to 1).

| Channel | Spline keyframes (Time→Value) | Spring (freq Hz, damping ratio) | CSS output |
|---|---|---|---|
| Scale (word) | 0→0.95, 0.7→1.04, 1→1 (`:50-54`) | f=0.88, ζ=0.64 (`:126-127`) | `scale: <v>` |
| Y offset (word) | 0→+0.01, 0.9→−1/60, 1→0, × `--DefaultLyricsSize` (`:68-72`) | f=1.45, ζ=0.52 (Spring renderer, `:116,125`) | `transform: translate3d(0, calc(var(--DefaultLyricsSize) * v), 0)` (`:1604-1610`) |
| Glow (word) | 0→0, 0.15→1, 0.6→1, 1→0 (`:74-79`) | f=1.18, ζ=0.56 (`:128-129`) | `--text-shadow-blur-radius: 4+2g px`, `--text-shadow-opacity: min(35g,100)%` (`:1617-1629`) |
| Gradient sweep | Active: `-20 + 120p` %. NotSung: −20 %. Sung: 100 % (`:1555-1569`) | none (direct) | `--gradient-position` |

* States come from `getElementState(pos, start, end)`. NotSung uses spline(0) targets and Sung uses spline(1) targets (`:1546-1570`).
* Spring solver: `upstream:src/modules/Spring.ts`. It is a port of **Fraktality/spr (MIT)**: an analytic critically-damped, underdamped or overdamped step, where frequency in Hz becomes ×2π rad/s. The sleep threshold is offset² < (1/3840)² and v² < 1e-4.
* The CSS fill (`upstream:src/css/Lyrics/Mixed.css`):
  * Words and lines use `-webkit-text-fill-color: transparent; background-clip: text; font-weight: 700` (`:51-58`).
  * Gradient variables: `--gradient-color:255`, `--gradient-alpha:0.85`, `--gradient-alpha-end:0.5`, `--gradient-degrees:90deg` (words) (`:78-87`).
  * The active line, word or letter is painted with `linear-gradient(var(--gradient-degrees), rgba(255,255,255,α) pos, rgba(255,255,255,α_end) calc(pos + 20% + offset))` (`:112-121`).
  * The glow on active words is `text-shadow: 0 0 var(--text-shadow-blur-radius) rgba(255,255,255,var(--text-shadow-opacity))` (`:384-388`).
  * The resting scale of every word is 0.95 (`Animator/Shared.ts:1-2`).

### 1.3 Letter-level emphasis (held words)

* **Spring renderer.** Any word lasting **≥ 1000 ms** is split into letters (`Applyer/Utils/IsLetterCapable.ts:4-8`). Each letter runs its own springs:
  * Scale spline 0→0.95, 0.7→**1.175**, 1→1 (`LyricsAnimator.ts:56-60`), at f=0.88 and ζ=0.8.
  * Y offset 0→+0.01, 0.9→−1/56, 1→0, applied ×2 (`:94-98,1929-1935`), at f=1.45 and ζ=0.75 (`:118-119,234-248`).
  * Glow at f=1.18 and ζ=0.56. Its blur is `4 + 8g` px and its opacity `80g` % (`:43-48`).
  * Only the current letter sweeps, using `-20 + 120·easeSinOut(letterProgress)` (`:1880-1895`).
  * Letter timing ends 250 ms early (`Applyer/Utils/Emphasize.ts:8-11`). Right-to-left text is never split.
* **Bloom renderer.** Only words of **2 to 7 letters held ≥ 1 s** are split. Background vocals are never split (`IsLetterCapable.ts:10-24`). The swell is driven by a "flame" (`LyricsAnimator.ts:275-420`):
  * Scale gain is 0.14 at full strength. Strength runs from 0 at 1000 ms to full at 2000 ms.
  * Letters set off `min(0.4·dur/n, 400 ms)` apart. Each swells for `2·dur/n`, then eases back. Each phase is capped at 3000 ms.
  * Easing is `cubic-bezier(0.25,0.1,0.25,1)`. Glow is white at alpha ≤ 0.5 with blur `0.17em + 1px`.
  * Each letter is pushed sideways away from the word's middle by half its growth (`:396-418`).
  * The lift is a stiff spring: ω=5 rad/s, ζ=0.93, height 0.0588 em (`:294-299,311-320`).
  * Letter tone runs from unlit 0.18 to lit 0.94 (`:726-731`).

### 1.4 Bloom renderer specifics

* The fill is one soft edge travelling along the whole line rather than once per word ("line sweep", `:472-534`).
  * The fade width is `0.882em` (`Mixed.css:133-152`). It is drawn on a background image of `calc(200% + fade)` that is slid with `background-position: calc((100% − pos)/1.5)`.
  * Position runs from −50 % to 100 %. Alpha is 1 and alpha-end 0.3; on the active non-background line, alpha-end is 0.4 (`:96-102,154-167`).
  * A row's leftover words light up in a 500 ms rush (`RushMs`).
* Words lift on a critically damped spring and stay up. No scale, no glow (`:1070-1098`).
* Line opacities: NotSung 0.45 and Sung 0.35 (`Mixed.css:281-284`).
* Line spacing is `0.8em` (`LyricsVirtualizer.ts:80`). The scroll is a cascading ripple:
  * Each row lets go 42 ms after the row above it, and the steps shrink ×0.9 below the active line.
  * Rows spring home at 2.1 Hz.
  * A jump bigger than 70 % of the viewport is a jump, not a ripple (`LyricsVirtualizer.ts:85-95`).
  * Moves without the ripple use the curve `cubic-bezier(0.4,0.1,0,1)` (`:102`).

### 1.5 Line-synced and static lyrics

* Line type uses a whole-line gradient: `--gradient-position = p·100%` with `--gradient-degrees: 180deg`, so it fills top to bottom (`Mixed.css:274`). A glow spring runs at f=1, ζ=0.5 with spline 0→0, 0.5→1, 1→0. Blur is `4 + 8g` px and opacity `50g` % (`LyricsAnimator.ts:1170-1200,2643-2680`).
* Static lyrics: `.line.static` sets gradient alpha 1/1 (`Mixed.css:603-608`), with optional auto-scroll ("Auto-scroll Unsynced Lyrics", `stores.ts:236`, `Scrolling/StaticPace.ts`).

### 1.6 Line states, opacity and blur of inactive lines

* Line opacity variables (`Mixed.css:261-279`):
  * `--Vocal-NotSung-opacity: 0.51`, `--Vocal-Active-opacity: 1`, `--Vocal-Sung-opacity: 0.497`, `--Vocal-Hover-opacity: 1`.
  * `line-height: 1.1818`. The block gradient alpha-end is 0.35.
  * Opacity transitions as `opacity 0.2s cubic-bezier(0.61, 1, 0.88, 1)` (`:47`).
* **Blur.** It is done with `text-shadow` rather than `filter`. The fill is transparent, so the shadow *is* the visible text:
  * NotSung: `text-shadow: 0 0 var(--BlurAmount) rgba(255,255,255,α_end)`. Sung: the same with `α` (`Mixed.css:232-254`).
  * `--BlurAmount` for line *i* is `min(1.25·|i − active|, 1.25·5.465 ≈ 6.83) px`. The active line and the active state get 0 (`Animator/Shared.ts:5`, `LyricsAnimator.ts:1329-1362`).
  * It is recomputed only when the active line changes (`:1477-1480`).
  * While the user scrolls, `.HideLineBlur` forces 0 px (`Mixed.css:16-18`, `Scrolling/ScrollToActiveLine.ts:318-323`).
* Hover: a sung or not-yet-sung line goes to opacity 1 (`Mixed.css:439-446`). An optional soft box appears behind the line ("Highlight on Hover", `Mixed.css:1316-1340`).
* "Fade Away Previous Lines" (minimal mode) hides sung lines in Fullscreen and Cinema. Lines animate `scale 0.4s ease-in-out, opacity 0.4s linear` (`Mixed.css:868-900`).

### 1.7 Background vocals

* Rendered as a separate `.line.bg-line` under the lead line, at **0.75 × the lyrics size** and weight 600 (`Mixed.css:980-987`).
* Gradient alpha 0.6 and alpha-end 0.3 (`:390-394`). Margins `-1cqw 0 1cqw` (`:551-553`). The gap between a line and its background line is 0.2 cqw, versus 1 cqw between lines (`LyricsVirtualizer.ts:19-20`).
* Background vocals have their own timing and sweep. On the Line type, they are appended to the text in parentheses.

### 1.8 Duets (opposite-aligned singers)

* `.line.OppositeAligned { justify-content: flex-end; text-align: end; column-gap: .32ch }` (`Mixed.css:396-412`). Transform origin is right center.
* When the song has duet lines, "Duet Line Padding" adds an inset of `--DuetLineInset: 15cqw` on the far side of each singer. Without duets, lines get `padding-right: 5cqw` (`Mixed.css:756-806`).
* Right-to-left lines mirror this behaviour (`:286-300,780-806`). The credits can follow the last singer's side ("Credits Follow the Last Singer").

### 1.9 Interludes (the "•••" dots)

* An interlude line (`.musical-line`) is inserted when the first line starts at **≥ 3 s**, or when the gap between lines is **≥ 3 s** (5 s in minimal mode) (`lyrics.ts:12`, `Applyer/Synced/Line.ts:97,209,228`, `Syllable.ts:233,338`).
* An inactive interlude collapses to zero height. The active one restores its height (`Mixed.css:808-866`).
* Dots are 1.3 × the lyrics size, `scale: 0.75` and resting opacity 0.35, with a gap of `clamp(.005rem, 1.7cqw, .18rem)` (`:555-590`).
* **Spring dots** (`LyricsAnimator.ts:131-166,2560-2640`). Each dot has its own progress window:
  * Scale spline 0→0.75, 0.7→1.05, 1→1 (f=0.7, ζ=0.6).
  * Y offset 0→0, 0.9→−0.12 em, 1→0 (f=1.25, ζ=0.4).
  * Glow 0→0, 0.6→1, 1→1 (f=1, ζ=0.5).
  * Opacity 0.35 → 1 at 0.6 (f=1, ζ=0.5).
* **Bloom dots** (`:958-1048`):
  * Each dot fades in over 750 ms with a 50 ms stagger and fills with `cubic-bezier(0,.25,1,.58)` from 0.18 to 0.94.
  * The group "breathes" ±20 % with a period of at least 4 s, eased by `cubic-bezier(.5,.02,.42,.98)`.
  * On exit, it swells for 750 ms, then shrinks to 0.5 and fades over 250 ms with `cubic-bezier(.25,0,1,.2)`. It ends 500 ms before the next line (`preHiddenDotLineMs`, `lyrics.ts:362`).
* The collapse animates `scale 0.4s` with a custom `linear(...)` overshoot easing (`Mixed.css:833-835`).

### 1.10 Dynamic background

* Styles: `dynamic | artist | cover | color | none` (`stores.ts:149-151`). There is an "Image Blur" slider (`backgroundBlur`) and an "Animated Background" toggle.
* **dynamic**: **Kawarp**, npm `@kawarp/core@1.3.1`, **MIT**, from `github.com/better-lyrics/kawarp`. It is a WebGL renderer that applies domain warping and Kawase blur to the cover art.
  * Options: `warpIntensity 1, blurPasses 8, animationSpeed 0.1, saturation 1.5, dithering 0.008, transitionDuration 500, tintIntensity 0, scale 1` (`components/DynamicBG/dynamicBackground.ts:25-35`).
  * Paused speed is 0.1. It respects `prefers-reduced-motion`.
  * An optional music-reactive clock (`BackgroundMotion.ts`, `audioAnalysis.ts`) changes speed with Spotify's audio analysis. Juniper has no equivalent data source.
* **cover / artist**: a static image with `filter: brightness(.55) contrast(1.05) saturate(1.7) blur(var(--BackgroundImageBlur))` and `scale: 1.25`. Images cross-fade in and out with 850 ms `cubic-bezier(.66,0,.34,1)` and settle from scale 1.035 (`css/DynamicBG/spicy-dynamic-bg.css:147-224`).
* **color**: a palette gradient that transitions between songs (`dynamicBackground.ts:793-820`).
* Extras that Juniper either cannot use or that need care:
  * Spotify Canvas video (`CanvasVideo.ts`, `CanvasImmersive.ts`).
  * Apple "motion artwork" fetched through **Spicy's own `artworkapi.spicylyrics.org`** (`MotionArtworkSource.ts:10`). Juniper should fetch Apple's motion artwork directly from the catalog instead.
  * Seasonal snow (`Seasonal/`).

### 1.11 Fullscreen, Cinema View and Compact mode

* Fullscreen uses `document.documentElement.requestFullscreen()`. Cinema View is the same layout without OS fullscreen (`components/Utils/Fullscreen.ts:330-390`).
* Controls fade on mouse idle through springs: opacity goal 0.65 and artwork brightness goal 0.78, each on `Spring(0, 2 Hz, ζ 2)`. A dock lift runs on `Spring(0, 2.5, 1)` (`:32-35,146-180`).
* Compact mode moves the "NowBar" (cover, title and controls) to the side. It turns on automatically when the width is ≤ `70.812rem` in fullscreen, or can be forced (`components/Utils/CompactMode.ts`, `Pages/PageView.ts:437-452`). There is also a portrait-fullscreen layout (`css/PortraitFullscreen.css`).
* Also present: a Now Playing sidebar lyrics card (`NPVLyrics.ts`), a popup or PiP window (`PopupLyrics.ts`), queue and next-up views, and a release-year label.

### 1.12 Romanization and translation

* Script detection uses `franc-all` together with regexes (`Lyrics/ProcessLyrics.ts:27-107`). Priority order: Japanese, Chinese, Korean, Cyrillic, Greek.
  * **Japanese**: kuromoji (IPADIC) for kanji readings, then kuroshiro `kanaToRomaji(…,"hepburn")` (`RomanizeJapaneseLine.ts`), plus a legacy path.
  * **Chinese**: `pinyin@4` (lazy-loaded).
  * **Korean**: a built-in Revised Romanization (`RomanizeKorean.ts`).
  * **Cyrillic**: `cyrillic-romanization`. It covers be, bg, kk, ky, mk, mn, ru, sr, tg and uk, with Ukrainian-specific letters (`ProcessLyrics.ts:39,77-95`).
  * **Greek**: a GreekRomanization package.
* Romanization prefers the source's own transliteration (TTML or API `TransliteratedText`). It is shown either in place of the line or as a smaller row under the line, with its own sweep ("Romanization: Replace the line / Under each line", `Applyer/Utils/RomanizedRow.ts`). It is toggled per page.
* **Translation is not rendered by Spicy Lyrics itself.** The TTML parser keeps `TranslatedText`, but only the separate "Spicy Lyric Translator" extension renders translations (`LyricsAnimator.ts:861-865`). Juniper's Apple-translation row is therefore *ahead* of upstream.

### 1.13 Seek on click, scrolling and timing

* Click a line to seek to its start minus **300 ms** ("Seek Fade-in Compensation", which counters Spotify's audio fade-in) (`lyrics.ts:251-259`).
* Auto-scroll:
  * Manual scroll pauses following for **750 ms** (`USER_SCROLL_COOLDOWN`) and turns off blur while scrolling.
  * A "scroll to active" button appears when you are away from the active line (`ScrollToActiveLine.ts:49,312-333,540-552`, `css/Lyrics/ScrollToActive.css`).
  * Optional "Smooth Scrolling" uses a spring (f=1, ζ=1). Optional "Early Scroll" starts 250 ms ahead (`stores.ts:246-249`, `LyricsVirtualizer.ts:36-45`).
  * When an interlude collapses, rows glide 500 ms with `cubic-bezier(.22,1,.36,1)` (`:68-70`).
* Playback offset can be set for all songs or per song (`PlaybackSection.tsx`, `utils/songOffsets.ts`).
* The list is virtualized with an overscan of 5 (`LyricsVirtualizer.ts:54`).

### 1.14 Credits and attribution in the extension

* "Written by <songwriters>", "Provided by <Apple Music | Spicy Lyrics | …>", and a community uploader and maker line (`Applyer/Credits/ApplyLyricsCredits.ts:29`, `ApplyProvider.ts:5-34`, `ApplyIsByCommunity.tsx`).
* "Pinned Credits" can be off, no writers, or full.

### 1.15 Complete settings list (upstream)

Sources: `SettingsPanel/*Section.tsx` and `utils/stores.ts:150-258`.

| Section | Settings |
|---|---|
| Lyrics | Lyrics Size (60–200 %, step 5); Renderer Visual Style (Spring/Bloom); Fade Away Previous Lines; Join Split Words (off/all/steady/held); Keep Syllable Pace; Romanization (replace/under line); Highlight on Hover; Duet Line Padding; Credits Follow the Last Singer; Pinned Credits (off/noWriters/full) |
| Appearance | Use System Font (otherwise the bundled "SpicyLyrics" font); Limit Frame Rate plus FPS |
| Background | Background (dynamic/artist/cover/color/none); Image Blur; Animated Background; NPV sidebar dynamic background |
| Playback | Playback Offset (all songs / this song); Seek Fade-in Compensation; Smooth Scrolling; Early Scroll plus time; Auto-scroll Unsynced Lyrics; Scroll-to-active button |
| Interface | View Controls Position; Timeline Outside Media Box; Release Year; Lock Media Box in Compact; No Lyrics Notice; Show Queue When No Lyrics; Volume Slider; Motion Artwork (plus background, canvas priority, on stage); NPV Lyrics Card; Hide Card When No Lyrics; Popup Lyrics; Hide Spotify's Lyrics Button |
| Advanced | Clear Song Cache; Clear Stored Lyrics; Reset Song's Lyrics; Developer Mode; TTML Maker/Upload mode (local TTML database, `utils/Lyrics/manager/`) |

---

## 2. Data sources and APIs

### 2.1 The extension's private backend (NOT usable by Juniper)

* Endpoint: `POST https://api.spicylyrics.org/query` (`upstream:src/components/Global/Defaults.ts:6`, `utils/API/Query.ts:131-146`).
* Headers: `X-mode: 2`, `Content-Type: application/json`, `SpicyLyrics-Version: <ext version>`, and **`SpicyLyrics-WebAuth: Bearer <Spotify access token>`**, plus client-check headers.
* Body: `{"queries":[{"operation":"lyrics","variables":{"id":"<spotify track id>","auth":"SpicyLyrics-WebAuth"}}],"client":{"version":"…"}}` (`utils/Lyrics/fetchLyrics.ts:458-486`). The fork is identical: `gn:spicy-lyrics/src/utils/Lyrics/fetchLyrics.ts:186-202`.
* The token is the Spotify desktop client's own session token, from `sp://oauth/v2/token` (`gn:spicy-lyrics/src/components/Global/Platform.ts:34-53`). A 401 triggers a token refresh and one retry.
* The response is packed with a custom `SLObjPack` (`utils/objpack.ts`). The server can answer 503 with "queued", and the client retries (`LyricsQueueRetry.ts`). A circuit breaker handles 429 and 5xx (`API/CircuitBreaker.ts`).
* Other edge endpoints: `/bp/init` (token), `/bp/svc?selector=…`, `/bp/processors/intake` (`utils/API/EdgeService.ts:4-6`).
* **Terms** (`upstream:docs/terms.md:28,35`):
  * "only official Spicy Lyrics builds may use them, unless we've given you written permission".
  * You may not "use the servers behind the extension from another app, a fork or a modified build without permission (**other apps can use our developer API instead**)".
* Verdict: it needs a Spotify id and a Spotify token, and it is contractually off-limits. **Do not use it.**

### 2.2 The public developer API (usable with a key)

Docs: https://developers.spicylyrics.org/llms-full.txt (Getting started, Finding tracks, Sync sources, Attribution, Keys, Reference).

**Get Lyrics**: `GET https://api.spicylyrics.org/v1/lyrics/{id}`

* `{id}` is one of:
  * a Spotify track id (22 base62 characters)
  * an **ISRC** (12 characters)
  * an **Apple Music track id** (digits; the `i=` value of a song URL)

  The API works out which kind was sent.
* `Authorization: Bearer <key>`. Two kinds of key:
  * `sl_sk_…` secret key: one limit per application, no per-viewer limit.
  * `sl_pk_…` publishable key: an origin allowlist plus a **per-viewer IP limit**. It has an opt-in "**No origin header** … For Spicetify and native clients only" mode.
* Keyless: `401 {"Body":{"error":"missing_authorization","message":"Send your key as \`Authorization: Bearer <key>\`."},"Status":401,"Type":"object"}`. I verified this with one live request (2026-12-02 23:10 UTC, host region `eu.sk.kosice`).
* Rate limits:
  * The numbers are not published. Per the ToS §9, they are shown in the dashboard and can change.
  * Every response carries `RateLimit-Limit`, `RateLimit-Remaining` and `RateLimit-Reset` (seconds).
  * `429` comes with `Retry-After`. So does `503`, which means "temporarily unable" (key verification, upstream credentials, id lookup, or a saturated parser).
* Error codes:
  * Server side: `missing_authorization, malformed_authorization, origin_not_allowed, missing_scope, rate_limited, invalid_track_id, invalid_request, not_found, track_not_found, lyrics_not_found, verification_unavailable, server_busy, internal_error, upstream_unavailable, upstream_rate_limited, upstream_error`.
  * Key verification: `key_not_found, key_malformed, key_revoked, key_disabled_by_admin, application_paused, application_suspended, user_suspended, application_deleted, origins_not_configured`.
  * `404` is either `lyrics_not_found` or `track_not_found` (the ISRC or Apple id could not be linked).
* Source hierarchy: community sync first (`spicy_lyrics`), then Apple Music, then Spotify. Word-level beats line-level across the commercial sources. You cannot pick the source.
* Response envelope (from the docs, abbreviated):

```jsonc
{
  "Body": {
    "Type": "Syllable",                  // "Syllable" | "Line" | "Static"
    "source": "spicy_lyrics",            // "spicy_lyrics" | "apple_music" | "spotify" | "unknown"
    "id": "1QV6tiMFM6fSOKOGLMHYYg",      // always the Spotify id
    "ids": { "spotify": "…", "isrc": "USUM70824409", "apple_music": "713369399", "tidal": "…", "youtube": "…" },
    "SongWriters": ["…"],
    "StartTime": 7.357, "EndTime": 234.731,   // seconds
    "HasTransliterations": true, "HasTranslations": true,   // present only when true
    "UploadAttribution": {               // ONLY when source == "spicy_lyrics"
      "Uploader": { "id": "…", "username": "spikerko", "url": "https://spicylyrics.org/uid/…", "avatar": "…" },
      "Maker":    { "id": "…", "username": "gc",       "url": "https://spicylyrics.org/uid/…" }   // may be absent
    },
    "Content": [                         // Syllable type
      { "Type": "Vocal", "OppositeAligned": false,
        "Lead": { "StartTime": 7.357, "EndTime": 9.1, "TranslatedText": "…", "TransliteratedText": "…",
                  "Syllables": [ { "Text": "Hel", "StartTime": 7.357, "EndTime": 7.6, "IsPartOfWord": true,
                                   "TransliteratedText": "…", "TransliteratedIsPartOfWord": false } ] },
        "Background": [ { "StartTime": …, "EndTime": …, "Syllables": [ … ] } ] }
    ]
    // Line type:   "Content": [ { "Type":"Vocal","OppositeAligned":false,"Text":"…","StartTime":…,"EndTime":…,"TranslatedText"?,"TransliteratedText"? } ]
    // Static type: "Lines":   [ { "Text":"…","TranslatedText"?,"TransliteratedText"? } ]
  },
  "Status": 200,
  "Type": "object"
}
```

**Search Tracks**: `GET /v1/tracks/search?title=&artist=&album=&duration=` (or `q=`)

* Returns `results[]` with `id` (Spotify), `ids`, `title`, `artists`, `album`, `duration`, `explicit`, `artwork`, `tier` and `variants`.
* `tier` is one of `exact | likely | version | other_artist | related`. Take a result automatically only when it is `exact`.
* Each search costs one request.

**Is it usable from Juniper?** Yes. `Track.id` is the Apple catalog id whenever `Track::playable()` is true (`juniper:src/model.rs:35-37`), so we can call `/v1/lyrics/{track.id}` directly. The ISRC is optional. Juniper's `Track` has no `isrc` field today, but the Apple catalog `songs` resource exposes `attributes.isrc` if we want a second id. The docs warn that an Apple id or ISRC "links to one release … a Spotify id can find a community sync that the others do not". The `/v1/tracks/search` round trip could recover that, but costs an extra request.

**Developer terms that bind the implementation** (https://developers.spicylyrics.org/terms, updated 2026-11-05):

* §3: one account per person. **Do not share a key.** Every response carries an invisible mark that identifies the key.
  * Secret keys belong "on a server you control". **Never ship one** in a client handed to users.
  * "If your app runs on other people's devices and each of them needs a key, submit it as an **app template** (§12) rather than asking them to create applications of their own."
* §4: showing lyrics to your own users is fine.
* §5:
  * No redistribution, and **no downloader**. No export to LRC, SRT, TTML or JSON, and no "copy raw response".
  * No bulk scraping or prefetching of the catalogue.
  * Do not work around limits, and do not use the signed-out demo instead of a key.
  * Do not remove attribution.
  * **Do not use the Spicy Lyrics name or branding** in the app's name, icon or store listing, or in a way that suggests endorsement. A port must "say plainly that it is unofficial".
* §6 attribution:
  * **Always name the provider.** When `source == spicy_lyrics`, also credit and link the Uploader, and the Maker if present.
  * The credit must sit *with the lyrics*. It may be the last item in the scroll. It must not be behind a tooltip or on another page.
  * If `source` is unknown, say "unknown".
* §7: you may cache, but **anything stored must be refetched or discarded within 30 days**. A persistent mirror is forbidden.
* §8: no rights in the lyrics text. Community sync data comes under a revocable, limited licence, conditional on §§5–7.
* §9: free, no SLA, and limits can change at any time.

### 2.3 Juniper's current sources (for comparison)

* **Apple Music TTML.**
  * `Catalog::lyric_document` calls `GET /v1/catalog/{store}/songs/{id}/syllable-lyrics`, then `…/lyrics`, on the media catalog host with `extend=ttmlLocalizations`. It adds `l=ru-*` when the store supports it (`juniper:src/catalog.rs:516-537`).
  * `apple_lyrics` tries syllable first, then line, with a 3 s timeout each (`juniper:src/lyrics.rs:140-152`).
  * This is the user's own Apple Music session, so there are no third-party terms beyond Apple's.
* **LRCLIB** (keyless, open). `get-cached` with title, artist, album and duration, then `search` by title plus localized aliases from the catalog, ranked by match, album and duration (`juniper:src/lyrics.rs:66-138,154-195`). It parses enhanced LRC word times (`:267-320`).
* Cache: an in-memory LRU of 24 entries keyed by `(track.id, store)` (`juniper:src/desktop/player.rs:200,500-514`). Nothing is stored on disk.

---

## 3. Licensing

* **Spicy Lyrics code (both repos): GNU AGPL-3.0** (`upstream:LICENSE`, `gn:spicy-lyrics/LICENSE`). The extension ToS also says "The extension's code is open source under the GNU AGPL v3 … that licence decides what you can do with the code" (`upstream:docs/terms.md:26`).
  * Porting CSS rules, animator logic or the TTML parser is a derivative work. The ported files, and the work they are combined into, must be distributed under AGPL-3.0-compatible terms, with Corresponding Source offered (§6). Keep the copyright and licence notices (§5).
  * The desktop app is not offered over a network, so the AGPL §13 network clause does not apply.
  * Juniper already ships `assets/third-party/spicy-lyrics/LICENSE` and a header in `src/desktop/spicy-lyrics.css:1-3`. `SOURCES.md` lists the adaptation.
  * **But the Juniper repo has no top-level LICENSE**, and `Cargo.toml` has no `license` field. An AGPL-derived file inside an otherwise unlicensed binary is a compliance gap. The project owner should either license Juniper as AGPL-3.0 (or GPL-3.0-or-later plus AGPL for these parts) or keep the Spicy-derived code to a clean-room reimplementation.
  * `SOURCES.md` still says the sweep is adapted in `src/desktop/lyrics-timing.js`, which `lyric_sync.rs` replaced (`juniper:src/desktop/lyric_sync.rs:1-2,63`). Update it, and bump it to the upstream revision if more code is ported.
* **Re-implementable without AGPL:**
  * The **spring** maths is a port of Fraktality/spr (**MIT**, per `upstream:src/modules/Spring.ts:1`). Port it from spr directly.
  * **Kawarp** is **MIT** (`@kawarp/core` 1.3.1, github.com/better-lyrics/kawarp). It can be bundled as-is in the WebView build.
  * The numeric tuning constants (spline keyframes, spring frequencies, opacities) are arguably unprotectable facts. Re-expressing them in our own Rust and CSS is the lowest-risk route. Still, credit Spicy Lyrics as the reference in `SOURCES.md`.
* **Branding.** The developer ToS §5 forbids using "Spicy Lyrics" in a way that implies endorsement. A "this is an unofficial port" statement is required. Juniper's style picker labels the preset "Spicy Lyrics" and links to the fork (`juniper:src/desktop/preferences.rs:248`), and the popover is titled "Настройки Spicy Lyrics" ("Spicy Lyrics settings", `pages.rs:1342`).
  * If we use the developer API, rename the preset to something like "Spicy-style (неофициальный порт)" ("Spicy-style (unofficial port)"), or add "неофициальная адаптация" ("unofficial adaptation") next to the name.
  * "Lyrics from Spicy Lyrics" is allowed as an *attribution*.

---

## 4. Juniper's current implementation (what exists)

* **Model** (`juniper:src/lyrics.rs:9-32`):
  * `Lyrics::{Timed(Vec<Line>), Plain(String), Instrumental}`.
  * `Line { time, end, text, words: Vec<Word>, background: Vec<Word>, romanized, translated }` and `Word { time, end, text }`.
  * There is no source or attribution, no songwriters, no agent or opposite flag, no part-of-word flag, and only one background group.
* **TTML** (`juniper:src/lyrics/ttml.rs`):
  * Reads `<p begin end itunes:key>`, nested `<span begin end>`, `ttm:role="x-bg"`, `<br/>`, and `<translation>` / `<transliteration>` `<text for=…>` (`:60-154`).
  * Merges a localized document (`:156-167`).
  * Falls back to `romanize_russian` (Russian only) when there is no transliteration (`:175`, `lyrics.rs:234-253`).
  * **Ignores `ttm:agent`** (no duets), `iTunesMetadata/songwriters`, per-syllable transliterations and inline `x-roman`.
* **Sync** (`juniper:src/desktop/lyric_sync.rs`):
  * A 16 ms position sampler while playing and 200 ms while paused (`:20-23,124-143`).
  * `Cursor` gives started and singing (`:28-47`). Line states are past, near and active (`:42-46`).
  * The active line's words re-render every frame with `data-word=waiting|singing|sung` and `--word-progress = -20 + 120p %` (`:57-67,242-257`).
  * Clicking a line seeks to `line.time − offset` (`:200,207`).
  * The active line is centred with `scrollIntoView`, smooth when animations are on. Wheel input pauses following for **4.5 s** (`:24-25,168-188`).
  * The line for an empty LRC entry renders a static "• • •" (`:192-198`).
  * Background, romanization and translation appear as secondary spans inside the same button (`:215-229`).
* **CSS** (`juniper:src/desktop/spicy-lyrics.css:1-71`):
  * A mask fade at the top and bottom edges (64 px).
  * Inactive line colours `#a7afc08c` and far lines `#a7afc059`. The active line is white with a `0 0 14px rgba(255,255,255,.4)` glow.
  * The singing word uses a 90° gradient `#fff` to `#a7afc07a` over a 20 % band, plus `drop-shadow(0 0 3px)`. A sung word is white with a 12 px glow.
  * Secondary rows are 0.55 em. Background vocals use opacity 0.73.
  * "Simple" removes the glow.
  * The artwork background is a single `radial-gradient` of `--cover-tone` (`:62-64`, with `--cover-tone` from `src/desktop/mod.rs:238`).
* **Views:**
  * `LyricsPanel`, the side panel (`juniper:src/desktop/pages.rs:1298-1383`).
  * `LyricsStage`, the cover-plus-lyrics "stage", similar to Cinema View (`:1273-1295`). `f` toggles window fullscreen (`controls.rs:821`).
* **Settings:**
  * `Extensions.lyrics_style` (Plain/Beautiful/Spicy) and `SpicyLyricsSettings { simple, minimal, romanization (default on), translation, artwork_background }` (`juniper:src/model.rs:286-367`). The UI is `SpicyOptions` (`juniper:src/desktop/preferences.rs:208-221`).
  * The general `lyrics_follow`, `lyrics_size` (16–36 px) and global `lyrics_offset_ms` (±5000) are in `model.rs:391-434,493-494`.
* **Renderer caveat.** The default `dioxus-ui` (WebView2) build supports everything Spicy uses, including `background-clip:text`, `@property`, `text-shadow`, `mask-image`, `linear()` easing, container units and WebGL. The experimental `blitz-ui` build does **not** paint `background-clip:text`, `text-shadow`, `filter`, `mask-image` or `@property` (`juniper:docs/migration/blitz-audit.md:311-332`). There, a faithful port would need a custom paint path, so treat Blitz as out of scope for this work.

---

## 5. Gap table

Legend: ✅ present · ◐ partial · ✗ missing. Effort: **S** < ½ day, **M** 1–3 days, **L** > 3 days.

| # | Spicy feature | Juniper | What to implement, and where | Effort |
|---|---|---|---|---|
| 1 | Syllable sweep (−20→100 %, 20 % band, 90°) | ◐ (`lyric_sync.rs:57-67`, CSS `:30-47`) | Already matches the maths. Switch the CSS to Spicy's model: transparent fill plus `background-clip:text`, alpha 0.85 → 0.5 band, `--gradient-offset`, set per word with `@property --gradient-position`. | S |
| 2 | Per-word **springs**: scale 0.95→1.04→1, lift +0.01→−1/60 em, glow 0→1→1→0 | ✗ | New `src/desktop/spring.rs` (port of MIT spr: `Spring { p, v, g, f, d }::step(dt)`) and `spline.rs` (natural cubic spline, 3–4 knots). Keep the springs per word in `SungWords` (`lyric_sync.rs:244`) in a `use_signal<Vec<WordSprings>>`, stepped with the real dt from the 16 ms sampler. Emit inline `scale`, `transform: translate3d(0, calc(var(--lyric-size)*y),0)`, `--text-shadow-blur-radius: 4+2g px` and `--text-shadow-opacity: min(35g,100)%`. Words of the just-finished line must keep stepping until settled, which means a "settling" set rather than switching to `static_words` straight away. | M |
| 3 | **Letter-level emphasis** for words ≥ 1 s (Spring: scale 1.175, lift ×2 −1/56, glow blur 4+8g, opacity 80g; Bloom: flame) | ✗ | When building lines, split eligible words into letters with evenly divided times, ending 250 ms early in Spring. Add `Word.letters: Option<Vec<Letter>>` in `lyrics.rs` or compute it at render time. Render `span.lyric-letter` with its own springs, and use `easeSinOut` on the active letter's sweep. Skip RTL text. | M |
| 4 | Inactive-line **blur by distance** (1.25 px × distance, max ≈ 6.83 px) via text-shadow; off while scrolling | ✗ | `LyricLine` already knows `Cursor`. Set `--blur: {min(1.25*|i-active|, 6.83)}px` per line, but only when the active index changes, since the memo already re-renders only on state changes. CSS: `.lyric-line { color: transparent; text-shadow: 0 0 var(--blur) rgba(255,255,255,α) }`. On wheel input, set `data-scrolling` on `.lyric-text` to force 0 px. | S |
| 5 | Line opacity states (NotSung 0.51, Sung 0.497, Active 1, hover 1; transition 0.2 s `cubic-bezier(.61,1,.88,1)`) | ◐ (colours, not opacity) | Replace the colour rules in `spicy-lyrics.css:18-28` with opacity variables. Keep `data-near` as an extra dimming step or drop it. | S |
| 6 | **Duets** / OppositeAligned (+15 cqw inset, end-aligned) | ✗ | `ttml.rs`: read `ttm:agent` on `<p>` (and `<div>` / `<body>` fallback), plus the head `<ttm:agent xml:id>`. Treat `v2` / `v2000` as opposite. Add `Line.opposite: bool`. CSS `.lyric-line[data-opposite=true] { text-align:end; justify-content:flex-end }`, plus inset padding when any opposite line exists (`data-duet` on `.lyric-text`). Map the Spicy API `OppositeAligned` too. | S–M |
| 7 | **Background vocals** as their own line (0.75 ×, weight 600, α 0.6/0.3, own sweep, multiple groups) | ◐ (inline span, opacity 0.73) | Make `Line.background: Vec<Vec<Word>>` so several groups are possible. In `LyricLine`, render a sibling `div.lyric-bg-line` after the button, not inside it, with its own `SungWords` and timing. CSS from `Mixed.css:390-394,551-553,980-987`. | S |
| 8 | **Interlude dots**: auto-inserted for an intro ≥ 3 s and for gaps ≥ 3 s (5 s minimal), collapse when inactive, animated | ◐ (static "• • •" only for empty LRC lines) | In `lyric_sync.rs`, derive virtual interlude entries from gaps; this needs `Line.end` or the next line's start. Render `.lyric-break` with three dots driven by the Spring dot table (§1.9) or the Bloom breath. Collapse with `height:0` → auto, plus a scale transition of 0.4 s. | M |
| 9 | **Dynamic background**: Kawarp WebGL (warp 1, 8 blur passes, speed 0.1, saturation 1.5) / blurred cover / colour palette / none | ◐ (radial tone gradient) | In the WebView build, bundle `@kawarp/core` (MIT) as a small JS module loaded by `dioxus::document::eval` into a `<canvas class="lyrics-bg">` inside `.lyrics-stage` / `.lyrics-panel`, fed the cover URL that `Cover` already has. Fallback with no JS: two stacked `img` layers with `filter: brightness(.55) contrast(1.05) saturate(1.7) blur(N)`, `scale 1.25`, an 850 ms cross-fade, and an optional slow `rotate` keyframe. Replace `artwork_background: bool` with `background: Dynamic \| Cover \| Color \| None` plus a `blur` slider in `model.rs`. | M |
| 10 | Credits: "Written by …", "Provided by …", community uploader/maker | ✗ | Parse `iTunesMetadata/songwriters` in `ttml.rs`. Add `LyricsMeta { source, songwriters, attribution }` next to `Lyrics` (returned from `lyrics::fetch`). Render the credits as the last item of `TimedLines` / plain text. **Required** for the Spicy API (§2.2 ToS §6). It would also be correct to credit LRCLIB and Apple. | S |
| 11 | **Spicy developer API** source (optional key) | ✗ | New `src/lyrics/spicy.rs` plus settings. See §6. | M |
| 12 | Romanization coverage: ja (kuromoji + Hepburn), zh (pinyin), ko (RR), Cyrillic (ru/uk/be/bg/kk/ky/mk/mn/sr/tg), Greek | ◐ (Apple transliterations when present plus Russian-only fallback, `lyrics.rs:216-253`) | Cheap first: Spicy API / Apple `TransliteratedText` per syllable, plus Korean RR, Ukrainian and Greek tables in `lyrics.rs`, all pure Rust (S each). Chinese via the `pinyin` crate (S–M). Japanese via `lindera` (IPADIC) plus kana→Hepburn (L, adds about 15–50 MB of dictionary; gate it behind a feature). | S→L |
| 13 | Romanization display: replace the line, or a smaller synced row under it | ◐ (always under, unsynced, 0.55 em) | Add `RomanizationDisplay { Replace, Under }` to `SpicyLyricsSettings`. In Replace mode, render `romanized` words in place of `words` when per-syllable transliteration exists; otherwise render the line text. | S |
| 14 | Translation row | ✅ (Juniper ahead; upstream needs a separate extension) | Keep. Also map Spicy API `TranslatedText`. | — |
| 15 | TTML support (agents, songwriters, x-roman / x-translation inline, per-syllable transliteration, local TTML upload/DB) | ◐ | Agents and songwriters are #6 and #10. Inline `x-roman` and `x-translation` spans and per-syllable `<transliteration>` timing go in `ttml.rs`. A local TTML import (drag a .ttml onto the panel, stored per track id) is optional. | S–M |
| 16 | Seek on click, with 300 ms fade compensation | ◐ (exact seek) | Add a `seek_fade_compensation` toggle (default **off**). Juniper's Apple core may not fade in after a seek, so measure first. | S |
| 17 | Scroll: 750 ms manual-scroll cooldown; "scroll to active" pill; early scroll 250 ms; spring smooth scroll; Bloom cascade | ◐ (4.5 s hold, native smooth `scrollIntoView`) | Shorten the hold, or make it "until the active line leaves the view". Add a floating "К текущей строке" ("To current line") button when the active line is out of view: you already have the `MountedData` for the active line. Early scroll means comparing against `position + lead`. A spring or cascade needs JS or per-row transforms (M–L; low priority). | S / M |
| 18 | Fade Away Previous Lines (minimal) with scale 0.4 s / opacity 0.4 s | ◐ (`display:none` on past lines, stage only) | Swap `display:none` for an opacity/scale transition and collapse; keep the setting. | S |
| 19 | Lyrics size 60–200 % (relative, all views) | ◐ (absolute 16–36 px) | Optional: express it as a percentage and size the stage with `clamp(1.85rem, 7cqw, 3.5rem) × scale` (Spicy `css/Lyrics/main.css:36`) using `container-type: inline-size` on `.lyric-scroll`. | S |
| 20 | Per-song offset | ✗ (global only) | Add `HashMap<track_id, i32>` in settings, surfaced in `SpicyOptions`. | S |
| 21 | Fullscreen / Cinema with auto-hiding controls; Compact mode at ≤ 70.8 rem | ◐ (`LyricsStage`, OS fullscreen via `f`) | Fade the stage controls after 3 s of mouse idle (opacity 0.65 → 0, cover brightness 0.78). Add a media query that stacks or narrows the cover column below about 1130 px. | S |
| 22 | Bloom renderer as a second style | ✗ | After #2 and #3: the line sweep with a fixed 0.882 em fade, flame letters, breath dots, opacities 0.45/0.35. Expose it as `renderer: Spring \| Bloom`. | L |
| 23 | Highlight on hover (soft box) | ✗ | CSS `::before` on `.lyric-line:hover` (`Mixed.css:1316-1340`) plus a toggle. | S |
| 24 | Join Split Words / Keep Syllable Pace | ✗ | This needs `IsPartOfWord`. Apple TTML carries it implicitly as the absence of a space between spans. Merge adjacent syllables with no whitespace into one rendered word with letter-level pacing. | M |
| 25 | FPS cap, system font vs bundled font | ◐ (fixed 16 ms) | Make `FRAME` configurable (30/60). Bundled font: optional. | S |
| 26 | Motion artwork / Canvas / popup PiP / NowBar / seasonal snow | ✗ | Out of the lyrics core. Motion artwork can come straight from the Apple catalog (`editorialVideo` on albums), **not** Spicy's `artworkapi`. | L (later) |

**Priority order:** P1 is the look plus the source; P2 is polish; P3 is optional.

1. **P1**: #4 blur, #5 opacity, #1 fill model, #7 background line, #6 duets. These are mostly CSS plus small model changes and give the biggest visual win for S–M effort.
2. **P1**: #2 word springs, #3 letter emphasis. This is the "Spicy feel".
3. **P1**: #10 credits and #11 the Spicy API with an optional key. Credits are a hard prerequisite for #11.
4. **P1**: #8 interlude dots, #9 Kawarp/cover background.
5. **P2**: #17 scroll pill and cooldown, #13 romanization display, #12 cheap romanizers (ko, uk, el, zh), #18, #19, #20, #21, #23, #16.
6. **P3**: #22 Bloom, #24 join split words, #12 Japanese morphological romanization, #15 TTML upload, #26.

---

## 6. Design: optional "Spicy Lyrics API key" plus keyless fallback

### 6.1 Fallback order (what the evidence supports)

```
No key  (default):  Apple Music TTML (syllable → line)  →  LRCLIB (get-cached → search + catalog aliases)        [unchanged]
With key:           ┌ Apple Music TTML (syllable → line) ┐  run in parallel, 3 s / 4 s timeouts
                    └ Spicy API  GET /v1/lyrics/{apple id}┘
                    pick:  1. Spicy if source == "spicy_lyrics" (community sync)        ← the reason to use the key
                           2. else Apple TTML if Syllable  (richer: our own localizations, agents, l=ru)
                           3. else best of {Spicy (apple_music|spotify), Apple TTML} by precision Syllable > Line > Static
                    →  LRCLIB  (as today)
```

Why:

* There is no keyless Spicy route. The private `/query` endpoint needs a Spotify session token and is forbidden for third-party apps, and the demo cannot stand in for a key (§2).
* Apple TTML is already first-party for our users, and its `ttmlLocalizations` give Russian translations and transliterations that Spicy's Apple-sourced copy may not have. Asking Spicy for `source: apple_music` lyrics we can already fetch ourselves wastes rate limit.
* The parallel request costs one Spicy call per track change. That is acceptable, and it avoids adding Spicy's latency on top of Apple's.
* To save quota, add the option "Только синхронизации сообщества" ("Community syncs only"), default **on**. With it, Spicy is called but its answer is used only for `spicy_lyrics`. A variant with lower traffic: call Spicy only when Apple has no syllable sync. Expose both as `SpicyApiMode { CommunityFirst, FillGaps }`.

### 6.2 Settings model (`juniper:src/model.rs`)

```rust
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SpicyApiSettings {
    pub enabled: bool,              // implicit true when a key is stored; lets the user pause it
    pub mode: SpicyApiMode,         // CommunityFirst (default) | FillGaps
    // NOTE: the key itself is NOT stored here.
}
// SpicyLyricsSettings { …, pub api: SpicyApiSettings }
```

* **Key storage.** Not in `settings.json`, which may be the portable `juniper-settings.json` next to the exe (`model.rs:468-472`).
  * Store the key in `app_data()/secrets/spicy-lyrics.key` inside a folder encrypted with the existing `crate::session::protect` (EFS, `juniper:src/session.rs:3-11`), or with DPAPI `CryptProtectData`. Load it once into `Catalog`-like state.
  * Accept the `sl_pk_` and `sl_sk_` prefixes and reject anything else locally. Never log the key. Send it with `HeaderValue::set_sensitive(true)`, the way `catalog.rs` does for Apple tokens.
* **UI** in `SpicyOptions` (`juniper:src/desktop/preferences.rs:208-221`):
  * A masked field "Ключ Spicy Lyrics API (необязательно)" ("Spicy Lyrics API key (optional)").
  * Buttons "Проверить" ("Check"), which makes one `GET /v1/lyrics/{current track id}` and shows the status or error code in Russian, and "Удалить" ("Remove").
  * A link to `https://developers.spicylyrics.org`.
  * A hint: "Без ключа используются Apple Music и LRCLIB." ("Without a key, Apple Music and LRCLIB are used.")
  * A mode select.
  * A line that says this is an unofficial port and that the key belongs to the user (ToS §3 and §5).
* **Distribution.** Per ToS §3 and §12, Juniper should be **submitted as an app template** on developers.spicylyrics.org. A user then clicks "Add" in the catalog and gets their own key with the template's limits and settings. Recommend asking the template to issue a publishable key with "No origin header" allowed, which the docs mark for native clients. Until the template is approved, users who have their own developer account can paste their own key. **Never ship a built-in key.**

### 6.3 Client (`src/lyrics/spicy.rs`, new)

```rust
pub(super) async fn fetch(client: &reqwest::Client, key: &str, track: &Track) -> Result<(Lyrics, LyricsMeta), SpicyError>
// GET https://api.spicylyrics.org/v1/lyrics/{track.id}   (only if track.playable(); otherwise use ISRC if known, else skip)
// headers: Authorization: Bearer <key> (sensitive), User-Agent: "Juniper Music/<ver>", Accept: application/json
// timeout 4 s; body limit 1 MiB via catalog::limited_body (as lyrics.rs:255-265)
```

* Map the response with serde:
  * `Syllable`: each `Content[i]` becomes a `Line`. `Lead.Syllables` become `words`, with `time = (s*1000).round()`. Join `IsPartOfWord` syllables with no space; otherwise append `" "`. `Background[]` becomes `background` groups. `OppositeAligned` becomes `Line.opposite`. `Lead.TranslatedText` becomes `translated`. `TransliteratedText` (line or syllable) becomes `romanized`.
  * `Line` becomes lines without words.
  * `Static` becomes `Lyrics::Plain(lines.join("\n"))`.
  * `SongWriters`, `source` and `UploadAttribution` become `LyricsMeta`.
* Errors:
  * `401` / `403` with a key-verification code: mark the key invalid. Show it in settings, stop calling until the key changes, and fall through.
  * `404`: fall through.
  * `429` / `503`: read `Retry-After` and open a circuit breaker until then. Also back off when `RateLimit-Remaining == 0` until `RateLimit-Reset`. Fall through.
  * Other `5xx`: fall through with a breaker of a few minutes.
* **Rapid skip.** Debounce the Spicy call by about 400 ms after a track change and drop it if the track has changed meanwhile. Upstream does the same (`fetchLyrics.ts:184-217`). Never prefetch upcoming queue tracks: ToS §5 forbids systematic extraction.
* **Cache.**
  * The current in-memory cache (`player.rs:500-514`) is fine.
  * Any disk cache must store `fetched_at` and `source` and drop Spicy entries after **≤ 30 days**. Use about 7 days to stay safe.
  * Cache "not found" for a short time, for example 1 day.
* **Attribution UI** (required). At the end of the lyrics scroll in both `LyricsPanel` and `LyricsStage`:
  * "Текст: Apple Music" ("Lyrics: Apple Music"), "Текст: Spotify через Spicy Lyrics" ("Lyrics: Spotify via Spicy Lyrics"), or "Синхронизация сообщества Spicy Lyrics — загрузил [Uploader](url), автор [Maker](url)" ("Spicy Lyrics community sync — uploaded by [Uploader](url), made by [Maker](url)"). Use the profile links. Show the Maker only when present.
  * For `unknown`, show "источник неизвестен" ("source unknown").
  * Open the links with `webbrowser`, which is already a dependency.
  * Do the same for LRCLIB and Apple, for consistency.
* **No export.** Juniper has no lyrics export today (the only clipboard use copies a URL, `pages.rs:728`). Keep it that way for Spicy-sourced lyrics: no "copy all lyrics" or "save LRC". Users selecting text on screen is allowed per ToS §5.

### 6.4 Code touch-points

* `src/lyrics.rs`:
  * `fetch(track, catalog, spicy: Option<&SpicyKey>) -> Result<(Lyrics, LyricsMeta), LyricsError>`.
  * Run `apple_lyrics` and `spicy::fetch` with `tokio::join!` and pick per §6.1. Keep the LRCLIB tail unchanged.
  * Extend `Line` with `opposite: bool` and background groups, and add `LyricsMeta`.
* `src/engine.rs:609`: pass the key handle and send `Event::Lyrics(id, Result<Arc<(Lyrics, LyricsMeta)>>)`.
* `src/desktop/player.rs`: store `lyrics_meta` and include it in the cache.
* `src/desktop/pages.rs:1298-1383`: render the credits footer and pass `opposite` through.
* `src/desktop/lyric_sync.rs`: duet, background line, blur, springs and dots (gap table #2–#8).
* `src/desktop/spicy-lyrics.css`: the new fill, blur and opacity model, plus duet and background CSS.
* `src/desktop/preferences.rs`: key field, status and mode.
* `src/model.rs`: `SpicyApiSettings` and the new background enum.
* `assets/third-party/SOURCES.md`: update the revision, the file list (`lyric_sync.rs` instead of `lyrics-timing.js`), the Kawarp MIT notice and the spr MIT credit.

---

## 7. Open questions for the owner

1. **Project licence.** Should Juniper become AGPL-3.0, or should further porting be a clean-room reimplementation from the documented parameters (§3)?
2. Should we submit an app template to developers.spicylyrics.org? It needs an account and a human review. Templates are refused if the app "uses the Spicy Lyrics name or branding", so the preset name probably needs to change first.
3. Japanese morphological romanization adds a large dictionary to the zip. Should it ship, be optional, or be dropped?
4. Should Kawarp be bundled, which means about 30–60 KB of JS loaded into the WebView, or should we keep a pure-CSS blurred-cover background?
