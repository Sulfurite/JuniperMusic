//! Blitz sends mouse events to the element under the pointer throughout a drag.
//! Supports both single-row in-playlist reordering and dragging 1 or more tracks
//! from any track list onto an editable playlist in the left sidebar.
use super::*;
use crate::desktop::shell;
use dioxus::html::{
    input_data::MouseButton,
    point_interaction::{InteractionLocation, PointerInteraction},
};
use std::sync::Arc;

struct Press {
    request: u64,
    page: Option<Arc<Page>>,
    /// Set only when dragging a single row inside an editable playlist to reorder it.
    reorder_from: Option<usize>,
    /// Tracks carried by the drag (1 for a single row, N for multi-select).
    tracks: Vec<Track>,
    start_x: f64,
    start_y: f64,
    scroll: i8,
}

impl Press {
    fn current(&self, player: &Player) -> bool {
        if self.request != player.request {
            return false;
        }
        match &self.page {
            Some(page) => player
                .page
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|current| Arc::ptr_eq(current, page)),
            None => true,
        }
    }

    fn moved_past_threshold(&self, x: f64, y: f64) -> bool {
        (self.start_x - x).abs() >= 4.0 || (self.start_y - y).abs() >= 4.0
    }

    fn catalog_tracks(&self) -> Vec<Track> {
        self.tracks
            .iter()
            .filter(|track| track.in_catalog())
            .cloned()
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(in crate::desktop) struct Drag {
    press: CopyValue<Option<Press>>,
    // Track pointer motion separately so only the floating label follows every move.
    pointer: Signal<Option<(f64, f64)>>,
    marker: Signal<Option<(usize, usize)>>,
    /// Highlighted sidebar playlist ID while hovering a drag over the left sidebar.
    sidebar_target: Signal<Option<String>>,
}

pub(in crate::desktop) fn provide() -> Drag {
    use_context_provider(|| Drag {
        press: CopyValue::new(None),
        pointer: Signal::new(None),
        marker: Signal::new(None),
        sidebar_target: Signal::new(None),
    })
}

pub(in crate::desktop) fn marker(index: usize) -> Option<&'static str> {
    let drag = try_consume_context::<Drag>()?;
    let (from, to) = drag.marker.read().as_ref().copied()?;
    if index == from {
        Some("source")
    } else if index != to {
        None
    } else if to < from {
        Some("before")
    } else {
        Some("after")
    }
}

pub(in crate::desktop) fn is_sidebar_target(playlist_id: &str) -> bool {
    let Some(drag) = try_consume_context::<Drag>() else {
        return false;
    };
    drag.sidebar_target
        .read()
        .as_deref()
        == Some(playlist_id)
}

#[component]
pub(in crate::desktop) fn DragLabel() -> Element {
    let drag = use_context::<Drag>();
    let Some((x, y)) = (drag.pointer)() else {
        return rsx! {};
    };
    let press = drag.press.peek();
    let Some(p) = press.as_ref() else {
        return rsx! {};
    };
    let label = if p.tracks.len() > 1 {
        tn(p.tracks.len() as u64, "{n} трек|{n} трека|{n} треков")
    } else if let Some(track) = p.tracks.first() {
        track.title.clone()
    } else {
        return rsx! {};
    };
    let [width, height] = shell::window().viewport();
    let left = (x + 14.).min(width - 230.);
    let top = if y > height - 52. { y - 46. } else { y + 12. };
    rsx! {
        div { class: "playlist-drag-label", "aria-hidden": "true", style: "left:{left}px;top:{top}px",
            Glyph { name: "note" }
            span { "{label}" }
        }
    }
}

impl Drag {
    pub(in crate::desktop) fn cancel(mut self) -> bool {
        if self.press.take().is_none() {
            return false;
        }
        if self.marker.peek().is_some() {
            self.marker.set(None);
        }
        if self.pointer.peek().is_some() {
            self.pointer.set(None);
        }
        if self.sidebar_target.peek().is_some() {
            self.sidebar_target.set(None);
        }
        true
    }

    fn scroll(mut self, ui: Ui, direction: i8) {
        {
            let mut press = self.press.write();
            let Some(press) = press.as_mut() else { return };
            if press.scroll == direction {
                return;
            }
            press.scroll = direction;
        }
        if direction == 0 {
            return;
        }
        let window = shell::window();
        spawn(async move {
            let active = || {
                self.press
                    .peek()
                    .as_ref()
                    .is_some_and(|p| p.scroll == direction && p.current(&ui.player.peek()))
            };
            while active() {
                let Some([offset, max]) = window.scroll_metrics("juniper-content".into()).await
                else {
                    break;
                };
                if !active() || (direction > 0 && offset >= max) || (direction < 0 && offset <= 0.)
                {
                    break;
                }
                window.scroll_by("juniper-content", 0.0, f64::from(direction) * 10.0);
                tokio::time::sleep(Duration::from_millis(28)).await;
            }
        });
    }
}

pub(in crate::desktop) fn start(
    ui: Ui,
    index: usize,
    reorder: bool,
    tracks: Vec<Track>,
    event: &MouseEvent,
) {
    if event.trigger_button() != Some(MouseButton::Primary) || tracks.is_empty() {
        return;
    }
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    let player = ui.player.peek();
    if player.playlists.busy() {
        return;
    }
    // Outside editable playlists, only start a drag when at least one track can be added to a playlist.
    if !reorder && !tracks.iter().any(Track::in_catalog) {
        return;
    }
    let page = player.page.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    if reorder && page.is_none() {
        return;
    }
    let coords = event.client_coordinates();
    drag.cancel();
    drag.press.set(Some(Press {
        request: player.request,
        page,
        reorder_from: reorder.then_some(index),
        tracks,
        start_x: coords.x,
        start_y: coords.y,
        scroll: 0,
    }));
}

