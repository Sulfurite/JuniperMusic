//! Cards, shelves and strips of the catalogue pages.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum PlaylistSort {
    Title,
    Reverse,
    Library,
}

#[component]
pub(super) fn PlaylistLibrary(page: VisiblePage) -> Element {
    use super::super::shell;
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let mut searching = use_signal(|| false);
    let mut filter = use_signal(String::new);
    let mut sort = use_signal(|| PlaylistSort::Title);
    use_effect(move || {
        if searching() {
            shell::focus("playlist-filter");
        }
    });
    let query = filter.read().trim().to_lowercase();
    let mut items: Vec<_> = page.0.groups.first().into_iter()
        .flat_map(|group| &group.collections)
        .filter(|item| !player.removed_from_library(FavoriteKey::collection(item)))
        .filter(|item| query.is_empty() || item.name.to_lowercase().contains(&query))
        .collect();
    let order = sort();
    if order != PlaylistSort::Library {
        let russian = crate::i18n::current() == crate::i18n::Language::Russian;
        items.sort_by_cached_key(|item| {
            let name = item.name.trim().to_lowercase();
            let group = match name.chars().next() {
                Some(c) if c.is_numeric() => 0,
                Some('а'..='я' | 'ё') if russian => 1,
                _ => 2,
            };
            (group, name)
        });
        if order == PlaylistSort::Reverse { items.reverse(); }
        items.sort_by_key(|item| !item.is_favorite_songs());
    }
    let search_icon = if searching() { "close" } else { "search" };
    rsx! {
        div { class: "playlist-heading",
            if searching() {
                div { class: "native-field",
                    Placeholder { shown: filter.read().is_empty(), text: t("Поиск по плейлистам") }
                    input { id: "playlist-filter", r#type: "text", value: filter(), "aria-label": t("Поиск по плейлистам"),
                        oninput: move |event| filter.set(event.value()),
                        onkeydown: move |event| if event.key() == Key::Escape {
                            event.stop_propagation();
                            filter.set(String::new());
                            searching.set(false);
                        }
                    }
                }
            } else {
                h1 { {t("Все плейлисты")} }
            }
            div { class: "playlist-tools",
                IconButton { class: "playlist-search", icon: search_icon,
                    label: if searching() { t("Закрыть") } else { t("Поиск по плейлистам") },
                    action: move |_| { filter.set(String::new()); searching.toggle(); }
                }
                ContextMenu { label: t("Сортировка"), icon: "sort", class: "playlist-sort",
                    for (mode, label) in [
                        (PlaylistSort::Title, t("По названию")),
                        (PlaylistSort::Reverse, t("По названию в обратном порядке")),
                        (PlaylistSort::Library, t("В порядке Apple Music"))
                    ] {
                        button { role: "menuitemradio", "aria-checked": (order == mode).to_string(),
                            onclick: move |_| sort.set(mode),
                            if order == mode { Glyph { name: "check" } } else { span { class: "glyph" } }
                            "{label}"
                        }
                    }
                }
            }
        }
        section { class: "shelf playlist-grid",
            h2 { {t("Мои плейлисты")} }
            if items.is_empty() {
                p { class: "subtle", role: "status",
                    if query.is_empty() { {t("Чтобы создать плейлист, нажмите правой кнопкой на «Плейлисты» в боковой панели.")} }
                    else { {t("Ничего не найдено")} }
                }
            } else {
                div { class: "cards",
                    for item in items { Card { key: "{item.kind}-{item.id}", item: item.clone() } }
                }
            }
        }
    }
}

