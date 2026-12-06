use crate::{BaseDocument, DocumentMutator};
use blitz_traits::events::{BlitzMouseButtonEvent, DomEvent, DomEventData, EventState, MouseEventButton, UiEvent};
use std::collections::VecDeque;

pub trait EventHandler {
    fn handle_event(
        &mut self,
        chain: &[usize],
        event: &mut DomEvent,
        mutr: &mut DocumentMutator<'_>,
        event_state: &mut EventState,
    );
}

pub struct NoopEventHandler;
impl EventHandler for NoopEventHandler {
    fn handle_event(
        &mut self,
        _chain: &[usize],
        _event: &mut DomEvent,
        _mutr: &mut DocumentMutator<'_>,
        _event_state: &mut EventState,
    ) {
        // Do nothing
    }
}

pub struct EventDriver<'doc, Handler: EventHandler> {
    mutr: DocumentMutator<'doc>,
    handler: Handler,
}

impl<'doc, Handler: EventHandler> EventDriver<'doc, Handler> {
    fn doc_mut(&mut self) -> &mut BaseDocument {
        self.mutr.doc
    }

    fn doc(&self) -> &BaseDocument {
        &*self.mutr.doc
    }

    pub fn new(mutr: DocumentMutator<'doc>, handler: Handler) -> Self {
        EventDriver { mutr, handler }
    }

    pub fn handle_ui_event(&mut self, event: UiEvent) {
        let viewport_scroll = self.doc().viewport_scroll();
        let zoom = self.doc().viewport.zoom();

        let focussed_node_id = self.doc().focus_node_id;

        // The overlay scrollbar takes the pointer before the page does.
        match &event {
            UiEvent::MouseDown(event) if event.button == MouseEventButton::Main => {
                let x = event.x + viewport_scroll.x as f32 / zoom;
                let y = event.y + viewport_scroll.y as f32 / zoom;
                if self.doc_mut().start_scroll_drag(x, y) {
                    return;
                }
            }
            UiEvent::MouseMove(event) if self.doc().scroll_drag.is_some() => {
                let y = event.y + viewport_scroll.y as f32 / zoom;
                self.doc_mut().drag_scroll(y);
                return;
            }
            UiEvent::MouseUp(_) if self.doc_mut().scroll_drag.take().is_some() => return,
            _ => {}
        }

        if let UiEvent::MouseMove(pointer) | UiEvent::MouseDown(pointer) | UiEvent::MouseUp(pointer) = &event {
            let x = pointer.x + viewport_scroll.x as f32 / zoom;
            let y = pointer.y + viewport_scroll.y as f32 / zoom;
            self.doc_mut().set_hover_to(x, y);
        }
        let hover_node_id = self.doc().hover_node_id;

        // Update document input state (hover, focus, active, etc)
        match &event {
            UiEvent::MouseDown(event) => {
                self.doc_mut().active_node();
                if event.button == MouseEventButton::Main {
                    let pressed = hover_node_id.map(|id| self.doc().non_anon_ancestor_if_anon(id));
                    self.doc_mut().set_mousedown_node_id(pressed);
                }
            }
            UiEvent::MouseUp(_) => {
                self.doc_mut().unactive_node();
            }
            _ => {}
        };

        let target = match event {
            UiEvent::MouseMove(_) => hover_node_id,
            UiEvent::MouseUp(_) => hover_node_id,
            UiEvent::MouseDown(_) => hover_node_id,
            UiEvent::KeyUp(_) => focussed_node_id,
            UiEvent::KeyDown(_) => focussed_node_id,
            UiEvent::Ime(_) => focussed_node_id,
        };

        let data = match event {
            UiEvent::MouseMove(data) => DomEventData::MouseMove(BlitzMouseButtonEvent {
                x: data.x + viewport_scroll.x as f32 / zoom,
                y: data.y + viewport_scroll.y as f32 / zoom,
                ..data
            }),
            UiEvent::MouseUp(data) => DomEventData::MouseUp(BlitzMouseButtonEvent {
                x: data.x + viewport_scroll.x as f32 / zoom,
                y: data.y + viewport_scroll.y as f32 / zoom,
                ..data
            }),
            UiEvent::MouseDown(data) => DomEventData::MouseDown(BlitzMouseButtonEvent {
                x: data.x + viewport_scroll.x as f32 / zoom,
                y: data.y + viewport_scroll.y as f32 / zoom,
                ..data
            }),
            UiEvent::KeyUp(data) => DomEventData::KeyUp(data),
            UiEvent::KeyDown(data) => DomEventData::KeyDown(data),
            UiEvent::Ime(data) => DomEventData::Ime(data),
        };

        let target = target.unwrap_or_else(|| self.doc().root_element().id);
        let dom_event = DomEvent::new(target, data);

        self.handle_dom_event(dom_event);
    }

    pub fn handle_dom_event(&mut self, event: DomEvent) {
        let mut queue = VecDeque::with_capacity(4);
        queue.push_back(event);

        while let Some(mut event) = queue.pop_front() {
            let chain = if event.bubbles {
                self.doc().node_chain(event.target)
            } else {
                vec![event.target]
            };

            let mut event_state = EventState::default();
            self.handler
                .handle_event(&chain, &mut event, &mut self.mutr, &mut event_state);

            if !event_state.is_cancelled() {
                self.doc_mut()
                    .handle_dom_event(&mut event, |new_evt| queue.push_back(new_evt));
            }
        }
    }
}
