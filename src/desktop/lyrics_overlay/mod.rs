//! Transparent borderless always-on-top desktop lyrics overlay.
//!
//! - `state`: pure-Rust lyrics projection engine, screen-bounds clamping, and Win32 hotkey mapping.
//! - `win32`: native layered Direct2D + DirectWrite window on its own message-pump thread (`#[cfg(windows)]`).

pub(super) mod state;
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod win32;

use super::{hotkeys, player::Player};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// Public helper for tray / shortcut wiring: toggles the desktop lyrics overlay on/off.
#[allow(dead_code)]
pub(in crate::desktop) fn toggle_overlay(player: &mut Player) {
    player.toggle_overlay();
}

/// Public helper for tray / shortcut wiring: toggles click-through lock mode on/off.
#[allow(dead_code)]
pub(in crate::desktop) fn toggle_overlay_lock(player: &mut Player) {
    player.toggle_overlay_lock();
}

/// Deduplicates a hotkey fired both globally via `RegisterHotKey` and locally via winit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeySource {
    InApp,
    #[cfg(all(windows, not(test)))]
    Global,
}

#[derive(Default)]
struct HotkeyDebounce {
    last: Option<(hotkeys::Action, HotkeySource, Instant)>,
}

impl HotkeyDebounce {
    const WINDOW: Duration = Duration::from_millis(250);

    fn accept(&mut self, action: hotkeys::Action, source: HotkeySource, now: Instant) -> bool {
        if let Some((last_action, last_source, at)) = self.last
            && last_action == action
            && last_source != source
            && now.saturating_duration_since(at) < Self::WINDOW
        {
            return false;
        }
        self.last = Some((action, source, now));
        true
    }
}

static DEBOUNCE: Mutex<HotkeyDebounce> = Mutex::new(HotkeyDebounce { last: None });

pub(super) fn accept_in_app_hotkey(action: hotkeys::Action) -> bool {
    DEBOUNCE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .accept(action, HotkeySource::InApp, Instant::now())
}

#[cfg(all(windows, not(test)))]
fn accept_global_hotkey(action: hotkeys::Action) -> bool {
    DEBOUNCE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .accept(action, HotkeySource::Global, Instant::now())
}

#[cfg(all(windows, not(test)))]
mod platform {
    use super::{
        accept_global_hotkey,
        state::{RenderFrame, Win32Hotkey, hotkey_to_win32, project},
        win32::{OverlayCommand, OverlayEvent, OverlayHost},
    };
    use crate::{
        desktop::{Ui, hotkeys, player::Player},
        model::Playback,
    };
    use dioxus::prelude::*;
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::sync::mpsc::unbounded_channel;

    static ACTIVE_HOST: Mutex<Option<Arc<OverlayHost>>> = Mutex::new(None);

    fn snapshot_frame(player: &Player) -> RenderFrame {
        let settings = player.settings.lyrics_overlay.sanitized();
        let lyrics = player
            .lyrics
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(std::sync::Arc::as_ref);
        let is_playing = player.state.status == Playback::Playing;
        let snapshot = project(
            lyrics,
            player.position(),
            player.lyrics_offset_ms(),
            player.duration(),
            &settings,
            is_playing,
        );
        let placeholder = player
            .settings
            .queue
            .current
            .as_ref()
            .map(|track| {
                if track.artist.is_empty() {
                    track.title.clone()
                } else {
                    format!("{} — {}", track.title, track.artist)
                }
            })
            .or_else(|| Some("♪ Juniper Music".to_owned()));
        let accent = if player.settings.cover_accent {
            player
                .cover_tone
                .as_ref()
                .map_or(player.settings.accent, |(_, tone)| *tone)
        } else {
            player.settings.accent
        };
        RenderFrame {
            snapshot,
            settings,
            accent,
            placeholder,
        }
    }

    fn resolved_hotkeys(player: &Player) -> (Option<Win32Hotkey>, Option<Win32Hotkey>) {
        // Suspend global hotkeys while Settings is capturing a new shortcut so rebinding works cleanly.
        if player.hotkey_capture.is_some() {
            return (None, None);
        }
        let toggle = hotkeys::binding(&player.settings, hotkeys::Action::LyricsOverlay)
            .and_then(|hk| hotkey_to_win32(&hk));
        let lock = hotkeys::binding(&player.settings, hotkeys::Action::LyricsOverlayLock)
            .and_then(|hk| hotkey_to_win32(&hk));
        (toggle, lock)
    }

