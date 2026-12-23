//! A private copy of the running build replaces the player only after Windows has
//! released it. The downloaded build is never used to perform the installation.

use super::{
    MAX_ZIP, UpdateError,
    package::{Outcome, Plan},
};
use ::windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
    },
    core::{HSTRING, PWSTR, w},
};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{self, Stdio},
    thread,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PREFIX: &str = ".juniper-update-";
const APPLY: &str = "--juniper-apply";
const UPDATED: &str = "--juniper-updated";
const RESTORED: &str = "--juniper-restored";

fn helper_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".exe"))
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}

fn copy_helper() -> io::Result<tempfile::TempPath> {
    let app = env::current_exe()?;
    let mut helper = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(16)
        .suffix(".exe")
        .tempfile_in(app.parent().ok_or(io::ErrorKind::NotFound)?)?;
    io::copy(&mut fs::File::open(app)?, &mut helper)?;
    helper.as_file().sync_all()?;
    Ok(helper.into_temp_path())
}

pub(super) async fn prepare(
    bytes: Vec<u8>,
    digest: String,
    name: String,
) -> Result<(), UpdateError> {
    let helper = tokio::task::spawn_blocking(copy_helper)
        .await
        .map_err(|_| UpdateError::Setup)?
        .map_err(|_| UpdateError::Setup)?;
    let mut child = tokio::process::Command::new(helper.as_os_str())
        .args([APPLY, &process::id().to_string(), &digest, &name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|_| UpdateError::Setup)?;
    let exchange = async {
        let mut input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        input.write_all(&bytes).await?;
        drop(input);
        child
            .stdout
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .read_u8()
            .await
    };
    match tokio::time::timeout(Duration::from_secs(90), exchange).await {
        Ok(Ok(1)) => {
            // The restarted player removes this one file after the helper exits.
            let _ = helper.keep();
            Ok(())
        }
        result => {
            if result.is_err() {
                let _ = child.kill().await;
            } else {
                let _ = child.wait().await;
            }
            if matches!(result, Ok(Ok(2))) {
                Err(UpdateError::Integrity)
            } else {
                Err(UpdateError::Setup)
            }
        }
    }
}

pub fn rolled_back() -> bool {
    env::args_os().nth(1).is_some_and(|mode| mode == RESTORED)
}

/// Called before claiming the single-instance mutex. The helper is deliberately
/// not a second instance of the UI and never opens a profile or the playback core.
pub fn handle_startup() -> bool {
    let mut args = env::args_os().skip(1);
    let Some(mode) = args.next() else {
        return false;
    };
    if mode == APPLY {
        let values = args
            .filter_map(|arg| arg.into_string().ok())
            .collect::<Vec<_>>();
        if let [pid, digest, name] = values.as_slice()
            && let Ok(pid) = pid.parse()
        {
            let _ = apply(pid, digest, name);
        }
        return true;
    }
    if (mode == UPDATED || mode == RESTORED)
        && let Some(file) = args
            .next()
            .and_then(|arg| arg.into_string().ok())
            .filter(|s| helper_name(s))
        && let Ok(app) = env::current_exe()
    {
        thread::spawn(move || {
            let path = app.with_file_name(file);
            for _ in 0..100 {
                if fs::remove_file(&path).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
    }
    false
}

/// Derive the target from an open process handle, never from a path supplied on
/// the command line. The helper and the target must share an installation folder.
fn player_path(handle: HANDLE, helper: &Path) -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let mut name = vec![0u16; 32_768];
    let mut len = name.len() as u32;
    // SAFETY: name has space for len UTF-16 units. The caller owns handle.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(name.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    let app = PathBuf::from(OsString::from_wide(&name[..len as usize]));
    if app.parent() != helper.parent() || app == helper || !same_binary(&app, helper)? {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(app)
}

fn same_binary(app: &Path, helper: &Path) -> io::Result<bool> {
    use sha2::{Digest, Sha256};
    let hash = |path| -> io::Result<_> {
        let mut digest = Sha256::new();
        io::copy(&mut fs::File::open(path)?, &mut digest)?;
        Ok(digest.finalize())
    };
    Ok(hash(app)? == hash(helper)?)
}

fn apply(pid: u32, digest: &str, name: &str) -> io::Result<()> {
    let exe = env::current_exe()?;
    let helper = exe
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| helper_name(s))
        .ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: query and wait rights only. The short-lived helper owns the handle
    // until the wait completes or the process exits on a preparation error.
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    let app = player_path(handle, &exe)?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_ZIP as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ZIP {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let plan = match Plan::stage(&app, bytes, digest, name) {
        Ok(plan) => plan,
        Err(error) => {
            let status = if error == UpdateError::Integrity {
                2
            } else {
                0
            };
            io::stdout().write_all(&[status])?;
            return io::stdout().flush();
        }
    };
    io::stdout().write_all(&[1])?;
    io::stdout().flush()?;
    // SAFETY: the handle identifies the exact same process even if a PID is reused.
    let exited = unsafe { WaitForSingleObject(handle, 60_000) } == WAIT_OBJECT_0;
    let _ = unsafe { CloseHandle(handle) };
    if !exited {
        return Ok(());
    }
    let restart = |mode: &str| process::Command::new(&app).args([mode, helper]).spawn();
    let result = plan.apply(|| {
        let mut child = restart(UPDATED)?;
        // CreateProcess can return success before the loader has found every DLL.
        thread::sleep(Duration::from_millis(1500));
        if child.try_wait()?.is_some_and(|status| !status.success()) {
            return Err(io::Error::other("startup failed"));
        }
        Ok(())
    });
    let message = match result {
        Outcome::Installed => return Ok(()),
        Outcome::Restored if restart(RESTORED).is_ok() => return Ok(()),
        Outcome::Restored => format!("Please restart Juniper Music manually.\n{}", app.display()),
        Outcome::Recovery(path) => format!("Juniper Music recovery files\n{}", path.display()),
    };
    // SAFETY: the dialog borrows both live strings for the duration of this call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Juniper Music"),
            MB_ICONERROR,
        );
    }
    Ok(())
}
