# Writing Juniper extensions and themes

Juniper Music can load extensions and themes written by third-party developers. This guide is
the reference for **plugin API version 1**. You write a package as a folder with a `plugin.json`
manifest, stylesheets and, for an extension, a declarative page. Juniper lists it in
**Настройки → Расширения** next to the built-in items, with a «Сторонний» badge. The user turns it on there.

Two complete examples ship with the source:

| Package | Folder | What it shows |
|---|---|---|
| Now Playing Card (extension) | [`examples/plugins/now-playing`](../examples/plugins/now-playing) | A sidebar page bound to playback, player buttons, a song-menu item, settings, a scoped stylesheet, and WebAssembly logic that counts songs, remembers them and announces them |
| Rose Quartz (theme) | [`examples/plugins/rose-quartz`](../examples/plugins/rose-quartz) | Colour tokens, light appearance, a scoped stylesheet |
| Last.fm (bundled extension) | [`assets/plugins/lastfm`](../assets/plugins/lastfm) | The `network` permission: signed HTTPS calls, a browser sign-in with `open_url`, a `secret` setting, a retry queue in storage, all in dependency-free Rust (`logic/`) |

The implementation is in `src/desktop/plugins.rs` and `src/desktop/plugins/`. The tests in
`src/desktop/plugins/tests.rs` load both examples from disk and drive them in the whole app,
headless.

## Contents