    pub(super) fn use_lyrics_overlay(ui: Ui) {
        use_future(move || async move {
            let (event_tx, mut event_rx) = unbounded_channel::<OverlayEvent>();
            let Some(host) = OverlayHost::start(event_tx) else {
                crate::journal::warn("lyrics-overlay", "failed to start Win32 lyrics overlay window");
                return;
            };
            let host = Arc::new(host);
            if let Ok(mut slot) = ACTIVE_HOST.lock() {
                if let Some(previous) = slot.replace(host.clone()) {
                    previous.shutdown();
                }
            }

            let mut last_frame: Option<RenderFrame> = None;
            let mut last_hotkeys: Option<(Option<Win32Hotkey>, Option<Win32Hotkey>)> = None;
            let mut last_click_through: Option<bool> = None;
            let mut hidden = true;

            loop {
                let (frame, hk_pair) = {
                    let player = ui.player.peek();
                    (snapshot_frame(&player), resolved_hotkeys(&player))
                };

                if last_hotkeys != Some(hk_pair) {
                    host.send(OverlayCommand::SetHotkeys {
                        toggle: hk_pair.0,
                        lock: hk_pair.1,
                    });
                    last_hotkeys = Some(hk_pair);
                }

                let enabled = frame.settings.enabled;
                if let Some(prev_lock) = last_click_through {
                    if enabled && prev_lock != frame.settings.click_through {
                        host.send(OverlayCommand::FlashLock(frame.settings.click_through));
                    }
                }
                last_click_through = Some(frame.settings.click_through);

                let period = if !enabled {
                    if !hidden {
                        host.send(OverlayCommand::Hide);
                        hidden = true;
                        last_frame = None;
                    }
                    Duration::from_millis(160)
                } else {
                    hidden = false;
                    let changed = last_frame
                        .as_ref()
                        .is_none_or(|prev| !prev.same_visual(&frame));
                    if changed {
                        host.send(OverlayCommand::Render(frame.clone()));
                        last_frame = Some(frame.clone());
                    }
                    if frame.snapshot.is_playing {
                        if frame
                            .snapshot
                            .primary
                            .as_ref()
                            .is_some_and(|line| line.word_timed || line.instrumental)
                        {
                            Duration::from_millis(33)
                        } else {
                            Duration::from_millis(66)
                        }
                    } else {
                        Duration::from_millis(140)
                    }
                };

                tokio::select! {
                    maybe_event = event_rx.recv() => {
                        let Some(event) = maybe_event else { break };
                        match event {
                            OverlayEvent::Moved(pos) => {
                                ui.settings(|s| s.lyrics_overlay.position = Some(pos));
                            }
                            OverlayEvent::ToggleOverlay => {
                                if accept_global_hotkey(hotkeys::Action::LyricsOverlay) {
                                    ui.update(Player::toggle_overlay);
                                }
                            }
                            OverlayEvent::ToggleLock => {
                                if accept_global_hotkey(hotkeys::Action::LyricsOverlayLock) {
                                    ui.update(Player::toggle_overlay_lock);
                                }
                            }
                        }
                    }
                    _ = tokio::time::sleep(period) => {}
                }
            }
        });
    }

    pub(super) fn shutdown() {
        if let Ok(mut slot) = ACTIVE_HOST.lock()
            && let Some(host) = slot.take()
        {
            host.shutdown();
        }
    }
}

#[cfg(not(all(windows, not(test))))]
mod platform {
    use crate::desktop::Ui;

    pub(super) fn use_lyrics_overlay(_ui: Ui) {}
    pub(super) fn shutdown() {}
}

pub(super) fn use_lyrics_overlay(ui: super::Ui) {
    platform::use_lyrics_overlay(ui);
}

pub(super) fn shutdown() {
    platform::shutdown();
}

/// Computes the active total lyrics offset (global + per-track) used by both the
/// in-app lyrics view and the desktop lyrics overlay.
pub(super) fn total_offset_ms(player: &Player) -> i64 {
    let track_offset = player
        .settings
        .queue
        .current
        .as_ref()
        .and_then(|track| {
            player
                .settings
                .extensions
                .spicy_lyrics
                .track_offsets
                .get(&format!("{}/{}", track.store, track.id))
        })
        .copied()
        .unwrap_or_default()
        .clamp(-5000, 5000);
    i64::from(player.settings.lyrics_offset_ms) + i64::from(track_offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Settings, Track};

    #[test]
    fn total_offset_combines_global_and_per_track_offset() {
        let mut settings = Settings::default();
        settings.lyrics_offset_ms = 250;
        settings
            .extensions
            .spicy_lyrics
            .track_offsets
            .insert("us/42".into(), -400);
        settings.queue.current = Some(Track {
            id: "42".into(),
            store: "us".into(),
            ..Track::default()
        });
        let player = Player::from_settings(settings, Default::default(), None);
        assert_eq!(total_offset_ms(&player), -150);
        assert_eq!(player.lyrics_offset_ms(), -150);
    }

    #[test]
    fn toggle_helpers_flip_overlay_and_lock_state() {
        let mut player = Player::from_settings(Settings::default(), Default::default(), None);
        assert!(!player.settings.lyrics_overlay.enabled);
        assert!(!player.settings.lyrics_overlay.click_through);
        toggle_overlay(&mut player);
        assert!(player.settings.lyrics_overlay.enabled);
        toggle_overlay_lock(&mut player);
        assert!(player.settings.lyrics_overlay.click_through);
        toggle_overlay(&mut player);
        assert!(!player.settings.lyrics_overlay.enabled);
    }
}
