//! One Juniper Music at a time. A second launch does not open a window of its own (which then
//! failed on the session the first one holds): it brings the open window forward, which says
//! the app is already open, and exits.

/// Only the Windows Run entry passes this marker. Manual opens and restarts stay visible.
pub(crate) const AUTOSTART_ARG: &str = "--autostart";

pub(crate) fn launched_at_login() -> bool {
    cfg!(windows) && std::env::args_os().nth(1).is_some_and(|arg| arg == AUTOSTART_ARG)
}

/// The name both launches agree on: a mutex for "is one running", and a window message the
/// running one answers.
#[cfg(windows)]
const NAME: windows::core::PCWSTR = windows::core::w!("Local\\JuniperMusic.Instance");
#[cfg(windows)]
pub const REOPEN_MESSAGE: windows::core::PCWSTR = windows::core::w!("JuniperMusic.Reopen");

// Created before the mutex, so even a second launch racing the first frame can signal us.
// An auto-reset event coalesces a burst of launches into one activation.
#[cfg(windows)]
static PENDING: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn take_reopen() -> bool {
    use windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
    // SAFETY: the winning process retains this event handle until exit. Never block the UI.
    PENDING.get().is_some_and(|&event| unsafe {
        WaitForSingleObject(HANDLE(event as _), 0) == WAIT_OBJECT_0
    })
}

/// True when this is the only instance and the app should start; false when another one runs
/// and has been asked to come forward.
#[cfg(windows)]
pub fn claim() -> bool {
    use windows::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM},
        System::Threading::{CreateEventW, CreateMutexW, SetEvent},
        UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, HWND_BROADCAST, PostMessageW, RegisterWindowMessageW},
    };
    // SAFETY: static name and default security attributes.
    let pending = unsafe { CreateEventW(None, false, false, windows::core::w!("Local\\JuniperMusic.PendingActivation")) }.ok();
    // SAFETY: a static NUL-terminated name; the handle stays open for the process's life, so
    // the mutex lives exactly as long as this instance.
    let Ok(mutex) = (unsafe { CreateMutexW(None, false, NAME) }) else {
        // Do not open a second writer if Windows denied access to the existing mutex.
        return false;
    };
    // SAFETY: reads this thread's last error, set by the call above.
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        // The handle is never closed: the mutex lives as long as this process.
        let _ = mutex;
        if let Some(event) = pending {
            let _ = PENDING.set(event.0 as usize);
        }
        return true;
    }
    // A login launch that loses a race to another instance must not unhide it.
    if launched_at_login() {
        return false;
    }
    // SAFETY: static NUL-terminated name; broadcasting a registered message reaches only the
    // windows that registered it (the running Juniper Music); the running one may then take
    // the foreground, which Windows otherwise refuses a background process.
    unsafe {
        let message = RegisterWindowMessageW(REOPEN_MESSAGE);
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let signalled = pending.is_some_and(|event| SetEvent(event).is_ok());
        if message != 0 {
            let _ = PostMessageW(Some(HWND_BROADCAST), message, WPARAM(signalled as usize), LPARAM(0));
        }
    }
    false
}

#[cfg(not(windows))]
pub fn claim() -> bool {
    true
}
