//! One Juniper Music at a time. A second launch does not open a window of its own (which then
//! failed on the session the first one holds): it brings the open window forward, which says
//! the app is already open, and exits.

/// The name both launches agree on: a mutex for "is one running", and a window message the
/// running one answers.
#[cfg(windows)]
const NAME: windows::core::PCWSTR = windows::core::w!("Local\\JuniperMusic.Instance");
#[cfg(windows)]
pub const REOPEN_MESSAGE: windows::core::PCWSTR = windows::core::w!("JuniperMusic.Reopen");

/// True when this is the only instance and the app should start; false when another one runs
/// and has been asked to come forward.
#[cfg(windows)]
pub fn claim() -> bool {
    use windows::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, HWND_BROADCAST, PostMessageW, RegisterWindowMessageW},
    };
    // SAFETY: a static NUL-terminated name; the handle stays open for the process's life, so
    // the mutex lives exactly as long as this instance.
    let Ok(mutex) = (unsafe { CreateMutexW(None, false, NAME) }) else {
        return true;
    };
    // SAFETY: reads this thread's last error, set by the call above.
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        // The handle is never closed: the mutex lives as long as this process.
        let _ = mutex;
        return true;
    }
    // SAFETY: static NUL-terminated name; broadcasting a registered message reaches only the
    // windows that registered it (the running Juniper Music); the running one may then take
    // the foreground, which Windows otherwise refuses a background process.
    unsafe {
        let message = RegisterWindowMessageW(REOPEN_MESSAGE);
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if message != 0 {
            let _ = PostMessageW(Some(HWND_BROADCAST), message, WPARAM(0), LPARAM(0));
        }
    }
    false
}

#[cfg(not(windows))]
pub fn claim() -> bool {
    true
}
