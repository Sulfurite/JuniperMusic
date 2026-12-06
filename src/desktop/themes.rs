//! The bundled Spicetify themes (Dribbblish, Sleek, SharkBlue). Their color.ini schemes become
//! `--spice-<key>` custom properties on `#juniper`, as Spicetify does for Spotify; themes.css
//! adapts each theme's user.css to Juniper's elements, and the parts of Dribbblish's theme.js
//! that make sense here live in this module (the sidebar scroll fade) and in
//! `controls::NowProgress` (the playback-time tooltip).

use crate::model::{Palette, Theme};
#[cfg(feature = "blitz-ui")]
use dioxus::prelude::*;

const DRIBBBLISH: &str = include_str!("../../assets/third-party/spicetify-themes/Dribbblish.ini");
const SLEEK: &str = include_str!("../../assets/third-party/spicetify-themes/Sleek.ini");
const SHARK_BLUE: &str = include_str!("../../assets/third-party/spicetify-themes/SharkBlue.ini");

/// Spotify's own colours, which Spicetify keeps for every key a scheme leaves out
/// (spicetify-cli `utils.BaseColorList`).
const SPOTIFY: [(&str, &str); 18] = [
    ("text", "ffffff"),
    ("subtext", "b3b3b3"),
    ("main", "121212"),
    ("main-elevated", "242424"),
    ("highlight", "1a1a1a"),
    ("highlight-elevated", "2a2a2a"),
    ("sidebar", "000000"),
    ("player", "181818"),
    ("card", "282828"),
    ("shadow", "000000"),
    ("selected-row", "ffffff"),
    ("button", "1db954"),
    ("button-active", "1ed760"),
    ("button-disabled", "535353"),
    ("tab-active", "333333"),
    ("notification", "4687d6"),
    ("notification-error", "e22134"),
    ("misc", "7f7f7f"),
];

/// The scroll box of the sidebar's navigation list.
pub(super) const SIDEBAR_LIST: &str = "sidebar-list";

fn scheme(palette: Palette) -> Option<(&'static str, &'static str)> {
    Some(match palette {
        Palette::Default => return None,
        Palette::NordDark => (DRIBBBLISH, "[nord-dark]"),
        Palette::CatppuccinMocha => (DRIBBBLISH, "[catppuccin-mocha]"),
        Palette::SleekCherry => (SLEEK, "[Cherry]"),
        Palette::SleekDeep => (SLEEK, "[Deep]"),
        Palette::SharkBlue => (SHARK_BLUE, "[Base]"),
    })
}

/// Dribbblish ships a light sibling of each dark scheme; under the light appearance themes.css
/// swaps the `--spice-<key>` colours for these `--spice-light-<key>` ones.
fn light_scheme(palette: Palette) -> Option<(&'static str, &'static str)> {
    match palette {
        Palette::NordDark => Some((DRIBBBLISH, "[nord-light]")),
        Palette::CatppuccinMocha => Some((DRIBBBLISH, "[catppuccin-latte]")),
        _ => None,
    }
}

/// The `key = rrggbb` lines of one section of a color.ini, as lowercase hex without `#`.
fn section(ini: &str, section: &str) -> Vec<(String, String)> {
    let mut colors: Vec<(String, String)> = Vec::new();
    for line in ini
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != section)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
    {
        let Some((key, color)) = line.split_once('=') else {
            continue;
        };
        let color = color.split(';').next().unwrap_or("").trim();
        if color.len() != 6 || !color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let key = key.trim();
        let color = color.to_ascii_lowercase();
        match colors.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 = color,
            None => colors.push((key.to_owned(), color)),
        }
    }
    colors
}