pub(in crate::desktop) fn over(ui: Ui, index: usize, event: MouseEvent) {
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    let point = event.client_coordinates();
    let reorder_from = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else { return };
        if !p.current(&ui.player.peek()) || !event.held_buttons().contains(MouseButton::Primary) {
            drop(press);
            drag.cancel();
            return;
        }
        event.stop_propagation();
        if drag.pointer.peek().is_none() && !p.moved_past_threshold(point.x, point.y) {
            return;
        }
        p.reorder_from
    };
    if drag.sidebar_target.peek().is_some() {
        drag.sidebar_target.set(None);
    }
    let marker = reorder_from.map(|from| (from, index));
    if *drag.marker.peek() != marker {
        drag.marker.set(marker);
    }
    let pointer = Some((point.x, point.y));
    if *drag.pointer.peek() != pointer {
        drag.pointer.set(pointer);
    }
    let direction = if reorder_from.is_some() {
        if point.y > shell::window().viewport()[1] - 34.0 {
            1
        } else if point.y < 115.0 {
            -1
        } else {
            0
        }
    } else {
        0
    };
    drag.scroll(ui, direction);
}

pub(in crate::desktop) fn release(ui: Ui, index: usize, event: MouseEvent) {
    if event.trigger_button() != Some(MouseButton::Primary) {
        return;
    }
    let Some(drag) = try_consume_context::<Drag>() else {
        return;
    };
    let point = event.client_coordinates();
    let (reorder_from, moved, current) = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else { return };
        (
            p.reorder_from,
            drag.pointer.peek().is_some() || p.moved_past_threshold(point.x, point.y),
            p.current(&ui.player.peek()),
        )
    };
    drag.cancel();
    if moved || !current {
        event.prevent_default();
        event.stop_propagation();
        if current
            && let Some(from) = reorder_from
            && from != index
        {
            ui.update(|p| p.move_playlist_song(from, index));
        }
    }
}

pub(in crate::desktop) fn over_sidebar_playlist(
    ui: Ui,
    playlist_id: &str,
    event: &MouseEvent,
) {
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    let point = event.client_coordinates();
    let can_drop = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else { return };
        if !p.current(&ui.player.peek()) || !event.held_buttons().contains(MouseButton::Primary) {
            drop(press);
            drag.cancel();
            return;
        }
        if drag.pointer.peek().is_none() && !p.moved_past_threshold(point.x, point.y) {
            return;
        }
        p.tracks.iter().any(Track::in_catalog)
    };
    event.stop_propagation();
    if let Some(press) = drag.press.write().as_mut() {
        press.scroll = 0;
    }
    if drag.marker.peek().is_some() {
        drag.marker.set(None);
    }
    let pointer = Some((point.x, point.y));
    if *drag.pointer.peek() != pointer {
        drag.pointer.set(pointer);
    }
    let target = can_drop.then(|| playlist_id.to_owned());
    if *drag.sidebar_target.peek() != target {
        drag.sidebar_target.set(target);
    }
}

pub(in crate::desktop) fn drop_on_sidebar_playlist(
    ui: Ui,
    target: Collection,
    event: &MouseEvent,
) -> bool {
    if event.trigger_button() != Some(MouseButton::Primary) {
        return false;
    }
    let Some(drag) = try_consume_context::<Drag>() else {
        return false;
    };
    let point = event.client_coordinates();
    let tracks = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else {
            return false;
        };
        let moved = drag.pointer.peek().is_some() || p.moved_past_threshold(point.x, point.y);
        if !moved || !p.current(&ui.player.peek()) {
            return false;
        }
        p.catalog_tracks()
    };
    drag.cancel();
    event.prevent_default();
    event.stop_propagation();
    if !tracks.is_empty() && target.can_edit {
        ui.update(|p| p.add_to_playlist(target, tracks));
        if let Some(selection) = try_consume_context::<crate::desktop::pages::TrackSelection>() {
            selection.clear();
        }
        return true;
    }
    false
}

pub(in crate::desktop) fn outside(ui: Ui, event: &MouseEvent, released: bool) {
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    if drag.press.peek().is_none() {
        return;
    }
    if released || !event.held_buttons().contains(MouseButton::Primary) {
        if drag.pointer.peek().is_some() {
            event.prevent_default();
        }
        drag.cancel();
    } else {
        let point = event.client_coordinates();
        let active = {
            let mut press = drag.press.write();
            let Some(p) = press.as_mut() else { return };
            if !p.current(&ui.player.peek()) {
                drop(press);
                drag.cancel();
                return;
            }
            p.scroll = 0;
            drag.pointer.peek().is_some() || p.moved_past_threshold(point.x, point.y)
        };
        if drag.marker.peek().is_some() {
            drag.marker.set(None);
        }
        if drag.sidebar_target.peek().is_some() {
            drag.sidebar_target.set(None);
        }
        if active {
            let pointer = Some((point.x, point.y));
            if *drag.pointer.peek() != pointer {
                drag.pointer.set(pointer);
            }
        }
    }
}
