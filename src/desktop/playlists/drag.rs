//! Blitz sends mouse events to the row under the pointer throughout a drag.
use super::*;
use crate::desktop::shell;
use dioxus::html::{
    input_data::MouseButton,
    point_interaction::{InteractionLocation, PointerInteraction},
};
use std::sync::Arc;

struct Press {
    request: u64,
    page: Arc<Page>,
    from: usize,
    y: f64,
    scroll: i8,
}

impl Press {
    fn current(&self, player: &Player) -> bool {
        self.request == player.request
            && player
                .page
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|page| Arc::ptr_eq(page, &self.page))
    }
}

#[derive(Clone, Copy)]
pub(in crate::desktop) struct Drag {
    press: CopyValue<Option<Press>>,
    // Track pointer motion separately so only the floating label follows every move.
    pointer: Signal<Option<(f64, f64)>>,
    marker: Signal<Option<(usize, usize)>>,
}

pub(in crate::desktop) fn provide() -> Drag {
    use_context_provider(|| Drag {
        press: CopyValue::new(None),
        pointer: Signal::new(None),
        marker: Signal::new(None),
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

#[component]
pub(in crate::desktop) fn DragLabel() -> Element {
    let drag = use_context::<Drag>();
    let Some((x, y)) = (drag.pointer)() else {
        return rsx! {};
    };
    let press = drag.press.peek();
    let Some(track) = press
        .as_ref()
        .and_then(|p| p.page.groups.first()?.tracks.get(p.from))
    else {
        return rsx! {};
    };
    let [width, height] = shell::window().viewport();
    let left = (x + 14.).min(width - 230.);
    let top = if y > height - 52. { y - 46. } else { y + 12. };
    rsx! {
        div { class: "playlist-drag-label", "aria-hidden": "true", style: "left:{left}px;top:{top}px",
            Glyph { name: "note" }
            span { "{track.title}" }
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

pub(in crate::desktop) fn start(ui: Ui, index: usize, event: &MouseEvent) {
    if event.trigger_button() != Some(MouseButton::Primary) {
        return;
    }
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    let player = ui.player.peek();
    if player.playlists.busy() {
        return;
    }
    let Some(Ok(page)) = &player.page else { return };
    drag.cancel();
    drag.press.set(Some(Press {
        request: player.request,
        page: page.clone(),
        from: index,
        y: event.client_coordinates().y,
        scroll: 0,
    }));
}

pub(in crate::desktop) fn over(ui: Ui, index: usize, event: MouseEvent) {
    let Some(mut drag) = try_consume_context::<Drag>() else {
        return;
    };
    let point = event.client_coordinates();
    let from = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else { return };
        if !p.current(&ui.player.peek()) || !event.held_buttons().contains(MouseButton::Primary) {
            drop(press);
            drag.cancel();
            return;
        }
        event.stop_propagation();
        if drag.pointer.peek().is_none() && (p.y - point.y).abs() < 4.0 {
            return;
        }
        p.from
    };
    let marker = Some((from, index));
    if *drag.marker.peek() != marker {
        drag.marker.set(marker);
    }
    let pointer = Some((point.x, point.y));
    if *drag.pointer.peek() != pointer {
        drag.pointer.set(pointer);
    }
    let direction = if point.y > shell::window().viewport()[1] - 34.0 {
        1
    } else if point.y < 115.0 {
        -1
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
    let (from, moved, current) = {
        let press = drag.press.peek();
        let Some(p) = press.as_ref() else { return };
        (
            p.from,
            drag.pointer.peek().is_some() || (p.y - event.client_coordinates().y).abs() >= 4.,
            p.current(&ui.player.peek()),
        )
    };
    drag.cancel();
    if moved || !current {
        event.prevent_default();
        event.stop_propagation();
        if current && from != index {
            ui.update(|p| p.move_playlist_song(from, index));
        }
    }
}

pub(in crate::desktop) fn outside(event: &MouseEvent, released: bool) {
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
        if let Some(press) = drag.press.write().as_mut() {
            press.scroll = 0;
        }
        if drag.marker.peek().is_some() {
            drag.marker.set(None);
        }
        if drag.pointer.peek().is_some() {
            drag.pointer.set(None);
        }
    }
}