/// Every colour of the palette's scheme, Spotify's defaults filling the keys it leaves out,
/// as lowercase hex without `#`.
pub(super) fn colors(palette: Palette) -> Vec<(String, String)> {
    let Some((ini, name)) = scheme(palette) else {
        return Vec::new();
    };
    let mut colors = section(ini, name);
    // Sleek.user.css `:root` derives these from its own keys.
    let derived: &[(&str, &str)] = match palette {
        Palette::SleekCherry | Palette::SleekDeep => &[
            ("main-elevated", "main"),
            ("highlight", "main-secondary"),
            ("highlight-elevated", "main-secondary"),
        ],
        _ => &[],
    };
    for (key, source) in derived {
        let color = colors.iter().find(|(name, _)| name == source).map(|(_, color)| color.clone());
        if let Some(color) = color.filter(|_| !colors.iter().any(|(name, _)| name == key)) {
            colors.push(((*key).to_owned(), color));
        }
    }
    for (key, color) in SPOTIFY {
        if !colors.iter().any(|(name, _)| name == key) {
            colors.push((key.to_owned(), color.to_owned()));
        }
    }
    colors
}

/// Inline custom properties for `#juniper` (and the palette previews in the settings).
pub(super) fn tokens(palette: Palette) -> String {
    let colors = colors(palette);
    let mut css = String::new();
    for (key, color) in &colors {
        css.push_str(&format!("--spice-{key}:#{color};"));
    }
    if let Some((ini, name)) = light_scheme(palette) {
        for (key, color) in section(ini, name) {
            css.push_str(&format!("--spice-light-{key}:#{color};"));
        }
    }
    let get = |key: &str| colors.iter().find(|(name, _)| *name == key).map(|(_, color)| color);
    // The settings swatches and the WebView slider read these names.
    for (name, key) in [
        ("--preview-bg", "main"),
        ("--preview-rail", "sidebar"),
        ("--preview-accent", "button"),
        ("--theme-progress", "playback-bar"),
    ] {
        if let Some(color) = get(key) {
            css.push_str(&format!("{name}:#{color};"));
        }
    }
    css
}

/// The window theme `#juniper` is drawn in (`data-theme`). Sleek and SharkBlue only have dark
/// schemes, and Black Cosmic Sky (`cosmic`) is black whatever the palette, so they stay dark
/// under the light and system appearances, where the light rules of the other stylesheets
/// (white glass, white chips) would land on dark colours.
pub(super) fn appearance(palette: Palette, theme: Theme, cosmic: bool) -> &'static str {
    match theme {
        _ if cosmic || matches!(palette, Palette::SleekCherry | Palette::SleekDeep | Palette::SharkBlue) => "dark",
        Theme::Dark => "dark",
        Theme::Light => "light",
        Theme::System => "system",
    }
}

/// Dribbblish and Sleek move the progress bar to the edge of the player, across its whole
/// width; in Juniper that is the bottom edge of the title bar.
pub(super) fn edge_progress(palette: Palette) -> bool {
    matches!(
        palette,
        Palette::NordDark | Palette::CatppuccinMocha | Palette::SleekCherry | Palette::SleekDeep
    )
}

fn dribbblish(palette: Palette) -> bool {
    matches!(palette, Palette::NordDark | Palette::CatppuccinMocha)
}

/// Dribbblish's playlist-list fade (theme.js): `top` once scrolled to the end, `bottom` at the
/// start, `full` in between. A list that does not scroll hides nothing and does not fade.
#[cfg_attr(not(feature = "blitz-ui"), allow(dead_code))]
pub(super) fn fade_edges(top: f64, range: f64) -> Option<&'static str> {
    if range < 1.0 {
        None
    } else if top <= 0.5 {
        Some("bottom")
    } else if range - top <= 0.5 {
        Some("top")
    } else {
        Some("full")
    }
}