#[component]
pub(super) fn Card(
    item: Collection,
    #[props(default)] featured: bool,
    #[props(default)] animated: bool,
    #[props(default)] release_year: bool,
) -> Element {
    if let Some(station) = crate::radio::Station::from_collection(&item) {
        return rsx! { super::super::radio::StationCard { station, featured } };
    }
    let ui = use_context::<Ui>();
    let menu = super::super::controls::use_menu_scope();
    let artist = is_artist(&item);
    let view = ui.player.peek().view;
    let art = item.art.clone();
    let motion = animated
        .then(|| {
            let wide = featured && view == View::Browse;
            if wide {
                item.motion_wide
                    .clone()
                    .or_else(|| item.motion_square.clone())
            } else if featured {
                item.motion_tall
                    .clone()
                    .or_else(|| item.motion_square.clone())
            } else {
                item.motion_square
                    .clone()
                    .or_else(|| item.motion_tall.clone())
            }
        })
        .flatten();
    let title = item.name.clone();
    let subtitle = if release_year && !item.year.is_empty() {
        item.year.clone()
    } else {
        item.artist.clone()
    };
    let editorial = if featured && matches!(view, View::ForYou | View::Browse) {
        item.editorial_summary.as_deref()
    } else {
        None
    };
    let can_play = supports_collection_play(&item) && ui.player.peek().playable();
    let open = item.clone();
    let play = item.clone();
    rsx! {
        article { class: "card-tile", class: if featured { "featured" }, class: if artist { "artist-card" }, onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            button { class: "music-card",
                onclick: move |_| ui.update(|p| p.open_collection(open.clone())),
                Cover { art, motion, playlist: playlist_art(&item), pixels: if featured { 720 } else { 400 }, eager: featured }
                span { class: "card-copy",
                    if featured && view == View::ForYou {
                        PosterTitle { title }
                    } else {
                        strong { title: "{title}", "{title}" }
                    }
                    if let Some(editorial) = editorial {
                        span { class: "card-editorial", title: "{editorial}", "{editorial}" }
                    } else if !subtitle.is_empty() {
                        span { title: "{subtitle}", "{subtitle}" }
                    }
                }
            }
            if can_play {
                IconButton { class: "card-play", icon: "play", label: t("Воспроизвести подборку"),
                    action: move |_| ui.update(|p| p.collection_action(play.clone(), CollectionAction::Play))
                }
            }
            ContextMenu { scope: menu, label: t("Действия с карточкой"), class: "card-menu",
                CollectionMenu { item }
            }
        }
    }
}

#[component]
pub(super) fn PosterTitle(title: String) -> Element {
    {
        use super::super::shell::{self, WindowEvent};

        let ui = use_context::<Ui>();
        let window = shell::use_window();
        let id = format!("juniper-poster-title-{}", dioxus::core::current_scope_id().0);
        let mut width = use_signal(|| None::<f32>);
        let measure = use_callback({
            let id = id.clone();
            move |()| {
                let id = id.clone();
                let window = window.clone();
                spawn(async move {
                    if let Some(rect) = window.measure(id).await {
                        let new_width = Some(rect.width as f32);
                        if *width.peek() != new_width {
                            width.set(new_width);
                        }
                    }
                });
            }
        });
        use_effect(move || {
            let _ = ui.rail.read();
            let _ = ui.structure.read();
            measure.call(());
        });
        shell::use_window_events(move |event| {
            if event == WindowEvent::Resized {
                measure.call(());
            }
        });
        let full_title = title.clone();
        let label = use_memo(use_reactive!(|(title,)| {
            width().map_or_else(|| title.clone(), |width| fit_poster_title(&title, width))
        }));
        rsx! { strong { id, title: "{full_title}", "{label}" } }
    }
}

pub(super) fn fit_poster_title(title: &str, width: f32) -> String {
    use parley::{FontContext, LayoutContext, StyleProperty};
    use std::cell::RefCell;
    use unicode_segmentation::UnicodeSegmentation;

    thread_local! {
        static TEXT: RefCell<(FontContext, LayoutContext<()>)> = RefCell::new({
            let mut fonts = FontContext::new();
            fonts.collection.register_fonts(parley::fontique::Blob::new(Arc::new(
                include_bytes!("../../../assets/Inter.ttf").as_slice(),
            )), None);
            (fonts, LayoutContext::new())
        });
    }

    TEXT.with_borrow_mut(|(fonts, context)| {
        let mut fits = |text: &str| {
            let mut builder = context.ranged_builder(fonts, text, 1.0, true);
            builder.push_default(StyleProperty::FontStack("Inter, Segoe UI, sans-serif".into()));
            builder.push_default(StyleProperty::FontSize(13.0));
            builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(700.0)));
            builder.build(text).calculate_content_widths().max <= width.floor()
        };
        if fits(title) {
            return title.to_owned();
        }
        let boundaries: Vec<_> = title.grapheme_indices(true).map(|(index, _)| index).collect();
        let count = boundaries.partition_point(|&end| fits(&format!("{}…", title[..end].trim_end())));
        let end = count.checked_sub(1).map_or(0, |index| boundaries[index]);
        format!("{}…", title[..end].trim_end())
    })
}

