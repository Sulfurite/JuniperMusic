//! Per-user credentials and masked system prompts for the desktop client.

use std::io;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Service {
    Youtube,
    SpicyLyrics,
}

#[cfg(windows)]
impl Service {
    fn target(self) -> &'static str {
        match self {
            Self::Youtube => "JuniperMusic/YouTubeData",
            Self::SpicyLyrics => "JuniperMusic/SpicyLyrics",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Youtube => "Ключ YouTube Data API",
            Self::SpicyLyrics => "Ключ Spicy Lyrics Developer API",
        }
    }
}

#[cfg(windows)]
pub(crate) use platform::{load, prompt, prompt_apple_password, remove, save};

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr, slice, sync::Mutex};
    use zeroize::Zeroize;

    const GENERIC: u32 = 1;
    const LOCAL_MACHINE: u32 = 2;
    const NOT_FOUND: i32 = 1168;
    const CANCELLED: u32 = 1223;
    const MAX_BLOB: usize = 5 * 512;

    // Win32 CREDENTIALW and CREDUI_INFOW. Pointer fields refer only to
    // buffers that live across the respective synchronous call.
    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target: *const u16,
        comment: *const u16,
        last_written: [u32; 2],
        blob_size: u32,
        blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *const u16,
        username: *const u16,
    }

    #[repr(C)]
    struct Dialog {
        size: u32,
        parent: *mut c_void,
        message: *const u16,
        caption: *const u16,
        banner: *mut c_void,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredReadW(
            target: *const u16,
            kind: u32,
            flags: u32,
            result: *mut *mut Credential,
        ) -> i32;
        fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    #[link(name = "credui")]
    unsafe extern "system" {
        fn CredUIPromptForCredentialsW(
            ui: *const Dialog,
            target: *const u16,
            context: *mut c_void,
            auth_error: u32,
            username: *mut u16,
            username_size: u32,
            password: *mut u16,
            password_size: u32,
            save: *mut i32,
            flags: u32,
        ) -> u32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub(crate) fn load(service: Service) -> io::Result<Option<Zeroizing<String>>> {
        let target = wide(service.target());
        let mut credential = ptr::null_mut();
        // SAFETY: target is terminated and the output pointer is writable.
        if unsafe { CredReadW(target.as_ptr(), GENERIC, 0, &mut credential) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(NOT_FOUND) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: CredReadW returned an owned allocation, released with
        // CredFree after copying and clearing its credential data.
        let result = unsafe {
            let entry = &mut *credential;
            let result = if entry.blob_size == 0 || entry.blob.is_null() {
                Ok(None)
            } else {
                let bytes = slice::from_raw_parts_mut(entry.blob, entry.blob_size as usize);
                let value = std::str::from_utf8(bytes)
                    .map(|value| Some(Zeroizing::new(value.to_owned())))
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
                bytes.zeroize();
                value
            };
            CredFree(credential.cast());
            result
        };
        result
    }

    pub(crate) fn save(service: Service, value: &str) -> io::Result<()> {
        if value.is_empty() || value.len() > MAX_BLOB {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid credential length",
            ));
        }
        let target = wide(service.target());
        let username = wide("Juniper Music");
        let mut bytes = Zeroizing::new(value.as_bytes().to_vec());
        let entry = Credential {
            flags: 0,
            kind: GENERIC,
            target: target.as_ptr(),
            comment: ptr::null(),
            last_written: [0; 2],
            blob_size: bytes.len() as u32,
            blob: bytes.as_mut_ptr(),
            persist: LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null_mut(),
            target_alias: ptr::null(),
            username: username.as_ptr(),
        };
        // SAFETY: all non-null pointers are backed by the local buffers above.
        if unsafe { CredWriteW(&entry, 0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(crate) fn remove(service: Service) -> io::Result<()> {
        let target = wide(service.target());
        // SAFETY: target is null terminated and lives through the call.
        if unsafe { CredDeleteW(target.as_ptr(), GENERIC, 0) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(NOT_FOUND) {
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) fn prompt(service: Service) -> io::Result<Option<Zeroizing<String>>> {
        prompt_secret(service.label(), "Введите ключ в поле «Пароль».")
    }

    pub(crate) fn prompt_apple_password() -> io::Result<Option<Zeroizing<String>>> {
        prompt_secret("Apple Music", "Введите пароль Apple Account.")
    }

    fn prompt_secret(label: &str, message: &str) -> io::Result<Option<Zeroizing<String>>> {
        // Simultaneous provider actions must not open competing dialogs.
        static PROMPT: Mutex<()> = Mutex::new(());
        let _guard = PROMPT.try_lock().map_err(|_| {
            io::Error::new(io::ErrorKind::WouldBlock, "credential prompt already open")
        })?;
        let target = wide(&format!("JuniperMusic/Prompt/{label}"));
        let message = wide(message);
        let caption = wide(&format!("Juniper Music · {label}"));
        let info = Dialog {
            size: std::mem::size_of::<Dialog>() as u32,
            parent: ptr::null_mut(),
            message: message.as_ptr(),
            caption: caption.as_ptr(),
            banner: ptr::null_mut(),
        };
        let mut username = [0u16; 514];
        let preset = wide("Juniper Music");
        username[..preset.len()].copy_from_slice(&preset);
        let mut password = Zeroizing::new([0u16; 257]);
        let mut save = 0;
        const GENERIC_CREDENTIALS: u32 = 0x40000;
        const ALWAYS_SHOW_UI: u32 = 0x80;
        const DO_NOT_PERSIST: u32 = 0x02;
        const KEEP_USERNAME: u32 = 0x100000;
        // SAFETY: all source pointers and fixed-size output buffers remain
        // valid for the modal call, which does not retain them.
        let status = unsafe {
            CredUIPromptForCredentialsW(
                &info,
                target.as_ptr(),
                ptr::null_mut(),
                0,
                username.as_mut_ptr(),
                username.len() as u32,
                password.as_mut_ptr(),
                password.len() as u32,
                &mut save,
                GENERIC_CREDENTIALS | ALWAYS_SHOW_UI | DO_NOT_PERSIST | KEEP_USERNAME,
            )
        };
        match status {
            0 => {
                let end = password
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(password.len());
                let value = String::from_utf16(&password[..end])
                    .map(Zeroizing::new)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                Ok((!value.is_empty()).then_some(value))
            }
            CANCELLED => Ok(None),
            error => Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
}

#[cfg(not(windows))]
mod platform_unavailable {
    use super::*;

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system credential storage requires Windows",
        ))
    }

    pub(crate) fn load(_: Service) -> io::Result<Option<Zeroizing<String>>> {
        Ok(None)
    }
    pub(crate) fn save(_: Service, _: &str) -> io::Result<()> {
        unsupported()
    }
    pub(crate) fn remove(_: Service) -> io::Result<()> {
        unsupported()
    }
    pub(crate) fn prompt(_: Service) -> io::Result<Option<Zeroizing<String>>> {
        unsupported()
    }
    pub(crate) fn prompt_apple_password() -> io::Result<Option<Zeroizing<String>>> {
        unsupported()
    }
}

#[cfg(not(windows))]
pub(crate) use platform_unavailable::{load, prompt, prompt_apple_password, remove, save};
