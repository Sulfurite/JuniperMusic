//! The packages that ship with Juniper: every built-in extension and theme of the catalogue is
//! a `plugin.json` in `assets/plugins`, read by the same loader and held to the same checks as
//! a third-party package. What they do beyond the manifest goes through the same public API:
//! the services of [`super::manifest::Feature`], theme schemes and stylesheets.

use super::{Plugin, manifest::Manifest, sandbox};
use std::{path::PathBuf, sync::OnceLock};

/// One bundled package: its folder name, `plugin.json`, and the stylesheets it names.
struct Bundle {
    manifest: &'static str,
    files: &'static [(&'static str, &'static str)],
}

macro_rules! bundles {
    ($($id:literal $([$($file:literal),*])?),* $(,)?) => {
        const BUNDLES: &[Bundle] = &[$(
            Bundle {
                manifest: include_str!(concat!("../../../assets/plugins/", $id, "/plugin.json")),
                files: &[$($(($file, include_str!(concat!("../../../assets/plugins/", $id, "/", $file))),)*)?],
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
    "lyric-stage",
    "artist-data",
    "theme-default",
    "theme-nord-dark",
    "theme-catppuccin-mocha",
    "theme-sleek-cherry",
    "theme-sleek-deep",
    "theme-sharkblue",
);

fn load(bundle: &Bundle) -> Result<Plugin, String> {
    let manifest = Manifest::parse_bundled(bundle.manifest)?;
    let mut css = String::new();
    let sheets = manifest.styles.iter().chain(manifest.theme.iter().flat_map(|theme| &theme.css));
    for sheet in sheets {
        let (_, text) = bundle.files.iter().find(|(name, _)| name == sheet).ok_or_else(|| format!("нет файла {sheet}"))?;
        css.push_str(&sandbox::sanitize_css(text).map_err(|reason| format!("{sheet}: {reason}"))?);
        css.push('\n');
    }
    Ok(Plugin { manifest, folder: PathBuf::new(), css, preview: None, wasm: None, bundled: true })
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
                    eprintln!("bundled package: {reason}");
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
