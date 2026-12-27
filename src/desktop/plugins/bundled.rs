//! The packages that ship with Juniper: every built-in extension and theme of the catalogue is
//! a `plugin.json` in `assets/plugins`, read by the same loader and held to the same checks as
//! a third-party package. What they do beyond the manifest goes through the same public API:
//! the services of [`super::manifest::Feature`], theme schemes and stylesheets.

use super::{Plugin, manifest::Manifest, sandbox};
use crate::i18n::tf;
use std::{path::PathBuf, sync::OnceLock};

/// One bundled package: its folder name, `plugin.json`, the stylesheets it names, and the
/// WebAssembly module of its logic (`main`), if it has one.
struct Bundle {
    manifest: &'static str,
    files: &'static [(&'static str, &'static str)],
    main: Option<(&'static str, &'static [u8])>,
}

macro_rules! bundle_main {
    ($id:literal) => {
        None
    };
    ($id:literal, $main:literal) => {
        Some(($main, include_bytes!(concat!("../../../assets/plugins/", $id, "/", $main)).as_slice()))
    };
}

macro_rules! bundles {
    ($($id:literal $([$($file:literal),*])? $(main $main:literal)?),* $(,)?) => {
        const BUNDLES: &[Bundle] = &[$(
            Bundle {
                manifest: include_str!(concat!("../../../assets/plugins/", $id, "/plugin.json")),
                files: &[$($(($file, include_str!(concat!("../../../assets/plugins/", $id, "/", $file))),)*)?],
                main: bundle_main!($id $(, $main)?),
            },
        )*];
    };
}

bundles!(
    "beautiful-lyrics",
    "spicy-lyrics",
    "release-date",
    "cosmic-sky",
    "cosmic-motion",
    "liquid-glass",
    "wave-player",
    "smart-wave",
    "queue-time",
    "loopy-loop",
    "lyric-stage",
    "artist-data",
    "listen-together" ["listen-together.css"],
    "theme-default",
    "theme-nord-dark",
    "theme-catppuccin-mocha",
    "theme-sleek-cherry",
    "theme-sleek-deep",
    "theme-sharkblue",
    "lastfm" main "lastfm.wasm",
    "listenbrainz" main "listenbrainz.wasm",
);

fn load(bundle: &Bundle) -> Result<Plugin, String> {
    let manifest = Manifest::parse_bundled(bundle.manifest)?;
    let mut css = String::new();
    let sheets = manifest.styles.iter().chain(manifest.theme.iter().flat_map(|theme| &theme.css));
    for sheet in sheets {
        let (_, text) = bundle.files.iter().find(|(name, _)| name == sheet).ok_or_else(|| tf("нет файла {}", &[&sheet]))?;
        css.push_str(&sandbox::sanitize_css(text).map_err(|reason| format!("{sheet}: {reason}"))?);
        css.push('\n');
    }
    let wasm = match (&manifest.main, bundle.main) {
        (Some(file), Some((name, bytes))) if file == name && bytes.starts_with(b"\0asm") => Some(bytes.to_vec()),
        (None, None) => None,
        _ => return Err(tf("{}: main не совпадает с модулем пакета", &[&manifest.id])),
    };
    Ok(Plugin { manifest, folder: PathBuf::new(), css, preview: None, wasm, bundled: true })
}

/// The bundled packages, in catalogue order. A bundled package that fails its checks is a bug
/// in Juniper, caught by the tests.
pub(super) fn packages() -> &'static [&'static Plugin] {
    static PACKAGES: OnceLock<Vec<&'static Plugin>> = OnceLock::new();
    PACKAGES.get_or_init(|| {
        BUNDLES
            .iter()
            .filter_map(|bundle| match load(bundle) {
                Ok(plugin) => Some(&*Box::leak(Box::new(plugin))),
                Err(reason) => {
                    crate::journal::error("packages", format!("bundled package: {reason}"));
                    None
                }
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_package_loads() {
        for bundle in BUNDLES {
            if let Err(reason) = load(bundle) {
                panic!("{reason}\n{}", bundle.manifest);
            }
        }
        assert_eq!(packages().len(), BUNDLES.len());
    }
}
