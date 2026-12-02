use crate::model::Palette;

const DRIBBBLISH: &str = include_str!("../../assets/third-party/spicetify-themes/Dribbblish.ini");
const SLEEK: &str = include_str!("../../assets/third-party/spicetify-themes/Sleek.ini");
const SHARK_BLUE: &str = include_str!("../../assets/third-party/spicetify-themes/SharkBlue.ini");

pub(super) fn tokens(palette: Palette) -> String {
    let (ini, section) = match palette {
        Palette::Default => return String::new(),
        Palette::NordDark => (DRIBBBLISH, "[nord-dark]"),
        Palette::CatppuccinMocha => (DRIBBBLISH, "[catppuccin-mocha]"),
        Palette::SleekCherry => (SLEEK, "[Cherry]"),
        Palette::SleekDeep => (SLEEK, "[Deep]"),
        Palette::SharkBlue => (SHARK_BLUE, "[Base]"),
    };
    let mut css = String::new();
    for line in ini.lines().map(str::trim).skip_while(|line| *line != section)
        .skip(1).take_while(|line| !line.starts_with('['))
    {
        let Some((key, color)) = line.split_once('=') else { continue; };
        let css_name = match key.trim() {
            "main" => "--preview-bg",
            "sidebar" => "--preview-rail",
            "sidebar-text" => "--theme-rail-text",
            "button" => "--preview-accent",
            "player" => "--theme-player",
            "card" => "--theme-card",
            "main-secondary" => "--theme-secondary",
            "text" => "--theme-text",
            "subtext" => "--theme-muted",
            "tab-active" => "--theme-selected",
            "nav-active" => "--theme-nav-active",
            "nav-active-text" => "--theme-nav-active-text",
            "playback-bar" => "--theme-progress",
            "play-button" => "--theme-play",
            _ => continue,
        };
        let color = color.split(';').next().unwrap_or("").trim();
        if color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            css.push_str(&format!("{css_name}:#{color};"));
        }
    }
    css
}
