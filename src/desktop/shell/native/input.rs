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

/// A menu, route change or zoom may leave :hover on a different scroller.
/// Hit-test the current layout, even when the pointer hasn't moved.
pub(super) fn wheel_target(doc: &BaseDocument, (x, y): (f32, f32)) -> Option<usize> {
    let scroll = doc.viewport_scroll();
    let zoom = doc.viewport().zoom();
    doc.hit(x + scroll.x as f32 / zoom, y + scroll.y as f32 / zoom)
        .map(|hit| hit.node_id)
        .or_else(|| doc.get_hover_node_id())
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

/// The hotkeys the window passes on to the app; `None` until the settings bind them.
static BOUND: std::sync::RwLock<Option<Vec<crate::model::Hotkey>>> = std::sync::RwLock::new(None);
/// Set while the settings wait for a new hotkey: every key goes to the app.
static CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The hotkeys in use, from the settings.
pub(in crate::desktop) fn bind_hotkeys(hotkeys: Vec<crate::model::Hotkey>) {
    let mut bound = BOUND.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if bound.as_ref() != Some(&hotkeys) {
        *bound = Some(hotkeys);
    }
}

/// Sends every key to the app while the settings wait for a new hotkey.
pub(in crate::desktop) fn capture_keys(on: bool) {
    CAPTURE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn shortcut(
    key: &WinitKey,
    physical_key: PhysicalKey,
    mods: winit::keyboard::ModifiersState,
    text_input: bool,
    control: bool,
) -> Option<WindowEvent> {
    let bound = BOUND.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    let defaults;
    let bound = match bound.as_ref() {
        Some(bound) => bound.as_slice(),
        None => {
            defaults = super::super::super::hotkeys::default_bound();
            defaults.as_slice()
        }
    };
    let capture = CAPTURE.load(std::sync::atomic::Ordering::Relaxed);
    shortcut_in(bound, capture, key, physical_key, mods, text_input, control)
}

/// Turns a key press into a window shortcut when it is a fixed key (media keys, Escape) or a
/// bound hotkey that does not take a key away from a text field or a focused control.
pub(super) fn shortcut_in(
    bound: &[crate::model::Hotkey],
    capture: bool,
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
    let fixed = match key {
        WinitKey::Named(NamedKey::BrowserBack) => Some(Key::BrowserBack),
        WinitKey::Named(NamedKey::BrowserForward) => Some(Key::BrowserForward),
        WinitKey::Named(NamedKey::MediaPlayPause) => Some(Key::MediaPlayPause),
        WinitKey::Named(NamedKey::MediaTrackNext) => Some(Key::MediaTrackNext),
        WinitKey::Named(NamedKey::MediaTrackPrevious) => Some(Key::MediaTrackPrevious),
        WinitKey::Named(NamedKey::MediaStop) => Some(Key::MediaStop),
        WinitKey::Named(NamedKey::Escape) if mods.is_empty() && (capture || !text_input) => Some(Key::Escape),
        WinitKey::Named(NamedKey::F9) if mods.is_empty() => Some(Key::F9),
        WinitKey::Character(letter) if mods.is_empty() && !text_input && !capture
            && letter.eq_ignore_ascii_case("q") => Some(Key::Character("q".into())),
        _ => None,
    };
    let key = match fixed {
        Some(key) => key,
        None if meta => return None,
        None => {
            let key = app_key(key, physical_key, ctrl || alt)?;
            let hotkey = crate::model::Hotkey {
                key: super::super::super::hotkeys::key_name(&key)?,
                ctrl,
                alt,
                shift,
            };
            // Ctrl+F opens search unless bound to another action.
            let search_alias = ctrl && !alt && !shift && hotkey.key == "f";
            let modifier_keys = matches!(
                key,
                Key::Control | Key::Shift | Key::Alt | Key::AltGraph | Key::Meta | Key::Super
            );
            if capture {
                if modifier_keys {
                    return None;
                }
            } else if !(bound.contains(&hotkey) || search_alias)
                || (text_input && !passes_text_input(&hotkey))
                || (control && hotkey.key == "Space")
            {
                return None;
            }
            key
        }
    };
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::CONTROL, ctrl);
    modifiers.set(Modifiers::SHIFT, shift);
    modifiers.set(Modifiers::ALT, alt);
    modifiers.set(Modifiers::META, meta);
    Some(WindowEvent::Shortcut { key, modifiers })
}

/// Whether a hotkey may act while a text field has focus: it needs Ctrl or Alt and must not be
/// one the field edits with (select all, clipboard, undo, moving by words, deleting words).
fn passes_text_input(hotkey: &crate::model::Hotkey) -> bool {
    let function = hotkey.key.len() > 1 && hotkey.key.starts_with('F') && hotkey.key[1..].parse::<u8>().is_ok();
    if function {
        return true;
    }
    if !(hotkey.ctrl || hotkey.alt) {
        return false;
    }
    let editing_letter = matches!(hotkey.key.as_str(), "a" | "c" | "v" | "x" | "z" | "y");
    let caret_key = matches!(
        hotkey.key.as_str(),
        "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End" | "Backspace" | "Delete"
    );
    !(hotkey.ctrl && !hotkey.alt && (editing_letter || caret_key))
}

/// The key as the app names it. With Ctrl or Alt held, a character key is named by its place
/// on a US keyboard, so a hotkey works in any layout (Ctrl+F is Ctrl+А in Russian).
fn app_key(key: &WinitKey, physical_key: PhysicalKey, modified: bool) -> Option<Key> {
    Some(match key {
        WinitKey::Named(NamedKey::Space) => Key::Character(" ".into()),
        WinitKey::Named(NamedKey::ArrowLeft) => Key::ArrowLeft,
        WinitKey::Named(NamedKey::ArrowRight) => Key::ArrowRight,
        WinitKey::Named(NamedKey::ArrowUp) => Key::ArrowUp,
        WinitKey::Named(NamedKey::ArrowDown) => Key::ArrowDown,
        WinitKey::Named(NamedKey::Home) => Key::Home,
        WinitKey::Named(NamedKey::End) => Key::End,
        WinitKey::Named(NamedKey::PageUp) => Key::PageUp,
        WinitKey::Named(NamedKey::PageDown) => Key::PageDown,
        WinitKey::Named(NamedKey::Insert) => Key::Insert,
        WinitKey::Named(NamedKey::Delete) => Key::Delete,
        WinitKey::Named(NamedKey::Backspace) => Key::Backspace,
        WinitKey::Named(NamedKey::Enter) => Key::Enter,
        WinitKey::Named(NamedKey::Tab) => Key::Tab,
        WinitKey::Named(NamedKey::Escape) => Key::Escape,
        WinitKey::Named(NamedKey::Control) => Key::Control,
        WinitKey::Named(NamedKey::Shift) => Key::Shift,
        WinitKey::Named(NamedKey::Alt) => Key::Alt,
        WinitKey::Named(NamedKey::AltGraph) => Key::AltGraph,
        WinitKey::Named(NamedKey::Super) => Key::Super,
        WinitKey::Named(named) => function_key(*named)?,
        WinitKey::Character(value) if value.as_str() == " " => Key::Character(" ".into()),
        WinitKey::Character(value) => match (modified, us_key(physical_key)) {
            (true, Some(latin)) => Key::Character(latin.into()),
            _ => Key::Character(value.to_lowercase()),
        },
        _ => return None,
    })
}

fn function_key(key: NamedKey) -> Option<Key> {
    Some(match key {
        NamedKey::F1 => Key::F1,
        NamedKey::F2 => Key::F2,
        NamedKey::F3 => Key::F3,
        NamedKey::F4 => Key::F4,
        NamedKey::F5 => Key::F5,
        NamedKey::F6 => Key::F6,
        NamedKey::F7 => Key::F7,
        NamedKey::F8 => Key::F8,
        NamedKey::F9 => Key::F9,
        NamedKey::F10 => Key::F10,
        NamedKey::F11 => Key::F11,
        NamedKey::F12 => Key::F12,
        _ => return None,
    })
}

/// The character a key prints on a US keyboard.
fn us_key(physical_key: PhysicalKey) -> Option<&'static str> {
    let PhysicalKey::Code(code) = physical_key else { return None };
    Some(match code {
        KeyCode::KeyA => "a",
        KeyCode::KeyB => "b",
        KeyCode::KeyC => "c",
        KeyCode::KeyD => "d",
        KeyCode::KeyE => "e",
        KeyCode::KeyF => "f",
        KeyCode::KeyG => "g",
        KeyCode::KeyH => "h",
        KeyCode::KeyI => "i",
        KeyCode::KeyJ => "j",
        KeyCode::KeyK => "k",
        KeyCode::KeyL => "l",
        KeyCode::KeyM => "m",
        KeyCode::KeyN => "n",
        KeyCode::KeyO => "o",
        KeyCode::KeyP => "p",
        KeyCode::KeyQ => "q",
        KeyCode::KeyR => "r",
        KeyCode::KeyS => "s",
        KeyCode::KeyT => "t",
        KeyCode::KeyU => "u",
        KeyCode::KeyV => "v",
        KeyCode::KeyW => "w",
        KeyCode::KeyX => "x",
        KeyCode::KeyY => "y",
        KeyCode::KeyZ => "z",
        KeyCode::Digit0 => "0",
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::Comma => ",",
        KeyCode::Period => ".",
        KeyCode::Slash => "/",
        KeyCode::Semicolon => ";",
        KeyCode::Quote => "'",
        KeyCode::BracketLeft => "[",
        KeyCode::BracketRight => "]",
        KeyCode::Minus => "-",
        KeyCode::Equal => "=",
        KeyCode::Backquote => "`",
        KeyCode::Backslash => "\\",
        _ => return None,
    })
}
