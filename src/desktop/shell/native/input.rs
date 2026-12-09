//! Input: wheel scrolling, focus moves, resize edges and keyboard shortcuts.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Scroll {
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) started: Instant,
}

/// A wheel scroll eased over a few frames. Notches that arrive meanwhile add to it.
#[derive(Clone, Copy, Debug)]
pub(super) struct WheelScroll {
    /// Where the wheel turned; the scroll bubbles from here like Blitz's own. `None` is the viewport.
    pub(super) node: Option<usize>,
    /// CSS pixels, in `BaseDocument::scroll_node_by`'s sign (positive moves towards the start).
    pub(super) distance: [f64; 2],
    pub(super) applied: [f64; 2],
    pub(super) started: Instant,
}

impl WheelScroll {
    pub(super) fn position(&self, now: Instant) -> [f64; 2] {
        let progress = (now.saturating_duration_since(self.started).as_secs_f64()
            / WHEEL_EASE.as_secs_f64())
        .min(1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        self.distance.map(|distance| distance * eased)
    }

    pub(super) fn remaining(&self) -> [f64; 2] {
        [self.distance[0] - self.applied[0], self.distance[1] - self.applied[1]]
    }

    pub(super) fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= WHEEL_EASE
    }

    /// Scrolls to where the curve is at `now`.
    pub(super) fn step(&mut self, doc: &mut BaseDocument, now: Instant) -> bool {
        let position = self.position(now);
        let delta = [position[0] - self.applied[0], position[1] - self.applied[1]];
        self.applied = position;
        scroll_target(doc, self.node, delta)
    }
}

/// Scrolls the wheel's target, bubbling to its scrolling ancestors and then the viewport.
pub(super) fn scroll_target(doc: &mut BaseDocument, node: Option<usize>, [x, y]: [f64; 2]) -> bool {
    if x == 0.0 && y == 0.0 || !x.is_finite() || !y.is_finite() {
        return false;
    }
    match node.filter(|&node| doc.get_node(node).is_some()) {
        Some(node) => doc.scroll_node_by_has_changed(node, x, y),
        None => doc.scroll_viewport_by_has_changed(x, y),
    }
}

/// The CSS pixels a wheel event scrolls by, in Blitz's sign, and whether they come from the
/// notches of a wheel and should ease. Windows reports every wheel, touchpads included, in
/// lines: whole ones per notch, fractions from precision touchpads and free-spinning wheels.
/// `lines` is the system's lines (`[horizontal, vertical]`) per notch, `None` for a page.
pub(super) fn wheel_pixels(
    delta: winit::event::MouseScrollDelta,
    scale: f64,
    shift: bool,
    page: [f64; 2],
    lines: [Option<f64>; 2],
) -> ([f64; 2], bool) {
    use winit::event::MouseScrollDelta::{LineDelta, PixelDelta};
    let (pixels, notched) = match delta {
        LineDelta(x, y) => {
            let delta = [f64::from(x), f64::from(y)];
            let mut pixels = [0.0; 2];
            for axis in 0..2 {
                pixels[axis] = delta[axis] * lines[axis].map_or(page[axis], |lines| lines * PIXELS_PER_LINE);
            }
            (pixels, delta.iter().all(|delta| delta.fract() == 0.0))
        }
        PixelDelta(position) => ([position.x / scale, position.y / scale], false),
    };
    // Shift turns a vertical wheel sideways, as in Windows apps and browsers.
    let pixels = if shift && pixels[0] == 0.0 { [pixels[1], 0.0] } else { pixels };
    (pixels.map(|pixels| if pixels.is_finite() { pixels } else { 0.0 }), notched)
}

/// The system's wheel lines per notch, `[horizontal, vertical]`; `None` scrolls a page.
#[cfg(windows)]
pub(super) fn wheel_lines() -> [Option<f64>; 2] {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut core::ffi::c_void, ini: u32) -> i32;
    }
    const SPI_GETWHEELSCROLLLINES: u32 = 0x0068;
    const SPI_GETWHEELSCROLLCHARS: u32 = 0x006C;
    const WHEEL_PAGESCROLL: u32 = u32::MAX;
    let read = |action| {
        let mut value = 3_u32;
        // SAFETY: both actions write a single UINT to `value`.
        let read = unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) } != 0;
        match value {
            _ if !read => Some(3.0),
            WHEEL_PAGESCROLL => None,
            lines => Some(f64::from(lines)),
        }
    };
    [read(SPI_GETWHEELSCROLLCHARS), read(SPI_GETWHEELSCROLLLINES)]
}