1. [Install and develop](#install-and-develop)
2. [Package layout](#package-layout)
3. [The manifest](#the-manifest)
4. [Permissions and the sandbox](#permissions-and-the-sandbox)
   * [Network](#network)
5. [Themes: colour tokens and CSS](#themes-colour-tokens-and-css)
6. [Extension stylesheets](#extension-stylesheets)
7. [Contribution points](#contribution-points)
   * [Translations](#translations)
8. [Views and templates](#views-and-templates)
9. [Events and logic](#events-and-logic)
10. [Versioning and compatibility](#versioning-and-compatibility)
11. [Troubleshooting](#troubleshooting)

## Install and develop

To install a package, put its folder in the plugins folder:

```
%LOCALAPPDATA%\JuniperMusic\plugins\<any-folder-name>\plugin.json
```

You can open the folder from **Настройки → Расширения и темы → Открыть папку расширений**.
Reopening the catalogue rescans the manifest and referenced files in the background. Disabling
an extension keeps its files and settings. Juniper loads subfolders containing a `plugin.json`, in name order,
and skips folders whose names start with a dot.

While you develop, point Juniper at your working folder instead:

```bash
JUNIPER_PLUGINS=/path/to/my-packages juniper-music
```

`JUNIPER_PLUGINS` replaces the plugins folder for that run. The folder you name holds package
folders, the same as the real plugins folder does.

A package that fails to load never runs. It is listed under the catalogue toolbar
(«Не загрузились: …») with the reason, for example a misspelt field, an unknown permission or a
stylesheet with an address in it.

## Package layout

```
now-playing/
├── plugin.json      the manifest (required)
├── preview.png      card picture, square, PNG, at most 512 KB (optional)
├── style.css        stylesheets named by the manifest (optional)
└── now_playing.wasm the extension's logic, WebAssembly (optional)
```

Every file the manifest names must be inside the package folder: a relative path with `/`
separators and no `..`, drive letters or backslashes. Links that resolve outside the folder are
refused. Other files, such as your sources or a README, are ignored.

Size limits: `plugin.json` 64 KB, each stylesheet 256 KB (after comments are removed),
`preview.png` 512 KB, the `main` module 4 MB.
For live reloads, Juniper reuses identical versions and keeps at most 512 distinct external
package revisions with a total payload of 128 MiB per process. Restart to clear old revisions.

## The manifest

`plugin.json` is JSON in UTF-8. Unknown fields are an error, so a typo fails loudly instead of
being silently ignored.

[`plugin-manifest.schema.json`](plugin-manifest.schema.json) is a JSON Schema of this format for
editors and CI. Point your editor at it (VS Code: `"json.schemas"` in the settings, with
`"fileMatch": ["plugin.json"]`) rather than adding a `$schema` key, which Juniper refuses like any
other unknown field. Juniper's own checks are the authority: a few rules, such as no control
characters or translations naming only the package's own settings, are not in the schema. The test
`desktop::plugins::schema_tests` keeps the schema in step with the code.

```json
{
  "api": 1,
  "id": "dev.example.now-playing",
  "kind": "extension",
  "name": "Now Playing Card",
  "version": "1.0.0",
  "author": "Juniper Examples",
  "description": "Страница с текущей песней и кнопками.",
  "tags": ["пример", "плеер"],
  "homepage": "https://example.com/now-playing",
  "updated": "2026-12-06",
  "permissions": ["now-playing", "playback-control"],
  "preview": "preview.png",
  "styles": ["style.css"],
  "settings": [],
  "contributes": {}
}
```

| Field | Required | Meaning |
|---|---|---|
| `api` | yes | The plugin API version the package targets. Juniper refuses versions newer than it implements (currently `1`). |
| `id` | yes | Globally unique, reverse-DNS style: lowercase Latin letters and digits in parts joined by `.` or `-`, 3–64 characters, e.g. `com.yourname.lyrics-counter`. Cannot start with `juniper`, `builtin` or `theme-`. |
| `kind` | yes | `extension` or `theme`. |
| `name`, `author` | yes | Shown on the card, up to 48 characters each. |
| `version` | yes | `MAJOR.MINOR.PATCH`, optionally `-pre.1`. |
| `description` | no | Up to 240 characters. |
| `tags` | no | Up to 5 tags, 20 characters each. They are searchable in the catalogue. |
| `homepage` | no | An `https://` address, shown as «Исходный проект». |
| `updated` | no | `YYYY-MM-DD`, used by the «сначала недавно обновлённые» sort. |
| `permissions` | no | See [Permissions](#permissions-and-the-sandbox). Themes have none. |
| `network` | with `network` | The hosts the `network` permission reaches, up to 16: `api.example.com`, or `*.example.com` for its subdomains. See [Network](#network). Required with the permission, refused without it. |
| `preview` | no | A PNG for the card and the dialog. |
| `styles` | no | Extensions only: up to 8 stylesheets, applied while the extension is on. |
| `theme` | themes | See [Themes](#themes-colour-tokens-and-css). Required for `kind: "theme"`, refused otherwise. |
| `settings` | no | Extensions only: the options shown in the package's dialog. See [Settings](#settings). |
| `contributes` | no | Extensions only: a `page` and `menu` items. See [Contribution points](#contribution-points). |
| `main` | no | Extensions only: a WebAssembly module in the package, the extension's logic. See [Events and logic](#events-and-logic). |
| `translations` | no | The package's text in other interface languages. See [Translations](#translations). |

A theme has only the `theme` section. `main`, `styles`, `permissions`, `settings` and
`contributes` are refused for themes.

## Permissions and the sandbox

A package sees nothing and does nothing unless its manifest lists a permission for it. The
catalogue dialog shows each permission to the user in plain words before they turn the package on.

| Permission | Grants |
|---|---|
| `now-playing` | The current song (`id`, `title`, `artist`, optional `main_artist`, `album`, `duration`, `release_date`, `genre`, `explicit`) and the playback state and position. |
| `lyrics` | The line of the current song's synced lyrics being sung, and the next one. |
| `navigation` | Which page is open, and opening the app's main pages. |
| `playback-control` | `player:*` actions: play, pause, toggle, next and previous. |
| `notifications` | Short messages at the bottom of the window, prefixed with the package's name. |
| `storage` | Up to 64 KB of the package's own data as JSON, kept between launches. |
| `network` | HTTPS requests (`http`) to the hosts in the manifest's `network` list, and opening those hosts in the browser (`open_url`). The dialog lists the hosts. See [Network](#network). |

Some things are not part of the API, whatever the permissions:

* **No account data.** Packages never see Apple Music tokens, cookies, the core session, Windows
  Credential Manager entries, the YouTube or Spicy Lyrics keys, the storefront, the library or
  the queue. Juniper builds the data it shows packages from a fixed list of fields.
  `templates_see_only_what_the_permissions_grant` in the tests checks that no account field
  appears.
* **No network from CSS, and none at all without `network`.** Package CSS cannot load anything:
  `@import`, `image-set()`, `src()` and any `url()` other than an inline `data:image/…` are
  refused. So are addresses (`//`), backslash escapes and HTML entities, which could spell those
  back. This also blocks the attribute-selector trick that leaks field values through background
  requests. A package's logic reaches the network only through `http`, with the `network`
  permission, and only the hosts it lists.
* **No files.** A package reads only its own folder, and only the files its manifest names.
  Storage goes to `%LOCALAPPDATA%\JuniperMusic\plugin-data\<id>.json`, which only Juniper writes.
* **No markup or scripts in the window.** Pages and menu items are declarative. Juniper draws them
  with its own components, so a package cannot add HTML, event handlers or JavaScript.
* **No settings of others.** A package reads and writes only its own settings and storage.

Every host call is checked against the permissions again when it is made. A call the package did
not declare a permission for is refused (-1, with the reason in its log) and does nothing. See
`host_calls_check_the_permissions` and `the_runtime_holds_modules_to_their_limits` in the tests.

### Network

A package that talks to a web service lists the permission and the hosts:

```json
"permissions": ["network", "storage"],
"network": ["ws.audioscrobbler.com", "*.last.fm"]
```

* **Hosts.** Each entry is a domain name in lower case (`api.example.com`), or `*.` and a domain
  of at least two labels (`*.example.com`), which covers every subdomain of `example.com` but
  not `example.com` itself. No scheme, port, path, IP address, `localhost` or names of the local
  network (`.local`, `.lan`, `.internal`, `.home`, `.corp`, `.arpa`, `.test`, `.invalid`). At most
  16 entries. The package's dialog shows the list beside the permission («Обращается к сайтам из
  списка: …»), so the user sees where it goes before turning it on.
* **HTTPS on port 443 only.** `http://`, other ports, IP literals and user names in the address
  are refused. A name that resolves to a loopback, private, link-local or other internal address
  is refused at connection time too, so a listed name cannot be pointed at the user's network.
* **Redirects** are followed (up to 5) only to listed hosts over HTTPS; any other redirect ends
  the request with an error.
* **Nothing of Juniper's goes along.** Requests leave from a client of their own: no cookies
  (none are kept, and `Set-Cookie` is removed from responses), no Apple Music or other app
  tokens, no `Referer`. The package sets its own headers, except `Host`, `Cookie`,
  `Content-Length`, `Transfer-Encoding`, `Connection`, `Upgrade`, `Expect`, `TE`, `Trailer`,
  `Keep-Alive`, `Proxy-*` and `Sec-*`. The `User-Agent` is `JuniperMusic-Plugin/1` unless the
  package sets one.
* **Limits.** 10 seconds per request (connecting, sending and reading the body), 1 MB of response
  body, 32 requests a minute per package, 32 headers of up to 4 KB, and the 64 KB limit of every
  host call argument for the request itself.

The request blocks the package's own thread until it is done (at most 10 s); the window and the
other packages never wait for it. Events that arrive meanwhile queue up as usual.

## Themes: colour tokens and CSS

```json
{
  "api": 1,
  "id": "dev.example.rose-quartz",
  "kind": "theme",
  "name": "Rose Quartz",
  "version": "1.0.0",
  "author": "Juniper Examples",
  "preview": "preview.png",
  "theme": {
    "appearance": "light",
    "tokens": { "accent": "#d6336c", "bg": "#fbf3f5", "surface": "#ffffff", "text": "#2b1d22" },
    "css": "theme.css"
  }
}
```

**Applying a theme.** «Применить» replaces the active palette. Choosing a built-in palette or
removing the theme brings the palette back. If the package is uninstalled while it is in use,
Juniper falls back to the saved palette.

**`appearance`.** `dark` (the default) or `light` sets `data-theme` on the window, which decides
the light or dark variant of every built-in component. Black Cosmic Sky keeps the window dark
whatever the theme.

**`tokens`.** Tokens are the design tokens every Juniper component reads. Juniper writes them as
custom properties on `#juniper`, where they override the built-in palette. Only the public tokens
below are accepted. Values must be a colour (`#hex`, `rgb()`, `hsl()`, `oklch()`, `color-mix()`, a
`var(--token)` or a named colour) or, for the radii, a length.

| Token | Colours |
|---|---|
| `bg` | The page behind the content. |
| `rail`, `rail-text` | The sidebar and its text. |
| `bar` | The title bar. |
| `surface` | Cards, panels and dialogs. |
| `raised` | Raised controls and selected tabs. |
| `flyout` | Menus and popovers. |
| `text`, `muted` | Body text and secondary text. |
| `accent`, `accent-text`, `accent-tint`, `on-accent` | The accent, accent-coloured text, a light accent wash, and text on an accent fill. |
| `border`, `hover`, `pressed` | Hairlines and the hover and pressed fills of rows and buttons. |
| `track` | The unfilled part of sliders and progress bars. |
| `play-background`, `play-foreground` | The play button. |
| `artist-page` | The artist page background. |
| `modal-shade` | The shade behind dialogs. |
| `glass`, `glass-strong`, `glass-bar` | The fills of Liquid Glass panels. |
| `now-radius`, `control-radius` | Corner radii of the song capsule and of form controls (lengths). |

**`css`.** An optional stylesheet, applied after the app's own stylesheets while the theme is
active. Scope every rule to the theme's attribute so nothing leaks while another theme is in use:

```css
#juniper[data-plugin-theme="dev.example.rose-quartz"] .now { border-radius: var(--now-radius); }
```

Stable selectors you can rely on in API version 1:

| Selector | Element |
|---|---|
| `#juniper` | The window root. It carries `data-theme`, `data-plugin-theme`, `data-glass`, `data-collapsed` and `data-compact`. |
| `.titlebar`, `.now`, `.now-progress` | The title bar, the song capsule and its progress bar. |
| `.sidebar`, `.sidebar .nav-item`, `.nav-item[aria-current="page"]` | The sidebar and its buttons. |
| `.content` | The page area. |
| `.listen-panel` | The lyrics and queue panel. |
| `.modal`, `.toast`, `.context-menu` | Dialogs, notifications and menus. |
| `.button`, `.button.primary` | Buttons. |
| `.plugin-page[data-plugin="<id>"]` | An extension's page (see below). |

Other class names are internal and may change between Juniper releases.

The renderer is Blitz, not a browser. Custom properties, `color-mix()`, gradients, flex, grid and
`backdrop-filter` work; `mask-image` does not. Check your theme in Juniper itself.

## Extension stylesheets

`styles` work like a theme's `css` and follow the same sandbox rules. They apply while the
extension is on, whatever theme is active. Scope rules to your own page or menu items:

```css
.plugin-page[data-plugin="dev.example.now-playing"] .plugin-column { max-width: 420px; }
```

## Contribution points

### Page

`contributes.page` adds a button to the sidebar (under the queue) and a page in the content area:

```json
"page": {
  "title": "Сейчас играет",
  "icon": "note",
  "view": { "type": "column", "children": [ { "type": "heading", "text": "{track.title}" } ] }
}
```

* `title`: up to 32 characters, used for the button, its tooltip and the page heading.
* `icon`: one of `note`, `star`, `home`, `browse`, `library`, `album`, `artist`, `playlist`,
  `history`, `lyrics`, `queue`, `info`. The default is `note`.
* `view`: what the page shows. See [Views and templates](#views-and-templates).

The page is rendered as `section.plugin-page[data-plugin="<id>"]`. It is redrawn as playback
moves, so templates such as `{playback.position_text}` stay current.

### Menu items

`contributes.menu` adds up to 4 items to the «…» menu of every song (the title bar capsule and
song lists):

```json
"menu": [ { "id": "remember", "label": "Запомнить песню", "where": "track" } ]
```

Choosing the item sends the package a `menu` event with the item's `id` and the song it was
chosen for. The user picked that song, so the event carries it even without `now-playing`.

### Settings

`settings` lists options shown in the package's dialog in the catalogue once it is installed.
Values are saved in Juniper's settings, normalized to the declared type, and readable in
templates as `{settings.<key>}`:

```json
"settings": [
  { "key": "announce", "label": "Сообщать о новой песне", "hint": "Короткое уведомление.", "type": "toggle", "default": false },
  { "key": "style", "label": "Вид", "type": "choice", "default": "full",
    "options": [ { "value": "full", "label": "Полный" }, { "value": "compact", "label": "Компактный" } ] },
  { "key": "greeting", "label": "Заголовок", "type": "text", "default": "Сейчас играет", "max-length": 40 },
  { "key": "size", "label": "Размер", "type": "number", "min": 12, "max": 32, "step": 2, "default": 18 }
]
```

| `type` | Control | Value |
|---|---|---|
| `toggle` | A switch | `true` or `false` |
| `choice` | A dropdown (1–12 options) | One of the `value`s |
| `text` | A text field (`max-length` 1–2000, default 200) | A string |
| `number` | A slider (`min` < `max`, `step` ≥ 0) | A number, clamped and stepped |
| `secret` | A masked text field (`max-length` 1–2000, default 200; no `default`) | A string |

Keys use `a-z`, `0-9`, `-` and `_`, up to 40 characters. A package has at most 24 settings.

A `secret` is for API keys, shared secrets and passwords of the package's own service:

```json
{ "key": "api_secret", "label": "Shared secret", "type": "secret", "max-length": 64 }
```

The dialog shows it as a password field. It is kept in Juniper's settings file like the other
settings (not encrypted) and sent to the package's logic in `start` and `settings` events, but it
is never filled into templates: `{settings.api_secret}` reads as nothing, so a view cannot put it
on screen by accident.

### Translations

Juniper's interface is Russian or English (Settings → Основные / General → «Язык интерфейса»;
«Как в системе» follows the Windows display language). The text fields of `plugin.json` are
the package's base text, shown in any language without a translation of its own. `translations`
adds the text for other languages, keyed by language code (`en`, `ru`; up to 16 languages; an
unknown code is kept and simply never shown):

```json
"translations": {
  "en": {
    "name": "Lyrics Counter",
    "description": "Counts the lines of the current song.",
    "tags": ["lyrics", "stats"],
    "note": "Its other options are in the Lyrics section.",
    "page-title": "Counter",
    "menu": { "remember": "Remember song" },
    "settings": {
      "mode": {
        "label": "Mode",
        "hint": "What to count.",
        "options": { "lines": "Lines", "words": "Words" }
      }
    }
  }
}
```

Every field is optional; a missing one falls back to the base text. The catalogue shows (and
searches) the current language's name, description and tags; the dialog its note and settings;
the sidebar its page title; the song menu its menu labels. Translations follow the limits of the
text they replace (name 48, description 240, note 160, 5 tags of 20, page title 32, menu label
40, setting label 60, hint 160, option label 40 characters), and may only name the package's own
menu item ids, setting keys and choice values: anything else refuses the whole package, like any
other manifest error. A package written in English can translate itself into Russian with an
`"ru"` entry the same way.

Text the package's logic puts in its views is not translated by Juniper.

## Views and templates

A view is a tree of the nodes below, at most 200 nodes and 8 levels deep. Juniper draws each node
with its own component.

| Node | Fields | Drawn as |
|---|---|---|
| `column` | `children` | A vertical stack (`.plugin-column`) |
| `row` | `children` | A wrapping horizontal row (`.plugin-row`) |
| `heading` | `text` | A section heading (`.plugin-heading`) |
| `text` | `text`, `tone`: `normal`, `muted` or `accent` | A paragraph (`.plugin-text[data-tone]`) |
| `button` | `label`, `action`, `primary` | A button (`.plugin-button[data-action]`) |
| `progress` | `value` (0 to 1, a number or a template), `label` | A bar (`.plugin-progress`) |
| `divider` | none | A hairline |

A button's `action` is one of:

* `player:toggle`, `player:play`, `player:pause`, `player:next` or `player:previous`. Juniper
  carries these out itself when the package has `playback-control`; otherwise the button is
  disabled.
* Your own key (`a-z0-9-_`), which sends the package an `action` event.

**Templates.** Every `text`, `label` and `value` can hold `{path}` placeholders, filled from what
the package may read. `{{` and `}}` write literal braces. A path the package may not read, or that
does not exist, reads as nothing.

| Path | Needs | Example |
|---|---|---|
| `track.title`, `track.artist`, `track.main_artist` (optional), `track.album`, `track.genre`, `track.release_date` | `now-playing` | `Первая песня` |
| `track.duration` (ms), `track.duration_text` | `now-playing` | `200000`, `3:20` |
| `track.explicit` | `now-playing` | `да` / `нет` |
| `playback.state` | `now-playing` | `idle`, `buffering`, `playing`, `paused`, `ended`, `error` |
| `playback.position` (ms), `playback.position_text`, `playback.progress` (0–1) | `now-playing` | `50000`, `0:50`, `0.25` |
| `lyrics.line`, `lyrics.next`, `lyrics.index` | `lyrics` | `Строка песни` |
| `view` | `navigation` | `home`, `browse`, `library`, `favorites`, `queue`, `recent`, `settings`, `collection`, `plugin:<id>` |
| `settings.<key>` | none | Your setting's value (not for `secret` settings) |

The Now Playing Card example is entirely declarative:

```json
{ "type": "column", "children": [
  { "type": "heading", "text": "{settings.greeting}" },
  { "type": "text", "text": "{track.title}", "tone": "accent" },
  { "type": "text", "text": "{track.artist} — {track.album}", "tone": "muted" },
  { "type": "progress", "value": "{playback.progress}", "label": "Позиция в песне" },
  { "type": "text", "text": "{playback.position_text} / {track.duration_text}", "tone": "muted" },
  { "type": "row", "children": [
    { "type": "button", "label": "Назад", "action": "player:previous" },
    { "type": "button", "label": "Пауза / играть", "action": "player:toggle", "primary": true },
    { "type": "button", "label": "Дальше", "action": "player:next" }
  ] }
] }
```

## Events and logic

A page, menu items and settings need no code. When an extension has to react to something (count
songs, keep a list, announce a track), its manifest names a WebAssembly module in `main`, and
Juniper calls it with events. Juniper runs the module in [wasmi](https://github.com/wasmi-labs/wasmi),
an interpreter written in Rust. The module gets nothing but the host calls listed below.

### What the module can and cannot do

* **No WASI.** No files, random numbers, environment or threads; the time only from `now`, and
  the network only through `http` with the `network` permission. A module that imports anything
  other than the `juniper` calls below fails to start.
* **Fuel.** Each event, and the module's start, may run about 20 million instructions. A handler
  that runs longer, such as an endless loop, is stopped with «превышен лимит вычислений на одно
  событие».
* **Memory.** At most 16 MB of linear memory, one memory and one table. `memory.grow` beyond that
  returns -1 inside the module.
* **Its own thread.** Each package's module runs on a thread of its own, one event at a time, in
  the order they happened. The window never waits for a package: a slow or stuck handler holds up
  only that package, and the others go on getting their events.
* **Calls take effect when the handler returns.** Notifications, views, navigation and player
  actions from one event are applied together, on the app's next frame after the handler ends.
* **A queue of 64 events.** If a package falls that far behind, newer events are dropped and its
  log says «очередь событий переполнена». Keep handlers short.

### The ABI (version 1)

The module exports:

| Export | Signature | Meaning |
|---|---|---|
| `memory` | memory | The module's linear memory. |
| `juniper_alloc` | `(len: i32) -> i32` | Returns a buffer of `len` bytes. Juniper writes the event's JSON there. |
| `juniper_event` | `(ptr: i32, len: i32) -> i32` | Handles one event, UTF-8 JSON at `ptr`. Return 0. Any other value stops the package. |

It may import, from module `juniper` (strings are UTF-8 pointer and length):

| Import | Signature | Needs | Effect |
|---|---|---|---|
| `log` | `(ptr, len) -> i32` | none | A line in the package's log, shown in its dialog (last 50 lines are kept). |
| `set_view` | `(ptr, len) -> i32` | a page | Replaces the page's view with this JSON view; `null` brings back the manifest's. Templates keep working in it. |
| `notify` | `(ptr, len) -> i32` | `notifications` | A notification of up to 120 characters for 5 s. |
| `player` | `(ptr, len) -> i32` | `playback-control` | `toggle`, `play`, `pause`, `next` or `previous`. |
| `navigate` | `(ptr, len) -> i32` | `navigation` | Opens `home`, `browse`, `library`, `favorites`, `queue`, `recent`, `settings` or `plugin` (its own page). |
| `storage_set` | `(key_ptr, key_len, json_ptr, json_len) -> i32` | `storage` | Saves a JSON value under a key (`a-z0-9-_`); `null` deletes it. 64 KB in total. |
| `storage_get` | `(key_ptr, key_len, out_ptr, out_cap) -> i32` | `storage` | Returns the length of the value's JSON (`null` when unset) and writes it to `out` if it fits in `out_cap` bytes. Call again with a bigger buffer if not. |
| `http` | `(req_ptr, req_len, out_ptr, out_cap) -> i32` | `network` | Makes an HTTPS request and returns the length of the response's JSON, writing it to `out` if it fits, like `storage_get`. See below. |
| `open_url` | `(ptr, len) -> i32` | `network` | Opens an `https://` address on a listed host in the user's browser, for sign-in pages. Only while handling an `action` or `menu` event (a click of the user), once per event. |
| `now` | `() -> i64` | none | The time in milliseconds since the Unix epoch. |

Each call returns 0 (or a length) on success. It returns -1 when it is refused: a missing
permission, a bad argument or an argument over 64 KB. The reason goes to the package's log as
«отказано: …», and the module carries on.

The host's calls (`notify`, `player`, `navigate`, `set_view`, `open_url`) take effect after
`juniper_event` returns. `http` is the exception: it runs while the handler waits, and the
handler reads the response right away.

### HTTP requests

The request is a JSON object:

```json
{"method": "POST", "url": "https://ws.audioscrobbler.com/2.0/",
 "headers": {"Content-Type": "application/x-www-form-urlencoded"}, "body": "method=track.scrobble&…"}
```

`method` is `GET` (the default) or `POST`; `headers` and `body` are optional, and a `GET` has no
body. Unknown fields are refused. The response:

```json
{"status": 200, "headers": {"content-type": "application/json"}, "body": "{…}"}
```

Header names are in lower case; repeated headers are joined with `, `. The body is text (invalid
UTF-8 is replaced). When the request got no response at all (no connection, a timeout, a
response over 1 MB, a refused redirect) `status` is `0` and `error` says why:

```json
{"status": 0, "headers": {}, "body": "", "error": "operation timed out"}
```

So -1 means Juniper refused the request (host not listed, `http://`, an IP address, a forbidden
header, more than 32 requests a minute, no `network` permission: the reason is in the log), and
a response with `status: 0` means the request was allowed but failed on the way.

**A buffer too small.** When the response does not fit in `out_cap`, `http` returns its length
and keeps it. Call `http` again with **the same request bytes** and a buffer that large: the kept
response is written without the request going out again (a `POST` is never sent twice). Any other
request, or the end of the event, drops the kept response.

```rust
fn http(request: &str) -> Option<String> {
    let mut buffer = vec![0u8; 4096];
    loop {
        let length = unsafe { juniper_http(request.as_ptr(), request.len(), buffer.as_mut_ptr(), buffer.len()) };
        if length < 0 {
            return None; // refused, see the log
        }
        if length as usize <= buffer.len() {
            buffer.truncate(length as usize);
            return String::from_utf8(buffer).ok();
        }
        buffer.resize(length as usize, 0);
    }
}
```

**Signing in.** A service that signs users in in the browser (OAuth-style, or Last.fm's token
flow) fits the API like this: a «Войти» button of the page sends an `action`; the handler gets a
token with `http` and opens the service's sign-in page with `open_url`; a second button («Я
вошёл») exchanges the token for a session with `http`, and the package keeps the session in
`storage`. The bundled Last.fm package does exactly this; its logic is in
[`assets/plugins/lastfm/logic`](../assets/plugins/lastfm/logic), with an MD5 and a JSON reader
of its own and no dependencies.

### A minimal module in Rust

```rust
#[link(wasm_import_module = "juniper")]
unsafe extern "C" {
    fn notify(ptr: *const u8, len: usize) -> i32;
}

static mut EVENT: Vec<u8> = Vec::new();

#[unsafe(no_mangle)]
pub extern "C" fn juniper_alloc(len: usize) -> *mut u8 {
    unsafe {
        let event = &mut *std::ptr::addr_of_mut!(EVENT);
        event.resize(len, 0);
        event.as_mut_ptr()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn juniper_event(ptr: *const u8, len: usize) -> i32 {
    let event = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr, len)) };
    if event.contains(r#""type":"track""#) {
        let text = "Новая песня!";
        unsafe { notify(text.as_ptr(), text.len()) };
    }
    0
}
```

```toml
[lib]
crate-type = ["cdylib"]

[profile.release]
opt-level = "z"
lto = true
panic = "abort"
strip = true
```

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
```

Copy `target/wasm32-unknown-unknown/release/<name>.wasm` into the package, and name it in `main`.
The complete example is [`examples/plugins/now-playing/logic`](../examples/plugins/now-playing/logic).
It has no dependencies; a real plugin can use `serde_json` to read events. Any language that
compiles to WebAssembly without WASI works the same way (C, Zig, AssemblyScript, TinyGo).

### Events

Events are JSON objects with a `type`. A package receives only the ones its permissions allow:

| `type` | When | Payload | Needs |
|---|---|---|---|
| `start` | The package was turned on, or Juniper started with it on | `api`, `state` (the template scope) | none |
| `settings` | The user changed one of its settings | `settings` | none |
| `action` | A button of its page with its own key was pressed | `id` | none |
| `menu` | One of its menu items was chosen | `id`, `track` | none |
| `track` | Another song became current | `track` | `now-playing` |
| `playback` | Playback started, paused, stopped or jumped by more than 3 s | `playback` | `now-playing` |
| `lyrics` | The sung line changed | `lyrics` | `lyrics` |
| `navigation` | Another page was opened | `view` | `navigation` |

`state` in `start` and the payloads hold exactly the template paths of
[Views and templates](#views-and-templates). For example:

```json
{"type":"track","track":{"album":"Альбом","artist":"Исполнитель","duration":200000,"duration_text":"3:20","explicit":false,"genre":"","id":"2","release_date":"","title":"Вторая песня"}}
```

A package whose handler traps, runs out of fuel or returns nonzero is stopped until the user turns
it off and on again or restarts Juniper. The reason is shown on its page and in its dialog.

## Versioning and compatibility

* `api: 1` covers everything in this document. Juniper keeps loading `api: 1` packages for as long
  as it supports version 1. New optional fields may arrive in a later minor revision of version 1.
  Anything that changes meaning gets a new `api` number.
* The stable surface for CSS is the token list and the selector table above. Other class names
  are internal.
* Package ids are permanent. A package's settings and storage are keyed by its id, so changing the
  id loses them.

## Troubleshooting

| Message in the catalogue | Fix |
|---|---|
| `plugin.json: unknown field …` | A misspelt field. Field names are kebab-case (`max-length`, not `maxLength`). |
| `нужна версия API N` | The package targets a newer Juniper. |
| `недопустимый id` | Use lowercase reverse-DNS, e.g. `com.you.tool`. |
| `путь … должен вести внутрь пакета` | Use relative paths with `/`, inside the folder. |
| `адреса в CSS запрещены`, `url() … только data:image/…` | Inline images as `data:` URLs; don't load anything over the network. |
| `экранирование «\» в CSS запрещено` | Write characters as they are (`content: "→"`, not `"\2192"`). |
| `токен … не из публичного списка` | Use only the tokens in the table above. |
| `id … уже занят другим пакетом` | Two folders hold the same id. Remove one. |
| `модуль не запустился: …` | The module imports something other than the `juniper` calls (often WASI: build for `wasm32-unknown-unknown`, not `wasm32-wasi`), or its start function failed. |
| `нет экспорта juniper_alloc` / `juniper_event` | Export both with `#[unsafe(no_mangle)] pub extern "C"`, and build a `cdylib`. |
| `превышен лимит вычислений на одно событие` | A handler ran too long. Do less per event. |
| `отказано: нет разрешения …` in the log | Add the permission to `permissions`. |
| `разрешению network нужен список сайтов network…` | List the hosts in `network` next to the permission, or drop both. |
| `сайт «…» в network: …` | Write a bare host name (`api.example.com` or `*.example.com`): no `https://`, port, path or IP. |
| `отказано: сайта … нет в списке network пакета` in the log | Add the host to `network`; a `*.` entry does not cover the bare domain. |
| `отказано: больше 32 запросов в минуту` in the log | Batch requests, or wait and retry later. |
| `отказано: open_url работает только в ответ на нажатие…` | Call `open_url` while handling an `action` or `menu` event. |
