# Blitz / Dioxus Native audit for JuniperMusic (dioxus 0.7.10)

Research snapshot: 2026-12-03. The implementation status below reflects the migration that followed.

The project now contains the custom launcher and resource provider in `src/desktop/shell`, renderer-specific controls and styles, and managed canvases for stars, lyrics and artwork. A managed canvas receives its paint source through the launcher and its producer requests frames on demand. The local AnyRender patch handles texture release and swapchain acquisition failures. [Current status](progress.md)

All claims below are taken from the crate sources that Cargo resolved for
`dioxus = { version = "=0.7.10", default-features = false, features = ["native", "minimal", "document"] }`.
Paths are given relative to the Cargo registry:

```
$REG = ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f
```

Resolved versions (from `cargo tree` of the probe crate):

| crate | version | crate | version |
|---|---|---|---|
| dioxus-native / dioxus-native-dom | 0.7.10 | blitz-dom | 0.2.4 |
| blitz-shell | 0.2.3 | blitz-paint | 0.2.1 |
| blitz-net | 0.2.1 | blitz-html / blitz-traits | 0.2.0 |
| stylo (servo mode) | 0.8.0 | stylo_taffy / taffy | 0.2.0 / 0.9.2 |
| anyrender / anyrender_vello | 0.6.2 | vello | 0.6.0 |
| wgpu / wgpu_context | 26.0.1 / 0.1.2 | winit | 0.30.13 |
| parley | 0.6.0 | image | 0.25.6 (gif, jpeg, png, webp) |
| reqwest (inside blitz-net) | 0.12.28, `default-tls` (native-tls) | tokio | 1.54 |

`anyrender_vello_cpu` is **not** in the Windows tree: it is only a dependency for
`cfg(all(target_os = "ios", target_abi = "sim"))` (`$REG/dioxus-native-0.7.10/Cargo.toml`, section
`[target.'cfg(all(target_os = "ios", target_abi = "sim"))'.dependencies.anyrender_vello_cpu]`).

Probe crates (scratch, not part of the repo):
`C:\Users\asnir\AppData\Local\Temp\claude\31ad37a7a61548fb\1b5704b3-8f71-453c-9aa4-a1bb0d21649e\scratchpad\blitz-probe`
with three binaries: `src/main.rs` (hello world: a div and a data-URI img), `src/bin/custom.rs` (custom launcher with
window context, own NetProvider, embedder events), `src/bin/canvas.rs` (CustomPaintSource in a `<canvas>`).

---

## 1. Dependencies, launch API, runtime, renderer, build result

### Dependency setup

```toml
dioxus = { version = "=0.7.10", default-features = false, features = ["native", "minimal", "document"] }
# only if you write the custom launcher from section 2 (versions unify with the ones dioxus-native pulls):
dioxus-document = "=0.7.10"
blitz-shell  = { version = "0.2", default-features = false }
blitz-dom    = { version = "0.2", default-features = false }
blitz-traits = "0.2"
winit = "0.30"
wgpu  = "26"   # only for CustomPaintSource (section 6)
```

* Feature names verified in `$REG/dioxus-0.7.10/Cargo.toml` `[features]`: `native = ["dep:dioxus-native", "dioxus-config-macro/native"]`,
  `minimal = ["macro","html","signals","hooks","launch"]`, `document = [... "dep:dioxus-document", "dep:dioxus-history"]`.
* `dioxus-native` is pulled with its **default features** (the `[dependencies.dioxus-native]` entry has no
  `default-features = false`): `accessibility, hot-reload, net, html, svg, system-fonts, clipboard, file_dialog`
  (`$REG/dioxus-native-0.7.10/Cargo.toml` `[features]`).
* Effective blitz-dom features in that tree: `accessibility, svg, system_fonts` only — **no `woff-rust`**, no
  `incremental`, no `file_input`, no `autofocus` (checked with `cargo tree -e features -i blitz-dom`).
* `desktop` and `native` must not both be enabled: `$REG/dioxus-0.7.10/src/launch.rs:21-33,330-333` — if `native` is on,
  the LaunchBuilder always routes to `dioxus_native::launch_cfg`.
* `dioxus::native` is a re-export of `dioxus_native` (`$REG/dioxus-0.7.10/src/lib.rs:115-117`).

### Launch with a root component and window config

`dioxus_native::launch_cfg_with_props` (`$REG/dioxus-native-0.7.10/src/lib.rs:57-167`) accepts boxed configs and
downcasts them to `Features`, `Limits`, `WindowAttributes` or `dioxus_native::Config` (lines 80-91).
Through the LaunchBuilder only `Config` works, because only it implements `LaunchConfig`
(`$REG/dioxus-native-0.7.10/src/config.rs:9`; `LaunchBuilder::with_cfg(impl LaunchConfig)` in
`$REG/dioxus-0.7.10/src/launch.rs:284`).

```rust
use dioxus::prelude::*;
use dioxus::native::{Config, LogicalSize, WindowAttributes};
use winit::window::{Icon, WindowLevel};

fn main() {
    let attrs = WindowAttributes::default()
        .with_title("JuniperMusic")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .with_decorations(false)
        .with_window_level(WindowLevel::AlwaysOnTop)        // or Normal
        .with_window_icon(Icon::from_rgba(rgba, w, h).ok());
    dioxus::LaunchBuilder::new()
        .with_cfg(Config::new().with_window_attributes(attrs))
        .launch(app);
    // or: dioxus::native::launch_cfg(app, vec![], vec![Box::new(Config::new().with_window_attributes(attrs))]);
    // wgpu Features/Limits can only be passed through launch_cfg (they do not implement LaunchConfig).
}
```

`Config::default()` sets only the title (`config.rs:11-19`). All other window options are plain winit 0.30
`WindowAttributes` (decorations, min size, icon, window level, `with_visible`, transparency, Windows-specific
extensions such as `WindowAttributesExtWindows::with_undecorated_shadow`). `Icon` is not re-exported, so depend on
`winit = "0.30"` directly (it unifies with 0.30.13).

### Tokio runtime

* `launch_cfg_with_props` **builds its own multi-thread runtime and enters it on the main thread** when the `net`
  feature is on (default): `lib.rs:99-106`
  (`tokio::runtime::Builder::new_multi_thread().enable_all().build()`, `let _guard = rt.enter();`).
* Consequence: `tokio::spawn`, `tokio::time::sleep`, `Handle::current()` work from component code and from
  Dioxus `spawn`/`use_future` futures (verified: `src/bin/custom.rs` uses `tokio::time::sleep` inside `use_future`
  and compiles). Dioxus futures themselves are polled on the main thread by the vdom; their waker sends
  `BlitzShellEvent::Poll` to the event loop (`$REG/blitz-shell-0.2.3/src/event.rs:64-92`).
* The app today (`src/desktop/mod.rs:20-31`) already builds a runtime and enters it before launching. That keeps
  working: dioxus-native creates a **second** runtime and its guard becomes the current one during the event loop.
  Two thread pools exist (wasteful, but harmless). Do not call `launch` from inside `#[tokio::main]`/`block_on`:
  dioxus-native drops its runtime when the event loop exits, and dropping a runtime inside an async context panics.
  The custom launcher in section 2 can reuse the app's runtime instead of building a second one.

### Renderer choice

* Windows always uses `anyrender_vello::VelloWindowRenderer` (GPU, wgpu): `$REG/dioxus-native-0.7.10/src/dioxus_renderer.rs:12-16`.
  The CPU renderer is compiled only for the iOS simulator (lines 15-16). There is **no feature or config to select
  vello_cpu in 0.7.10**.
* Tunables: `wgpu::Features`/`Limits` via `launch_cfg` (`lib.rs:81-89,152-153` → `with_features_and_limits`,
  `dioxus_renderer.rs:54-62`). `VelloRendererOptions` also has `base_color` (default **white**) and
  `antialiasing_method` (default `Msaa16`) (`$REG/anyrender_vello-0.6.2/src/window_renderer.rs:43-60`), but
  `DioxusNativeWindowRenderer` does not expose them (`with_inner_renderer` is private, `dioxus_renderer.rs:64`).
  The window clears to white until the first frame.