/// The value of the sidebar's `data-fade` under Dribbblish: measured after each render of the
/// sidebar, after wheel scrolling (Blitz sends no scroll events) and after resizes.
pub(super) fn use_sidebar_fade(palette: Palette) -> Option<&'static str> {
    let enabled = dribbblish(palette);
    #[cfg(feature = "blitz-ui")]
    {
        use super::shell::{WindowEvent, use_window, use_window_events};
        let mut fade = use_signal(|| None::<&'static str>);
        let window = use_window();
        // `use_callback` keeps the closure of the latest render, so `enabled` stays current.
        let measure = use_callback(move |()| {
            if !enabled {
                return;
            }
            let window = window.clone();
            spawn(async move {
                let state = window
                    .scroll_metrics(SIDEBAR_LIST.into())
                    .await
                    .and_then(|[top, range]| fade_edges(top, range));
                if *fade.peek() != state {
                    fade.set(state);
                }
            });
        });
        use_window_events(move |event| {
            if matches!(event, WindowEvent::Wheel { .. } | WindowEvent::Resized) {
                measure.call(());
            }
        });
        if enabled {
            measure.call(());
            return fade();
        }
        None
    }
    #[cfg(not(feature = "blitz-ui"))]
    {
        let _ = enabled;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(palette: Palette, key: &str) -> Option<String> {
        let css = tokens(palette);
        let name = format!("--spice-{key}:");
        let start = css.find(&name)? + name.len();
        Some(css[start..].split(';').next()?.to_owned())
    }

    #[test]
    fn every_scheme_key_becomes_a_custom_property() {
        for (palette, ini, section) in [
            (Palette::NordDark, DRIBBBLISH, "[nord-dark]"),
            (Palette::CatppuccinMocha, DRIBBBLISH, "[catppuccin-mocha]"),
            (Palette::SleekCherry, SLEEK, "[Cherry]"),
            (Palette::SleekDeep, SLEEK, "[Deep]"),
            (Palette::SharkBlue, SHARK_BLUE, "[Base]"),
        ] {
            let keys: Vec<_> = ini
                .lines()
                .map(str::trim)
                .skip_while(|line| *line != section)
                .skip(1)
                .take_while(|line| !line.starts_with('['))
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.trim(), value.split(';').next().unwrap().trim().to_ascii_lowercase()))
                .collect();
            assert!(keys.len() >= 5, "{section}");
            for (key, value) in keys {
                assert_eq!(token(palette, key).as_deref(), Some(format!("#{value}").as_str()), "{section} {key}");
            }
            // Spicetify fills in what the scheme leaves out.
            for (key, _) in SPOTIFY {
                assert!(token(palette, key).is_some(), "{section} lacks {key}");
            }
        }
        assert_eq!(token(Palette::NordDark, "sidebar-text").as_deref(), Some("#434c5e"));
        assert_eq!(token(Palette::NordDark, "notification-error").as_deref(), Some("#bf616a"));
        assert_eq!(token(Palette::CatppuccinMocha, "misc").as_deref(), Some("#45475a"));
        assert_eq!(token(Palette::SleekCherry, "nav-active-text").as_deref(), Some("#131c26"));
        assert_eq!(token(Palette::SleekDeep, "button-secondary").as_deref(), Some("#ffffff"));
        assert_eq!(token(Palette::SleekDeep, "highlight").as_deref(), Some("#06142d"));
        assert_eq!(token(Palette::SleekCherry, "main-elevated").as_deref(), Some("#131c26"));
        assert_eq!(token(Palette::NordDark, "main-elevated").as_deref(), Some("#242424"));
        assert_eq!(token(Palette::SharkBlue, "button").as_deref(), Some("#0573ff"));
        assert_eq!(token(Palette::SharkBlue, "text").as_deref(), Some("#ffffff"));
        assert_eq!(token(Palette::SharkBlue, "subtext").as_deref(), Some("#b3b3b3"));
        assert!(tokens(Palette::Default).is_empty());
        assert!(tokens(Palette::SleekDeep).contains("--theme-progress:#37b778;"));
        assert!(tokens(Palette::NordDark).contains("--preview-rail:#88c0d0;"));
    }

    #[test]
    fn dribbblish_carries_its_light_scheme_and_the_dark_only_themes_stay_dark() {
        // nord-light and catppuccin-latte, for the light appearance.
        assert!(tokens(Palette::NordDark).contains("--spice-light-main:#eceff4;"));
        assert!(tokens(Palette::NordDark).contains("--spice-light-sidebar:#5e81ac;"));
        assert!(tokens(Palette::CatppuccinMocha).contains("--spice-light-main:#eff1f5;"));
        assert!(tokens(Palette::CatppuccinMocha).contains("--spice-light-text:#4c4f69;"));
        // The dark scheme stays the inline one.
        assert_eq!(token(Palette::NordDark, "main").as_deref(), Some("#2e3440"));
        for palette in [Palette::SleekCherry, Palette::SleekDeep, Palette::SharkBlue, Palette::Default] {
            assert!(!tokens(palette).contains("--spice-light-"), "{palette:?}");
        }
        for theme in [Theme::Light, Theme::System, Theme::Dark] {
            for palette in [Palette::SleekCherry, Palette::SleekDeep, Palette::SharkBlue] {
                assert_eq!(appearance(palette, theme, false), "dark");
            }
            assert_eq!(appearance(Palette::NordDark, theme, true), "dark");
        }
        assert_eq!(appearance(Palette::NordDark, Theme::Light, false), "light");
        assert_eq!(appearance(Palette::CatppuccinMocha, Theme::System, false), "system");
        assert_eq!(appearance(Palette::Default, Theme::Light, false), "light");
    }

    #[test]
    fn the_sidebar_fades_where_items_are_hidden() {
        assert_eq!(fade_edges(0.0, 0.0), None);
        assert_eq!(fade_edges(0.0, 120.0), Some("bottom"));
        assert_eq!(fade_edges(40.0, 120.0), Some("full"));
        assert_eq!(fade_edges(120.0, 120.0), Some("top"));
        assert!(!edge_progress(Palette::Default) && !edge_progress(Palette::SharkBlue));
        assert!(edge_progress(Palette::NordDark) && edge_progress(Palette::SleekDeep));
    }
}

