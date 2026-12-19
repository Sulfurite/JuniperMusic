//! Keeps the app's services ([`Feature`]) and themes in step with the packages that ask for
//! them. Packages are the source of truth: a service is on while an enabled package names it,
//! and the active theme is a package. The renderers still read the settings they always read
//! (`lyrics_style`, `glass`, `cosmic_sky`, `palette`...), which the WebView build shares, so
//! [`reconcile`] writes those from the packages on every sync.
//!
//! The settings may also change from outside: Settings → Appearance picks a palette, the lyrics
//! page a lyrics style, an older settings file arrives with its flags. A flag that changed since
//! the last sync turns the packages that provide it on or off first, so the two never disagree
//! for longer than one sync.

use super::{Plugin, manifest::Feature};
use crate::desktop::player::Player;
use crate::model::{LyricsStyle, Palette, Settings, WaveMode};

/// What the settings say is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::desktop) struct Features {
    on: [bool; Feature::ALL.len()],
    palette: Palette,
    theme: Option<String>,
}

/// The id of the bundled theme package of a palette.
pub(in crate::desktop) fn theme_id(palette: Palette) -> String {
    format!("theme-{}", palette.key())
}

/// The palette a theme package stands for: its own for a bundled one, the original for the rest.
pub(in crate::desktop) fn palette_of(theme: Option<&str>) -> Palette {
    theme
        .and_then(|id| id.strip_prefix("theme-"))
        .and_then(|key| Palette::CHOICES.iter().find(|(_, _, other)| *other == key))
        .map_or(Palette::Default, |(palette, _, _)| *palette)
}

/// `None` stands for the original theme.
fn normalize(theme: Option<&str>) -> Option<String> {
    theme.filter(|id| *id != "theme-default").map(str::to_owned)
}

impl Features {
    fn read(settings: &Settings) -> Self {
        let extensions = &settings.extensions;
        let flags = [
            (Feature::BeautifulLyrics, extensions.lyrics_style == LyricsStyle::Beautiful),
            (Feature::SpicyLyrics, extensions.lyrics_style == LyricsStyle::Spicy),
            (Feature::ReleaseInfo, extensions.release_date),
            (Feature::Starfield, extensions.cosmic_sky),
            (Feature::StarfieldMotion, extensions.cosmic_motion),
            (Feature::LiquidGlass, settings.glass),
            (Feature::MiniPlayer, extensions.wave_mini),
            (Feature::SmartQueue, extensions.wave_mode != WaveMode::Off),
            (Feature::QueueTime, extensions.queue_time),
            (Feature::LoopyLoop, extensions.loopy_loop),
            (Feature::LyricsStage, extensions.lyric_stage),
            (Feature::ArtistStats, extensions.artist_data),
            (Feature::ListenTogether, extensions.listen_together),
        ];
        let mut on = [false; Feature::ALL.len()];
        for (feature, enabled) in flags {
            on[feature as usize] = enabled;
        }
        Self {
            on,
            palette: settings.palette,
            theme: normalize(extensions.plugin_theme.as_deref()),
        }
    }

    /// Writes the flags that differ; true when anything did.
    fn write(&self, player: &mut Player) -> bool {
        let before = Self::read(&player.settings);
        if before == *self && player.settings.extensions.plugin_theme == self.theme {
            return false;
        }
        let on = |feature: Feature| self.on[feature as usize];
        let settings = &mut player.settings;
        let extensions = &mut settings.extensions;
        extensions.lyrics_style = if on(Feature::SpicyLyrics) {
            LyricsStyle::Spicy
        } else if on(Feature::BeautifulLyrics) {
            LyricsStyle::Beautiful
        } else {
            LyricsStyle::Plain
        };
        extensions.release_date = on(Feature::ReleaseInfo);
        extensions.cosmic_sky = on(Feature::Starfield);
        extensions.cosmic_motion = on(Feature::StarfieldMotion);
        settings.glass = on(Feature::LiquidGlass);
        extensions.wave_mini = on(Feature::MiniPlayer);
        extensions.wave_mode = match (on(Feature::SmartQueue), extensions.wave_mode) {
            (false, _) => WaveMode::Off,
            (true, WaveMode::Off) => WaveMode::Flow,
            (true, mode) => mode,
        };
        extensions.queue_time = on(Feature::QueueTime);
        extensions.loopy_loop = on(Feature::LoopyLoop);
        if !extensions.loopy_loop {
            player.skip_from = None;
        }
        extensions.lyric_stage = on(Feature::LyricsStage);
        extensions.artist_data = on(Feature::ArtistStats);
        extensions.listen_together = on(Feature::ListenTogether);
        settings.palette = self.palette;
        extensions.plugin_theme = self.theme.clone();
        if !extensions.lyric_stage {
            player.lyrics_stage = false;
        }
        if before.on[Feature::ArtistStats as usize] != on(Feature::ArtistStats) {
            player.refresh_artist_data();
        }
        true
    }
}

fn enabled(player: &Player, plugin: &Plugin) -> bool {
    player.settings.extensions.plugins.get(&plugin.manifest.id).is_some_and(|state| state.enabled)
}

/// Turns a package on or off. Turning one on turns off the enabled packages whose services
/// cannot be on beside its own (another lyrics style).
pub(in crate::desktop) fn set_enabled(player: &mut Player, plugin: &'static Plugin, on: bool) {
    if on {
        let groups = plugin.manifest.contributes.features.iter().filter_map(|feature| feature.group()).collect::<Vec<_>>();
        let rivals = player
            .plugins
            .packages()
            .iter()
            .copied()
            .filter(|other| *other != plugin && enabled(player, other))
            .filter(|other| other.manifest.contributes.features.iter().any(|feature| feature.group().is_some_and(|group| groups.contains(&group))))
            .collect::<Vec<_>>();
        for rival in rivals {
            player.settings.extensions.plugins.entry(rival.manifest.id.clone()).or_default().enabled = false;
        }
    }
    player.settings.extensions.plugins.entry(plugin.manifest.id.clone()).or_default().enabled = on;
}