* Backend selection: `wgpu::Backends::from_env()` and `initialize_adapter_from_env_or_default`
  (`$REG/wgpu_context-0.1.2/src/lib.rs:58-59,143`), so `WGPU_BACKEND=dx12|vulkan|gl` and `WGPU_POWER_PREF` can be
  set before launch. Requested features are intersected with adapter features (`lib.rs:146-150`), so unsupported
  features do not fail device creation.
* Present mode `AutoVsync` (`$REG/anyrender_vello-0.6.2/src/window_renderer.rs:139`).

### Build and run result (measured on this machine)

| probe | command | result |
|---|---|---|
| `src/main.rs` (div + data: img) | `cargo build --release` (cold, all deps) | **success**, 2 min 27 s, `blitz-probe.exe` = **24,949,760 bytes** (23.8 MiB, `strip = true`) |
| `src/bin/custom.rs` | `cargo build --release --bin custom` | success, 22,201,344 bytes |
| `src/bin/canvas.rs` | `cargo build --release --bin canvas` | success, 25,009,152 bytes |

Runtime check (launched, measured, then killed): `blitz-probe.exe` opened a window titled "Dioxus App", needs no
WebView2 or other runtime, working set **377 MB** after 6 s (GPU driver allocations included), 4.06 s CPU during
start-up (device and shader setup, system font enumeration), then **0.06 s CPU over the next 4 s idle**.
`canvas.exe` (continuous redraw, section 8): 219-220 MB working set, 0.94-1.59 s CPU per 5 s (about 19-32 % of one
core). One of four `canvas.exe` launches exited by itself within 5 s with no stderr output; it was not reproduced in
three further launches.

---

## 2. Window control from components

**There is no `use_window()` / `DesktopContext` in 0.7.10.** The only contexts injected into the root scope are the
`dioxus_document::Document` (head elements), a `MemoryHistory`, and the `DioxusNativeWindowRenderer`
(`$REG/dioxus-native-0.7.10/src/dioxus_application.rs:134-147`). The winit `Window` lives in
`blitz_shell::View::window: Arc<Window>` (`$REG/blitz-shell-0.2.3/src/window.rs:49-56`), which components cannot reach.
`DioxusNativeApplication::inner` is private (`dioxus_application.rs:35-39`), so you cannot get at it by wrapping that type.

Other relevant shell behaviour:
* `CloseRequested` is handled inside `BlitzApplication::window_event`: it drops the window and exits the loop when it
  was the last one (`$REG/blitz-shell-0.2.3/src/application.rs:66-76`). There is no hook (no "minimize to tray").
* `Resized`, `ScaleFactorChanged`, `Occluded`, `ThemeChanged` only update the viewport (`window.rs:265-284`); none of them
  reach Dioxus code.
* `ShellProvider` (used by blitz-dom) only offers redraw, cursor, title, clipboard, file dialog (`$REG/blitz-shell-0.2.3/src/lib.rs:85-169`).

### Cleanest hook point: a small custom launcher (verified to compile)

Every building block is public: `blitz_shell::{BlitzApplication, View, WindowConfig, BlitzShellEvent,
BlitzShellNetCallback, create_default_event_loop}`, `BlitzApplication::windows` is a `pub HashMap<WindowId, View<_>>`
(`application.rs:12-16`), `View::window` and `View::doc` are `pub`, and `DioxusNativeEvent::CreateHeadElement` plus
`DioxusDocument::create_head_element` are public. The launcher replicates `launch_cfg_with_props` (about 40 lines) and
`DioxusNativeApplication` (about 60 lines) and adds:

* an `Arc<winit::Window>` and `EventLoopProxy<BlitzShellEvent>` as root contexts;
* a replacement for the crate-private `DioxusNativeDocument` (head elements are still forwarded as
  `DioxusNativeEvent::CreateHeadElement`);
* interception of `WindowEvent`s (close requested, resize, keyboard, mouse buttons 4/5) before forwarding to
  `BlitzApplication`;
* app-defined embedder events (`BlitzShellEvent::embedder_event(MyEvent)`) handled with full `&mut DioxusDocument`
  access, which is what programmatic scrolling and element rects need (section 7);
* the app's own `NetProvider` (section 5) and, if wanted, the app's existing tokio runtime.

Excerpt of `src/bin/custom.rs` (complete file in the probe; it builds in release mode):

```rust
#[derive(Clone)]
pub struct NativeWindow { pub window: Arc<Window>, pub proxy: EventLoopProxy<BlitzShellEvent> }

impl ApplicationHandler<BlitzShellEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Some(cfg) = self.pending.take() {
            let mut view = View::init(cfg, el, &self.proxy);
            let renderer = view.renderer.clone();
            let id = view.window_id();
            let nw = NativeWindow { window: view.window.clone(), proxy: self.proxy.clone() };
            let proxy = self.proxy.clone();
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            doc.vdom.in_scope(ScopeId::ROOT, move || {
                provide_context(Rc::new(HeadDoc { proxy, window: id }) as Rc<dyn dioxus_document::Document>);
                provide_context(renderer);           // keeps use_wgpu working
                provide_context(nw);                 // our "use_window"
            });
            doc.initial_build();
            view.request_redraw();
            self.inner.windows.insert(id, view);
        }
        self.inner.resumed(el);
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        if matches!(ev, WindowEvent::CloseRequested) { /* hide to tray, persist state, ... */ }
        self.inner.window_event(el, id, ev)
    }
    // user_event: handle DioxusNativeEvent::CreateHeadElement and app embedder events, forward the rest
}

// in a component
let win = use_context::<NativeWindow>();
rsx! {
    div { class: "titlebar", onmousedown: move |_| { let _ = win.window.drag_window(); } }
    button { onclick: move |_| win.window.set_minimized(true), "min" }
    button { onclick: move |_| { let m = win.window.is_maximized(); win.window.set_maximized(!m); } }
}
```

What becomes available through `Arc<winit::Window>` (winit 0.30, all callable from the main thread where component
handlers run): `drag_window()`, `drag_resize_window(ResizeDirection)` (needed for resizing a borderless window),
`set_minimized`, `set_maximized`/`is_maximized`, `set_fullscreen(Some(Fullscreen::Borderless(None)))`,
`set_window_level(WindowLevel::AlwaysOnTop)`, `request_inner_size`, `set_min_inner_size`, `scale_factor()`,
`set_visible`, `set_cursor`. `drag_window` works from `onmousedown` because Dioxus handlers run synchronously
inside `handle_ui_event` while the button is down (`$REG/dioxus-native-dom-0.7.10/src/dioxus_document.rs:202-209`).
Window events (resize, close requested, focus, theme) must be pushed into Dioxus by the launcher, for example by
writing to a `Signal` captured from the root scope or through a channel read by a `use_future`.

