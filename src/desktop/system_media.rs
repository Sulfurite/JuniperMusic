//! The player in Windows itself: System Media Transport Controls (the media flyout, the lock
//! screen, Bluetooth headsets and apps that read media sessions, such as FluentFlyout) and the
//! previous / play-pause / next buttons under the taskbar preview.
//!
//! Commands from both arrive on other threads or inside the window procedure, so they go
//! through one channel to the interface and reach the player through `Ui::transport`, like
//! the transport buttons. Media keys pressed while the window has focus take the same path:
//! Windows may also hand them to the media session, and the two copies of one press are
//! merged here.
//!
//! Everything platform-specific lives in `platform`; elsewhere the hooks do nothing.

use super::player::Player;
use crate::{
    model::{Playback, Repeat, WaveMode},
};
use std::time::{Duration, Instant};

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaCommand {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    /// A position in milliseconds.
    Seek(u64),
    /// Juniper Music was launched again: the open window came forward instead.
    Reopened,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// A media key pressed while the window has focus.
    Keyboard,
    /// The system media session: flyouts, headsets and media keys routed by Windows.
    System,
    /// A button under the taskbar preview.
    Taskbar,
}

/// Runs `command` the way the matching in-app control or media key does.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn apply(player: &mut Player, command: MediaCommand) {
    match command {
        MediaCommand::Toggle => player.toggle(),
        MediaCommand::Play => {
            if !player.playback_running() {
                player.toggle();
            }
        }
        MediaCommand::Pause => {
            if player.playback_running() {
                player.toggle();
            }
        }
        MediaCommand::Next => player.next(false),
        MediaCommand::Previous => player.previous(),
        MediaCommand::Stop => player.stop(),
        MediaCommand::Seek(position) => {
            if player.settings.queue.current.is_some() && player.radio.is_none() && player.duration() > 0 {
                player.seek_to(position);
            }
        }
        MediaCommand::Reopened => player.notice(crate::i18n::t("Juniper Music уже открыт")),
    }
}

/// Merges the two copies of one media key press: the one the focused window receives and
/// the one Windows routes to the media session.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct Debounce {
    last: Option<(u8, Source, Instant)>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Debounce {
    const WINDOW: Duration = Duration::from_millis(600);

    fn accept(&mut self, command: MediaCommand, source: Source, at: Instant) -> bool {
        let kind = match command {
            MediaCommand::Toggle | MediaCommand::Play | MediaCommand::Pause => 0,
            MediaCommand::Next => 1,
            MediaCommand::Previous => 2,
            MediaCommand::Stop => 3,
            MediaCommand::Seek(_) | MediaCommand::Reopened => return true,
        };
        let keys = |source| matches!(source, Source::Keyboard | Source::System);
        if let Some((last, previous, time)) = self.last
            && last == kind
            && previous != source
            && keys(previous)
            && keys(source)
            && at.saturating_duration_since(time) < Self::WINDOW
        {
            return false;
        }
        self.last = Some((kind, source, at));
        true
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Closed,
    Stopped,
    Playing,
    Paused,
}

/// What Windows shows about the player, apart from the position.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq)]
struct NowPlaying {
    id: String,
    title: String,
    artist: String,
    album: String,
    /// An `https` artwork URL.
    art: Option<String>,
    art_template: Option<String>,
    duration: u64,
    status: Status,
    can_previous: bool,
    can_toggle: bool,
    can_next: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl NowPlaying {
    /// The same state the transport buttons in the window show.
    fn changed(player: &Player, shown: Option<&Self>) -> Option<Self> {
        let available = player.playable();
        // A station on air replaces the song, as in the title bar.
        let station = player.radio.as_ref().map(crate::radio::Station::as_track);
        let radio = station.is_some();
        let track = station.as_ref().or(player.settings.queue.current.as_ref());
        let current = track.is_some() && !radio;
        let next = (!radio && !player.settings.queue.upcoming.is_empty())
            || (current
                && (player.settings.repeat == Repeat::All
                    || player.settings.extensions.wave_mode != WaveMode::Off));
        let status = match (track, player.state.status) {
            (None, _) => Status::Closed,
            (Some(_), Playback::Playing | Playback::Buffering) => Status::Playing,
            (Some(_), Playback::Paused) => Status::Paused,
            (Some(_), _) => Status::Stopped,
        };
        let duration = player.duration();
        let can_previous = available && current;
        let can_toggle = available && (current || next || radio);
        let can_next = available && next;
        let template = track.and_then(|track| track.art.as_deref());
        // Most updates advance only the clock. Compare borrowed metadata before allocating
        // strings and parsing artwork URLs for Windows.
        if shown.is_some_and(|old| {
            old.status == status && old.duration == duration && old.can_previous == can_previous
                && old.can_toggle == can_toggle && old.can_next == can_next
                && old.art_template.as_deref() == template
                && old.id == track.map_or("", |t| t.id.as_str())
                && old.title == track.map_or("", |t| t.title.as_str())
                && old.artist == track.map_or("", |t| t.artist.as_str())
                && old.album == track.map_or("", |t| t.album.as_str())
        }) {
            return None;
        }
        Some(Self {
            id: track.map(|track| track.id.clone()).unwrap_or_default(),
            title: track.map(|track| track.title.clone()).unwrap_or_default(),
            artist: track.map(|track| track.artist.clone()).unwrap_or_default(),
            album: track.map(|track| track.album.clone()).unwrap_or_default(),
            art_template: template.map(str::to_owned),
            art: template
                .and_then(|template| crate::catalog::artwork_url(template, 600))
                .filter(|url| url.scheme() == "https")
                .map(String::from),
            duration,
            status,
            can_previous,
            can_toggle,
            can_next,
        })
    }
}

/// Decides when the position shown by Windows needs an update: on a new track or state, on a
/// seek, and every few seconds while playing, never every frame.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct Timeline {
    sent: Option<(Instant, u64, bool, u64)>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Timeline {
    const REFRESH: Duration = Duration::from_secs(5);
    /// Larger drifts from the expected position are seeks.
    const JUMP: u64 = 1500;

    fn reset(&mut self) {
        self.sent = None;
    }

    fn due(&mut self, now: Instant, position: u64, playing: bool, duration: u64) -> bool {
        let due = match self.sent {
            None => true,
            Some((time, sent, was_playing, length)) => {
                let elapsed = now.saturating_duration_since(time);
                let expected = if was_playing {
                    sent.saturating_add(elapsed.as_millis() as u64).min(duration)
                } else {
                    sent
                };
                was_playing != playing
                    || length != duration
                    || position.abs_diff(expected) > Self::JUMP
                    || (playing && elapsed >= Self::REFRESH)
            }
        };
        if due {
            self.sent = Some((now, position, playing, duration));
        }
        due
    }
}

/// Glyphs of the taskbar buttons.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Glyph {
    Previous,
    Play,
    Pause,
    Next,
}

#[cfg_attr(not(windows), allow(dead_code))]
const PREVIOUS: u32 = 1;
#[cfg_attr(not(windows), allow(dead_code))]
const TOGGLE: u32 = 2;
#[cfg_attr(not(windows), allow(dead_code))]
const NEXT: u32 = 3;

/// Pure description of one taskbar thumbnail toolbar button.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ButtonSpec {
    id: u32,
    glyph: Glyph,
    tooltip: &'static str,
    enabled: bool,
}

