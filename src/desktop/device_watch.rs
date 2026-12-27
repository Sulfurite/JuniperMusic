//! Auto-pause when the active Windows audio output device disconnects.
//!
//! Uses a dedicated MTA thread hosting a Win32 COM `IMMNotificationClient` registered on
//! `IMMDeviceEnumerator`. COM callbacks only copy the event data onto a channel and return
//! immediately (never invoking COM methods synchronously inside the notification callback),
//! avoiding Core Audio deadlocks. The pure-Rust [`DeviceDisconnectTracker`] state machine decides
//! whether a sequence of OS notifications represents a real output disconnect versus plugging in
//! headphones or manually switching between active outputs.

use super::player::Player;
use std::time::{Duration, Instant};

/// Normalized state of an MMDevice audio endpoint.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceState {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
}

impl DeviceState {
    pub(crate) fn is_active(self) -> bool {
        self == Self::Active
    }
}

/// Pure state machine that distinguishes genuine active output disconnects from benign device
/// switches (such as plugging in headphones while speakers remain active) and debounces bursts
/// of overlapping Windows Core Audio callbacks.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct DeviceDisconnectTracker {
    /// Currently tracked default render endpoint ID.
    current_default: Option<String>,
    /// Previous default that was still active when Windows switched defaults; if it becomes
    /// unplugged/removed shortly afterwards, Windows merely reordered the two notifications.
    recent_previous: Option<(String, Instant)>,
    /// Timestamp of the last emitted disconnect pause, used to debounce multi-callback bursts.
    last_triggered: Option<Instant>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl DeviceDisconnectTracker {
    /// Window during which a newly replaced default going inactive/removed still counts as a
    /// disconnect of the device the user was listening on (covers Bluetooth / USB ordering).
    pub(crate) const HANDOFF_WINDOW: Duration = Duration::from_millis(1_500);
    /// Minimum spacing between disconnect triggers so overlapping `eConsole` / `eMultimedia` /
    /// `OnDeviceStateChanged` / `OnDeviceRemoved` notifications only pause once.
    pub(crate) const DEBOUNCE_WINDOW: Duration = Duration::from_millis(1_500);

    pub(crate) fn new(initial_default: Option<String>) -> Self {
        Self {
            current_default: initial_default.filter(|id| !id.is_empty()),
            recent_previous: None,
            last_triggered: None,
        }
    }

    fn same_id(a: &str, b: &str) -> bool {
        a.eq_ignore_ascii_case(b)
    }

    fn matches_current(&self, id: &str) -> bool {
        self.current_default
            .as_deref()
            .is_some_and(|current| Self::same_id(current, id))
    }

    fn matches_recent_previous(&self, id: &str, now: Instant) -> bool {
        self.recent_previous.as_ref().is_some_and(|(prev, at)| {
            Self::same_id(prev, id) && now.saturating_duration_since(*at) <= Self::HANDOFF_WINDOW
        })
    }

    fn trigger(&mut self, now: Instant) -> bool {
        if self
            .last_triggered
            .is_some_and(|last| now.saturating_duration_since(last) < Self::DEBOUNCE_WINDOW)
        {
            return false;
        }
        self.last_triggered = Some(now);
        true
    }

    /// Handles `IMMNotificationClient::OnDeviceRemoved`.
    pub(crate) fn on_device_removed(&mut self, id: &str, now: Instant) -> bool {
        if id.is_empty() {
            return false;
        }
        if self.matches_current(id) {
            self.current_default = None;
            self.recent_previous = None;
            return self.trigger(now);
        }
        if self.matches_recent_previous(id, now) {
            self.recent_previous = None;
            return self.trigger(now);
        }
        false
    }

    /// Handles `IMMNotificationClient::OnDeviceStateChanged`.
    pub(crate) fn on_device_state_changed(
        &mut self,
        id: &str,
        new_state: DeviceState,
        now: Instant,
    ) -> bool {
        if id.is_empty() || new_state.is_active() {
            return false;
        }
        if self.matches_current(id) {
            self.current_default = None;
            self.recent_previous = None;
            return self.trigger(now);
        }
        if self.matches_recent_previous(id, now) {
            self.recent_previous = None;
            return self.trigger(now);
        }
        false
    }

    /// Handles `IMMNotificationClient::OnDefaultDeviceChanged` for `eRender` (`eConsole` /
    /// `eMultimedia`).
    ///
    /// `previous_still_active` reports whether the previously tracked default endpoint is still
    /// present and in `DEVICE_STATE_ACTIVE` according to `IMMDeviceEnumerator::GetDevice`.
    pub(crate) fn on_default_device_changed(
        &mut self,
        new_default: Option<&str>,
        previous_still_active: bool,
        now: Instant,
    ) -> bool {
        let new_default = new_default.filter(|id| !id.is_empty());

        // Ignore duplicate notifications for the same default (e.g. `eConsole` then `eMultimedia`).
        if match (self.current_default.as_deref(), new_default) {
            (Some(curr), Some(next)) => Self::same_id(curr, next),
            (None, None) => true,
            _ => false,
        } {
            return false;
        }

        let previous = self.current_default.take();
        self.current_default = new_default.map(str::to_owned);

        let Some(prev_id) = previous else {
            return false;
        };

        // No default render device left at all, or the previous default already went away.
        if self.current_default.is_none() || !previous_still_active {
            self.recent_previous = None;
            return self.trigger(now);
        }

        // Previous device is still active (e.g. user plugged in headphones or switched output).
        // Remember it briefly in case Windows delivers its unplug/removal callback right after.
        self.recent_previous = Some((prev_id, now));
        false
    }

    pub(crate) fn current_default(&self) -> Option<&str> {
        self.current_default.as_deref()
    }
}

