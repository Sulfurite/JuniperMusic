//! What keeps a package's stylesheets and colour tokens inside the lines: CSS cannot run code,
//! but it can fetch addresses (`url()`, `@import`, `image-set()`), and a fetch keyed on an
//! attribute selector leaks what the page shows. Packages therefore get no network at all from
//! CSS: only `data:` images, no imports, no escapes or entities that could spell either back.

use crate::i18n::{t, tf};

/// The largest stylesheet a package may ship, after comments are removed.
pub const MAX_CSS: usize = 256 * 1024;

/// The design tokens of style.css a theme may set (docs/plugins.md lists what each colours).
pub const PUBLIC_TOKENS: [&str; 26] = [
    "accent",
    "accent-text",
    "accent-tint",
    "on-accent",
    "bg",
    "rail",
    "rail-text",
    "bar",
    "surface",
    "raised",
    "text",
    "muted",
    "border",
    "hover",
    "pressed",
    "track",
    "play-background",
    "play-foreground",
    "artist-page",
    "flyout",
    "modal-shade",
    "glass",
    "glass-strong",
    "glass-bar",
    "now-radius",
    "control-radius",
];

/// A colour or length for one of [`PUBLIC_TOKENS`]: a hex colour, a colour function, a `var()`
/// of another token, a named colour or a length. Nothing that could close the declaration.
pub fn check_token(name: &str, value: &str) -> Result<(), String> {
    if !PUBLIC_TOKENS.contains(&name) {
        return Err(tf("токен «{}» не из публичного списка", &[&name]));
    }
    let lower = value.trim().to_ascii_lowercase();
    let allowed = |c: char| c.is_ascii_alphanumeric() || " #%.,()-+/".contains(c);
    let function = ["rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "oklab(", "color-mix(", "var(--"];
    let ok = !lower.is_empty()
        && lower.len() <= 120
        && lower.chars().all(allowed)
        && !lower.contains("url")
        && !lower.contains("image")
        && lower.matches('(').count() == lower.matches(')').count()
        && (lower.starts_with('#')
            || function.iter().any(|f| lower.starts_with(f))
            || lower.chars().all(|c| c.is_ascii_lowercase())
            || lower.chars().next().is_some_and(|c| c.is_ascii_digit()));
    if ok { Ok(()) } else { Err(tf("значение токена «{}» — не цвет и не размер: {}", &[&name, &value])) }
}

/// Custom properties for `#juniper` from a theme's checked tokens.
pub fn token_css<'a>(tokens: impl IntoIterator<Item = (&'a String, &'a String)>) -> String {
    tokens
        .into_iter()
        .filter(|(name, value)| check_token(name, value).is_ok())
        .map(|(name, value)| format!("--{name}:{};", value.trim()))
        .collect()
}

fn strip_comments(css: &str) -> Result<String, String> {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let end = rest[start + 2..].find("*/").ok_or(t("незакрытый комментарий"))?;
        out.push(' ');
        rest = &rest[start + 2 + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Checks a package stylesheet and returns it without comments, ready for a `<style>` element.
pub fn sanitize_css(css: &str) -> Result<String, String> {
    let css = strip_comments(css)?;
    if css.len() > MAX_CSS {
        return Err(tf("таблица стилей больше {} КБ", &[&(MAX_CSS / 1024)]));
    }
    if css.contains('\\') {
        return Err(t("экранирование «\\» в CSS запрещено: пишите символы как есть").into());
    }
    if css.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(t("управляющие символы в CSS").into());
    }
    // Blitz decodes HTML entities in <style> text, so `&#58;` would turn back into `:`.
    let bytes = css.as_bytes();
    for (index, _) in css.match_indices('&') {
        let next = &bytes[index + 1..];
        let numeric = next.first() == Some(&b'#') && next.get(1).is_some_and(|b| b.is_ascii_digit() || *b == b'x' || *b == b'X');
        let named = {
            let letters = next.iter().take_while(|b| b.is_ascii_alphanumeric()).count();
            letters > 0 && next.get(letters) == Some(&b';')
        };
        if numeric || named {
            return Err(t("HTML-сущности в CSS запрещены").into());
        }
    }
    let lower = css.to_ascii_lowercase();
    for forbidden in ["@import", "@namespace", "image-set(", "src(", "expression(", "javascript:", "-moz-binding", "behavior:"] {
        if lower.contains(forbidden) {
            return Err(tf("«{}» в CSS пакета запрещено", &[&forbidden]));
        }
    }
    if lower.contains("//") && lower.match_indices("//").any(|(index, _)| !inside_data_url(&lower, index)) {
        return Err(t("адреса в CSS запрещены: пакет не ходит в сеть").into());
    }
    for (index, _) in lower.match_indices("url(") {
        let target = lower[index + 4..].trim_start().trim_start_matches(['"', '\'']);
        if !target.starts_with("data:image/") {
            return Err(t("url() в CSS пакета — только data:image/…").into());
        }
    }
    Ok(css)
}

/// Whether the `//` at `index` sits inside a `url(data:…)`, where base64 may contain it.
fn inside_data_url(css: &str, index: usize) -> bool {
    css[..index].rfind("url(").is_some_and(|start| {
        let between = &css[start..index];
        !between.contains(')') && between[4..].trim_start().trim_start_matches(['"', '\'']).starts_with("data:image/")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_take_colours_and_lengths_only() {
        for (name, value) in [
            ("accent", "#e0457b"),
            ("bg", "rgb(255 240 244)"),
            ("text", "color-mix(in srgb, var(--accent) 20%, black)"),
            ("border", "transparent"),
            ("now-radius", "14px"),
        ] {
            assert!(check_token(name, value).is_ok(), "{name}: {value}");
        }
        for (name, value) in [
            ("accent", "red; display: none"),
            ("accent", "url(https://x.test/a)"),
            ("accent", "red}body{color:red"),
            ("accent", "rgb(1 2 3"),
            ("user-accent", "red"),
            ("accent", "image(red)"),
            ("accent", ""),
        ] {
            assert!(check_token(name, value).is_err(), "{name}: {value}");
        }
        let tokens = [("accent".to_owned(), "#fff".to_owned()), ("x".to_owned(), "red".to_owned())];
        assert_eq!(token_css(tokens.iter().map(|(a, b)| (a, b))), "--accent:#fff;");
    }

    #[test]
    fn stylesheets_cannot_reach_the_network() {
        let fine = ".titlebar { background: var(--bar); } /* note */ #juniper .now { border-radius: 14px; }\n\
                    .sidebar { background-image: url(\"data:image/svg+xml;base64,PHN2Zy8+//8=\"); } a > b { color: red; } .x { &.y { color: red; } }";
        let clean = sanitize_css(fine).unwrap();
        assert!(!clean.contains("note"));
        for bad in [
            "@import 'https://x.test/a.css';",
            "@IMPORT url(a.css);",
            ".a { background: url(https://x.test/leak?a) }",
            ".a { background: url( 'http://x.test') }",
            ".a { background: url(file.png) }",
            "input[value^='a'] { background-image: image-set('https://x.test/a' 1x) }",
            ".a { background: u\\72l(https://x.test) }",
            ".a { content: '&#58;' }",
            ".a { content: '&colon;' }",
            "@font-face { font-family: x; src: url(//x.test/f.ttf) }",
            ".a { color: red } /* open",
            "@namespace svg url(http://www.w3.org/2000/svg);",
        ] {
            assert!(sanitize_css(bad).is_err(), "accepted {bad}");
        }
        assert!(sanitize_css(&"a{color:red}".repeat(30_000)).is_err());
    }
}