/// The themes laid out by Blitz with the app's stylesheets. The markup mirrors
/// `controls::Transport`/`NowProgress` and the shell of `App`.
#[cfg(all(test, feature = "blitz-ui", not(feature = "dioxus-ui")))]
mod layout {
    use super::*;
    use crate::desktop::shell::Headless;
    use std::cell::Cell;

    const WIDTH: f64 = 1100.0;
    const HEIGHT: f64 = 740.0;
    const RAIL: f64 = 220.0;

    thread_local! {
        static CASE: Cell<(Palette, f64, bool)> = const { Cell::new((Palette::Default, 0.0, false)) };
        static FADE: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    fn app() -> Element {
        let (palette, progress, edge) = CASE.get();
        let style = format!(
            "--window-width:{WIDTH}px;--window-height:{HEIGHT}px;--cq:8px;--rail-width:{RAIL}px;{}",
            tokens(palette)
        );
        let bar = rsx! {
            div { id: "progress", class: "now-progress", style: "--progress:{progress}%",
                div { class: "now-times", time { "1:00" } time { "3:00" } }
                div { class: "native-slider", style: "--level:{progress}%",
                    div { id: "track", class: "native-slider-track", div { class: "native-slider-fill" } }
                    div { class: "native-slider-thumb" }
                }
                span { id: "tooltip", class: "progress-tooltip", "1:00 / 3:00" }
            }
        };
        rsx! {
            div { id: "juniper", class: "app", "data-renderer": "native", "data-theme": "dark",
                "data-palette": palette.key(), "data-glass": "true", "data-collapsed": "false", style,
                header { id: "bar", class: "titlebar",
                    div { class: "transport-start",
                        div { class: "player-controls", button { class: "icon-button play-button", "P" } }
                    }
                    div { id: "now", class: "now",
                        span { class: "cover now-art" }
                        div { class: "now-meta", div { class: "now-heading", strong { class: "now-title", "Song" } } }
                        if !edge { {bar.clone()} }
                    }
                    if edge { {bar} }
                    div { class: "title-end", div { class: "window-actions", button { class: "icon-button", "x" } } }
                }
                div { class: "workspace",
                    aside { id: "sidebar", class: "sidebar", "data-fade": FADE.get(),
                        nav { id: SIDEBAR_LIST, div { class: "nav-group", button { id: "nav", class: "nav-item", "Home" } } }
                        div { class: "sidebar-foot", button { class: "nav-item", "Settings" } }
                    }
                    main { id: "content", class: "content", p { "Page" } }
                }
            }
        }
    }

    fn render(palette: Palette, progress: f64) -> Headless {
        CASE.set((palette, progress, edge_progress(palette)));
        FADE.set(None);
        Headless::new(app, WIDTH as u32, HEIGHT as u32)
    }

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() <= 0.5
    }