#[cfg(test)]
#[test]
fn poster_titles_preserve_fitting_text_and_whole_graphemes() {
    use unicode_segmentation::UnicodeSegmentation;

    let title = "Су́пердлинное название плейлиста";
    assert_eq!(fit_poster_title(title, 400.0), title);
    let short = fit_poster_title(title, 44.0);
    let prefix = short.strip_suffix('…').unwrap();
    assert!(!prefix.is_empty());
    assert!(title.grapheme_indices(true).any(|(index, _)| index == prefix.len()));
    assert!(title.starts_with(prefix));
}

#[component]
pub(super) fn AlbumShelf(title: String, items: Vec<Collection>, artist: Option<Collection>) -> Element {
    let ui = use_context::<Ui>();
    let mut expanded = use_signal(|| false);
    let show_year = artist.is_some();
    let expanded_now = expanded();
    let indicator = if expanded_now { "down" } else { "forward" };
    rsx! {
        section { class: "shelf album-shelf",
            h2 { button { class: "section-link",
                "aria-expanded": (!show_year).then(|| expanded_now.to_string()),
                onclick: move |_| {
                    if let Some(artist) = &artist { ui.update(|p| p.open_collection(artist.clone())); }
                    else { expanded.toggle(); }
                },
                "{title}" Glyph { name: indicator }
            } }
            if expanded_now {
                div { class: "cards",
                    for item in items { Card { key: "{item.id}", item } }
                }
            } else {
                CardStrip { label: title,
                    for item in items { Card { key: "{item.id}", item, release_year: show_year } }
                }
            }
        }
    }
}

#[component]
pub(super) fn CardStrip(label: String, children: Element) -> Element {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_STRIP: AtomicU64 = AtomicU64::new(0);
    let id = use_hook(|| format!("card-strip-{}", NEXT_STRIP.fetch_add(1, Ordering::Relaxed)));
    rsx! {
        div { class: "card-strip",
            div { id: "{id}", class: "cards one-row",
                tabindex: "0", role: "region", "aria-label": "{label}",
                {children}
            }
            StripStep { target: id.clone(), previous: true }
            StripStep { target: id.clone(), previous: false }
        }
    }
}

#[component]
pub(super) fn StripStep(target: String, previous: bool) -> Element {
    let (direction, class, label, icon) = if previous {
        (-1, "strip-back", t("Прокрутить влево"), "back")
    } else {
        (1, "strip-forward", t("Прокрутить вправо"), "forward")
    };
    rsx! {
        button { class: "strip-step {class}", "data-strip-step": "{direction}",
            "aria-label": label, title: label,
            onclick: move |_| {
                {
                    let window = super::super::shell::window();
                    let target = target.clone();
                    spawn(async move {
                        if let Some(rect) = window.measure(target.clone()).await {
                            window.scroll_by(&target, f64::from(direction) * (rect.width * 0.83).max(120.0), 0.0);
                        }
                    });
                }
            },
            Glyph { name: icon }
        }
    }
}

/// The most a home shelf shows: one row of cards at the widest window. The shelf shows the
/// cards that fit in one row and its title opens the rest; drawing whole grids (and a strip
/// of twenty recent songs) made the home page slow to scroll.
pub(super) const HOME_ROW: usize = 10;

#[component]
pub(super) fn HomeTracks(label: String, tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    rsx! {
        div { class: "cards", "data-one-row": true, role: "list", "aria-label": "{label}",
            for (index, track) in tracks.iter().enumerate() {
                {
                    let action_track = track.clone();
                    rsx! {
                        button { key: "{index}-{track.id}", class: "music-card", disabled: !track.playable() || !player.playable(),
                            onclick: move |_| ui.transport(|p| p.play(action_track.clone())),
                            Cover { art: track.art.clone(), pixels: 400 }
                            span { class: "card-copy", strong { "{track.title}" } span { "{track.artist}" } }
                        }
                    }
                }
            }
        }
    }
}