/// Pauses playback and shows a localized toast when auto-pause on disconnect is enabled and
/// playback is currently running. Returns whether playback was paused.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn apply_disconnect(player: &mut Player) -> bool {
    if !player.settings.pause_on_device_disconnect
        || !player.playable()
        || !player.playback_running()
    {
        return false;
    }
    player.toggle();
    player.notice(crate::i18n::t(
        "Воспроизведение приостановлено: аудиоустройство отключено",
    ));
    true
}

pub(super) use platform::{shutdown, use_device_watch};

#[cfg(windows)]
mod platform {
    use super::{DeviceDisconnectTracker, DeviceState, apply_disconnect};
    use crate::desktop::{Ui, shell, system_media, tray};
    use dioxus::prelude::*;
    use std::{
        ffi::c_void,
        sync::{
            Mutex,
            atomic::{AtomicU32, Ordering, fence},
            mpsc,
        },
        thread,
        time::Instant,
    };
    use tokio::sync::mpsc::unbounded_channel;
    use windows::{
        Win32::{
            Foundation::{E_NOINTERFACE, E_POINTER, PROPERTYKEY, S_OK},
            Media::Audio::{
                DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
                DEVICE_STATE_NOTPRESENT, DEVICE_STATE_UNPLUGGED, EDataFlow, ERole, IMMDevice,
                IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Vtbl,
                MMDeviceEnumerator, eConsole, eMultimedia, eRender,
            },
            System::Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
        },
        core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR},
    };

    enum RawEvent {
        StateChanged {
            id: String,
            state: DeviceState,
        },
        Removed {
            id: String,
        },
        DefaultRenderChanged {
            id: Option<String>,
        },
        Shutdown,
    }

    static CONTROL: Mutex<Option<mpsc::Sender<RawEvent>>> = Mutex::new(None);

    struct ComGuard;

    impl Drop for ComGuard {
        fn drop(&mut self) {
            // SAFETY: balances the matching successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }

    fn read_pcwstr(ptr: PCWSTR) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Windows guarantees callback `PCWSTR` arguments are valid NUL-terminated UTF-16
        // for the duration of the callback.
        unsafe { ptr.to_string() }.ok().filter(|s| !s.is_empty())
    }

    fn map_device_state(state: DEVICE_STATE) -> DeviceState {
        if state == DEVICE_STATE_ACTIVE {
            DeviceState::Active
        } else if state == DEVICE_STATE_DISABLED {
            DeviceState::Disabled
        } else if state == DEVICE_STATE_NOTPRESENT {
            DeviceState::NotPresent
        } else if state == DEVICE_STATE_UNPLUGGED {
            DeviceState::Unplugged
        } else {
            DeviceState::NotPresent
        }
    }

    /// Manual COM object implementing `IUnknown` + `IMMNotificationClient` without extra crate
    /// dependencies. All callbacks are non-blocking and only push `RawEvent` to the watcher thread.
    #[repr(C)]
    struct EndpointClient {
        vtbl: *const IMMNotificationClient_Vtbl,
        refs: AtomicU32,
        tx: mpsc::Sender<RawEvent>,
    }

    impl EndpointClient {
        const VTBL: IMMNotificationClient_Vtbl = IMMNotificationClient_Vtbl {
            base__: IUnknown_Vtbl {
                QueryInterface: Self::query_interface,
                AddRef: Self::add_ref,
                Release: Self::release,
            },
            OnDeviceStateChanged: Self::on_device_state_changed,
            OnDeviceAdded: Self::on_device_added,
            OnDeviceRemoved: Self::on_device_removed,
            OnDefaultDeviceChanged: Self::on_default_device_changed,
            OnPropertyValueChanged: Self::on_property_value_changed,
        };

        fn into_interface(tx: mpsc::Sender<RawEvent>) -> IMMNotificationClient {
            let boxed = Box::new(Self {
                vtbl: &Self::VTBL,
                refs: AtomicU32::new(1),
                tx,
            });
            // SAFETY: `boxed` begins with `vtbl: *const IMMNotificationClient_Vtbl`, has refcount
            // 1, and transfers that owning reference to `IMMNotificationClient` (which calls
            // `Release` on drop).
            unsafe { IMMNotificationClient::from_raw(Box::into_raw(boxed).cast()) }
        }

        unsafe extern "system" fn query_interface(
            this: *mut c_void,
            iid: *const GUID,
            interface: *mut *mut c_void,
        ) -> HRESULT {
            if interface.is_null() {
                return E_POINTER;
            }
            // SAFETY: `interface` was checked non-null.
            unsafe { *interface = core::ptr::null_mut() };
            if this.is_null() || iid.is_null() {
                return E_NOINTERFACE;
            }
            // SAFETY: `iid` is valid for the duration of the COM call.
            let iid = unsafe { *iid };
            if iid == IUnknown::IID || iid == IMMNotificationClient::IID {
                // SAFETY: `this` is a live `EndpointClient`.
                unsafe { Self::add_ref(this) };
                // SAFETY: `interface` was checked non-null.
                unsafe { *interface = this };
                return S_OK;
            }
            E_NOINTERFACE
        }

        unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
            // SAFETY: `this` is a live `EndpointClient`.
            let client = unsafe { &*(this as *const Self) };
            client.refs.fetch_add(1, Ordering::Relaxed) + 1
        }

        unsafe extern "system" fn release(this: *mut c_void) -> u32 {
            // SAFETY: `this` is a live `EndpointClient` with refcount >= 1.
            let remaining = {
                let client = unsafe { &*(this as *const Self) };
                client.refs.fetch_sub(1, Ordering::Release) - 1
            };
            if remaining == 0 {
                fence(Ordering::Acquire);
                // SAFETY: refcount reached 0 after acquire fence; reclaim original `Box`.
                unsafe { drop(Box::from_raw(this as *mut Self)) };
            }
            remaining
        }

        unsafe extern "system" fn on_device_state_changed(
            this: *mut c_void,
            pwstrdeviceid: PCWSTR,
            dwnewstate: DEVICE_STATE,
        ) -> HRESULT {
            if !this.is_null()
                && let Some(id) = read_pcwstr(pwstrdeviceid)
            {
                // SAFETY: `this` is a live `EndpointClient`.
                let client = unsafe { &*(this as *const Self) };
                let _ = client.tx.send(RawEvent::StateChanged {
                    id,
                    state: map_device_state(dwnewstate),
                });
            }
            S_OK
        }

        unsafe extern "system" fn on_device_added(
            _this: *mut c_void,
            _pwstrdeviceid: PCWSTR,
        ) -> HRESULT {
            S_OK
        }

        unsafe extern "system" fn on_device_removed(
            this: *mut c_void,
            pwstrdeviceid: PCWSTR,
        ) -> HRESULT {
            if !this.is_null()
                && let Some(id) = read_pcwstr(pwstrdeviceid)
            {
                // SAFETY: `this` is a live `EndpointClient`.
                let client = unsafe { &*(this as *const Self) };
                let _ = client.tx.send(RawEvent::Removed { id });
            }
            S_OK
        }

        unsafe extern "system" fn on_default_device_changed(
            this: *mut c_void,
            flow: EDataFlow,
            role: ERole,
            pwstrdefaultdeviceid: PCWSTR,
        ) -> HRESULT {
            if !this.is_null() && flow == eRender && (role == eConsole || role == eMultimedia) {
                // SAFETY: `this` is a live `EndpointClient`.
                let client = unsafe { &*(this as *const Self) };
                let _ = client.tx.send(RawEvent::DefaultRenderChanged {
                    id: read_pcwstr(pwstrdefaultdeviceid),
                });
            }
            S_OK
        }

        unsafe extern "system" fn on_property_value_changed(
            _this: *mut c_void,
            _pwstrdeviceid: PCWSTR,
            _key: PROPERTYKEY,
        ) -> HRESULT {
            S_OK
        }
    }

    fn device_id(device: &IMMDevice) -> Option<String> {
        // SAFETY: `GetId` allocates a CoTaskMem UTF-16 string freed unconditionally below.
        let raw: PWSTR = unsafe { device.GetId() }.ok()?;
        let id = unsafe { raw.to_string() }.ok().filter(|s| !s.is_empty());
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        id
    }

    fn current_default_render(enumerator: &IMMDeviceEnumerator) -> Option<String> {
        // SAFETY: COM is initialized on the watcher thread and `enumerator` is live.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .or_else(|_| unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) })
            .ok()?;
        device_id(&device)
    }

    fn is_device_active(enumerator: &IMMDeviceEnumerator, id: &str) -> bool {
        let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is a live NUL-terminated UTF-16 string.
        let Ok(device) = (unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }) else {
            return false;
        };
        // SAFETY: `device` is a valid `IMMDevice` interface.
        unsafe { device.GetState() }.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
    }

    fn run_watcher(
        raw_tx: mpsc::Sender<RawEvent>,
        raw_rx: mpsc::Receiver<RawEvent>,
        notify_ui: tokio::sync::mpsc::UnboundedSender<()>,
    ) {
        // SAFETY: initializes COM MTA on this dedicated background thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com = hr.is_ok().then_some(ComGuard);

        // SAFETY: COM is initialized in MTA on this thread.
        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(enumerator) => enumerator,
                Err(error) => {
                    crate::journal::warn(
                        "audio",
                        format!("audio device watcher unavailable: {error}"),
                    );
                    return;
                }
            };

        let initial = current_default_render(&enumerator);
        let mut tracker = DeviceDisconnectTracker::new(initial);
        let client = EndpointClient::into_interface(raw_tx);

        // SAFETY: `client` stays alive until unregistered below.
        if let Err(error) = unsafe { enumerator.RegisterEndpointNotificationCallback(&client) } {
            crate::journal::warn(
                "audio",
                format!("could not register audio device notification callback: {error}"),
            );
            return;
        }

        while let Ok(event) = raw_rx.recv() {
            let now = Instant::now();
            let should_pause = match event {
                RawEvent::Shutdown => break,
                RawEvent::StateChanged { id, state } => {
                    tracker.on_device_state_changed(&id, state, now)
                }
                RawEvent::Removed { id } => tracker.on_device_removed(&id, now),
                RawEvent::DefaultRenderChanged { id } => {
                    let previous_still_active = tracker
                        .current_default()
                        .is_some_and(|prev| is_device_active(&enumerator, prev));
                    tracker.on_default_device_changed(id.as_deref(), previous_still_active, now)
                }
            };
            if should_pause && notify_ui.send(()).is_err() {
                break;
            }
        }

        // SAFETY: unregisters the callback registered above before dropping COM objects.
        let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
    }

    pub(in crate::desktop) fn use_device_watch(ui: Ui) {
        let window = shell::use_window();
        let has_window = window.hwnd().is_some();
        use_future(move || {
            let window = window.clone();
            async move {
                if !has_window || cfg!(test) {
                    return;
                }
                let (notify_tx, mut notify_rx) = unbounded_channel::<()>();
                let (raw_tx, raw_rx) = mpsc::channel::<RawEvent>();
                if let Ok(mut slot) = CONTROL.lock() {
                    if let Some(previous) = slot.replace(raw_tx.clone()) {
                        let _ = previous.send(RawEvent::Shutdown);
                    }
                }
                let spawned = thread::Builder::new()
                    .name("audio-device-watch".into())
                    .spawn(move || run_watcher(raw_tx, raw_rx, notify_tx));
                if let Err(error) = spawned {
                    crate::journal::warn(
                        "audio",
                        format!("could not spawn audio device watcher thread: {error}"),
                    );
                    return;
                }
                while notify_rx.recv().await.is_some() {
                    let mut paused = false;
                    ui.transport(|player| {
                        paused = apply_disconnect(player);
                    });
                    if paused {
                        system_media::update(&ui.player.peek());
                        tray::update(&ui.player.peek(), window.is_hidden());
                    }
                }
            }
        });
    }

    pub(in crate::desktop) fn shutdown() {
        if let Ok(mut slot) = CONTROL.lock()
            && let Some(tx) = slot.take()
        {
            let _ = tx.send(RawEvent::Shutdown);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::desktop::Ui;

    pub(in crate::desktop) fn use_device_watch(_ui: Ui) {}

    pub(in crate::desktop) fn shutdown() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        engine::Connection,
        i18n::{Language, tests::with as with_language},
        model::{Playback, Settings},
    };

    #[test]
    fn headphones_unplugged_pauses_and_debounces_followup_default_events() {
        let t0 = Instant::now();
        let mut tracker = DeviceDisconnectTracker::new(Some("{headphones}".into()));

        // Order A1: state flips to Unplugged, followed by eConsole and eMultimedia default switch.
        assert!(tracker.on_device_state_changed("{headphones}", DeviceState::Unplugged, t0));
        assert!(!tracker.on_default_device_changed(
            Some("{speakers}"),
            false,
            t0 + Duration::from_millis(15),
        ));
        assert!(!tracker.on_default_device_changed(
            Some("{speakers}"),
            false,
            t0 + Duration::from_millis(20),
        ));
        assert_eq!(tracker.current_default(), Some("{speakers}"));
    }

    #[test]
    fn bluetooth_battery_died_pauses_even_when_default_switches_first() {
        let t0 = Instant::now();
        let mut tracker = DeviceDisconnectTracker::new(Some("{bt-headset}".into()));

        // Case 1: previous default is already inactive when OnDefaultDeviceChanged fires.
        assert!(tracker.on_default_device_changed(Some("{speakers}"), false, t0));
        // Duplicate eMultimedia + late state change + removal must all be debounced.
        assert!(!tracker.on_default_device_changed(
            Some("{speakers}"),
            false,
            t0 + Duration::from_millis(10),
        ));
        assert!(!tracker.on_device_state_changed(
            "{bt-headset}",
            DeviceState::NotPresent,
            t0 + Duration::from_millis(40),
        ));
        assert!(!tracker.on_device_removed("{bt-headset}", t0 + Duration::from_millis(60)));

        // Case 2: Windows switched default slightly before flipping BT headset state to Unplugged.
        let t1 = t0 + Duration::from_secs(10);
        let mut tracker = DeviceDisconnectTracker::new(Some("{bt-headset}".into()));
        assert!(!tracker.on_default_device_changed(Some("{speakers}"), true, t1));
        assert!(!tracker.on_default_device_changed(
            Some("{speakers}"),
            true,
            t1 + Duration::from_millis(5),
        ));
        assert!(tracker.on_device_state_changed(
            "{bt-headset}",
            DeviceState::Unplugged,
            t1 + Duration::from_millis(200),
        ));
        // Duplicate removal shortly after does not pause a second time.
        assert!(!tracker.on_device_removed("{bt-headset}", t1 + Duration::from_millis(250)));
    }

    #[test]
    fn plugging_in_headphones_while_speakers_stay_active_does_not_pause() {
        let t0 = Instant::now();
        let mut tracker = DeviceDisconnectTracker::new(Some("{speakers}".into()));

        assert!(!tracker.on_device_state_changed("{headphones}", DeviceState::Active, t0));
        assert!(!tracker.on_default_device_changed(
            Some("{headphones}"),
            true,
            t0 + Duration::from_millis(10),
        ));
        assert!(!tracker.on_default_device_changed(
            Some("{headphones}"),
            true,
            t0 + Duration::from_millis(15),
        ));
        assert_eq!(tracker.current_default(), Some("{headphones}"));

        // Later unplugging those headphones DOES pause.
        let t1 = t0 + Duration::from_secs(30);
        assert!(tracker.on_device_removed("{HEADPHONES}", t1));
    }

    #[test]
    fn unplugging_unrelated_device_does_not_pause_and_losing_all_devices_pauses() {
        let t0 = Instant::now();
        let mut tracker = DeviceDisconnectTracker::new(Some("{speakers}".into()));

        assert!(!tracker.on_device_removed("{unused-hdmi}", t0));
        assert!(!tracker.on_device_state_changed(
            "{unused-usb}",
            DeviceState::Disabled,
            t0 + Duration::from_millis(50),
        ));

        // Losing the last active render device (new default = None) pauses immediately.
        assert!(tracker.on_default_device_changed(None, false, t0 + Duration::from_secs(5)));
        assert_eq!(tracker.current_default(), None);
    }

    #[test]
    fn apply_disconnect_honors_setting_and_playback_state() {
        let settings = Settings::default();
        assert!(settings.pause_on_device_disconnect);
        let mut player = Player::from_settings(settings, Default::default(), None);
        player.connection = Connection::Ready {
            store: Some("us".into()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };

        // Paused playback is left alone.
        player.state.status = Playback::Paused;
        assert!(!apply_disconnect(&mut player));
        assert!(player.notice.is_none());

        // Playing with setting disabled is left alone.
        player.state.status = Playback::Playing;
        player.settings.pause_on_device_disconnect = false;
        assert!(!apply_disconnect(&mut player));
        assert!(player.notice.is_none());

        // Playing with setting enabled pauses and shows localized toast.
        player.settings.pause_on_device_disconnect = true;
        assert!(apply_disconnect(&mut player));
        assert_eq!(
            player.notice.map(|(text, _)| text),
            Some("Воспроизведение приостановлено: аудиоустройство отключено")
        );

        // In English, toast notice is localized.
        with_language(Language::English, || {
            player.notice = None;
            assert!(apply_disconnect(&mut player));
            assert_eq!(
                player.notice.map(|(text, _)| text),
                Some("Playback paused: audio device disconnected")
            );
        });
    }
}
