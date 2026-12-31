use super::*;

fn layout_fixture() -> Element {
    rsx! {
        div { class: "app", "data-renderer": "native", "data-content-width": "430 515 525 640 690",
            style: "--window-width:700px;--window-height:520px;--cq:4px;",
            header { id: "layout-header", class: "titlebar",
                div { class: "transport-start", button { class: "icon-button", "Play" } }
                div { id: "layout-player", class: "now",
                    div { id: "layout-art", class: "now-art" }
                    div { id: "layout-meta", class: "now-meta",
                        div { class: "now-heading", strong { class: "now-title", "Выберите трек" } }
                        div { class: "now-subtitle", span { "Juniper Music" } }
                    }
                }
                div { class: "title-end", button { class: "icon-button", "Close" } }
            }
            div { class: "workspace",
                div { class: "sidebar" }
                main { class: "content",
                    section { class: "settings-detail",
                        section { class: "setting-group",
                            h3 { class: "group-title", "Playback" }
                            div { id: "layout-settings-card", class: "group-card",
                                div { class: "setting-row", "data-layout": "dropdown",
                                    div { class: "setting-text", "Output quality" }
                                    div { class: "setting-control", "data-dropdown": "true",
                                        div { class: "native-dropdown",
                                            button { id: "layout-select", class: "native-select", "High Resolution Lossless" }
                                        }
                                    }
                                }
                                div { id: "layout-last-setting", class: "setting-row", "Playback" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn titlebar_and_dropdown_keep_their_size_under_dpi_scaling() {
    use blitz_traits::shell::{ColorScheme, Viewport};
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut doc = DioxusDocument::new(VirtualDom::new(layout_fixture), DocumentConfig {
            viewport: Some(Viewport::new((700.0 * scale) as u32, (520.0 * scale) as u32, scale, ColorScheme::Dark)),
            ..Default::default()
        });
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);
        let header = rect_by_id(&doc, "layout-header").unwrap();
        let player = rect_by_id(&doc, "layout-player").unwrap();
        let art = rect_by_id(&doc, "layout-art").unwrap();
        let meta = rect_by_id(&doc, "layout-meta").unwrap();
        let card = rect_by_id(&doc, "layout-settings-card").unwrap();
        let last = rect_by_id(&doc, "layout-last-setting").unwrap();
        let select = rect_by_id(&doc, "layout-select").unwrap();
        assert!((header.height - 61.0).abs() <= 1.0, "{header:?} at {scale}");
        assert!(player.y >= header.y && player.y + player.height <= header.y + header.height, "{player:?} in {header:?} at {scale}");
        let top_gap = player.y - header.y;
        let bottom_gap = header.y + header.height - player.y - player.height;
        assert!((top_gap - bottom_gap).abs() <= 1.0, "{player:?} is off center in {header:?} at {scale}");
        // native.css: selects are --control-height (32 px) tall at every scale.
        assert!((select.height - 32.0).abs() <= 0.5 && select.width >= 160.0, "{select:?} at {scale}");
        assert!(meta.x >= art.x + art.width && meta.width > 100.0, "{meta:?} beside {art:?} at {scale}");
        assert!(last.y >= select.y + select.height && last.y + last.height <= card.y + card.height, "{last:?} within {card:?} at {scale}");
    }
}

#[test]
fn enabled_controls_are_not_dimmed() {
    #[derive(Props, Clone, PartialEq)]
    struct Flag {
        off: bool,
    }
    #[allow(non_snake_case)]
    fn Fixture(flag: Flag) -> Element {
        let off = flag.off;
        rsx! {
            div { class: "app", "data-renderer": "native",
                button { id: "enabled", class: "button", disabled: off, "Spring" }
                button { id: "disabled", class: "button", disabled: !off, "Bloom" }
            }
        }
    }
    let mut doc = DioxusDocument::new(VirtualDom::new_with_props(Fixture, Flag { off: false }), DocumentConfig::default());
    add_stylesheets(&mut doc);
    doc.initial_build();
    doc.resolve(0.0);
    let opacity = |id: &str| {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        node.primary_styles().unwrap().get_effects().opacity
    };
    assert_eq!(opacity("enabled"), 1.0);
    assert!(opacity("disabled") < 1.0);
}

#[test]
fn dioxus_cleanup_preserves_a_new_template_in_a_recycled_slot() {
    fn fixture() -> Element {
        rsx! { div { id: "parent", span { id: "old" } } }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    let parent = doc.get_element_by_id("parent").unwrap();
    let old = doc.get_element_by_id("old").unwrap();
    {
        let mut mutation = doc.mutate();
        mutation.remove_node(old);
        mutation.remove_node_if_unparented(old);
    }
    doc.resolve(0.0);
    assert!(doc.get_node(old).is_none());

    let mut mutation = doc.mutate();
    let template = mutation.create_element(blitz_dom::qual_name!("div", html), Vec::new());
    assert_eq!(template, old);
    mutation.remove_node_if_unparented(old);
    mutation.append_children(parent, &[template]);
    assert_eq!(mutation.parent_id(template), Some(parent));
}

#[test]
fn focus_does_not_return_to_an_unrelated_node_in_the_recycled_slot() {
    fn fixture() -> Element {
        rsx! { div { id: "parent", button { id: "original" } input { id: "search" } } }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let parent = doc.get_element_by_id("parent").unwrap();
    let original = doc.get_element_by_id("original").unwrap();
    doc.set_focus_to(original);
    let mut returned = None;
    move_focus(&mut doc, &Action::TakeFocus("search"), &mut returned);

    doc.mutate().remove_node(original);
    doc.resolve(0.0);
    {
        let mut mutation = doc.mutate();
        let replacement = mutation.create_element(blitz_dom::qual_name!("button", html), Vec::new());
        assert_eq!(replacement, original);
        mutation.append_children(parent, &[replacement]);
    }
    move_focus(&mut doc, &Action::ReturnFocus, &mut returned);
    assert_eq!(doc.get_focussed_node_id(), Some(doc.root_element().id));
}

#[test]
fn scrolling_alone_does_not_restyle_or_relayout() {
    use blitz_traits::shell::{ColorScheme, Viewport};
    fn fixture() -> Element {
        rsx! {
            style { ".row:hover {{ color: red; }}" }
            main { id: "scroller", style: "width: 250px; height: 100px; overflow-y: auto;",
                for index in 0..20 {
                    div { key: "{index}", id: "row{index}", class: "row", style: "height: 40px;", "Row {index}" }
                }
            }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    assert!(!doc.needs_resolve());

    let scroller = doc.get_element_by_id("scroller").unwrap();
    doc.scroll_node_by(scroller, 0.0, -100.0);
    assert!(!doc.needs_resolve());

    // Hover, DOM and viewport changes are still picked up.
    assert!(doc.set_hover_to(20.0, 20.0));
    assert!(doc.needs_resolve());
    doc.resolve(0.0);
    assert!(!doc.needs_resolve());

    let row = doc.get_element_by_id("row3").unwrap();
    doc.mutate().set_attribute(row, blitz_dom::qual_name!("style", html), "height: 90px;");
    assert!(doc.needs_resolve());
    doc.resolve(0.0);
    assert_eq!(doc.get_node(row).unwrap().final_layout.size.height, 90.0);

    let width = doc.get_node(doc.root_element().id).unwrap().final_layout.size.width;
    doc.set_viewport(Viewport::new(500, 300, 1.0, ColorScheme::Light));
    assert!(doc.needs_resolve());
    doc.resolve(0.0);
    let resized = doc.get_node(doc.root_element().id).unwrap().final_layout.size.width;
    assert!(resized != width && resized == 500.0, "{width} -> {resized}");
}

#[test]
fn a_shorter_page_clamps_the_previous_scroll_position() {
    fn fixture() -> Element {
        rsx! {
            main { id: "scroller", style: "width: 250px; height: 100px; overflow-y: auto;",
                div { id: "page", style: "height: 850px;", "Page" }
            }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);

    let scroller = doc.get_element_by_id("scroller").unwrap();
    let page = doc.get_element_by_id("page").unwrap();
    doc.scroll_node_by(scroller, 0.0, -600.0);
    assert_eq!(doc.get_node(scroller).unwrap().scroll_offset.y, 600.0);

    doc.mutate().set_attribute(page, blitz_dom::qual_name!("style", html), "height: 150px;");
    doc.resolve(0.0);
    assert_eq!(doc.get_node(scroller).unwrap().scroll_offset.y, 50.0);
}

#[test]
fn dropping_an_animating_node_stops_its_ticks() {
    fn fixture() -> Element {
        rsx! { div { div { id: "animated", style: "animation: fade 10s infinite;", "Animated" } } }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.create_head_element("style", &[], &Some("@keyframes fade { from { opacity: 0.1 } to { opacity: 1 } }".into()));
    doc.initial_build();
    doc.resolve(0.0);
    assert!(doc.is_animating());

    let animated = doc.get_element_by_id("animated").unwrap();
    doc.mutate().remove_and_drop_node(animated);
    doc.resolve(0.5);
    assert!(!doc.is_animating());
}

#[test]
fn changed_text_is_laid_out_again() {
    fn fixture() -> Element {
        let mut step = use_signal(|| 0);
        use_effect(move || {
            if step() < 2 {
                step += 1;
            }
        });
        let title = ["Основные", "Тексты", "Синхронизация"][step()];
        rsx! {
            div { class: "app", "data-renderer": "native",
                h2 { id: "title", "{title}" }
                div { class: "group", h3 { id: "group", "{title}" } p { "row" } }
                p { id: "inline", "Раздел: " strong { "{title}" } }
            }
        }
    }
    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    add_stylesheets(&mut doc);
    doc.initial_build();
    doc.resolve(0.0);
    for _ in 0..4 {
        blitz_dom::Document::poll(&mut doc, None);
        doc.resolve(0.0);
    }
    for (id, expected) in [
        ("title", "Синхронизация"),
        ("group", "Синхронизация"),
        ("inline", "Раздел: Синхронизация"),
    ] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let text = node
            .element_data()
            .and_then(|element| element.inline_layout_data.as_ref())
            .map(|layout| layout.text.as_str());
        assert_eq!(text, Some(expected), "#{id}");
    }
}

#[test]
fn nowrap_text_stays_on_one_line_after_the_viewport_shrinks() {
    use blitz_traits::shell::{ColorScheme, Viewport};

    fn fixture() -> Element {
        let text = "Длинное название песни и список приглашённых исполнителей";
        rsx! {
            div { id: "compact", style: "width: 40vw; white-space: nowrap; overflow: hidden;", "{text}" }
            div { id: "wrap", style: "width: 40vw;", "{text}" }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    for width in [1400, 420, 1400] {
        doc.set_viewport(Viewport::new(width, 600, 1.0, ColorScheme::Dark));
        doc.resolve(0.0);
        let lines = |id| {
            doc.get_node(doc.get_element_by_id(id).unwrap())
                .unwrap().element_data().unwrap().inline_layout_data.as_ref().unwrap().layout.len()
        };
        assert_eq!(lines("compact"), 1, "viewport {width}");
        if width == 420 {
            assert!(lines("wrap") > 1);
        }
    }
}

#[test]
fn titlebar_matches_the_webview_grid() {
    use blitz_traits::shell::{ColorScheme, Viewport};
    #[derive(Props, Clone, PartialEq)]
    struct Size {
        width: u32,
    }
    #[allow(non_snake_case)]
    fn Bar(size: Size) -> Element {
        let width = size.width;
        rsx! {
            div { class: "app", "data-renderer": "native",
                style: "--window-width:{width}px;--window-height:740px;--cq:8px;",
                header { id: "bar", class: "titlebar",
                    // Empty `if`s leave comment nodes that must not take grid cells.
                    if width == 0 { div { class: "mini-backdrop" } }
                    if width == 0 { div { class: "titlebar-drag" } }
                    div { id: "start", class: "transport-start",
                        button { class: "icon-button", "A" }
                        button { class: "icon-button", "B" }
                        button { class: "icon-button", "C" }
                    }
                    div { id: "now", class: "now",
                        span { id: "art", class: "cover now-art", "aria-hidden": "true" }
                        if width == 0 { span { class: "release-date-pill" } }
                        div { id: "meta", class: "now-meta",
                            div { class: "now-heading", strong { class: "now-title", "Выберите трек" } }
                            div { class: "now-subtitle", span { "Juniper Music" } }
                        }
                    }
                    div { id: "end", class: "title-end",
                        div { class: "player-tools",
                            div { class: "popover volume", button { id: "volume", class: "icon-button", "V" } }
                            button { class: "icon-button", "D" }
                            button { class: "icon-button", "E" }
                        }
                        div { class: "window-actions",
                            div { class: "window-drag" }
                            button { class: "icon-button window-button", "_" }
                            button { class: "icon-button window-button", "□" }
                            button { id: "close", class: "icon-button window-button window-close", "x" }
                        }
                    }
                }
            }
        }
    }
    for width in [1192_u32, 900, 700] {
        let mut doc = DioxusDocument::new(
            VirtualDom::new_with_props(Bar, Size { width }),
            DocumentConfig {
                viewport: Some(Viewport::new(width, 740, 1.0, ColorScheme::Dark)),
                ..Default::default()
            },
        );
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);
        let bar = rect_by_id(&doc, "bar").unwrap();
        let now = rect_by_id(&doc, "now").unwrap();
        let end = rect_by_id(&doc, "end").unwrap();
        // style.css: --header-height = 52 px song card + 9 px.
        assert!((bar.height - 61.0).abs() <= 0.5, "{bar:?} at {width}");
        assert!((now.height - 52.0).abs() <= 0.5, "{now:?} at {width}");
        assert!(end.x + end.width <= f64::from(width) + 0.5, "{end:?} at {width}");
        let art = rect_by_id(&doc, "art").unwrap();
        let meta = rect_by_id(&doc, "meta").unwrap();
        let volume = rect_by_id(&doc, "volume").unwrap();
        let close = rect_by_id(&doc, "close").unwrap();
        // Every control sits on the bar's centre line, as in the WebView grid.
        for item in [now, end, volume, close] {
            let centre = item.y + item.height / 2.0;
            assert!((centre - 30.0).abs() <= 1.0, "{item:?} off the bar centre at {width}");
        }
        // style.css narrows the player tools to 26 px below 805 px.
        let tool = if width <= 805 { 26.0 } else { 32.0 };
        assert!((volume.width - tool).abs() <= 0.5 && (volume.height - 32.0).abs() <= 0.5, "{volume:?} at {width}");
        // Equal 30 px columns (favourite, menu) either side of the text.
        assert!((meta.x - (art.x + art.width + 30.0)).abs() <= 0.5, "{meta:?} beside {art:?} at {width}");
        assert!((now.x + now.width - meta.x - meta.width - 30.0).abs() <= 0.5, "{meta:?} in {now:?} at {width}");
        if width > 1030 {
            // Equal 1fr side columns centre the player in the content box (14 px left
            // padding, none on the right), capped at 444 px.
            let centre = now.x + now.width / 2.0;
            assert!((centre - (f64::from(width) + 14.0) / 2.0).abs() <= 1.0, "{now:?} at {width}");
            assert!((now.width - 444.0).abs() <= 0.5, "{now:?} at {width}");
        }
    }
}

#[test]
fn featured_card_keeps_poster_proportions_and_rounded_clipping() {
    fn fixture() -> Element {
        rsx! {
            div { class: "app", style: "--cq:9px;--window-width:1192px;--window-height:740px",
                div { class: "featured-grid", style: "width:900px",
                    article { class: "card-tile featured",
                        button { id: "poster", class: "music-card",
                            span { id: "poster-cover", class: "cover" }
                            span { class: "card-copy", "Featured playlist" }
                        }
                    }
                }
            }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    add_stylesheets(&mut doc);
    doc.initial_build();
    doc.resolve(0.0);

    let cover = rect_by_id(&doc, "poster-cover").unwrap();
    assert!((cover.height - cover.width * 1.25).abs() <= 1.0, "{cover:?}");

    let poster = doc.get_node(doc.get_element_by_id("poster").unwrap()).unwrap();
    let data = poster.stylo_element_data.borrow();
    let style = data.as_ref().unwrap().styles.primary();
    assert!(style.get_box().overflow_x.is_scrollable());
    let border = style.get_border();
    for corner in [
        &border.border_top_left_radius,
        &border.border_top_right_radius,
        &border.border_bottom_left_radius,
        &border.border_bottom_right_radius,
    ] {
        assert_eq!(corner.0.width.0.to_length().unwrap().px(), 10.0);
        assert_eq!(corner.0.height.0.to_length().unwrap().px(), 10.0);
    }
}

#[test]
fn catalog_cards_keep_their_captions_below_the_cover() {
    fn fixture() -> Element {
        rsx! {
            div { class: "app", style: "--cq:9px;--window-width:1192px;--window-height:740px",
                main { class: "content",
                    div { class: "discover-grid",
                        article { class: "card-tile featured",
                            button { id: "editorial-card", class: "music-card",
                                span { id: "editorial-cover", class: "cover" }
                                span { id: "editorial-caption", class: "card-copy",
                                    strong { "New Music Daily" }
                                    span { class: "card-editorial", "Every day, discover new music." }
                                }
                            }
                        }
                    }
                    div { class: "cards one-row",
                        article { class: "card-tile",
                            button { id: "album-card", class: "music-card",
                                span { id: "album-cover", class: "cover" }
                                span { id: "album-caption", class: "card-copy",
                                    strong { "Album title" }
                                    span { "Artist name" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    add_stylesheets(&mut doc);
    doc.initial_build();
    doc.resolve(0.0);

    for (card, cover, caption) in [
        ("editorial-card", "editorial-cover", "editorial-caption"),
        ("album-card", "album-cover", "album-caption"),
    ] {
        let card = rect_by_id(&doc, card).unwrap();
        let cover = rect_by_id(&doc, cover).unwrap();
        let caption = rect_by_id(&doc, caption).unwrap();
        assert!(caption.height >= 25.0, "{caption:?}");
        assert!(caption.y >= cover.y + cover.height, "{caption:?} below {cover:?}");
        assert!(caption.y + caption.height <= card.y + card.height + 1.0, "{caption:?} inside {card:?}");
    }
}

#[test]
fn lyrics_panel_uses_its_own_width_for_home_breakpoints() {
    use crate::desktop::native_content_width;

    let (lyrics_width, panel) = native_content_width(922.0, 58.0, true, false, false);
    let (queue_width, queue) = native_content_width(922.0, 58.0, false, true, false);
    assert!(lyrics_width <= 515.0 && queue_width > 515.0);
    assert!(panel > queue);
    let (overlay_width, _) = native_content_width(700.0, 58.0, true, false, false);
    let (full_width, _) = native_content_width(700.0, 58.0, false, false, false);
    assert_eq!(overlay_width, full_width);
}

#[test]
fn custom_border_keeps_client_coordinates_and_corners() {
    assert_eq!(
        resize_edge((2.0, 3.0), [800.0, 600.0]),
        Some(ResizeDirection::NorthWest)
    );
    assert_eq!(
        resize_edge((400.0, 598.0), [800.0, 600.0]),
        Some(ResizeDirection::South)
    );
    assert_eq!(resize_edge((400.0, 20.0), [800.0, 600.0]), None);
    assert_eq!(resize_edge((-1.0, 590.0), [800.0, 600.0]), None);
}

#[test]
fn typing_spaces_in_search_does_not_toggle_playback() {
    assert!(
        shortcut(
            &WinitKey::Named(NamedKey::Space),
            PhysicalKey::Code(KeyCode::Space),
            winit::keyboard::ModifiersState::empty(),
            true,
            false
        )
        .is_none()
    );
    assert!(
        shortcut(
            &WinitKey::Named(NamedKey::MediaPlayPause),
            PhysicalKey::Code(KeyCode::MediaPlayPause),
            winit::keyboard::ModifiersState::empty(),
            true,
            false
        )
        .is_some()
    );
}

#[test]
fn search_shortcut_works_in_russian_layout() {
    use winit::keyboard::ModifiersState;

    let key = WinitKey::Character("а".into());
    let code = PhysicalKey::Code(KeyCode::KeyF);
    let event = shortcut(&key, code, ModifiersState::CONTROL, false, false);
    assert!(matches!(
        event,
        Some(WindowEvent::Shortcut { key: Key::Character(key), .. }) if key == "f"
    ));
    assert!(shortcut(&key, code, ModifiersState::empty(), true, false).is_none());
    let event = shortcut(
        &WinitKey::Character("л".into()),
        PhysicalKey::Code(KeyCode::KeyK),
        ModifiersState::CONTROL,
        true,
        false,
    );
    assert!(matches!(
        event,
        Some(WindowEvent::Shortcut { key: Key::Character(key), .. }) if key == "k"
    ));
    assert!(shortcut(
        &key, code, ModifiersState::CONTROL | ModifiersState::ALT, true, false,
    ).is_none());
}

#[test]
fn select_all_in_russian_text_input_replaces_the_selection() {
    use blitz_dom::Document;
    use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
    use dioxus::html::{Code, Location};

    fn fixture() -> Element {
        rsx! { input { id: "search", r#type: "search", value: "Apple Music" } }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let input = doc.get_element_by_id("search").unwrap();
    doc.set_focus_to(input);
    for (key, code, modifiers) in [
        ("ф", Code::KeyA, Modifiers::CONTROL),
        ("я", Code::KeyZ, Modifiers::empty()),
    ] {
        doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
            key: Key::Character(key.into()),
            code,
            modifiers,
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: Some(key.into()),
        }));
    }

    let node = doc.get_node(input).unwrap();
    let editor = &node.element_data().unwrap().text_input_data().unwrap().editor;
    assert_eq!(editor.raw_text(), "я");
}

#[test]
fn releasing_over_a_button_pressed_elsewhere_does_not_click() {
    use blitz_dom::Document;
    use blitz_traits::events::{
        BlitzMouseButtonEvent, MouseEventButton, MouseEventButtons, UiEvent,
    };

    fn fixture() -> Element {
        let mut clicked = use_signal(|| false);
        rsx! {
            div { id: "space", style: "width: 160px; height: 50px;" }
            button { id: "tab", "data-clicked": clicked().to_string(),
                style: "display: block; width: 160px; height: 40px;",
                onclick: move |_| clicked.set(true), "Плейлисты"
            }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let button = doc.get_element_by_id("tab").unwrap();
    let blank = doc.get_element_by_id("space").unwrap();
    let pointer = |id, buttons| {
        let point = doc.get_node(id).unwrap().absolute_position(3.0, 3.0);
        let hit = doc.hit(point.x, point.y).unwrap();
        assert!(doc.node_chain(hit.node_id).contains(&id), "#{id}: {point:?}");
        BlitzMouseButtonEvent {
            x: point.x,
            y: point.y,
            button: MouseEventButton::Main,
            buttons,
            mods: Modifiers::empty(),
        }
    };
    let start = pointer(blank, MouseEventButtons::Primary);
    let end = pointer(button, MouseEventButtons::None);
    let clicked = |doc: &DioxusDocument| {
        doc.get_node(button).unwrap().attr(blitz_dom::LocalName::from("data-clicked")) == Some("true")
    };

    doc.handle_ui_event(UiEvent::MouseMove(start.clone()));
    doc.handle_ui_event(UiEvent::MouseDown(start));
    doc.handle_ui_event(UiEvent::MouseMove(end.clone()));
    doc.handle_ui_event(UiEvent::MouseUp(end.clone()));
    doc.poll(None);
    assert!(!clicked(&doc));

    doc.handle_ui_event(UiEvent::MouseDown(BlitzMouseButtonEvent {
        buttons: MouseEventButtons::Primary,
        ..end.clone()
    }));
    doc.handle_ui_event(UiEvent::MouseUp(end));
    doc.poll(None);
    assert!(clicked(&doc));
}

#[test]
fn focused_button_responds_to_enter_and_space() {
    use blitz_dom::Document;
    use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
    use dioxus::html::{Code, Location};

    fn fixture() -> Element {
        let mut count = use_signal(|| 0);
        rsx! { button { id: "nav", "data-count": count().to_string(), onclick: move |_| count += 1, "Медиатека" } }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let id = doc.get_element_by_id("nav");
    assert_eq!(doc.focus_next_node(), id);
    let id = id.unwrap();
    for (key, code, expected) in [(Key::Enter, Code::Enter, "1"), (Key::Character(" ".into()), Code::Space, "2")] {
        assert_eq!(doc.get_focussed_node_id(), Some(id));
        doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
            key,
            code,
            modifiers: Modifiers::empty(),
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: None,
        }));
        doc.poll(None);
        doc.resolve(0.0);
        assert_eq!(doc.get_node(id).unwrap().attr(blitz_dom::LocalName::from("data-count")), Some(expected));
    }
}

#[test]
fn tab_wraps_inside_a_modal_in_both_directions() {
    fn fixture() -> Element {
        rsx! {
            button { "Behind" }
            section { "aria-modal": "true", role: "dialog", id: "dialog", tabindex: "-1",
                button { id: "first", "First" }
                button { id: "last", "Last" }
            }
            button { "Also behind" }
        }
    }
    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let [dialog, first, last] = ["dialog", "first", "last"].map(|id| doc.get_element_by_id(id).unwrap());
    doc.set_focus_to(dialog);
    assert_eq!(doc.focus_next_node(), Some(first));
    assert_eq!(doc.focus_previous_node(), Some(last));
    assert_eq!(doc.focus_next_node(), Some(first));
}

#[test]
fn keyboard_reaches_list_options_both_ways_and_skips_hidden_ones() {
    use blitz_dom::Document;
    use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
    use dioxus::html::{Code, Location};

    fn fixture() -> Element {
        let mut picked = use_signal(String::new);
        rsx! {
            div { id: "list", role: "listbox", "data-picked": picked(),
                button { id: "first", "Первая" }
                div { id: "hidden", tabindex: "0", style: "display: none", "Скрытая" }
                div { id: "option", role: "option", tabindex: "0", onclick: move |_| picked.set("option".into()), "Песня" }
            }
        }
    }
    fn press(doc: &mut DioxusDocument, key: Key, code: Code, modifiers: Modifiers) {
        doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
            key,
            code,
            modifiers,
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: None,
        }));
        doc.poll(None);
        doc.resolve(0.0);
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let [first, option] = ["first", "option"].map(|id| doc.get_element_by_id(id));
    press(&mut doc, Key::Tab, Code::Tab, Modifiers::empty());
    assert_eq!(doc.get_focussed_node_id(), first);
    press(&mut doc, Key::Tab, Code::Tab, Modifiers::empty());
    assert_eq!(doc.get_focussed_node_id(), option, "Tab passes over what is not shown");
    press(&mut doc, Key::Tab, Code::Tab, Modifiers::SHIFT);
    assert_eq!(doc.get_focussed_node_id(), first, "Shift+Tab goes back");
    press(&mut doc, Key::Tab, Code::Tab, Modifiers::SHIFT);
    assert_eq!(doc.get_focussed_node_id(), option, "and wraps round");

    press(&mut doc, Key::Enter, Code::Enter, Modifiers::empty());
    let list = doc.get_element_by_id("list").unwrap();
    assert_eq!(doc.get_node(list).unwrap().attr(blitz_dom::LocalName::from("data-picked")), Some("option"));
}

#[test]
fn screen_readers_get_aria_names_roles_and_values() {
    use accesskit::Role;

    fn fixture() -> Element {
        rsx! {
            button { id: "play", "aria-label": "Воспроизвести", "aria-pressed": "false", svg {} }
            div { id: "volume", role: "slider", tabindex: "0", "aria-label": "Громкость",
                "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": "40", "aria-valuetext": "40 %" }
            div { id: "song", role: "option", "aria-selected": "true", title: "Песня" }
        }
    }

    let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
    doc.initial_build();
    doc.resolve(0.0);
    let tree = doc.build_accessibility_tree();
    let node = |id: &str| {
        let id = accesskit::NodeId(doc.get_element_by_id(id).unwrap() as u64);
        tree.nodes.iter().find(|(node, _)| *node == id).map(|(_, node)| node.clone()).unwrap()
    };
    let play = node("play");
    assert_eq!((play.role(), play.label()), (Role::Button, Some("Воспроизвести")));
    assert_eq!(play.toggled(), Some(accesskit::Toggled::False));
    let volume = node("volume");
    assert_eq!((volume.role(), volume.label()), (Role::Slider, Some("Громкость")));
    assert_eq!((volume.numeric_value(), volume.max_numeric_value(), volume.value()), (Some(40.0), Some(100.0), Some("40 %")));
    let song = node("song");
    assert_eq!((song.role(), song.label(), song.is_selected()), (Role::ListBoxOption, Some("Песня"), Some(true)));
}

#[test]
fn queue_menu_key_reaches_the_window_but_not_while_typing() {
    let press = |text_input| shortcut_in(
        &[], false, &WinitKey::Character("q".into()), PhysicalKey::Code(KeyCode::KeyQ),
        winit::keyboard::ModifiersState::empty(), text_input, false,
    );
    assert!(matches!(press(false), Some(WindowEvent::Shortcut { key: Key::Character(k), .. }) if k == "q"));
    assert!(press(true).is_none());
}

#[test]
fn only_bound_hotkeys_leave_the_page_and_text_fields_keep_their_own() {
    use crate::model::Hotkey;
    use winit::keyboard::ModifiersState;

    let ctrl_j = Hotkey { key: "j".to_owned(), ctrl: true, ..Hotkey::default() };
    let ctrl_a = Hotkey { key: "a".to_owned(), ctrl: true, ..Hotkey::default() };
    let bound = [ctrl_j, ctrl_a];
    let press = |bound: &[Hotkey], capture, letter: &str, code, text_input| {
        shortcut_in(bound, capture, &WinitKey::Character(letter.into()), PhysicalKey::Code(code), ModifiersState::CONTROL, text_input, false)
    };
    // A bound hotkey works in any layout and in a text field.
    assert!(matches!(
        press(&bound, false, "о", KeyCode::KeyJ, true),
        Some(WindowEvent::Shortcut { key: Key::Character(key), .. }) if key == "j"
    ));
    // Select all stays with the field even when bound, and works as a hotkey elsewhere.
    assert!(press(&bound, false, "a", KeyCode::KeyA, true).is_none());
    assert!(press(&bound, false, "a", KeyCode::KeyA, false).is_some());
    // An unbound key is typed, not taken, unless the settings wait for a new hotkey.
    assert!(press(&[], false, "q", KeyCode::KeyQ, false).is_none());
    assert!(press(&[], true, "q", KeyCode::KeyQ, true).is_some());
    let f5 = shortcut_in(&[], true, &WinitKey::Named(NamedKey::F5), PhysicalKey::Code(KeyCode::F5), ModifiersState::empty(), false, false);
    assert!(matches!(f5, Some(WindowEvent::Shortcut { key: Key::F5, .. })));
    let shift = shortcut_in(&[], true, &WinitKey::Named(NamedKey::Shift), PhysicalKey::Code(KeyCode::ShiftLeft), ModifiersState::SHIFT, false, false);
    assert!(shift.is_none(), "a modifier alone is not a hotkey");
    // Ctrl+R is completely unbound by default so it can never trigger an accidental restart.
    assert!(press(&[], false, "r", KeyCode::KeyR, false).is_none());
    assert!(press(&[], false, "к", KeyCode::KeyR, false).is_none());
}

#[test]
fn background_throttles_redraws_to_250ms_and_pauses_animated_covers() {
    let mut pace = Pace::default();
    let t0 = Instant::now();

    assert!(animated_covers_visible(pace.background, true));
    assert!(pace.allow(t0));
    // Foreground redraws are never throttled.
    assert!(pace.allow(t0 + Duration::from_millis(16)));

    // Losing focus throttles redraws to BACKGROUND_FRAME (250 ms) and pauses covers.
    pace.set_focused(false);
    assert!(!animated_covers_visible(pace.background, true));
    let t1 = t0 + Duration::from_millis(16);
    assert!(!pace.allow(t1 + Duration::from_millis(50)));
    assert_eq!(pace.deferred, Some(t1 + BACKGROUND_FRAME));

    // Before 250 ms has elapsed, about_to_wait schedules a wakeup at the deadline.
    assert_eq!(pace.next_wait(t1 + Duration::from_millis(100), false), (false, Some(t1 + BACKGROUND_FRAME)));
    // Once 250 ms elapses, about_to_wait triggers the deferred redraw and clears it.
    assert_eq!(pace.next_wait(t1 + BACKGROUND_FRAME, false), (true, None));
    assert_eq!(pace.deferred, None);
    assert!(pace.allow(t1 + BACKGROUND_FRAME));

    // Regaining focus clears throttling and restores animated covers when visible.
    pace.set_focused(true);
    assert!(animated_covers_visible(pace.background, true));
    assert!(!animated_covers_visible(pace.background, false));
    assert!(pace.allow(t1 + BACKGROUND_FRAME + Duration::from_millis(10)));
}

#[test]
fn broken_vello_surface_retries_every_500ms_and_escalates_to_reset() {
    use anyrender_vello::health::{MAX_FAILURES, RESET_PAUSE, RecoveryAction, RecoveryTracker, SUBOPTIMAL_COOLDOWN};

    let mut pace = Pace::default();
    let t0 = Instant::now();
    assert!(pace.allow(t0));
    assert_eq!(pace.next_wait(t0 + Duration::from_millis(200), true), (false, Some(t0 + RETRY_FRAME)));
    assert_eq!(pace.next_wait(t0 + RETRY_FRAME, true), (true, Some(t0 + RETRY_FRAME + RETRY_FRAME)));

    let mut tracker = RecoveryTracker::default();
    // Healthy focus return refreshes the swapchain without rebuilding the GPU device.
    assert_eq!(tracker.decide(t0, true, false, true, false, false), RecoveryAction::Refresh);

    // Suboptimal swapchain reconfigures immediately, then cools down, and resets once optimal.
    assert!(tracker.should_reconfigure_suboptimal(t0));
    assert!(!tracker.should_reconfigure_suboptimal(t0 + Duration::from_millis(200)));
    assert!(tracker.should_reconfigure_suboptimal(t0 + SUBOPTIMAL_COOLDOWN));
    tracker.note_optimal();
    assert!(tracker.should_reconfigure_suboptimal(t0 + SUBOPTIMAL_COOLDOWN + Duration::from_millis(10)));

    // Consecutive failures escalate to a full reset at MAX_FAILURES, or immediately on focus refresh.
    for _ in 0..MAX_FAILURES - 1 {
        tracker.note_failure();
        assert_eq!(tracker.decide(t0, true, false, false, false, true), RecoveryAction::None);
    }
    assert_eq!(tracker.decide(t0, true, false, true, false, true), RecoveryAction::Reset);
    tracker.note_failure();
    assert_eq!(tracker.decide(t0, true, false, false, false, true), RecoveryAction::Reset);

    // After a failed reset, RESET_PAUSE prevents thrashing; after cooldown it retries while suspended.
    tracker.note_reset(t0, false);
    assert_eq!(tracker.decide(t0 + Duration::from_secs(1), false, false, false, false, true), RecoveryAction::None);
    assert_eq!(tracker.decide(t0 + RESET_PAUSE, false, false, false, false, true), RecoveryAction::Reset);

    // Device loss triggers reset once rested; presenting clears consecutive failures.
    tracker.note_reset(t0 + RESET_PAUSE, true);
    assert_eq!(tracker.failures(), 0);
    assert_eq!(
        tracker.decide(t0 + RESET_PAUSE + RESET_PAUSE, true, false, false, true, true),
        RecoveryAction::Reset
    );
    tracker.note_failure();
    assert_eq!(tracker.note_present(), 1);
    assert_eq!(tracker.failures(), 0);
}

#[test]
fn resize_margin_uses_logical_pixels_at_every_dpi_and_zoom() {
    use ResizeDirection::*;
    for dpi in [1.0_f64, 1.25, 1.5, 2.0] {
        let size = winit::dpi::PhysicalSize::new((800.0*dpi) as u32, (600.0*dpi) as u32)
            .to_logical::<f32>(dpi);
        for zoom in [0.75_f32, 0.9, 1.0, 1.1, 1.25, 1.5] {
            for (x, y, expected) in [
                (4., 4., Some(NorthWest)), (400., 4., Some(North)), (796., 4., Some(NorthEast)),
                (796., 300., Some(East)), (796., 596., Some(SouthEast)), (400., 596., Some(South)),
                (4., 596., Some(SouthWest)), (4., 300., Some(West)),
                (6., 6., None), (794., 594., None), (-1., 300., None), (801., 601., None),
            ] {
                let physical = winit::dpi::PhysicalPosition::new(x*dpi, y*dpi);
                let pointer = physical.to_logical::<f32>(dpi * f64::from(zoom));
                assert_eq!(resize_in_view((pointer.x, pointer.y), [size.width, size.height], zoom),
                    expected, "dpi={dpi} zoom={zoom} x={x} y={y}");
            }
        }
    }
}