    #[test]
    fn dribbblish_floats_the_title_bar_and_page_as_a_card_beside_the_sidebar() {
        for palette in [Palette::NordDark, Palette::CatppuccinMocha] {
            let doc = render(palette, 40.0);
            let bar = doc.rect("#bar").unwrap();
            let content = doc.rect("#content").unwrap();
            let sidebar = doc.rect("#sidebar").unwrap();
            // 10 px from the top and right, starting where the sidebar ends.
            assert!(close(bar.x, RAIL) && close(bar.y, 10.0), "{bar:?}");
            assert!(close(bar.x + bar.width, WIDTH - 10.0) && close(bar.height, 61.0), "{bar:?}");
            assert!(close(content.x, RAIL) && close(content.y, bar.y + bar.height), "{content:?}");
            assert!(close(content.x + content.width, WIDTH - 10.0), "{content:?}");
            assert!(close(content.y + content.height, HEIGHT - 10.0), "{content:?}");
            // The sidebar runs the full height of the window.
            assert!(close(sidebar.y, 0.0) && close(sidebar.height, HEIGHT), "{sidebar:?}");
            let nav = doc.rect("#nav").unwrap();
            assert!(close(nav.height, 48.0) && close(nav.y, 10.0), "{nav:?}");
            // A 2 px progress line along the bottom edge of the title bar, across its width.
            let progress = doc.rect("#progress").unwrap();
            let track = doc.rect("#track").unwrap();
            assert!(close(progress.x, bar.x) && close(progress.width, bar.width), "{progress:?}");
            assert!(close(track.height, 2.0) && close(track.y + track.height, bar.y + bar.height), "{track:?}");
        }
    }

    #[test]
    fn dribbblish_fades_the_hidden_ends_of_the_sidebar_list() {
        for (fade, shown) in [(None, [false, false]), (Some("bottom"), [false, true]), (Some("top"), [true, false]), (Some("full"), [true, true])] {
            CASE.set((Palette::NordDark, 0.0, true));
            FADE.set(fade);
            let doc = Headless::new(app, WIDTH as u32, HEIGHT as u32);
            let [top, bottom] = doc.pseudo_rects("#sidebar");
            assert_eq!([top.is_some(), bottom.is_some()], shown, "{fade:?}");
            // 10% of the list, which runs from the 10 px padding to the 58 px settings row.
            let list = HEIGHT - 10.0 - 10.0 - 58.0;
            if let Some(top) = top {
                assert!(close(top.y, 10.0) && close(top.height, list / 10.0) && close(top.width, RAIL), "{top:?}");
            }
            if let Some(bottom) = bottom {
                assert!(close(bottom.y + bottom.height, HEIGHT - 68.0) && close(bottom.height, list / 10.0), "{bottom:?}");
            }
        }
        // The other themes do not fade.
        CASE.set((Palette::SleekDeep, 0.0, true));
        FADE.set(Some("full"));
        assert_eq!(Headless::new(app, WIDTH as u32, HEIGHT as u32).pseudo_rects("#sidebar"), [None, None]);
    }