#[cfg(not(windows))]
pub(super) fn wheel_lines() -> [Option<f64>; 2] {
    [Some(3.0); 2]
}

/// Applies a wheel event to `target`: pixels at once, notches eased together with the rest of
/// an unfinished one. Returns whether anything scrolled now.
pub(super) fn wheel(
    state: &mut Option<WheelScroll>,
    doc: &mut BaseDocument,
    target: Option<usize>,
    pixels: [f64; 2],
    eased: bool,
    now: Instant,
) -> bool {
    if !eased {
        return scroll_target(doc, target, pixels);
    }
    let mut changed = false;
    let mut distance = pixels;
    if let Some(mut old) = state.take() {
        changed |= old.step(doc, now);
        let remaining = old.remaining();
        if old.node == target {
            // The rest of a scroll the same way adds up; turning the wheel back drops it.
            for axis in 0..2 {
                if remaining[axis] * pixels[axis] >= 0.0 {
                    distance[axis] += remaining[axis];
                }
            }
        } else {
            changed |= scroll_target(doc, old.node, remaining);
        }
    }
    *state = Some(WheelScroll {
        node: target,
        distance,
        applied: [0.0; 2],
        started: now,
    });
    changed
}

/// Where a wheel at `(x, y)` scrolls: the hovered node, or what lies under the pointer when
/// nothing is hovered yet.
pub(super) fn wheel_target(doc: &BaseDocument, (x, y): (f32, f32)) -> Option<usize> {
    doc.get_hover_node_id().or_else(|| {
        let scroll = doc.viewport_scroll();
        let zoom = doc.viewport().zoom();
        doc.hit(x + scroll.x as f32 / zoom, y + scroll.y as f32 / zoom)
            .map(|hit| hit.node_id)
    })
}

pub(super) fn resize_edge((x, y): (f32, f32), [width, height]: [f32; 2]) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    const BORDER: f32 = 5.0;
    if x < 0.0 || y < 0.0 || x >= width || y >= height {
        return None;
    }
    match (
        x < BORDER,
        y < BORDER,
        x >= width - BORDER,
        y >= height - BORDER,
    ) {
        (true, true, _, _) => Some(NorthWest),
        (_, true, true, _) => Some(NorthEast),
        (true, _, _, true) => Some(SouthWest),
        (_, _, true, true) => Some(SouthEast),
        (true, _, _, _) => Some(West),
        (_, true, _, _) => Some(North),
        (_, _, true, _) => Some(East),
        (_, _, _, true) => Some(South),
        _ => None,
    }
}

pub(super) fn center_target(doc: &BaseDocument, container: &str, target: &str) -> Option<(usize, f64, f64)> {
    let id = doc.get_element_by_id(container)?;
    let node = doc.get_node(id)?;
    let container = rect_by_id(doc, container)?;
    let target = rect_by_id(doc, target)?;
    let from = node.scroll_offset.y;
    let to = from + (target.y + target.height / 2.0) - (container.y + container.height / 2.0);
    Some((
        id,
        from,
        to.clamp(0.0, node.final_layout.scroll_height().into()),
    ))
}

/// Applies the focus and selection actions; `returned` is the focus `TakeFocus` replaced.
pub(super) fn move_focus(doc: &mut BaseDocument, action: &Action, returned: &mut Option<(usize, u64)>) {
    match action {
        Action::Focus(id) | Action::TakeFocus(id) => {
            if matches!(action, Action::TakeFocus(_)) {
                *returned = doc.get_focussed_node_id()
                    .and_then(|id| doc.get_node(id).map(|node| (id, node.instance)));
            }
            if let Some(node) = doc.get_element_by_id(id) {
                doc.set_focus_to(node);
            }
        }
        Action::ReturnFocus => {
            let node = returned.take().filter(|(id, instance)| {
                doc.get_node(*id)
                    .is_some_and(|node| node.instance == *instance && node.flags.is_in_document())
            });
            match node {
                Some((id, _)) => {
                    doc.set_focus_to(id);
                }
                None => doc.clear_focus(),
            }
        }
        Action::Reveal { list, start } => reveal(doc, list, *start),
        _ => {}
    }
}