Without a custom launcher there is no supported way. (GitHub issue
[DioxusLabs/blitz#481](https://github.com/DioxusLabs/blitz/issues/481) asks for exactly this; 0.8 adds it, see
section 10.)

---

## 3. Events in dioxus-native-dom 0.7.10

Pipeline: winit → `blitz_shell::View::handle_winit_event` (`window.rs:253-421`) → `UiEvent` (only `MouseMove`,
`MouseUp`, `MouseDown`, `KeyUp`, `KeyDown`, `Ime`: `$REG/blitz-traits-0.2.0/src/events.rs:49-55`) →
`EventDriver` (`$REG/blitz-dom-0.2.4/src/events/driver.rs:46-127`) → `DioxusEventHandler`
(`dioxus_document.rs:235-298`). Dioxus listeners are only counted/dispatched for names that parse as
`DomEventKind`: `mousemove, mousedown, mouseup, click, keypress, keydown, keyup, input, composition`
(`events.rs:117-127`; `mutation_writer.rs:242-264`). Every other listener is attached as an attribute but never fires.

| Dioxus handler | fires? | evidence / notes |
|---|---|---|
| `onclick` | **yes**, left button only | generated on mouse-up for `MouseEventButton::Main` (`events/mouse.rs:126-128`, i.e. the `handle_mouseup` body); it is dispatched to the node under the cursor at mouse-up, the "same node as mousedown" check is commented out (`mouse.rs:117-123`) |
| `onmousedown` / `onmouseup` | yes, **left and right only** | `window.rs:361-366`: `Left → Main`, `Right → Secondary`, any other button `return`s |
| `onmousemove` | yes | `window.rs:349-360`; coordinates are window-logical + viewport scroll (`driver.rs:81-85`) |
| `onmouseenter/leave/over/out` | **no** | not in `DomEventKind`; `CursorLeft` is ignored (`window.rs:347-348`), so `:hover` stays set when the pointer leaves the window |
| `onpointerdown/move/up` | **no** | `convert_pointer_data` is `unimplemented!` (`dioxus-native-dom events.rs:72-74`) but never reached because no pointer events are produced |
| `ondoubleclick` / `ondblclick` | **no** | no dblclick kind |
| `oncontextmenu` | **no** | right button produces only mousedown/up with `trigger_button() == Secondary` (`events.rs:205-213`) → use `onmousedown` and check the button |
| `onwheel` | **no** | wheel is consumed by the shell to scroll the hovered node (`window.rs:388-403`); no DOM event, cannot be prevented |
| `onscroll` | **no** | no scroll kind |
| `onkeydown` / `onkeyup` | yes, **target = focused element, else the root `<html>`** | `driver.rs:75-78,101`. With nothing focused the bubble chain starts at `<html>`, so a handler on the app's root `div` does **not** see keys. Focus is only set by mousedown in a text input (`mouse.rs:94`), click on checkbox/radio (`mouse.rs:159-183`) or Tab (`keyboard.rs:25-27`); clicking anything else clears focus (`mouse.rs:260`). Global shortcuts therefore need the custom launcher (intercept `WindowEvent::KeyboardInput`). |
| `oninput` | yes | text inputs (per edit, value = editor text: `events/keyboard.rs:51-56`), checkbox (value `"true"`/`"false"`), radio (`"true"`) (`mouse.rs:159-183`); `values()` is always empty (`dioxus_document.rs:263-266`) |
| `onchange` | **no** | not a kind; use `oninput` |
| `onfocus` / `onblur` / `onfocusin/out` | **no** | `convert_focus_data` exists but no focus events are generated |
| `onsubmit` | **no** | Enter in a text field calls blitz's implicit form submission (`keyboard.rs` `implicit_form_submission`), which goes to the navigation provider, not to Dioxus |
| `onmounted` | **no** | `convert_mounted_data` is `unimplemented!` (`events.rs:68-70`), but the mutation writer never emits mounted events, so it silently never fires |
| drag & drop (`ondragstart/over/drop`) | **no** | `convert_drag_data` unimplemented (`events.rs:56-58`); `DroppedFile`/`HoveredFile` ignored (`window.rs:405-408`) |
| `onresize`, `onvisible`, media, animation, transition events | **no** | converters unimplemented (`events.rs:44-106`) |

Event data caveats: `NativeClickData::client_coordinates()` works; `screen_coordinates()`, `page_coordinates()` and
`element_coordinates()` are `unimplemented!()` and **panic** if called (`events.rs:182-196`). Seek bars must compute
the ratio from client x and a known element rect (section 7).

`prevent_default` / `stop_propagation`: **honored**. After each handler call the Dioxus event's flags are copied to
blitz's `EventState`; `stop_propagation` breaks the bubble loop (`dioxus_document.rs:289-296`) and a cancelled event
skips blitz's default action (`driver.rs:122-125`), for example checkbox toggling, focus change or link navigation.

Mouse buttons 4/5 (back/forward): **dropped by the shell** (`window.rs:365`), even though `MouseEventButton::Fourth/Fifth`
exist in blitz-traits (`events.rs:276-288`). Only a custom launcher that inspects `WindowEvent::MouseInput { button:
MouseButton::Back | Forward }` can see them.

Form controls (construction in `$REG/blitz-dom-0.2.4/src/layout/construct.rs:88-108`):

| control | status |
|---|---|
| `input` text/email/number/search/tel/url, `textarea` | editable (parley `PlainEditor`), IME, clipboard, selection inside the field |
| `input type=password` | editable, but **not masked**: same code path as `text` (`construct.rs:102`, `layout/mod.rs:203`); no masking anywhere in blitz-dom/paint 0.2 |
| `checkbox`, `radio` | drawn and toggled by blitz (`create_checkbox_input`, `mouse.rs:159-183`); `:checked` matches |
| `input type=range` | **not implemented** (no special data, no painting, no input events) |
| `select` / `option` | **not implemented** as a control (no dropdown); `select` only appears in focusability and form-association lists (`node/element.rs:258-266`, `mutator.rs:567`) |
| `input type=file` | behind blitz-dom feature `file_input`, which is **off** in this tree |
| `details`/`summary` | **no toggling** (not handled in `handle_click`) and no hiding of closed content (UA sheet only styles the marker: `assets/default.css:812-830`) |
| `[popover]` | always hidden: UA rule `[popover]:not(:popover-open)` + `:popover-open` never matches (`default.css:36-38`, blitz `stylo.rs:443`) |
| `video`, `audio`, `iframe` | no rendering (only `object-fit` UA style for video) |
| `canvas` | only as a custom paint target (section 6) |

---

## 4. CSS support (Stylo 0.8.0 servo mode + blitz-dom 0.2.4 + blitz-paint 0.2.1)

How to read this: a property must be both **parsed** by Stylo in servo mode (otherwise the declaration is dropped)
and **used** by blitz layout/paint (otherwise it is parsed but has no effect). blitz enables only these Stylo prefs:
`layout.flexbox.enabled`, `layout.grid.enabled`, `layout.legacy_layout`, `layout.unimplemented`,
`layout.columns.enabled` (`$REG/blitz-dom-0.2.4/src/document.rs:232-236`). Every other `static_prefs::pref!` is
`false` (`$REG/stylo_static_prefs-0.8.0/src/lib.rs`, fallback arm `($string:literal) => false`).

The page https://blitz.is/status/css was fetched on 2026-12-03. It describes **Blitz main (0.3 line)**, not 0.2.x;
several entries there (filter, backdrop-filter, text-shadow, clip-path, mask, scrollbars, sticky "in progress")
are **not** in 0.7.10. The table below is about 0.7.10.

| feature | 0.7.10 | evidence |
|---|---|---|
| CSS variables, `calc()`, `min()/max()/clamp()` | yes | Stylo core |
| `color-mix()` | **yes** (parsed and computed) | `$REG/stylo-0.8.0/values/specified/color.rs:445`, no pref gate |
| `vw/vh/dvh/svh` | yes | `values/specified/length.rs:1107-1116` |
| container units `cqw/cqh/cqi/cqb` | **no**: invalid, the declaration is dropped | `length.rs:1166` `"cqw" if ... && cfg!(feature = "gecko")` |
| `@container`, `container-type` | **no** | `stylesheets/rule_parser.rs:707` `"container" if cfg!(feature = "gecko")`; `container-type` needs pref `layout.container-queries.enabled` (`properties/longhands/box.mako.rs:483-488`); blitz `query_container_size` returns nothing (`blitz-dom stylo.rs:943-949`) |
| `@property` | **no** (rule ignored) | `rule_parser.rs:752` gated on `layout.css.properties-and-values.enabled` = false |
| `@keyframes` + `animation` | **yes, ticked** | Stylo `DocumentAnimationSet` advanced in `blitz-dom stylo.rs:74-99,134-145`; shell keeps redrawing while `is_animating()` (`window.rs:227-229`) |
| `transition` | **yes, ticked** | same mechanism (`stylo.rs:91-97`) |
| `transform` 2D (translate px, rotate, scale, matrix) | yes, partially | `$REG/blitz-paint-0.2.1/src/render.rs:303-336` |
| `transform` with **percentages** (`translateX(-50%)`) | **no: whole transform ignored** | blitz calls `to_transform_3d_matrix(None)` and `unwrap_or(identity)` (`render.rs:307-311`); with no reference box a percentage returns `Err` (`$REG/stylo-0.8.0/values/computed/length_percentage.rs:550-555`, `values/generics/transform.rs:414-419`) |
| nested transforms (children of a transformed element) | **no** | `render.rs:305-306` "TODO: Implement nested transforms"; each element starts from its own untransformed position |
| hit testing on transformed elements | **no** | `render.rs:305` TODO; `Node::hit` ignores transforms (`node/node.rs:716-773`) |
| individual `translate`/`rotate`/`scale` properties | parsed, **ignored** (only `get_box().transform` is read) | `render.rs:307-310` |
| 3D transforms | no (skipped when `has_3d`) | `render.rs:311` |
| `transform-origin` | yes, but the Y component is resolved against the **width** | `render.rs:322-331` |
| `opacity` | yes, but every element with opacity < 1 is clipped to its padding box | `render.rs:168-173,225-229`; `layers.rs:50-58` |
| `box-shadow` (outset, inset) | yes (radii averaged) | `render/box_shadow.rs:10-116` |
| `border-radius` + `overflow: hidden/clip/scroll/auto` clipping | yes (rounded clip path) | `render.rs:175-185,225-229` (`padding_box_path`) |
| linear / radial / conic gradients, repeating | yes | `gradient.rs:57-82,138,169,278` |
| `filter` (blur, brightness, drop-shadow) | parsed, **not painted** | no filter code in blitz-paint 0.2.1 (only `layers.rs` blend handling) |
| `backdrop-filter` | parsed (pref `layout.unimplemented`), **not painted** | `longhands/effects.mako.rs:60-63`; no paint code |
| `mix-blend-mode` | parsed, **not painted** | `effects.mako.rs:76`; layers only use `Mix::Clip`/`Mix::Normal` (`layers.rs:50-55`) |
| `isolation` | parsed, no effect | `box.mako.rs:338` |
| `clip-path` | parsed, **not painted** | `svg.mako.rs:79`; no clip-path paint code in 0.2.1 |
| `mask-image` | parsed (`layout.unimplemented`), **not painted** | `svg.mako.rs:182` |
| `text-shadow` | parsed, **not painted** | `inherited_text.mako.rs:170`; no paint code (implemented later, blitz#271) |
| `background-clip: text` | **no**: invalid in servo mode, declaration dropped | `longhands/background.mako.rs:76-79` (`extra_gecko_values="text"`) |
| `text-overflow: ellipsis` | parsed, **no ellipsis** (text is just clipped) | `text.mako.rs:8-12`; no use in blitz-dom/paint |
| `-webkit-line-clamp`, `-webkit-box-orient` | **no** (gecko-only) | `box.mako.rs:590`, `xul.mako.rs:50` |
| `aspect-ratio` | yes | `$REG/stylo_taffy-0.2.0/src/convert.rs:233,570` |
| grid: named areas, `minmax`, `auto-fill/auto-fit`, `repeat`, `grid` shorthand | yes | `convert.rs:444-467`; `grid` shorthand gated on `layout.grid.enabled` (enabled) |
| `gap`, `place-items`, `place-content`, `inset`, logical shorthands (`padding-inline`, `inset-inline`) | yes | `convert.rs:283,599-601`; shorthands are `engines="gecko servo"` |
| `position: absolute` | yes, but positioned against the **direct parent** | taffy lays out absolute children inside each container (`$REG/taffy-0.9.2/src/compute/flexbox.rs:2060`, `compute/block.rs:580`) |
| `position: fixed` | **mapped to absolute** (parent-relative, scrolls with content) | `stylo_taffy convert.rs:215` |
| `position: sticky` | **mapped to relative** | `convert.rs:216` |
| `z-index` | only orders **siblings** (no stacking contexts across subtrees) | `$REG/blitz-dom-0.2.4/src/layout/damage.rs:353-380` |
| `overflow: auto/scroll` | wheel scrolling yes; **no scrollbars drawn**, no drag/keyboard scrolling, `auto` is treated as `scroll` | `document.rs:1258-1325`, `window.rs:388-403`, `stylo_taffy convert.rs:227-228`, no scrollbar code in blitz-paint 0.2.1 |
| `scrollbar-width/-color`, `scroll-behavior`, `overscroll-behavior`, `scroll-padding` effect | no | gecko-only / not defined / unused |
| `pointer-events` | parsed, **ignored by hit testing** | `Node::hit` (`node/node.rs:716-773`) has no pointer-events, visibility or clip checks |
| `:hover`, `:active`, `:focus`, `:checked` | yes | `blitz-dom stylo.rs:395,404,414,418` |
| `:focus-visible`, `:focus-within`, `:enabled`, `:disabled`, `:popover-open`, `:placeholder-shown` | **parsed but always false** | `stylo.rs:412-416,430,443` |
| `:is()` / `:where()` | yes | `$REG/stylo-0.8.0/servo/selector_parser.rs:524-526` |
| `:has()` | **no**: selector invalid, whole rule dropped | `selector_parser.rs:529-531` |
| `::before` / `::after` with `content` | yes | `layout/construct.rs:54-55,307-308` |
| `::-webkit-slider-*`, `::-webkit-details-marker` | **no**: unknown pseudo-element, whole rule dropped | not in servo `PseudoElement` list (`selector_parser.rs:626-646`) |
| media features | only `width`, `scan`, `resolution`, `device-pixel-ratio`, `prefers-color-scheme` | `$REG/stylo-0.8.0/servo/media_queries.rs:383-420`. No `height`, `hover`, `pointer`, `orientation`, `prefers-reduced-motion`: a query using them does not match. `prefers-color-scheme` follows the winit window theme (`window.rs:86-88,281-284`) |
| `@font-face` | partial | fetched through the net provider; TTF/OTF only here (WOFF/WOFF2 need the `woff-*` features that are off; WOFF1 is skipped: `net.rs:294-302`); **`font-family` in the rule is ignored**, fonts register under their internal family name (`document.rs:719-725`, "TODO: Implement FontInfoOveride"); `font-display` ignored |
| `font-variant-numeric`, `font-feature-settings` | **no** (gecko-only) | `font.mako.rs:208`; `font-feature-settings` engines="gecko" |
| `user-select`, `accent-color`, `appearance`, `caret-color`, `touch-action`, `text-underline-offset` | no (gecko-only) | see engine table in `properties/longhands/*.mako.rs` |
| `color-scheme` | parsed (`layout.unimplemented`), no effect | |
| `hidden` attribute | yes (presentational `display:none`) | `blitz-dom stylo.rs:928-931` |
| `appearance: none` on inputs | no | gecko-only |

---

## 5. Images and resources

* Fetch path: `img src` → `DocumentMutator::load_image` resolves against the base URL (`dioxus://index.html`,
  `dioxus_document.rs:82-86`) and calls `net_provider.fetch` with an `ImageHandler`
  (`$REG/blitz-dom-0.2.4/src/mutator.rs:690-702`).
* Schemes, default provider: `dioxus:` is served by `dioxus_asset_resolver::native::serve_asset` (bundled assets)
  (`$REG/dioxus-native-0.7.10/src/assets.rs:40-53`); everything else goes to `blitz_net::Provider`, which handles
  `data:`, `file:` and, through reqwest, `http(s):` (`$REG/blitz-net-0.2.1/src/lib.rs:51-74`).
  **Windows warning:** `file:` uses `std::fs::read(request.url.path())` (`lib.rs:57-59`). For `file:///C:/...` the path
  is `/C:/...`, still percent-encoded (the project path contains Cyrillic), so this is not a reliable way to load
  local files on Windows. Related open issue: [blitz#958](https://github.com/DioxusLabs/blitz/issues/958)
  (Windows drive letters are parsed as URL schemes, which makes a load block rendering).
* The current `http://juniper-media.localhost/...` URLs (WebView2 custom protocol) would go to reqwest and fail.
* **Pluggable provider: yes**, through the custom launcher: `DocumentConfig { net_provider: Some(Arc<dyn
  NetProvider<Resource>>), font_ctx: Some(FontContext), .. }` (`$REG/blitz-dom-0.2.4/src/config.rs`) passed to
  `DioxusDocument::new`. `NetProvider::fetch(doc_id, Request, BoxedHandler)` must eventually call
  `handler.bytes(doc_id, bytes, callback)`, where `callback = BlitzShellNetCallback::shared(proxy)`
  (`$REG/blitz-traits-0.2.0/src/net.rs`, `$REG/blitz-shell-0.2.3/src/net.rs`). The probe's `AppNet` serves an `app:`
  scheme from disk on `spawn_blocking` and forwards everything else; matching on
  `url.host_str() == Some("juniper-media.localhost")` keeps the existing URLs. With the stock `launch` the provider
  is hard-wired (`lib.rs:133`).
* Embedded fonts: either answer the `@font-face` URL from the provider with the TTF bytes, or pre-register the bytes in
  a `parley::FontContext` (`font_ctx.collection.register_fonts(Blob::new(Arc::new(bytes)), None)`, the same call
  blitz uses in `document.rs:719-725`) and pass it as `DocumentConfig::font_ctx`. In both cases use the font's
  **internal** family name in CSS.
* Decoding: `ImageHandler::bytes` decodes with `image::ImageReader::with_guessed_format().decode()` and converts to
  RGBA8 **on the thread that calls `handler.bytes`** (`$REG/blitz-dom-0.2.4/src/net.rs:314-345`).
  With blitz-net or the probe's provider that is a tokio worker, so decoding is off the UI thread. If
  raster decoding fails it tries SVG (usvg).
* **No image cache**: every `src` set triggers a new fetch and full decode; resources are keyed by node id only
  (`document.rs:669-681`), so a late response can overwrite a newer `src` (reported as
  [blitz#1610](https://github.com/DioxusLabs/blitz/issues/1610)). Mitigation: cache bytes in the provider, serve
  thumbnails at display size, keep `img` nodes stable (keyed) per artwork.
* Inline SVG: yes. The `svg` subtree is serialized with `outer_html()`, `currentColor` in attributes is replaced by
  the element's computed `color` (`node/node.rs:586-616`), then it is parsed by usvg and painted with
  `anyrender_svg` (`construct.rs:111-130`, `render.rs:511-557`). `stroke`, `stroke-width`, `fill` work as SVG
  **attributes**; CSS styling of SVG content is not applied. The colour is baked in at box construction, so a hover
  colour change may not reach the icon (verify per icon).

---

## 6. Custom GPU painting (`canvas` + `CustomPaintSource`)

Available and public in 0.7.10:

* `dioxus_native::{CustomPaintSource, CustomPaintCtx, DeviceHandle, TextureHandle, use_wgpu}`
  (`$REG/dioxus-native-0.7.10/src/lib.rs:25,30-31`).
* Trait (`$REG/anyrender_vello-0.6.2/src/custom_paint_source.rs:6-16`): `resume(&DeviceHandle)`, `suspend()`,
  `render(ctx, width, height, scale) -> Option<TextureHandle>`. `DeviceHandle` gives `instance, adapter, device,
  queue` (`$REG/wgpu_context-0.1.2/src/lib.rs:22-27`). `ctx.register_texture(wgpu::Texture)` /
  `unregister_texture(handle)` (lines 30-36).
* `use_wgpu(|| source)` registers the source on the window renderer (taken from context) and unregisters it on unmount;
  it returns a `u64` id (`dioxus_renderer.rs:19-35`).
* The id goes into the canvas `src` attribute; blitz parses it as `u64` (`$REG/blitz-dom-0.2.4/src/mutator.rs:704-715`).
  `paint_scene` fills the canvas content box with `Paint::Custom { source_id, width, height, scale }`
  (`blitz-paint render.rs:604-627`); vello calls `source.render(...)` during scene encoding and draws the returned
  texture as an image brush (`$REG/anyrender_vello-0.6.2/src/scene.rs:24-45`). It is drawn with the element's
  transform and inside its clip/opacity layer, so DOM content can sit on top of it.
* Any document containing a canvas is marked animating (`document.rs:1043-1044` `has_canvas | has_active_animations`),
  so the window redraws every vsync and `render` is called each frame (section 8).

Feeding frames (starfield or video): keep a `std::sync::mpsc::Receiver` (or `Arc<Mutex<Frame>>`) inside the source.
Producers (decoder thread, tokio task) send RGBA frames; `render` takes the newest one and uploads it with
`queue.write_texture`, or runs its own render pass into the registered texture. Verified-compiling example
(`src/bin/canvas.rs` in the probe):

```rust
struct Starfield { rx: Receiver<Msg>, device: Option<(wgpu::Device, wgpu::Queue)>,
                   tex: Option<(wgpu::Texture, TextureHandle)>, t: f32 }
impl CustomPaintSource for Starfield {
    fn resume(&mut self, h: &DeviceHandle) { self.device = Some((h.device.clone(), h.queue.clone())); }
    fn suspend(&mut self) { self.device = None; self.tex = None; }
    fn render(&mut self, mut ctx: CustomPaintCtx<'_>, w: u32, h: u32, _scale: f64) -> Option<TextureHandle> {
        let (device, queue) = self.device.as_ref()?;
        // (re)create a Rgba8Unorm texture with RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_DST | STORAGE_BINDING
        // on size change, ctx.register_texture(tex.clone()), ctx.unregister_texture(old)
        // drain self.rx and queue.write_texture(...) for video, or encode a render pass for the stars
        queue.submit(Some(encoder.finish()));
        Some(handle.clone())
    }
}
fn app() -> Element {
    let id = use_wgpu(|| Starfield { /* ... */ });
    rsx! { canvas { "src": "{id}", style: "position:absolute;inset:0;width:100%;height:100%" } }
}
```

The texture must be created on the `DeviceHandle` the renderer passes to `resume` (the same `wgpu::Device`), and
`wgpu = "26"` must match the version vello uses.

---

## 7. Programmatic scrolling and element geometry

* Dioxus `MountedData` (`onmounted`, `get_client_rect`, `scroll_to`, `set_focus`) is **not available**:
  `convert_mounted_data` is `unimplemented!` and mounted events are never emitted (section 3). `document::eval`
  is a no-op (`$REG/dioxus-native-0.7.10/src/contexts.rs:19-21` → `NoOpDocument`), so JS-based measuring is gone too.
  Tracked upstream in [dioxus#4479](https://github.com/DioxusLabs/dioxus/issues/4479) ("element.scrollTo",
  "Access to raw DOM nodes through onMounted").
* The underlying data is public on `BaseDocument`/`Node` and reachable with the custom launcher (the probe's
  `AppEvent::ScrollTo` handler compiles):
  * lookup: `doc.get_element_by_id(id)` (`$REG/blitz-dom-0.2.4/src/query_selector.rs:11-13`), `query_selector(sel)`
    (lines 20-27);
  * scroll: `node.scroll_offset` is a `pub` field (`node/node.rs:115`), `doc.scroll_node_by(id, dx, dy)` /
    `scroll_viewport_by` / `set_viewport_scroll` (`document.rs:1251-1357`). Note the sign: `scroll_node_by` subtracts
    the delta (`new_y = scroll_offset.y - y`, `document.rs:1280-1281`). Max scroll = `final_layout.scroll_height()`;
  * geometry: `node.final_layout` (`pub`, `node.rs:114`: location, size, padding, border, content_size) and
    `node.absolute_position(x, y)` (`node.rs:776`) give a document-space rect (subtract ancestors' `scroll_offset` and
    the viewport scroll for a client rect);
  * after changing offsets call `view.request_redraw()`.
* Pattern: components send `BlitzShellEvent::embedder_event(AppEvent::ScrollTo { id, y })` or
  `AppEvent::MeasureRequest { id, reply: oneshot::Sender<Rect> }` through the `EventLoopProxy` context; the launcher's
  `user_event` performs it on `&mut DioxusDocument` (`View::downcast_doc_mut`). Smooth scrolling has to be done by the
  app (a few animated steps); there is no `scroll-behavior`.

---

## 8. Redraw model and CPU use

* The event loop uses `ControlFlow::Wait` (`$REG/blitz-shell-0.2.3/src/lib.rs:61-62`): nothing is rendered while idle.
* Dioxus updates: signal writes wake the vdom waker → `BlitzShellEvent::Poll` → `View::poll` →
  `DioxusDocument::poll` runs `render_immediate` → `request_redraw` (`event.rs:64-92`, `window.rs:194-217`,
  `dioxus_document.rs:183-200`). Every winit window event also queues a `Poll` (`application.rs:82`).
* `RedrawRequested` → `View::redraw`: `doc.resolve(animation_time)` (style, layout), `paint_scene`, present; then, if
  the window is visible and `doc.is_animating()`, another redraw is requested immediately (`window.rs:219-230`).
  `is_animating = has_canvas | has_active_animations` (`document.rs:1043-1044`). Frames are paced only by
  `PresentMode::AutoVsync`.
* CSS animations/transitions: driven by Stylo with `animation_time` from `View::current_animation_time`
  (`window.rs:156-164`); `has_active_animations` is recomputed after each style pass (`stylo.rs:145`).
* Idle CPU measured: static page about 0.06 s CPU per 4 s (about 1.5 % of one core). With a `canvas` present
  (permanently animating) 0.94-1.59 s CPU per 5 s (19-32 % of one core) plus GPU work. Any infinite CSS animation
  (`.spinner`) has the same effect while it is in the document, even if it is off-screen. Full-window repaint every
  frame is reported in [blitz#1497](https://github.com/DioxusLabs/blitz/issues/1497) and unpaced redraws in
  [blitz#1309](https://github.com/DioxusLabs/blitz/issues/1309).
* There is no `requestAnimationFrame` hook for Dioxus code. Use a `use_future` loop with `tokio::time::sleep` /
  interval for app-driven animation, or a `CustomPaintSource` for per-frame GPU work.
* Occlusion: `Occluded(true)` stops the animation loop (`window.rs:267-272`).

---

## 9. Windows issues (verified against GitHub, 2026-12-03, via the GitHub REST API)

Only issues whose text matches the 0.7.10 code paths or that are labelled Windows:

| issue | state | relevance to 0.7.10 |
|---|---|---|
| [dioxus#4901](https://github.com/DioxusLabs/dioxus/issues/4901) "Minimal Dioxus Native instantly crashes on Windows" (0xc0000005) | open (since 2025-11-03, labels bug/native/windows) | Not reproduced here: the release-mode probe ran (Windows 11 build 29712). The debug build was not tested. |
| [blitz#958](https://github.com/DioxusLabs/blitz/issues/958) "Fix render-blocking asset deadlock on Windows local resource loading" | open, O-Windows | Absolute Windows paths (`D:\...`) are parsed as URL schemes → white window. Avoid raw paths in `href/src`; use a custom scheme handled by your NetProvider. |
| [blitz#293](https://github.com/DioxusLabs/blitz/issues/293) "Very slow resizing" + panic `failed to get surface texture: Timeout` | open | The panic is at `wgpu_context-0.1.2/src/surface_renderer.rs:215` (`get_current_texture().expect(...)`), the same crate version 0.7.10 uses. Any surface error (timeout, lost, outdated) aborts the app. |
| [blitz#374](https://github.com/DioxusLabs/blitz/issues/374) garbage content shown about 400 ms at start-up | open | Cosmetic start-up flash; combined with the white `base_color`. |
| [blitz#597](https://github.com/DioxusLabs/blitz/issues/597) inverted wheel delta vs WebView (tested on Windows 11) | open | Only matters once `onwheel` exists (0.8). |
| [blitz#1042](https://github.com/DioxusLabs/blitz/issues/1042) horizontal scrolling with a desktop mouse | open | Relevant to `.one-row` strips. In 0.7.10 there are no scrollbars at all. |
| [blitz#308](https://github.com/DioxusLabs/blitz/issues/308) emoji always coloured on Windows | open, O-Windows | Cosmetic. |
| [blitz#481](https://github.com/DioxusLabs/blitz/issues/481) frameless / custom-titlebar window support | open feature | Confirms that 0.7.10 has no window access (section 2). |
| [blitz#900](https://github.com/DioxusLabs/blitz/issues/900) expose `BaseDocument` handle to Dioxus Native | open | Confirms that 0.7.10 has no DOM access for scroll and geometry. |
| [blitz#307](https://github.com/DioxusLabs/blitz/issues/307) Windows DPI scaling | closed 2026-04-09 | Content is scaled by the window scale factor (`Viewport::new(.., scale, ..)`, `window.rs:84-88`), as in WebView2. |
| [blitz#348](https://github.com/DioxusLabs/blitz/issues/348) AccessKit panic on Windows | closed 2026-02-14 | Reported with accesskit_windows 0.32; 0.7.10 uses 0.24.1 and the probe did not panic. |
| [dioxus#5128](https://github.com/DioxusLabs/dioxus/issues/5128) SIGSEGV on window close | open | Reported on Linux, not Windows. |

---

## 10. What 0.8.0-alpha.4 / blitz 0.3.0-beta.6 adds (only items missing in 0.7.10)

Fetched with a scratch crate (`dioxus = "=0.8.0-alpha.4"`, features native/minimal/document). It resolves
blitz-* 0.3.0-beta.6, stylo 0.24.0, taffy 0.16.1, winit **0.31.0-beta.4**, wgpu 30, anyrender 0.15. This is a
breaking upgrade of the whole stack (dioxus-core is renamed to `dioxus-vdom`, the winit 0.31 API changes, and
JuniperMusic is pinned to `=0.7.10` everywhere).

| gap in 0.7.10 | 0.8.0-alpha.4 source |
|---|---|
| window access | `dioxus_native::use_window() -> Arc<dyn Window>` (`$REG/dioxus-native-0.8.0-alpha.4/src/lib.rs:84`), winit window and `ShellProvider` provided as root contexts (`dioxus_application.rs:198-229`), `use_window_event` (`hooks.rs:12`), `Config::with_base_color` / `with_alpha_mode` / `with_font_ctx` (`config.rs:70-86`) |
| events | `DomEventKind` gains pointer*, mouseenter/leave/over/out, touch*, scroll, wheel, resize, contextmenu, dblclick, focus/blur/focusin/focusout, drag*/drop (`$REG/blitz-traits-0.3.0-beta.6/src/events.rs:214-259`) |
| MountedData | `get_scroll_offset`, `get_scroll_size`, `get_client_rect`, `scroll_to`, `scroll`, `set_focus` implemented (`$REG/dioxus-native-dom-0.8.0-alpha.4/src/events.rs:254-348`) |
| renderer choice | features `vello-gpu` (default), `vello`, `vello-cpu`, `vello-cpu-softbuffer`, `skia`, `skia-softbuffer` (`dioxus-native-0.8.0-alpha.4/Cargo.toml` `[features]`) |
| scrollbars | feature `scrollbars` → `blitz-paint/scrollbars` (`$REG/blitz-paint-0.3.0-beta.6/src/render.rs:129-131,189`) |
| filter / backdrop-filter / mix-blend-mode / text-shadow / clip-path / mask | `blitz-paint-0.3.0-beta.6/src/{filters.rs, blend.rs, render/clip_path.rs, render/mask.rs, text.rs}`; backdrop filter wired in `render.rs:664-696`. The status page says filter is partial (blur and drop-shadow) and backdrop-filter is Skia-only. |
| `text-overflow`, `appearance`, `backdrop-filter`, `scrollbar-*`, `overscroll-behavior`, `scroll-behavior` prefs | enabled in `$REG/blitz-dom-0.3.0-beta.6/src/stylo/prefs.rs:8-60` |
| media features | `width height orientation pointer any-pointer hover any-hover aspect-ratio ...` (`$REG/stylo-0.24.0/servo/media_features.rs`); still **no `prefers-reduced-motion`** |
| `:has()` | parser present but gated on `layout.css.has-selector.enabled` (`stylo-0.24.0/servo/selector_parser.rs:601-603`); blitz's prefs list does not enable it |
| `position: sticky` | mapped to `taffy::Position::Sticky` (`$REG/stylo_taffy-0.3.0-beta.6/src/convert.rs:310`) |
| `details` toggling | `events/pointer.rs:674-681` |
| middle mouse button | mapped to `Auxiliary`; buttons 4/5 still fall into `Auxiliary` ("TODO", `$REG/blitz-shell-0.3.0-beta.6/src/window.rs:835-841`) |
| still missing in 0.3 | `input type=range`, `select` dropdown, password masking (only accessibility roles: `accessibility.rs:390-427`) |

Recommendation: **pin 0.7.10** together with the custom launcher (section 2). Everything blocking in 0.7.10
(window control, scroll/geometry, global keys, own net provider) can be added in about 200 lines of app-side code
on public APIs. The visual gaps (filters, backdrop blur, text-shadow, scrollbars) are not fixed by moving to 0.8 on
the GPU backend alone (backdrop-filter needs Skia there), and 0.8 is an alpha that also replaces winit and wgpu.
Re-evaluate when 0.8 is stable, because it removes the need for the custom launcher and adds MountedData and the
missing events.

---

## 11. Audit of `src/desktop/style.css` and `src/desktop/spicy-lyrics.css`

Snapshot: working tree on top of HEAD `3c9fb71` ("Keep open popovers above their dismiss layer"), read at about 02:10 on 2026-12-03, where
`style.css` has 862 lines and `spicy-lyrics.css` 71. The stylesheet was being edited by the migration while this audit
ran (popovers already moved from `<details>`/`[popover]` to Rust-rendered panels plus `.menu-shade`), so line numbers
can drift; the selectors are given as well.

Legend: **Dropped** = the declaration or rule is invalid in Stylo servo mode and disappears (the cascade behaves as if
it did not exist). **No effect** = parsed, but blitz does not implement it.

### Breaking (layout, stacking or visibility goes wrong)

| # | feature | where (style.css unless noted) | what happens in 0.7.10 | native alternative |
|---|---|---|---|---|
| 1 | container units `cqw` | 100, 102 (`.collection-hero`, `.album-art` palette overrides), 375 (`.artist-browser`), 387 (`.artist-preview`), 419-420 (`.cards`), 423 (`--strip-art`), 425, 439 (`.video-cards.one-row`), 440 (`--strip-art` for video strips), 576, 580 (`.album-art`), 601-602 (`.artist-hero`), 619, 645, 759, 762 | **Dropped**. Custom properties containing `cqw` (423, 440) are invalid at computed-value time, so `grid-auto-columns: var(--strip-art)` and `.strip-step { top: ... }` fall back to initial values | Compute the content width in Rust (window width − rail − side panel) and set `style: "--cq: {w / 100}px"` on `.content`; replace `22cqw` with `calc(22 * var(--cq))` |
| 2 | `@container` + `container-type` | 103-105, 361, 495, 842-846, 847-852, 853-861 | **Dropped**: none of the responsive variants apply | Breakpoint attribute from Rust (`data-cw="xs|s|m"` on `.content`), rewrite each `@container (max-width: N)` block as `.content[data-cw=...] ...` |
| 3 | `:has()` | 124 (`body:has(.app[data-stars])`), 440 (`.card-strip:has(.video-cards)`), 518 (`.cover:has(> video)`), 650 (`.artist-release-layout:not(:has(.cover))`) | **Whole rule dropped** | Data attributes written by Rust: root `data-stars` background on the outer wrapper, `.card-strip[data-kind="video"]`, `.cover[data-video]`, a full-span class when there is no cover |
| 4 | `transform` with percentages | 239 (`.release-date-pill { transform: translateX(-50%) }`), 427 (`.strip-step { transform: translateY(-50%) }`) | **Whole transform ignored** (render.rs:307-311): the pill is shifted right by half its width, the arrows sit 16 px low | 239: `left: 0; right: 0; margin-inline: auto; width: max-content`; 427: `top: calc(var(--strip-art) / 2 + 3px - 16px)` (button height 32 px) |
| 5 | `position: fixed` | 123 (`#juniper-cosmic-sky`), 294 (`.context-menu`), 302 (`.menu-shade`), 356 (`.resize-shade`), 797 (`.toast`), 801 (`.modal-shade`) | Treated as `absolute` relative to the **direct parent**, and it scrolls with that parent | Render overlays (shade, menus, toast, modal, starfield canvas) as direct children of the full-window root and use `position: absolute`; place context menus from `client_coordinates()` of the opening mousedown |
| 6 | `z-index` across subtrees | 125, 146, 159 (-1), 187, 201, 239, 256, 281, 300 (`.context-menu` 61), 302 (`.menu-shade` 60), 303-304 (61), 354, 356, 428, 461, 465, 467, 552, 605 (-2), 612 (-1), 714, 725, 797, 801, 837; spicy-lyrics 68 | z-index only orders **siblings** (damage.rs:353-380). The new `.menu-shade` (60) / panel (61) scheme only works when the shade and the open panel are siblings; a `.popover-body` inside `.titlebar` is still painted under any later sibling of `.titlebar` (for example `.workspace`), whatever its z-index | Same root-level overlay layer as #5: render the shade and the open panel next to each other under the root |
| 7 | `position: sticky` | 552 (`.track-columns`) | Acts as `relative`; the header scrolls away | Render the header outside the scroll container, as a sibling above the list, with the same grid template |
| 8 | `details`/`summary` | 795 (`.setting-doc summary`; markup in `preferences.rs:120-121`), 8 and 161 (selectors mentioning `summary`) | No toggle on click and closed content is always visible | `button` + `Signal<bool>` + conditional rendering, as already done for the popovers |
| 9 | `input type=range` + `::-webkit-slider-*` + `appearance` | 258-261 (`.now-progress .slider`), 269-278 (`.slider`), 790 (`.switch { appearance: none }`); markup in `controls.rs:604, 685`, `preferences.rs:181, 346` | Range inputs are **not implemented**; every `::-webkit-slider-*` rule is dropped (unknown pseudo-element); `appearance` is gecko-only | Custom slider: track `div` with a fill `div` (`width: var(--level)`) and a thumb; seek with `onmousedown` + `onmousemove` while `held_buttons()` contains Primary, using `client_coordinates().x` minus the slider rect (from the launcher, section 7, or derived from known layout widths). `element_coordinates()` panics, do not call it |
| 10 | `.switch` (checkbox + `::before` knob) | 786, 790-793 | `appearance: none` dropped; blitz paints its own checkbox; `::before` is not generated for `input` | `button role="switch" aria-checked=...` containing a knob `div`; style with `[aria-checked="true"]` |
| 11 | `background-clip: text` + `color: transparent` | spicy-lyrics 38-42 (`.lyric-word[data-word="singing"]`) | `background-clip: text` is **dropped**, `color: transparent` stays: the word being sung is **invisible** (a gradient box is painted behind it) | Two stacked spans: base colour underneath, white copy on top inside an inline-block wrapper with `overflow: hidden; width: var(--word-progress)`; or colour by state only |
| 12 | `select` | 5, 783 (`.extension-card footer select`), 786-789; markup in `preferences.rs:104, 151, 276, 355, 428` | No dropdown control | Custom dropdown (button + option list in the root overlay layer, #5) |
| 13 | `pointer-events: none` | 123, 160 (`.titlebar > :not(.titlebar-drag)`), 161, 184, 243, 264, 463, 490 | Parsed but **ignored by hit testing** (node.rs:716-773): `::before`/`::after` overlays (184, 463), `.now-times` (264) and `.video-buffering` (490) receive the hover and the click | Clicks still bubble to the parent, so cards keep working. The titlebar scheme at 159-161 (`.titlebar-drag` under everything, children `pointer-events: none`) does not work: put `onmousedown → drag_window()` on `.titlebar` itself and call `stop_propagation()` in the child controls' `onmousedown` |
| 14 | `@font-face` from `http://juniper-media.localhost/font` | 1 | Goes to blitz-net/reqwest and fails; when served, the `Inter` name in the rule is ignored (fonts register under their internal family name, document.rs:722); `font-display` ignored | Answer that URL from the custom NetProvider, or register the bytes in `DocumentConfig::font_ctx`; check that the TTF's internal family name is `Inter` |
| 15 | `.app { height: 100dvh }` + `overflow` scrolling regions | 31, 357 (`.content`, `.listen-panel`), 376, 424 (`.one-row`), 732 (`.lyric-scroll`) | Wheel scrolling works on the hovered region, but there are **no scrollbars**, no drag-to-scroll, no keyboard scrolling; horizontal `.one-row` strips only scroll with a horizontal wheel/trackpad | Wire `.strip-step` arrows and lyric auto-scroll to programmatic scrolling (section 7); optional custom scroll thumb |

### Visual degradations (layout intact)

| # | feature | where | 0.7.10 | alternative |
|---|---|---|---|---|
| 16 | `backdrop-filter: blur()` | 244, 640, 802, 809 | No effect | Higher background alpha (`color-mix(... 96%, transparent)`), or a pre-blurred cover image rendered by the app |
| 17 | `filter` | 412 (`.button.primary:hover { filter: brightness(.9) }`); spicy-lyrics 43, 71 | No effect | `background: color-mix(in srgb, var(--play-background) 90%, black)` on hover |
| 18 | `text-shadow` glow | 751; spicy-lyrics 5-6, 27, 35, 42, 46, 71 | No effect | Drop the glow, or a soft `radial-gradient` background behind the active line |
| 19 | `mask-image` fade | spicy-lyrics 7-9, 14 | No effect | Gradient overlay `div`s (`linear-gradient(var(--bg), transparent)`) at the top and bottom of `.lyric-scroll` |
| 20 | `clip-path: inset(... round ...)` | 454, 459, 518, 822 (`.sr-only`) | No effect | `overflow: hidden` + `border-radius` already clips with rounded corners; `.sr-only` already has `overflow: hidden` and 1 px size |
| 21 | `isolation: isolate` | 453, 459, 480, 518, 600 | No effect | Not needed once overlays are siblings |
| 22 | `text-overflow: ellipsis` | 240, 247, 341, 385, 448, 553, 568, 652, 674, 706, 722 | No ellipsis: text is cut at the box edge | Truncate in Rust (character budget) and keep `overflow: hidden` |
| 23 | `-webkit-line-clamp` / `display: -webkit-box` | 470-473 (`.card-editorial`) | Dropped | `max-height: calc(2 * 1.35em); overflow: hidden` plus Rust-side truncation |
| 24 | `scrollbar-width`, `scrollbar-color`, `overscroll-behavior`, `scroll-padding-block` | 327, 357, 376, 424, 731, 732; spicy-lyrics 10, 15 | Dropped or unused | Remove |
| 25 | `font-variant-numeric: tabular-nums` (and the invalid property name `font-variant-numeric-nums` at 291, 547) | 267, 291, 546, 547, 691 | Dropped (gecko-only); `font-feature-settings` is gecko-only too | A font with tabular digits by default for time labels, or fixed-width digit spans |
| 26 | `user-select` | 36, 735, 816, 821 | Dropped; there is no text selection outside inputs in blitz 0.2 | Remove |
| 27 | `accent-color`, `color-scheme` | 16, 35, 41, 50, 134, 483 | No effect | Style controls explicitly |
| 28 | `@media (prefers-reduced-motion: no-preference)` around lyric transitions | 752-758 | Unknown media feature → block never matches: no lyric-line transition/scale | Remove the media wrapper and gate on `[data-motion="true"]`, set from Rust (Windows `SPI_GETCLIENTAREAANIMATION`) |
| 29 | `@media (prefers-reduced-motion: reduce)` | 400, 862 | Never matches (spinner keeps spinning, cover videos not hidden) | Same `data-motion` attribute |
| 30 | `@media (hover: none)` | 437, 505-507 | Never matches (correct on desktop) | Remove |
| 31 | `@property --word-progress` | spicy-lyrics 31-33 | Rule ignored: no initial value | Value is set inline from Rust; use `var(--word-progress, -20%)` as a fallback |
| 32 | `transform-origin: left center` + `scale(1.015)` | 755-757 | Works, but blitz resolves the Y origin against the width (render.rs:322-331) and does not apply the transform to child elements (nested transforms TODO) | Acceptable at 1.5 %; otherwise drop the scale |
| 33 | `opacity` on containers | 130, 179, 189, 214, 243, 288, 311, 413, 430, 500, 523, 671; spicy-lyrics 51 | Any element with opacity < 1 is clipped to its padding box (render.rs:225-229) | Keep overflowing content (pills, menus) out of translucent ancestors |
| 34 | `.spinner` infinite animation | 397-399 | Works, but while any spinner is in the document the window redraws every vsync (section 8), even when it is scrolled out of view | Remove spinners from the tree when idle (already conditional), avoid hidden-but-mounted spinners |

### Selectors that never match (pseudo-classes that are always false in blitz 0.2)

| pseudo-class | where | effect | alternative |
|---|---|---|---|
| `:focus-visible` | 8, 211, 236, 249, 254, 260, 261, 310, 456, 465, 485, 678, 733, 744; spicy-lyrics 52 | No keyboard focus ring | `:focus` for real text inputs; `data-kbd-focus` set by the app for buttons |
| `:focus-within` | 246, 266, 379, 435, 502, 504, 529, 557, 664; spicy-lyrics 13 | The `:hover` half of these selectors still works; focus-driven reveal and the `.search-field` focus border do not | `.search-field:hover` or a `data-focused` attribute driven by input clicks |
| `:enabled` | 236, 309, 574, 594, 630, 635, 678, 744, 750; spicy-lyrics 52 | **Every `:hover:enabled` rule is dead** (menu items, track title underline, album and artist-hero buttons, lyric lines) | `:hover:not([disabled])` |
| `:disabled` | 7, 179, 214, 237, 270, 288, 311, 413, 555; and `:not(:disabled)` at 235, 287, which always matches | Disabled styling never applies | `[disabled]` attribute selector |

### Works as-is

CSS variables and the theme system; `color-mix()` (21-22, 45, 54-59, 64, 87, 97, 126-131, 143, 223, 235, 242, 297,
551, 615, 639, 697, 712, 724, 727, 747, 804, 808; spicy-lyrics 63); `calc()/clamp()/min()/max()`; `100dvh`, `vw`;
grid (`repeat(auto-fill|auto-fit, minmax())`, the `grid` shorthand, `grid-auto-flow: column`); flexbox; `gap`; `inset`
and logical padding/margin; `aspect-ratio`; `object-fit`/`object-position`; `border-radius` with overflow clipping;
`box-shadow`; linear and radial gradients (80, 84, 87, 97, 185, 273, 462, 613, 697, 804; spicy-lyrics 7 as a value
only, 38, 63); `@keyframes spinner-turn` with `rotate(1turn)`; colour transitions; `::before/::after` with
`content: ""`; `:hover`, `:active`, `:is()`, attribute selectors; `[hidden]`; `@media (max-width: ...)` (823, 827,
839); `@media (prefers-color-scheme: light)` (132, follows the Windows app theme via winit); `visibility: hidden`;
`white-space: pre-wrap`; `overflow-wrap: anywhere`; `letter-spacing`.

### Not CSS, but blocking in the same files' consumers

* `src/desktop/cosmic-sky.js` and `src/desktop/events.js` cannot run: `eval` is a no-op (`contexts.rs:19-21`). The
  starfield becomes a `CustomPaintSource` (section 6); the remaining event glue has to move to Rust.
* `video` (cover videos, music video page) and `iframe` are not rendered; animated covers need a decoder feeding a
  `CustomPaintSource`.
* Handlers in `src/**/*.rs` that never fire in 0.7.10: `onchange` (9), `onmounted` (4), `onwheel` (2),
  `oncontextmenu` (6), `ondoubleclick` (1), `onpointerdown` (1), `onsubmit` (3). `onkeydown` (10) fires only on the
  focused text input, not as a global shortcut handler (section 3).