/// Snapshot of everything the taskbar thumbnail buttons depend on, including the active
/// interface language so RU <-> EN switches immediately refresh button tooltips.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskbarState {
    playing: bool,
    can_previous: bool,
    can_toggle: bool,
    can_next: bool,
    language: crate::i18n::Language,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl TaskbarState {
    fn from_now_playing(now: &NowPlaying, language: crate::i18n::Language) -> Self {
        Self {
            playing: now.status == Status::Playing,
            can_previous: now.can_previous,
            can_toggle: now.can_toggle,
            can_next: now.can_next,
            language,
        }
    }

    fn specs(self) -> [ButtonSpec; 3] {
        [
            ButtonSpec {
                id: PREVIOUS,
                glyph: Glyph::Previous,
                tooltip: crate::i18n::t("Предыдущий"),
                enabled: self.can_previous,
            },
            if self.playing {
                ButtonSpec {
                    id: TOGGLE,
                    glyph: Glyph::Pause,
                    tooltip: crate::i18n::t("Пауза"),
                    enabled: self.can_toggle,
                }
            } else {
                ButtonSpec {
                    id: TOGGLE,
                    glyph: Glyph::Play,
                    tooltip: crate::i18n::t("Воспроизвести"),
                    enabled: self.can_toggle,
                }
            },
            ButtonSpec {
                id: NEXT,
                glyph: Glyph::Next,
                tooltip: crate::i18n::t("Следующий"),
                enabled: self.can_next,
            },
        ]
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn encode_taskbar_tooltip(text: &str) -> [u16; 260] {
    let mut tip = [0_u16; 260];
    let mut pos = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if pos + len > 259 {
            break;
        }
        let mut buf = [0_u16; 2];
        let encoded = ch.encode_utf16(&mut buf);
        tip[pos..pos + encoded.len()].copy_from_slice(encoded);
        pos += encoded.len();
    }
    tip
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Glyph {
    fn covers(self, x: f32, y: f32) -> bool {
        let triangle = |[ax, ay]: [f32; 2], [bx, by]: [f32; 2], [cx, cy]: [f32; 2]| {
            let edge = |[px, py]: [f32; 2], [qx, qy]: [f32; 2]| (qx - px) * (y - py) - (qy - py) * (x - px);
            let sides = [edge([ax, ay], [bx, by]), edge([bx, by], [cx, cy]), edge([cx, cy], [ax, ay])];
            sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
        };
        let bar = |left: f32, right: f32| (left..=right).contains(&x) && (0.2..=0.8).contains(&y);
        match self {
            Self::Play => triangle([0.3, 0.18], [0.3, 0.82], [0.84, 0.5]),
            Self::Pause => bar(0.25, 0.43) || bar(0.57, 0.75),
            Self::Next => {
                triangle([0.12, 0.24], [0.12, 0.76], [0.5, 0.5])
                    || triangle([0.5, 0.24], [0.5, 0.76], [0.88, 0.5])
            }
            Self::Previous => Self::Next.covers(1.0 - x, y),
        }
    }

    /// A white glyph on transparency, `size`×`size` pixels of `0xAARRGGBB` with straight
    /// alpha, top row first: the colour bitmap of an icon.
    fn pixels(self, size: u32) -> Vec<u32> {
        const SAMPLES: u32 = 4;
        if self == Self::Previous {
            // An exact mirror image, free of rounding at the edges.
            let mut pixels = Self::Next.pixels(size);
            pixels.chunks_mut(size as usize).for_each(<[u32]>::reverse);
            return pixels;
        }
        let scale = size as f32;
        let mut pixels = Vec::with_capacity((size * size) as usize);
        for row in 0..size {
            for column in 0..size {
                let mut covered = 0;
                for sy in 0..SAMPLES {
                    for sx in 0..SAMPLES {
                        let x = (column as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / scale;
                        let y = (row as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / scale;
                        covered += u32::from(self.covers(x, y));
                    }
                }
                let alpha = covered * 255 / (SAMPLES * SAMPLES);
                pixels.push(alpha << 24 | 0x00ff_ffff);
            }
        }
        pixels
    }
}

pub(super) use platform::{
    on_window_hidden, on_window_shown, set_app_id, update, use_system_media,
};

#[cfg(windows)]
mod platform {
    use super::{
        Debounce, Glyph, MediaCommand, NEXT, NowPlaying, PREVIOUS, Source, Status, TOGGLE,
        TaskbarState, Timeline, encode_taskbar_tooltip,
    };
    use crate::desktop::{Ui, player::Player, shell};
    use dioxus::prelude::*;
    use std::{
        cell::RefCell,
        sync::{
            Mutex,
            atomic::{AtomicU32, Ordering},
        },
        time::Instant,
    };
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
    use windows::{
        Foundation::{TimeSpan, TypedEventHandler, Uri},
        Media::{
            MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
            SystemMediaTransportControls, SystemMediaTransportControlsButton,
            SystemMediaTransportControlsButtonPressedEventArgs,
            SystemMediaTransportControlsTimelineProperties,
        },
        Storage::Streams::RandomAccessStreamReference,
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            Graphics::Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection,
                DIB_RGB_COLORS, DeleteObject,
            },
            System::{
                Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
                WinRT::ISystemMediaTransportControlsInterop,
            },
            UI::{
                Shell::{
                    DefSubclassProc, ITaskbarList3, RemoveWindowSubclass,
                    SetCurrentProcessExplicitAppUserModelID, SetWindowSubclass, TaskbarList,
                    THB_FLAGS, THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_ENABLED, THBN_CLICKED,
                    THUMBBUTTON,
                },
                WindowsAndMessaging::{
                    CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO,
                    IsWindowVisible, RegisterWindowMessageW, SM_CXSMICON, WM_COMMAND, WM_KEYDOWN,
                    WM_KEYUP, WM_NCDESTROY,
                },
            },
        },
        core::{HSTRING, w},
    };

    type Message = (MediaCommand, Source, Instant);

    /// Where commands go; replaced when the interface mounts.
    static SENDER: Mutex<Option<UnboundedSender<Message>>> = Mutex::new(None);
    /// The registered `TaskbarButtonCreated` message.
    static BUTTON_CREATED: AtomicU32 = AtomicU32::new(0);
    /// The message a second launch broadcasts (`crate::instance`).
    static REOPEN: AtomicU32 = AtomicU32::new(0);
    const SUBCLASS_ID: usize = 0x4a4d_5443;

    thread_local! {
        /// Lives on the window's thread; the window procedure only ever tries to borrow it.
        static BACKEND: RefCell<Option<Backend>> = const { RefCell::new(None) };
    }

    fn send(command: MediaCommand, source: Source) {
        if let Ok(sender) = SENDER.lock()
            && let Some(sender) = sender.as_ref()
        {
            let _ = sender.send((command, source, Instant::now()));
        }
    }

    /// Names the process before its first window, so the media session, the taskbar button
    /// and the taskbar entry carry one name.
    pub(in crate::desktop) fn set_app_id() {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
        // Without a Start-menu shortcut, Windows and FluentFlyout would show the raw ID;
        // this per-user key gives the media session its display name.
        let name: Vec<u16> = "Juniper Music".encode_utf16().chain([0]).collect();
        // SAFETY: static NUL-terminated strings and a live, NUL-terminated buffer whose byte
        // length is passed; this runs before any window exists.
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Classes\\AppUserModelId\\Juniper.Music"),
                w!("DisplayName"),
                REG_SZ.0,
                Some(name.as_ptr().cast()),
                (name.len() * 2) as u32,
            );
            let _ = SetCurrentProcessExplicitAppUserModelID(w!("Juniper.Music"));
        }
    }

    pub(in crate::desktop) fn use_system_media(ui: Ui) {
        let window = shell::use_window();
        let attach_window = window.clone();
        use_hook(move || {
            if let Some(hwnd) = attach_window.hwnd() {
                attach(HWND(hwnd as _));
            }
        });
        use_future(move || {
            let window = window.clone();
            async move {
                let (sender, mut receiver) = unbounded_channel::<Message>();
                if let Ok(mut slot) = SENDER.lock() {
                    *slot = Some(sender);
                }
                // A launch before the subclass was attached cannot have reached its procedure.
                if crate::instance::take_reopen() {
                    send(MediaCommand::Reopened, Source::System);
                }
                let mut debounce = Debounce::default();
                while let Some((command, source, at)) = receiver.recv().await {
                    if debounce.accept(command, source, at) {
                        if command == MediaCommand::Reopened {
                            window.show_and_focus();
                            crate::desktop::tray::update(&ui.player.peek(), false);
                        }
                        ui.transport(|player| super::apply(player, command));
                        update(&ui.player.peek());
                        crate::desktop::tray::update(&ui.player.peek(), window.is_hidden());
                    }
                }
            }
        });
    }

    /// Re-attaches or refreshes taskbar thumbnail buttons after the window returns from tray.
    pub(in crate::desktop) fn on_window_shown() {
        BACKEND.with(|backend| {
            if let Ok(mut backend) = backend.try_borrow_mut()
                && let Some(backend) = backend.as_mut()
            {
                backend.reattach_buttons();
            }
        });
    }

    /// Marks taskbar buttons as needing re-attachment after hiding the window to tray.
    pub(in crate::desktop) fn on_window_hidden() {
        BACKEND.with(|backend| {
            if let Ok(mut backend) = backend.try_borrow_mut()
                && let Some(backend) = backend.as_mut()
            {
                backend.buttons_added = false;
            }
        });
    }

    /// Shows the player's current state in Windows. Cheap when nothing changed.
    pub(in crate::desktop) fn update(player: &Player) {
        if crate::instance::take_reopen() {
            send(MediaCommand::Reopened, Source::System);
        }
        BACKEND.with(|backend| {
            if let Ok(mut backend) = backend.try_borrow_mut()
                && let Some(backend) = backend.as_mut()
            {
                backend.show(player);
            }
        });
    }

    struct Apartment;

    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: balances S_OK and S_FALSE on the window thread, after releasing COM objects.
            unsafe { CoUninitialize() };
        }
    }

    fn attach(hwnd: HWND) {
        crate::watchdog::register_window(hwnd.0 as isize);
        // SAFETY: COM is used on this thread from here on; an existing apartment is kept.
        let apartment = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok().then(|| Apartment);
        // SAFETY: a static NUL-terminated string.
        let created = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
        BUTTON_CREATED.store(created, Ordering::Relaxed);
        // SAFETY: a static NUL-terminated string.
        REOPEN.store(unsafe { RegisterWindowMessageW(crate::instance::REOPEN_MESSAGE) }, Ordering::Relaxed);
        let backend = Backend::new(hwnd, apartment);
        BACKEND.with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut() {
                *slot = Some(backend);
            }
        });
        // SAFETY: `hwnd` is the live main window of this thread; the procedure removes itself
        // on `WM_NCDESTROY`.
        if !unsafe { SetWindowSubclass(hwnd, Some(procedure), SUBCLASS_ID, 0) }.as_bool() {
            crate::journal::warn("media", "taskbar buttons and media keys unavailable: no window subclass");
        }
        // The taskbar button may already exist; otherwise `TaskbarButtonCreated` adds them.
        BACKEND.with(|backend| {
            if let Ok(mut backend) = backend.try_borrow_mut()
                && let Some(backend) = backend.as_mut()
            {
                backend.add_buttons();
            }
        });
    }

    fn media_key(key: usize) -> Option<MediaCommand> {
        // VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_MEDIA_PLAY_PAUSE.
        match key {
            0xB0 => Some(MediaCommand::Next),
            0xB1 => Some(MediaCommand::Previous),
            0xB2 => Some(MediaCommand::Stop),
            0xB3 => Some(MediaCommand::Toggle),
            _ => None,
        }
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_COMMAND && (wparam.0 >> 16) as u32 & 0xffff == THBN_CLICKED {
            let command = match wparam.0 as u32 & 0xffff {
                PREVIOUS => Some(MediaCommand::Previous),
                TOGGLE => Some(MediaCommand::Toggle),
                NEXT => Some(MediaCommand::Next),
                _ => None,
            };
            if let Some(command) = command {
                send(command, Source::Taskbar);
                return LRESULT(0);
            }
        }
        // Media keys skip winit's keyboard events, so `controls::shortcut` does not run them
        // a second time.
        if matches!(message, WM_KEYDOWN | WM_KEYUP)
            && let Some(command) = media_key(wparam.0)
        {
            let repeat = lparam.0 & (1 << 30) != 0;
            if message == WM_KEYDOWN && !repeat {
                send(command, Source::Keyboard);
            }
            return LRESULT(0);
        }
        let reopen = REOPEN.load(Ordering::Relaxed);
        if reopen != 0 && message == reopen {
            // Older versions broadcast without setting the event. Otherwise leave it
            // pending until our UI receiver exists, including during window creation.
            if wparam.0 == 0 || (SENDER.lock().is_ok_and(|s| s.is_some()) && crate::instance::take_reopen()) {
                send(MediaCommand::Reopened, Source::System);
            }
            return LRESULT(0);
        }
        let created = BUTTON_CREATED.load(Ordering::Relaxed);
        if created != 0 && message == created {
            BACKEND.with(|backend| {
                if let Ok(mut backend) = backend.try_borrow_mut()
                    && let Some(backend) = backend.as_mut()
                {
                    backend.buttons_added = false;
                    backend.add_buttons();
                }
            });
        }
        const WM_POWERBROADCAST: u32 = 0x0218;
        const PBT_APMSUSPEND: usize = 0x0004;
        const PBT_APMRESUMESUSPEND: usize = 0x0007;
        const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
        if message == WM_POWERBROADCAST {
            match wparam.0 {
                PBT_APMSUSPEND => crate::watchdog::notify_power_suspended(true),
                PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => {
                    crate::watchdog::notify_power_suspended(false);
                }
                _ => {}
            }
        }
        if message == WM_NCDESTROY {
            crate::watchdog::unregister_window();
            // SAFETY: removes this procedure from the window it was installed on.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(procedure), SUBCLASS_ID) };
            BACKEND.with(|backend| {
                if let Ok(mut backend) = backend.try_borrow_mut() {
                    backend.take();
                }
            });
        }
        // SAFETY: forwards the message to the next procedure in the chain.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    struct Controls {
        smtc: SystemMediaTransportControls,
        button: i64,
        seek: Option<i64>,
    }

    impl Controls {
        /// The media session of `hwnd`. `GetForWindow` binds it to the main window, like
        /// Chromium does, without a `MediaPlayer` and its unused playback pipeline.
        fn new(hwnd: HWND) -> windows::core::Result<Self> {
            let interop = windows::core::factory::<
                SystemMediaTransportControls,
                ISystemMediaTransportControlsInterop,
            >()?;
            // SAFETY: `hwnd` is this process's live top-level window.
            let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd) }?;
            smtc.SetIsEnabled(false)?;
            smtc.SetIsPlayEnabled(true)?;
            smtc.SetIsPauseEnabled(true)?;
            smtc.SetIsStopEnabled(true)?;
            smtc.SetIsNextEnabled(true)?;
            smtc.SetIsPreviousEnabled(true)?;
            smtc.DisplayUpdater()?.SetType(MediaPlaybackType::Music)?;
            let button = smtc.ButtonPressed(&TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(
                |_, args| {
                    let Some(args) = args.as_ref() else {
                        return Ok(());
                    };
                    let command = match args.Button()? {
                        SystemMediaTransportControlsButton::Play => MediaCommand::Play,
                        SystemMediaTransportControlsButton::Pause => MediaCommand::Pause,
                        SystemMediaTransportControlsButton::Stop => MediaCommand::Stop,
                        SystemMediaTransportControlsButton::Next => MediaCommand::Next,
                        SystemMediaTransportControlsButton::Previous => MediaCommand::Previous,
                        _ => return Ok(()),
                    };
                    send(command, Source::System);
                    Ok(())
                },
            ))?;
            let seek = smtc
                .PlaybackPositionChangeRequested(&TypedEventHandler::<
                    SystemMediaTransportControls,
                    PlaybackPositionChangeRequestedEventArgs,
                >::new(
                    |_, args| {
                        if let Some(args) = args.as_ref() {
                            let position = args.RequestedPlaybackPosition()?.Duration.max(0) as u64;
                            send(MediaCommand::Seek(position / 10_000), Source::System);
                        }
                        Ok(())
                    },
                ))
                .ok();
            Ok(Self { smtc, button, seek })
        }

        fn show(&self, now: &NowPlaying, previous: Option<&NowPlaying>) -> windows::core::Result<()> {
            let smtc = &self.smtc;
            if previous.is_none_or(|previous| previous.status != now.status) {
                smtc.SetIsEnabled(now.status != Status::Closed)?;
                smtc.SetPlaybackStatus(match now.status {
                    Status::Closed => MediaPlaybackStatus::Closed,
                    Status::Stopped => MediaPlaybackStatus::Stopped,
                    Status::Playing => MediaPlaybackStatus::Playing,
                    Status::Paused => MediaPlaybackStatus::Paused,
                })?;
            }
            if previous.is_none_or(|previous| {
                (previous.can_previous, previous.can_toggle, previous.can_next)
                    != (now.can_previous, now.can_toggle, now.can_next)
            }) {
                smtc.SetIsPreviousEnabled(now.can_previous)?;
                smtc.SetIsPlayEnabled(now.can_toggle)?;
                smtc.SetIsPauseEnabled(now.can_toggle)?;
                smtc.SetIsNextEnabled(now.can_next)?;
            }
            if previous.is_none_or(|previous| {
                (&previous.id, &previous.title, &previous.artist, &previous.album, &previous.art)
                    != (&now.id, &now.title, &now.artist, &now.album, &now.art)
            }) {
                let updater = smtc.DisplayUpdater()?;
                updater.ClearAll()?;
                updater.SetType(MediaPlaybackType::Music)?;
                let music = updater.MusicProperties()?;
                music.SetTitle(&HSTRING::from(now.title.as_str()))?;
                music.SetArtist(&HSTRING::from(now.artist.as_str()))?;
                music.SetAlbumArtist(&HSTRING::from(now.artist.as_str()))?;
                music.SetAlbumTitle(&HSTRING::from(now.album.as_str()))?;
                if let Some(art) = &now.art {
                    let uri = Uri::CreateUri(&HSTRING::from(art.as_str()))?;
                    updater.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
                }
                updater.Update()?;
            }
            Ok(())
        }

        fn timeline(&self, duration: u64, position: u64) -> windows::core::Result<()> {
            let span = |ms: u64| TimeSpan {
                Duration: i64::try_from(ms).unwrap_or(i64::MAX / 10_000) * 10_000,
            };
            let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
            timeline.SetStartTime(span(0))?;
            timeline.SetMinSeekTime(span(0))?;
            timeline.SetEndTime(span(duration))?;
            timeline.SetMaxSeekTime(span(duration))?;
            timeline.SetPosition(span(position.min(duration)))?;
            self.smtc.UpdateTimelineProperties(&timeline)
        }
    }

    impl Drop for Controls {
        fn drop(&mut self) {
            let _ = self.smtc.RemoveButtonPressed(self.button);
            if let Some(seek) = self.seek {
                let _ = self.smtc.RemovePlaybackPositionChangeRequested(seek);
            }
            let _ = self.smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
            let _ = self.smtc.SetIsEnabled(false);
        }
    }

    struct OwnedIcon(HICON);

    impl Drop for OwnedIcon {
        fn drop(&mut self) {
            // SAFETY: only created from our CreateIconIndirect, never from a shared icon.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }

    struct Icons<T = OwnedIcon> {
        previous: T,
        play: T,
        pause: T,
        next: T,
    }

    impl<T> Icons<T> {
        fn build(mut make: impl FnMut(Glyph) -> Option<T>) -> Option<Self> {
            // Each successful allocation is owned immediately, even if a later one fails.
            Some(Self {
                previous: make(Glyph::Previous)?,
                play: make(Glyph::Play)?,
                pause: make(Glyph::Pause)?,
                next: make(Glyph::Next)?,
            })
        }
    }

    impl Icons {
        fn new() -> Option<Self> {
            // SAFETY: a plain metric query.
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
            Self::build(|glyph| icon(glyph, size).map(OwnedIcon))
        }
    }

    #[test]
    fn partial_taskbar_icon_failure_releases_earlier_allocations() {
        let handle = std::rc::Rc::new(());
        let icons = Icons::build(|glyph| (!matches!(glyph, Glyph::Next)).then(|| handle.clone()));
        assert!(icons.is_none());
        assert_eq!(std::rc::Rc::strong_count(&handle), 1);
    }

    /// A 32-bit icon from `glyph`, drawn in code.
    fn icon(glyph: Glyph, size: u32) -> Option<HICON> {
        let pixels = glyph.pixels(size);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                // Negative: rows top to bottom.
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` describes a `size`×`size` 32-bit DIB; `bits` receives its memory.
        let color = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        if bits.is_null() {
            // SAFETY: `color` was just created and is not used elsewhere.
            let _ = unsafe { DeleteObject(color.into()) };
            return None;
        }
        // SAFETY: the DIB holds exactly `size * size` 32-bit pixels.
        unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len()) };
        // An all-zero AND mask; the colour bitmap's alpha does the masking.
        let stride = size.div_ceil(16) as usize * 2;
        let zeros = vec![0_u8; stride * size as usize];
        // SAFETY: `zeros` holds `size` WORD-aligned rows of `size` bits.
        let mask = unsafe { CreateBitmap(size as i32, size as i32, 1, 1, Some(zeros.as_ptr().cast())) };
        let icon = (!mask.is_invalid()).then(|| {
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            // SAFETY: both bitmaps are valid; the icon copies them.
            unsafe { CreateIconIndirect(&info) }.ok()
        });
        // SAFETY: the bitmaps are no longer needed once the icon exists.
        unsafe {
            let _ = DeleteObject(color.into());
            if !mask.is_invalid() {
                let _ = DeleteObject(mask.into());
            }
        }
        icon.flatten()
    }

    struct Backend {
        hwnd: HWND,
        controls: Option<Controls>,
        taskbar: Option<ITaskbarList3>,
        icons: Option<Icons>,
        buttons_added: bool,
        shown: Option<NowPlaying>,
        last_taskbar: Option<TaskbarState>,
        timeline: Timeline,
        // Keep this last so the controls and taskbar release their interfaces first.
        _apartment: Option<Apartment>,
    }

    impl Backend {
        fn new(hwnd: HWND, apartment: Option<Apartment>) -> Self {
            let controls = Controls::new(hwnd)
                .inspect_err(|error| crate::journal::warn("media", format!("system media controls unavailable: {error}")))
                .ok();
            // SAFETY: COM is initialised on this thread in `attach`.
            let taskbar = unsafe { CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) }
                .and_then(|taskbar| {
                    // SAFETY: initialises the object just created.
                    unsafe { taskbar.HrInit() }.map(|()| taskbar)
                })
                .inspect_err(|error| crate::journal::warn("media", format!("taskbar buttons unavailable: {error}")))
                .ok();
            Self {
                hwnd,
                controls,
                taskbar,
                icons: Icons::new(),
                buttons_added: false,
                shown: None,
                last_taskbar: None,
                timeline: Timeline::default(),
                _apartment: apartment,
            }
        }

        fn current_taskbar_state(&self) -> TaskbarState {
            let now = self.shown.clone().unwrap_or_default();
            TaskbarState::from_now_playing(&now, crate::i18n::current())
        }

        fn buttons(&self, state: TaskbarState) -> Option<[THUMBBUTTON; 3]> {
            let icons = self.icons.as_ref()?;
            let specs = state.specs();
            let to_thumb = |spec: super::ButtonSpec| {
                let hicon = match spec.glyph {
                    Glyph::Previous => icons.previous.0,
                    Glyph::Play => icons.play.0,
                    Glyph::Pause => icons.pause.0,
                    Glyph::Next => icons.next.0,
                };
                THUMBBUTTON {
                    dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    iId: spec.id,
                    hIcon: hicon,
                    szTip: encode_taskbar_tooltip(spec.tooltip),
                    dwFlags: if spec.enabled { THBF_ENABLED } else { THBF_DISABLED },
                    ..Default::default()
                }
            };
            Some([to_thumb(specs[0]), to_thumb(specs[1]), to_thumb(specs[2])])
        }

        /// Adds the buttons once the taskbar button exists; after Explorer restarts or the
        /// window returns from tray it is created again and they are added again.
        fn add_buttons(&mut self) {
            // SAFETY: checks whether our live window currently has a visible taskbar entry.
            if !unsafe { IsWindowVisible(self.hwnd).as_bool() } {
                return;
            }
            let state = self.current_taskbar_state();
            let (Some(taskbar), Some(buttons)) = (self.taskbar.as_ref(), self.buttons(state))
            else {
                return;
            };
            if self.buttons_added {
                return;
            }
            // SAFETY: `hwnd` is the live window that owns the taskbar button.
            let added = unsafe { taskbar.ThumbBarAddButtons(self.hwnd, &buttons) }
                // The buttons survive while the taskbar button does; only refresh them then.
                .or_else(|_| unsafe { taskbar.ThumbBarUpdateButtons(self.hwnd, &buttons) });
            self.buttons_added = added.is_ok();
            if self.buttons_added {
                self.last_taskbar = Some(state);
            }
        }

        fn reattach_buttons(&mut self) {
            self.buttons_added = false;
            self.add_buttons();
        }

        fn update_buttons(&mut self, state: TaskbarState) {
            if !self.buttons_added {
                self.add_buttons();
                return;
            }
            // SAFETY: avoid failing COM calls while hidden in the tray; `on_window_shown` will
            // re-attach with the latest state when restored.
            if !unsafe { IsWindowVisible(self.hwnd).as_bool() } {
                self.buttons_added = false;
                return;
            }
            if let (Some(taskbar), Some(buttons)) = (self.taskbar.as_ref(), self.buttons(state)) {
                // SAFETY: as in `add_buttons`.
                if unsafe { taskbar.ThumbBarUpdateButtons(self.hwnd, &buttons) }.is_ok() {
                    self.last_taskbar = Some(state);
                } else {
                    self.buttons_added = false;
                    self.add_buttons();
                }
            }
        }

        fn show(&mut self, player: &Player) {
            let position = player.position();
            if let Some(now) = NowPlaying::changed(player, self.shown.as_ref()) {
                if let Some(controls) = &self.controls
                    && let Err(error) = controls.show(&now, self.shown.as_ref())
                {
                    crate::journal::warn("media", format!("system media update failed: {error}"));
                }
                if self.shown.as_ref().is_none_or(|shown| shown.id != now.id) {
                    self.timeline.reset();
                }
                self.shown = Some(now);
            }
            let desired = self.current_taskbar_state();
            if self.last_taskbar != Some(desired) || !self.buttons_added {
                self.update_buttons(desired);
            }
            let Some(shown) = &self.shown else { return };
            if shown.status != Status::Closed
                && self.timeline.due(Instant::now(), position, shown.status == Status::Playing, shown.duration)
                && let Some(controls) = &self.controls
            {
                let _ = controls.timeline(shown.duration, position);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::desktop::{Ui, player::Player};

    pub(in crate::desktop) fn set_app_id() {}

    pub(in crate::desktop) fn use_system_media(_ui: Ui) {}

    pub(in crate::desktop) fn update(_player: &Player) {}

    pub(in crate::desktop) fn on_window_shown() {}

    pub(in crate::desktop) fn on_window_hidden() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_the_two_copies_of_one_media_key_press() {
        let start = Instant::now();
        let mut debounce = Debounce::default();
        assert!(debounce.accept(MediaCommand::Toggle, Source::Keyboard, start));
        // Windows routes the same press to the session as Pause.
        assert!(!debounce.accept(MediaCommand::Pause, Source::System, start + Duration::from_millis(80)));
        // A later press goes through.
        assert!(debounce.accept(MediaCommand::Play, Source::System, start + Duration::from_secs(2)));
        // Taskbar clicks and repeated presses from one source are deliberate.
        assert!(debounce.accept(MediaCommand::Toggle, Source::Taskbar, start + Duration::from_millis(2050)));
        assert!(debounce.accept(MediaCommand::Next, Source::Keyboard, start + Duration::from_secs(3)));
        assert!(debounce.accept(MediaCommand::Next, Source::Keyboard, start + Duration::from_millis(3100)));
        assert!(!debounce.accept(MediaCommand::Next, Source::System, start + Duration::from_millis(3200)));
        assert!(debounce.accept(MediaCommand::Previous, Source::System, start + Duration::from_millis(3300)));
        assert!(debounce.accept(MediaCommand::Seek(5), Source::System, start + Duration::from_millis(3301)));
    }

    #[test]
    fn updates_the_timeline_on_changes_and_seeks_only() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        assert!(timeline.due(start, 0, true, 200_000));
        assert!(!timeline.due(start + Duration::from_secs(1), 1_000, true, 200_000));
        assert!(!timeline.due(start + Duration::from_secs(2), 2_100, true, 200_000));
        // A seek.
        assert!(timeline.due(start + Duration::from_secs(3), 90_000, true, 200_000));
        // Every few seconds while playing.
        assert!(!timeline.due(start + Duration::from_secs(4), 91_000, true, 200_000));
        assert!(timeline.due(start + Duration::from_secs(8), 95_000, true, 200_000));
        // Pausing, then holding still.
        assert!(timeline.due(start + Duration::from_secs(9), 96_000, false, 200_000));
        assert!(!timeline.due(start + Duration::from_secs(30), 96_000, false, 200_000));
        timeline.reset();
        assert!(timeline.due(start + Duration::from_secs(31), 0, false, 180_000));
    }

    #[test]
    fn draws_taskbar_glyphs_in_white_with_soft_edges() {
        for glyph in [Glyph::Previous, Glyph::Play, Glyph::Pause, Glyph::Next] {
            let pixels = glyph.pixels(16);
            assert_eq!(pixels.len(), 256);
            assert!(pixels.iter().all(|pixel| pixel & 0x00ff_ffff == 0x00ff_ffff));
            let opaque = pixels.iter().filter(|pixel| *pixel >> 24 == 255).count();
            let partial = pixels.iter().filter(|pixel| matches!(*pixel >> 24, 1..=254)).count();
            assert!(opaque > 12, "{glyph:?}");
            assert!(partial > 0, "{glyph:?}");
            // Corners stay clear.
            assert_eq!(pixels[0] >> 24, 0);
            assert_eq!(pixels[255] >> 24, 0);
        }
        let next = Glyph::Next.pixels(20);
        let previous = Glyph::Previous.pixels(20);
        for row in 0..20 {
            for column in 0..20 {
                assert_eq!(next[row * 20 + column], previous[row * 20 + 19 - column]);
            }
        }
    }

    #[test]
    fn taskbar_buttons_sync_tooltips_with_language_and_playback_transitions() {
        use crate::{
            engine::Connection,
            i18n::{Language, tests::with as with_language},
            model::{Settings, Track},
        };

        let mut settings = Settings::default();
        settings.queue.start(Track {
            id: "100".into(),
            store: "us".into(),
            title: "Track One".into(),
            artist: "Artist".into(),
            duration: 180_000,
            ..Track::default()
        });
        settings.queue.upcoming.push(Track {
            id: "101".into(),
            store: "us".into(),
            title: "Track Two".into(),
            artist: "Artist".into(),
            duration: 200_000,
            ..Track::default()
        });
        let mut player = Player::from_settings(settings, Default::default(), None);

        // Disconnected: all buttons disabled, Play glyph shown.
        let disconnected = NowPlaying::changed(&player, None).expect("initial state");
        let state_off = TaskbarState::from_now_playing(&disconnected, Language::Russian);
        assert!(!state_off.playing);
        assert!(!state_off.can_previous && !state_off.can_toggle && !state_off.can_next);
        assert_eq!(
            state_off.specs().map(|s| (s.glyph, s.tooltip, s.enabled)),
            [
                (Glyph::Previous, "Предыдущий", false),
                (Glyph::Play, "Воспроизвести", false),
                (Glyph::Next, "Следующий", false),
            ]
        );

        // Connected and playing: Pause glyph + Russian tooltips + all buttons enabled.
        player.connection = Connection::Ready {
            store: Some("us".into()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };
        player.state.status = Playback::Playing;
        let playing = NowPlaying::changed(&player, Some(&disconnected)).expect("playing state");
        let state_ru = TaskbarState::from_now_playing(&playing, Language::Russian);
        assert_eq!(
            state_ru.specs().map(|s| (s.glyph, s.tooltip, s.enabled)),
            [
                (Glyph::Previous, "Предыдущий", true),
                (Glyph::Pause, "Пауза", true),
                (Glyph::Next, "Следующий", true),
            ]
        );

        // Switching interface language produces a distinct TaskbarState even when NowPlaying is unchanged.
        assert!(NowPlaying::changed(&player, Some(&playing)).is_none());
        with_language(Language::English, || {
            let state_en = TaskbarState::from_now_playing(&playing, crate::i18n::current());
            assert_ne!(state_en, state_ru);
            assert_eq!(
                state_en.specs().map(|s| (s.glyph, s.tooltip, s.enabled)),
                [
                    (Glyph::Previous, "Previous", true),
                    (Glyph::Pause, "Pause", true),
                    (Glyph::Next, "Next", true),
                ]
            );
        });

        // Paused with empty upcoming queue: Next disables, toggle switches back to Play.
        player.settings.queue.upcoming.clear();
        player.state.status = Playback::Paused;
        let paused = NowPlaying::changed(&player, Some(&playing)).expect("paused state");
        with_language(Language::English, || {
            let state_paused = TaskbarState::from_now_playing(&paused, crate::i18n::current());
            assert_eq!(
                state_paused.specs().map(|s| (s.glyph, s.tooltip, s.enabled)),
                [
                    (Glyph::Previous, "Previous", true),
                    (Glyph::Play, "Play", true),
                    (Glyph::Next, "Next", false),
                ]
            );
        });

        // Tooltip UTF-16 encoder stays NUL-terminated and valid.
        let encoded = encode_taskbar_tooltip("Пауза");
        let end = encoded.iter().position(|&c| c == 0).unwrap();
        assert_eq!(String::from_utf16(&encoded[..end]).unwrap(), "Пауза");
    }
}
