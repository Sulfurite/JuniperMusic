//! Audio quality icon in the Now Playing card and its Signal Path popover.

use super::{
    Ui,
    controls::{Glyph, NativePopover, close_menu, stop_window_drag, use_menu_scope, use_native_overlay},
    shell,
};
use crate::{i18n::t, signal_path::SignalPath};
use dioxus::prelude::*;

#[component]
pub(super) fn QualityBadge(#[props(default)] radio: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let scope = use_menu_scope();
    let window = shell::use_window();

    let player = ui.player.peek();
    let signal = SignalPath::from_state(&player.state)
        .and_then(|path| path.badge().map(|badge| (path, badge)));
    let open = signal.is_some() && (ui.menu)() == Some(scope.id);
    let standby = if !radio && player.settings.crossfade_mode == crate::model::CrossfadeMode::Auto {
        match player.state.next_status.as_str() {
            "opened" | "buffering" => Some((t("AutoMix · Заполняется буфер следующего трека."), false)),
            "analyzing" => Some((t("AutoMix · Анализ ритма и фраз."), false)),
            "planned" => Some((t("AutoMix · Подготовка звука перехода."), false)),
            "prepared" => Some((t("AutoMix · Переход готов."), false)),
            "late" => Some((t("AutoMix · Следующий трек не успел подготовиться."), true)),
            "preparing" => Some((t("AutoMix готовит следующий трек."), false)),
            "ready" => Some((t("AutoMix · Начало следующего трека загружено."), false)),
            "trackUnavailable" if player.relinking_next() => Some((t("AutoMix ищет доступное издание следующего трека."), false)),
            "trackUnavailable" => Some((t("AutoMix · Следующий трек недоступен в каталоге."), true)),
            "failed" | "decode" | "rateLimited" | "network" | "serverUnavailable" => Some((t("AutoMix · Не удалось подготовить следующий трек."), true)),
            "incompatible" => Some((t("AutoMix · Форматы не совпадают в эксклюзивном режиме."), true)),
            _ => None,
        }
    } else {
        None
    };
    let panel = signal.as_ref().filter(|_| open).map(|(path, _)| rsx! {
        NativePopover { body: "signal-path-body", origin: scope.origin,
            SignalPathPopover { path: path.clone(), standby: standby }
        }
    });
    use_native_overlay(scope.id, panel);

    let Some((path, badge)) = signal else {
        // The preferred quality is not evidence that the stream is lossless.
        let quality = player.settings.quality;
        let icon = if radio || quality == crate::model::Quality::Aac { "audio-wave" } else { "lossless" };
        let hint = t("Формат потока станет известен после начала воспроизведения.");
        let label = if radio {
            hint.to_owned()
        } else {
            format!("{} · {}. {hint}", t("Качество потока"), quality.label())
        };
        return rsx! {
            div { class: "popover signal-path-anchor", title: "{label}",
                button { class: "icon-button quality-badge", disabled: true, "aria-label": "{label}",
                    Glyph { name: icon }
                }
            }
        };
    };
    let bit_perfect = path.evaluate_bit_perfect();
    let icon = if path.is_lossless() { "lossless" } else { "audio-wave" };
    let quality = badge.short_label();
    let status = if bit_perfect { " · Bit-Perfect" } else { "" };
    let label = format!("{quality}{status} · {}", t("Путь сигнала и качество звука"));

    rsx! {
        div { class: "popover signal-path-anchor", "data-open": open.to_string(),
            button {
                id: scope.anchor_id(),
                class: "icon-button quality-badge",
                "data-tier": badge.css_key(),
                "data-bit-perfect": bit_perfect.to_string(),
                "aria-label": "{label}",
                title: "{label}",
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
                Glyph { name: icon }
            }
        }
    }
}

