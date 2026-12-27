//! Clickable audio quality badge (`Hi-Res` / `Lossless` / `AAC`) and compact Signal Path popover.

use super::{
    Ui,
    controls::{NativePopover, close_menu, stop_window_drag, use_menu_scope, use_native_overlay},
    shell,
};
use crate::{i18n::t, signal_path::SignalPath};
use dioxus::prelude::*;

/// Compact clickable quality badge inside `.player-tools`.
/// Renders nothing until playback reports a decoded audio format, leaving `.titlebar > .now` untouched.
#[component]
pub(super) fn QualityBadge() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let scope = use_menu_scope();
    let window = shell::use_window();

    let signal_path = {
        let player = ui.player.peek();
        if player.state.format.is_none() {
            None
        } else {
            SignalPath::from_state(&player.state)
        }
    };

    let open = signal_path.is_some() && (ui.menu)() == Some(scope.id);
    let panel = signal_path.as_ref().filter(|_| open).map(|path| {
        let path = path.clone();
        rsx! {
            NativePopover { body: "signal-path-body", origin: scope.origin,
                SignalPathPopover { path }
            }
        }
    });
    use_native_overlay(scope.id, panel);

    let Some(path) = signal_path else {
        return rsx! {};
    };
    let Some(badge) = path.badge() else {
        return rsx! {};
    };
    let bit_perfect = path.evaluate_bit_perfect();
    let label = t("Путь сигнала и качество звука");

    rsx! {
        div { class: "popover signal-path-anchor", "data-open": open.to_string(),
            button {
                id: scope.anchor_id(),
                class: "quality-badge",
                "data-tier": badge.css_key(),
                "data-bit-perfect": bit_perfect.to_string(),
                "aria-label": label,
                title: label,
                "aria-expanded": open.to_string(),
                onmousedown: stop_window_drag,
                onclick: move |event| {
                    event.stop_propagation();
                    if open {
                        close_menu(ui);
                    } else {
                        scope.open_from_trigger(ui, window.clone(), event, false);
                    }
                },
                if bit_perfect {
                    span { class: "quality-dot", "aria-hidden": "true" }
                }
                span { class: "quality-badge-text", "{badge.short_label()}" }
            }
        }
    }
}

#[component]
fn SignalPathPopover(path: SignalPath) -> Element {
    let grade = path.grade();
    let stages = path.stages();
    let notices = path.fallback_notices();
    let bit_perfect = path.evaluate_bit_perfect();
    rsx! {
        div { class: "signal-path-panel",
            div { class: "signal-path-header",
                span { class: "signal-path-title", {t("Путь сигнала")} }
                span { class: "signal-path-grade", "data-tone": grade.tone(),
                    i { "aria-hidden": "true" }
                    "{grade.label()}"
                }
            }
            div { class: "signal-path-stages",
                for (idx, stage) in stages.iter().enumerate() {
                    div { key: "{idx}-{stage.kind}", class: "signal-path-stage", "data-kind": stage.kind,
                        span { class: "signal-path-node", "aria-hidden": "true" }
                        div { class: "signal-path-stage-body",
                            span { class: "signal-path-stage-title", "{stage.title}" }
                            if !stage.detail.is_empty() {
                                span { class: "signal-path-stage-detail", "{stage.detail}" }
                            }
                        }
                    }
                }
            }
            if bit_perfect {
                p { class: "signal-path-note", "data-tone": "bit-perfect",
                    {t("Поток передаётся на ЦАП без передискретизации и DSP-обработки.")}
                }
            }
            for (idx, notice) in notices.iter().enumerate() {
                p { key: "fb-{idx}", class: "signal-path-warning", role: "status", "{notice}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Ui,
        player::Player,
        shell::Headless,
    };
    use crate::{
        model::{AudioFormat, Playback, Settings, Track},
        signal_path::{SignalOutput, SignalPath, SignalSource},
    };
    use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};

    #[test]
    fn quality_badge_renders_in_player_tools_and_opens_signal_path_popover() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let mut settings = Settings::default();
        settings.discord_enabled = false;
        settings.queue.current = Some(Track {
            id: "100".into(),
            title: "Test Hi-Res".into(),
            artist: "Artist".into(),
            duration: 180_000,
            ..Track::default()
        });
        let mut player = Player::from_settings(settings, Default::default(), None);
        player.state.status = Playback::Playing;
        player.state.track_id = "100".into();
        player.state.duration = 180_000;
        player.state.format = Some(AudioFormat {
            codec: "alac".into(),
            sample_rate: 96_000,
            bits: 24,
            channels: 2,
        });
        player.state.signal_path = Some(SignalPath {
            source: SignalSource {
                codec: "alac".into(),
                sample_rate: 96_000,
                bits: 24,
                channels: 2,
                quality: "hires".into(),
            },
            dsp: vec![],
            output: SignalOutput {
                mode: "exclusive".into(),
                device_id: "dac-1".into(),
                device_name: "USB DAC".into(),
                sample_rate: 96_000,
                bits: 32,
                channels: 2,
                device_fallback: false,
                exclusive_fallback: String::new(),
            },
            bit_perfect: true,
        });

        super::super::plugins::tests::set_fixture(player);
        let mut doc = Headless::new(super::super::App, 1280, 800);
        let _ui = doc
            .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
            .expect("App provides Ui");

        let now = doc.rect(".titlebar > .now").expect("now card");
        assert!((now.height - 52.0).abs() <= 0.5, "now height invariant: {now:?}");
        let badge = doc.rect(".player-tools .quality-badge").expect("quality badge");
        assert!(badge.x >= now.x + now.width, "badge sits outside .now: {badge:?} vs {now:?}");
        assert_eq!(doc.text(".quality-badge-text").as_deref(), Some("Hi-Res"));

        doc.click(badge.x + badge.width / 2.0, badge.y + badge.height / 2.0);
        let panel = doc.rect(".signal-path-panel").expect("signal path popover opens");
        assert!(panel.width >= 200.0 && panel.height >= 80.0, "{panel:?}");
        let panel_text = doc.text(".signal-path-panel").unwrap_or_default();
        assert!(panel_text.contains("Bit-Perfect"), "{panel_text}");
        assert!(panel_text.contains("USB DAC"), "{panel_text}");
    }
}