    #[test]
    fn dribbblish_tooltip_follows_the_position_and_stays_12px_inside_the_bar() {
        for (progress, expected) in [
            (0.0, RAIL + 12.0),
            (3.0, RAIL + 12.0),
            (50.0, RAIL + (WIDTH - RAIL - 10.0) / 2.0 - 50.0),
            (98.0, WIDTH - 10.0 - 12.0 - 100.0),
            (100.0, WIDTH - 10.0 - 12.0 - 100.0),
        ] {
            let doc = render(Palette::NordDark, progress);
            let tooltip = doc.rect("#tooltip").unwrap();
            let track = doc.rect("#track").unwrap();
            assert!(close(tooltip.x, expected), "{tooltip:?} at {progress}%");
            assert!(close(tooltip.width, 100.0) && close(tooltip.height, 25.0), "{tooltip:?}");
            // Above the line, 10 px clear of it.
            assert!(close(tooltip.y + tooltip.height, track.y - 10.0), "{tooltip:?} over {track:?}");
        }
        // No other theme shows it.
        for palette in [Palette::Default, Palette::SleekDeep, Palette::SharkBlue] {
            assert!(render(palette, 50.0).rect("#tooltip").is_none(), "{palette:?}");
        }
    }

    #[test]
    fn sleek_runs_a_4px_bar_along_the_title_bar() {
        let doc = render(Palette::SleekCherry, 30.0);
        let bar = doc.rect("#bar").unwrap();
        let progress = doc.rect("#progress").unwrap();
        let track = doc.rect("#track").unwrap();
        assert!(close(bar.x, 0.0) && close(bar.width, WIDTH), "{bar:?}");
        assert!(close(progress.x, 0.0) && close(progress.width, WIDTH), "{progress:?}");
        assert!(close(track.height, 4.0) && close(track.y + track.height, bar.y + bar.height), "{track:?}");
    }

    /// SharkBlue recolours the song card (style.css .now) but keeps its shape: 52 px in the
    /// 61 px bar, the 3 px progress on its bottom edge across its whole width.
    #[test]
    fn sharkblue_recolours_the_song_card_without_reshaping_it() {
        let doc = render(Palette::SharkBlue, 30.0);
        let bar = doc.rect("#bar").unwrap();
        let now = doc.rect("#now").unwrap();
        let progress = doc.rect("#progress").unwrap();
        let track = doc.rect("#track").unwrap();
        assert!(close(now.height, 52.0) && close(bar.height, 61.0), "{now:?} {bar:?}");
        assert!(close(progress.x, now.x) && close(progress.width, now.width), "{progress:?}");
        assert!(close(track.height, 3.0) && close(track.y + track.height, now.y + now.height), "{track:?}");
    }

    #[test]
    fn the_default_palette_keeps_its_layout() {
        let doc = render(Palette::Default, 30.0);
        let bar = doc.rect("#bar").unwrap();
        let now = doc.rect("#now").unwrap();
        let progress = doc.rect("#progress").unwrap();
        let sidebar = doc.rect("#sidebar").unwrap();
        assert!(close(bar.x, 0.0) && close(bar.y, 0.0) && close(bar.width, WIDTH), "{bar:?}");
        assert!(close(now.height, 52.0), "{now:?}");
        // On the card's bottom edge, across its whole width, cover included.
        let track = doc.rect("#track").unwrap();
        assert!(close(progress.x, now.x) && close(progress.width, now.width), "{progress:?}");
        assert!(close(progress.y + progress.height, now.y + now.height), "{progress:?}");
        assert!(close(track.height, 3.0) && close(track.y + track.height, now.y + now.height), "{track:?}");
        let nav = doc.rect("#nav").unwrap();
        assert!(close(nav.height, 34.0), "{nav:?}");
        // Glass puts the sidebar under the title bar.
        assert!(close(sidebar.y, 0.0), "{sidebar:?}");
    }
}
