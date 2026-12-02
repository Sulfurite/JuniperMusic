# Bug fixes

## P0: UI freezes while a track plays (WebView2 build)

**Symptom.** Starting a track (reported on "Moonlight — XXXTENTACION") left the play
button spinning; buttons, navigation and window dragging stopped responding for
3–10 s while audio kept playing.

**Evidence (2026-12-03, release build `dist/dioxus-current`, PID 43852).**

- Window reported `Responding=False` during the freeze.
- Main thread stack (cdb, two captures 5 s apart, identical):
  `win32u!NtUserSetWindowPos` ← `EmbeddedBrowserWebView.dll` (17 frames) ←
  `user32!DispatchMessageW` ← tao event loop. No Juniper code, no lock, no Tokio
  wait on the UI thread.
- The HWND being moved was a `Chrome_WidgetWin_0` child of the WebView2 parent.
  The parent had **103** such children owned by the UI thread: WebView2's
  implementation of CSS `app-region: drag` creates one child window per rectangle
  of "drag area minus every `no-drag` control".
- Sampling those 103 windows every 30 ms: **7–10 region rebuilds per second**
  during playback, continuously (238 in 30 s). Each rebuild repositions the
  windows with synchronous `SetWindowPos` on the UI thread.
- WebView2 GPU and renderer processes used ~600 s CPU each; Black Cosmic Sky
  (full-window canvas at 30 fps behind a translucent bar) and the playback
  progress bar keep the titlebar layer dirty, so the regions never settle. The
  user confirmed the freeze shrank to ~3 s with Black Cosmic Sky off.

**Root cause.** `.titlebar { app-region: drag }` with
`.titlebar :is(button, …) { app-region: no-drag }` (and `.lyrics-window-drag`).
The non-client drag regions are mirrored as ~100 HWNDs that are recomputed on
every compositor frame touching the titlebar. The UI thread spends its time in
`SetWindowPos`, so input, drag and Dioxus edits (including the Playing state that
replaces the spinner) queue behind it. The spinner was not a playback-state bug:
the `Playing` event arrived, but the frame that would show it could not be
processed.

**Fix.** Removed every `app-region` rule. A transparent `.titlebar-drag` layer
behind the bar's content calls the native caption drag (`window.drag()` →
`WM_NCLBUTTONDOWN/HTCAPTION`) on mouse-down and toggles maximize on double-click.
Non-interactive bar content has `pointer-events: none`, so empty space falls
through to the drag layer; controls keep `pointer-events: auto`.

Files: `src/desktop/controls.rs`, `src/desktop/style.css`.

**Status.** Builds (`cargo build --release --locked --no-default-features
--features dioxus-ui`). Needs live confirmation on the user's machine.
The Blitz migration removes WebView2 from the main UI entirely.