#[component]
fn SignalPathPopover(path: SignalPath, standby: Option<(&'static str, bool)>) -> Element {
    let ui=use_context::<Ui>();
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
            if let Some((text, warning)) = standby {
                p {
                    class: if warning { "signal-path-warning" } else { "signal-path-note" },
                    role: "status",
                    "{text}"
                }
            }
            if bit_perfect {
                p { class: "signal-path-note", "data-tone": "bit-perfect",
                    {t("Поток передаётся на ЦАП без передискретизации и DSP-обработки.")}
                }
            }
            if let Some(reason)=path.blocker(){
                p {class:"signal-path-note","Bit-Perfect · {reason}"}
                button {class:"queue-clear", onclick:move |_|{
                    close_menu(ui);
                    ui.update(|p|{p.audio_settings_request=1;p.navigate(super::View::Settings);});
                },{t("Открыть нужную настройку")}}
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
    fn quality_icon_sits_beside_the_heading_and_opens_signal_path() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let mut settings = Settings::default();
        settings.discord_enabled = false;
        settings.queue.current = Some(Track {
            id: "100".into(),
            title: "Маленькая леди".into(),
            artist: "Dora".into(),
            album: "Miss".into(),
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
        let ui = doc
            .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
            .expect("App provides Ui");

        let now = doc.rect(".titlebar > .now").expect("now card");
        if let Some(dir) = std::env::var_os("JUNIPER_SNAPSHOTS") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let card = image::imageops::crop_imm(
                &doc.pixels(), now.x as u32 - 4, now.y as u32 - 4,
                now.width as u32 + 8, now.height as u32 + 8,
            ).to_image();
            card.save(dir.join("now-lossless.png")).unwrap();
        }
        assert!((now.height - 52.0).abs() <= 0.5, "now height invariant: {now:?}");
        let badge = doc.rect(".now .quality-badge").expect("quality icon");
        let menu = doc.rect(".now-heading .now-menu .icon-button").expect("inline track menu");
        let progress = doc.rect(".now > .now-progress").expect("seek area");
        assert!(doc.rect(".player-tools .quality-badge").is_none());
        assert!(doc.rect(r#".quality-badge[data-tier="hires"] .glyph"#).is_some());
        assert!(doc.text(".quality-badge").unwrap_or_default().is_empty());
        assert!(badge.x >= now.x + now.width - 30.0 && badge.x + badge.width <= now.x + now.width);
        assert!(badge.y >= now.y && badge.y + badge.height <= progress.y);
        assert!(menu.x + menu.width <= badge.x + 0.5);
        assert!((badge.y + badge.height / 2.0 - menu.y - menu.height / 2.0).abs() <= 2.0);
        assert!(menu.y + menu.height <= progress.y);

        doc.click(badge.x + badge.width / 2.0, badge.y + badge.height / 2.0);
        let panel = doc.rect(".signal-path-panel").expect("signal path popover opens");
        let body = doc.rect(".signal-path-body").unwrap();
        assert!(body.y >= now.y + now.height, "popup must clear the card: {body:?}");
        let header = doc.rect(".signal-path-header").unwrap();
        assert!(header.x - body.x >= 14.0 && header.y - body.y >= 12.0, "{header:?} {body:?}");
        if let Some(dir) = std::env::var_os("JUNIPER_SNAPSHOTS") {
            image::imageops::crop_imm(&doc.pixels(), body.x as u32 - 4, body.y as u32 - 4,
                body.width as u32 + 8, body.height as u32 + 8).to_image()
                .save(std::path::PathBuf::from(dir).join("signal-path.png")).unwrap();
        }
        assert!(panel.width >= 200.0 && panel.height >= 80.0, "{panel:?}");
        let panel_text = doc.text(".signal-path-panel").unwrap_or_default();
        assert!(panel_text.contains("Bit-Perfect"), "{panel_text}");
        assert!(panel_text.contains("USB DAC"), "{panel_text}");
        assert!(!panel_text.contains("AutoMix"));
        doc.update(|| ui.update(|player| {
            player.settings.crossfade_mode = crate::model::CrossfadeMode::Auto;
            player.state.two_deck = true;
            player.state.next_status = "ready".into();
        }));
        assert!(doc.text(".signal-path-panel").unwrap().contains("AutoMix"));
        doc.update(|| ui.update(|player| player.state.next_status = "trackUnavailable".into()));
        assert!(doc.text(".signal-path-warning").unwrap().contains("AutoMix"));

        doc.click(badge.x + badge.width / 2.0, badge.y + badge.height / 2.0);
        doc.update(|| ui.update(|player| {
            player.state.format = None;
        }));
        assert!(doc.rect(".now .quality-badge").is_some());
        doc.update(|| ui.update(|player| {
            player.state.signal_path = None;
            player.state.format = Some(AudioFormat { codec: "alac".into(), sample_rate: 44_100, bits: 16, channels: 2 });
        }));
        assert!(doc.rect(r#".now .quality-badge[data-tier="lossless"] .glyph"#).is_some());
        doc.update(|| ui.update(|player| player.state.format = None));
        let waiting = doc.rect(".now .quality-badge[disabled]").unwrap();
        let idle_menu = doc.rect(".now-heading .now-menu .icon-button").unwrap();
        assert_eq!((badge.x, badge.y), (waiting.x, waiting.y));
        assert_eq!((menu.x, menu.y), (idle_menu.x, idle_menu.y));
        let title = doc.rect(".now-title").unwrap();
        let sub = doc.rect(".now-subtitle").unwrap();
        assert!((title.x + title.width / 2.0 - sub.x - sub.width / 2.0).abs() <= 1.0, "{title:?} {sub:?}");
        doc.resize(1100, 740);
        doc.update(|| ui.update(|player| {
            player.settings.queue.current.as_mut().unwrap().title = "Невероятно длинное название ".repeat(5);
            player.state.format = Some(AudioFormat { codec: "aac".into(), sample_rate: 44_100, bits: 16, channels: 2 });
        }));
        let aac = doc.rect(r#".now .quality-badge[data-tier="aac"]"#).expect("AAC indicator");
        let actions = doc.rect(".now-heading .now-menu .icon-button").unwrap();
        assert!(actions.x + actions.width <= aac.x + 0.5, "{actions:?} {aac:?}");
        doc.click(actions.x + actions.width / 2.0, actions.y + actions.height / 2.0);
        assert!(doc.rect(r#".now-menu button[aria-expanded="true"]"#).is_some());
        doc.click(1.0, 1.0);
        doc.update(|| ui.update(|player| player.state.format = None));
        assert!(doc.rect(".quality-badge[data-tier]").is_none());
        assert_eq!(doc.rect(".now-menu .icon-button").unwrap().height, 20.0);
        assert!(doc.rect("#sidebar-grip").is_some());
        assert!(doc.rect("#sidebar-grip[tabindex]").is_none());
        for _ in 0..40 {
            doc.key(dioxus::html::Key::Tab, dioxus::html::Modifiers::empty());
            assert_ne!(doc.focused().as_deref(), Some("sidebar-grip"));
        }
    }
}