pub(super) fn reveal(doc: &mut BaseDocument, list: &str, start: bool) {
    const MARGIN: f64 = 8.0;
    let Some(id) = doc.get_element_by_id(list) else {
        return;
    };
    let selected = doc.query_selector(&format!("#{list} [aria-selected=\"true\"]")).ok().flatten();
    let scroll = if start {
        doc.get_node(id).map_or(0.0, |node| -node.scroll_offset.y)
    } else if let Some((list, row)) = rect_of(doc, id).zip(selected.and_then(|row| rect_of(doc, row))) {
        let above = row.y - MARGIN - list.y;
        let below = row.y + row.height + MARGIN - list.y - list.height;
        if above < 0.0 { above } else { below.max(0.0) }
    } else {
        0.0
    };
    scroll_node(doc, id, 0.0, scroll);
}

pub(super) fn scroll_node(doc: &mut BaseDocument, id: usize, x: f64, y: f64) {
    if !x.is_finite() || !y.is_finite() {
        return;
    }
    if let Some(node) = doc.get_node(id) {
        let x = x.clamp(
            -node.scroll_offset.x,
            (f64::from(node.final_layout.scroll_width()) - node.scroll_offset.x).max(0.0),
        );
        let y = y.clamp(
            -node.scroll_offset.y,
            (f64::from(node.final_layout.scroll_height()) - node.scroll_offset.y).max(0.0),
        );
        doc.scroll_node_by(id, -x, -y);
    }
}

pub(super) fn shortcut(
    key: &WinitKey,
    physical_key: PhysicalKey,
    mods: winit::keyboard::ModifiersState,
    text_input: bool,
    control: bool,
) -> Option<WindowEvent> {
    let ctrl = mods.control_key();
    let shift = mods.shift_key();
    let alt = mods.alt_key();
    let meta = mods.super_key();
    let key = match key {
        WinitKey::Named(NamedKey::BrowserBack) => Key::BrowserBack,
        WinitKey::Named(NamedKey::BrowserForward) => Key::BrowserForward,
        WinitKey::Named(NamedKey::MediaPlayPause) => Key::MediaPlayPause,
        WinitKey::Named(NamedKey::MediaTrackNext) => Key::MediaTrackNext,
        WinitKey::Named(NamedKey::MediaTrackPrevious) => Key::MediaTrackPrevious,
        WinitKey::Named(NamedKey::MediaStop) => Key::MediaStop,
        WinitKey::Named(NamedKey::ArrowLeft)
            if (ctrl ^ alt) && !shift && !meta && (!text_input || alt) =>
        {
            Key::ArrowLeft
        }
        WinitKey::Named(NamedKey::ArrowRight)
            if (ctrl ^ alt) && !shift && !meta && (!text_input || alt) =>
        {
            Key::ArrowRight
        }
        WinitKey::Named(NamedKey::ArrowUp) if ctrl && !alt && !shift && !meta && !text_input => {
            Key::ArrowUp
        }
        WinitKey::Named(NamedKey::ArrowDown) if ctrl && !alt && !shift && !meta && !text_input => {
            Key::ArrowDown
        }
        WinitKey::Named(NamedKey::Space) if !text_input && !control && mods.is_empty() => {
            Key::Character(" ".into())
        }
        WinitKey::Character(value)
            if !text_input && !control && mods.is_empty() && value.as_str() == " " =>
        {
            Key::Character(" ".into())
        }
        WinitKey::Character(value) if ctrl && !alt && !meta => {
            let value = if value.is_ascii() {
                value.to_ascii_lowercase()
            } else {
                match physical_key {
                    PhysicalKey::Code(KeyCode::KeyF) => "f",
                    PhysicalKey::Code(KeyCode::KeyK) => "k",
                    PhysicalKey::Code(KeyCode::KeyL) => "l",
                    PhysicalKey::Code(KeyCode::KeyM) => "m",
                    PhysicalKey::Code(KeyCode::Comma) => ",",
                    PhysicalKey::Code(KeyCode::Period) => ".",
                    _ => return None,
                }
                .into()
            };
            if (shift && !matches!(value.as_str(), "m" | "f"))
                || (!shift && !matches!(value.as_str(), "." | "," | "f" | "k" | "l"))
            {
                return None;
            }
            Key::Character(value)
        }
        WinitKey::Named(NamedKey::Escape) if mods.is_empty() && !text_input => Key::Escape,
        WinitKey::Named(NamedKey::F9) if mods.is_empty() => Key::F9,
        _ => return None,
    };
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::CONTROL, ctrl);
    modifiers.set(Modifiers::SHIFT, shift);
    modifiers.set(Modifiers::ALT, alt);
    modifiers.set(Modifiers::META, meta);
    Some(WindowEvent::Shortcut { key, modifiers })
}
