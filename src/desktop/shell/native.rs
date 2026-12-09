use super::{ElementRect, WindowEvent};
use crate::model::{APP_NAME, Settings, Theme};
use blitz_dom::{
    BaseDocument,
};
use blitz_shell::{
    BlitzApplication, BlitzShellEvent, View, WindowConfig, create_default_event_loop,
};
use dioxus::{
    document::{self, NoOpDocument},
    native::{DioxusDocument, DioxusNativeEvent, DioxusNativeWindowRenderer, DocumentConfig},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{MouseButton, WindowEvent as NativeEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    keyboard::{Key as WinitKey, KeyCode, NamedKey, PhysicalKey},
    window::{
        Fullscreen, Icon, ResizeDirection, Theme as WinitTheme, WindowAttributes, WindowId,
        WindowLevel,
    },
};

mod head;
mod input;
mod render;
mod window;

use self::{head::*, input::*};
pub(in crate::desktop) use self::{render::*, window::*};
// Named, so they win over the same names in `dioxus::prelude::*`.
pub(in crate::desktop) use self::render::launch;
pub(in crate::desktop) use self::input::{bind_hotkeys, capture_keys};
use self::window::Action;

/// Wheel notches ease over this long, like Chrome and Edge on Windows; touchpads scroll at once.
const WHEEL_EASE: Duration = Duration::from_millis(150);
/// How long the pointer must rest after a scroll before what lies under it gets `:hover`.
const HOVER_AFTER_SCROLL: Duration = Duration::from_millis(60);
/// Chrome and Edge on Windows scroll 100 CSS pixels per notch at the default three lines.
const PIXELS_PER_LINE: f64 = 100.0 / 3.0;

/// A document without a window, for tests of whole components.
#[cfg(test)]
pub(in crate::desktop) mod headless;

#[cfg(test)]
mod tests;