/// Brings packages and settings into agreement; true when either changed.
pub(in crate::desktop) fn reconcile(player: &mut Player) -> bool {
    let current = Features::read(&player.settings);
    let last = player.plugins.features.take();
    // Called on every playback update: never copy the map of plugin settings and secrets.
    let mut changed = false;

    // Flags changed from outside since the last sync (all of them on the first one).
    for feature in Feature::ALL {
        let now = current.on[feature as usize];
        if last.as_ref().is_some_and(|last| last.on[feature as usize] == now) {
            continue;
        }
        let providers = player.plugins.packages().iter().copied().filter(|plugin| !plugin.is_theme() && plugin.manifest.has(feature)).collect::<Vec<_>>();
        if now {
            if !providers.iter().any(|plugin| enabled(player, plugin))
                && let Some(plugin) = providers.iter().copied().find(|plugin| plugin.bundled).or(providers.first().copied())
            {
                set_enabled(player, plugin, true);
                changed = true;
            }
        } else {
            for plugin in providers {
                if enabled(player, plugin) {
                    set_enabled(player, plugin, false);
                    changed = true;
                }
            }
        }
    }
    let mut theme = current.theme.clone();
    let palette_moved = last.as_ref().map_or(theme.is_none(), |last| last.palette != current.palette);
    if palette_moved {
        theme = normalize(Some(&theme_id(current.palette)));
    }
    // A theme whose package is gone gives way to the original one.
    let packages = player.plugins.packages();
    theme = theme.filter(|id| packages.iter().any(|plugin| plugin.is_theme() && plugin.manifest.id == *id));

    // Then the settings follow the packages.
    let mut on = [false; Feature::ALL.len()];
    for feature in packages
        .iter()
        .filter(|plugin| !plugin.is_theme() && enabled(player, plugin))
        .flat_map(|plugin| plugin.manifest.contributes.features.iter().copied())
    {
        on[feature as usize] = true;
    }
    let palette = palette_of(theme.as_deref());
    let derived = Features { on, palette, theme };
    let wrote = derived.write(player);
    player.plugins.features = Some(derived);
    wrote || changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ArtistListenersSource;

    fn player(settings: Settings) -> Player {
        Player::from_settings(settings, Default::default(), None)
    }

    fn on(player: &Player, id: &str) -> bool {
        player.settings.extensions.plugins.get(id).is_some_and(|state| state.enabled)
    }

    #[test]
    fn an_old_settings_file_turns_on_the_packages_of_its_flags() {
        let mut settings: Settings = serde_json::from_value(serde_json::json!({
            "extensions": {
                "cosmic_sky": true,
                "lyrics_style": "Spicy",
                "yandex_artist": false,
            },
        })).unwrap();
        settings.palette = Palette::SleekDeep;
        let mut player = player(settings);
        assert!(on(&player, "cosmic-sky") && on(&player, "spicy-lyrics"));
        assert!(!on(&player, "beautiful-lyrics") && !on(&player, "cosmic-motion"));
        assert!(on(&player, "liquid-glass"), "glass is on by default");
        assert!(!on(&player, "artist-data"));
        assert_eq!(player.settings.extensions.artist_listeners, ArtistListenersSource::Yandex);
        assert_eq!(player.settings.extensions.plugin_theme.as_deref(), Some("theme-sleek-deep"));
        assert_eq!(player.settings.palette, Palette::SleekDeep);
        assert!(player.settings.extensions.cosmic_sky, "the flags stay as they were");
        assert!(!reconcile(&mut player), "nothing left to do");
    }

    #[test]
    fn packages_drive_the_flags_and_flags_from_outside_drive_the_packages() {
        let mut player = player(Settings::default());
        reconcile(&mut player);
        assert!(on(&player, "beautiful-lyrics"), "the default lyrics style is a package too");

        let spicy = player.plugins.find("spicy-lyrics").unwrap();
        set_enabled(&mut player, spicy, true);
        assert!(!on(&player, "beautiful-lyrics"), "styles replace each other");
        reconcile(&mut player);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Spicy);

        let smart = player.plugins.find("smart-wave").unwrap();
        set_enabled(&mut player, smart, true);
        reconcile(&mut player);
        assert_eq!(player.settings.extensions.wave_mode, WaveMode::Flow);

        // Settings → Appearance and the lyrics page write the flags directly.
        player.settings.palette = Palette::NordDark;
        player.settings.extensions.lyrics_style = LyricsStyle::Plain;
        player.settings.glass = true;
        reconcile(&mut player);
        assert_eq!(player.settings.extensions.plugin_theme.as_deref(), Some("theme-nord-dark"));
        assert!(!on(&player, "spicy-lyrics") && !on(&player, "beautiful-lyrics"));
        assert!(on(&player, "liquid-glass"));
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Plain);

        // A theme from the catalogue moves the palette with it.
        player.settings.extensions.plugin_theme = Some("theme-sharkblue".into());
        reconcile(&mut player);
        assert_eq!(player.settings.palette, Palette::SharkBlue);
        player.settings.extensions.plugin_theme = Some("dev.example.rose".into());
        reconcile(&mut player);
        assert_eq!(player.settings.palette, Palette::Default, "a third-party theme draws on the original palette");
        player.settings.palette = Palette::Default;
        player.settings.extensions.plugin_theme = Some("theme-default".into());
        reconcile(&mut player);
        assert_eq!(player.settings.extensions.plugin_theme, None);
    }
}
