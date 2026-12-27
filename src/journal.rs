//! Juniper's log: `logs/juniper.log` in the app data folder, which people can send when
//! something goes wrong (Settings → General → Report a problem packs it with system details).
//!
//! It records each run's start (version, build, Windows version, GPU) and end, warnings and
//! errors from the app, the Native Core (its stderr) and the libraries underneath (the `log`
//! crate), the process's memory as it grows, and how the process died:
//! - a Rust panic, with its backtrace;
//! - a native fault (access violation and the like) from a GPU driver or C code, with the
//!   module and offset it happened at (Windows' unhandled exception filter);
//! - what Rust prints to stderr before it aborts (out of memory, stack overflow): stderr of
//!   a release build is this file;
//! - a run that ended without any of these (killed, or a fault nothing could catch) is named
//!   at the next start.
//!
//! Tokens never belong here; `redact` also masks anything shaped like one.

use std::{
    backtrace::Backtrace,
    fs::{File, OpenOptions},
    io::Write,
    panic,
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

/// The log moves to `juniper.old.log` past this size, at start.
const MAX_LOG: u64 = 2 * 1024 * 1024;
/// Messages from libraries (wgpu, the network stack…) allowed per run; a flood stops here.
const MAX_LIBRARY_MESSAGES: u32 = 300;
/// Lines of the Native Core's stderr kept per core process.
pub const MAX_CORE_LINES: u32 = 400;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

pub fn folder() -> PathBuf {
    crate::model::app_data().join("logs")
}

pub fn path() -> PathBuf {
    folder().join("juniper.log")
}

pub fn old_path() -> PathBuf {
    folder().join("juniper.old.log")
}

/// The file of a run in progress, removed when it ends: found at start, the last run died.
fn marker() -> PathBuf {
    folder().join("running")
}

static FILE: Mutex<Option<File>> = Mutex::new(None);
/// The same file for the native fault filter, which must not lock or allocate.
static FAULT_FILE: OnceLock<File> = OnceLock::new();
static LIBRARY_MESSAGES: AtomicU32 = AtomicU32::new(0);
static STARTED: OnceLock<Instant> = OnceLock::new();

pub fn info(area: &str, message: impl AsRef<str>) {
    write(Level::Info, area, message.as_ref());
}

pub fn warn(area: &str, message: impl AsRef<str>) {
    write(Level::Warn, area, message.as_ref());
}

pub fn error(area: &str, message: impl AsRef<str>) {
    write(Level::Error, area, message.as_ref());
}

/// Flushes and syncs the active log file to disk so recent entries survive a forced exit.
pub fn flush() {
    if let Ok(mut guard) = FILE.try_lock()
        && let Some(file) = guard.as_mut()
    {
        let _ = file.flush();
        let _ = file.sync_all();
        return;
    }
    if let Some(file) = FAULT_FILE.get() {
        let _ = file.sync_all();
    }
}

/// Dropped when the event loop returns: the run ended normally.
pub struct Run;

/// Opens the log for this run; call first thing in `main`.
pub fn start() -> Run {
    let _ = STARTED.set(Instant::now());
    let folder = folder();
    let _ = std::fs::create_dir_all(&folder);
    let path = path();
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > MAX_LOG) {
        let _ = std::fs::rename(&path, old_path());
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        if let Ok(copy) = file.try_clone() {
            let _ = FAULT_FILE.set(copy);
        }
        *FILE.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(file);
    }
    let previous = std::fs::read_to_string(marker()).ok();
    let _ = std::fs::write(marker(), format!("pid {} since {}", std::process::id(), now()));
    info("app", format!(
        "==== Juniper Music {} ({}) started, pid {} ====",
        env!("CARGO_PKG_VERSION"),
        option_env!("JUNIPER_BUILD").unwrap_or("local build"),
        std::process::id()
    ));
    info("app", format!("system: {}", system_summary()));
    if let Some(previous) = previous {
        warn("app", format!(
            "the previous run ({}) ended without closing: it crashed or was killed; any cause it left is above",
            previous.trim()
        ));
    }
    install_panic_hook();
    install_library_logger();
    platform::install();
    watch_memory();
    Run
}

impl Drop for Run {
    fn drop(&mut self) {
        let minutes = STARTED.get().map_or(0, |started| started.elapsed().as_secs() / 60);
        if std::thread::panicking() {
            error("app", format!("exited after a panic, {minutes} min after start"));
        } else {
            info("app", format!("exited normally after {minutes} min"));
        }
        let _ = std::fs::remove_file(marker());
        flush();
    }
}

fn install_panic_hook() {
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // A panic while a backtrace is captured must not recurse.
        static WRITING: AtomicBool = AtomicBool::new(false);
        if !WRITING.swap(true, Ordering::SeqCst) {
            let thread = std::thread::current();
            error("panic", format!(
                "in thread {}: {info}\n{}",
                thread.name().unwrap_or("unnamed"),
                Backtrace::force_capture()
            ));
            WRITING.store(false, Ordering::SeqCst);
        }
        default(info);
    }));
}

fn write(level: Level, area: &str, message: &str) {
    let line = format!("[{}] {} {area}: {}\n", now(), level.label(), redact(message));
    let mut file = FILE.lock().unwrap_or_else(|poison| poison.into_inner());
    match file.as_mut() {
        Some(file) => {
            let _ = file.write_all(line.as_bytes());
        }
        // Tests, and a folder that could not be opened.
        None if cfg!(debug_assertions) => eprint!("{line}"),
        None => {}
    }
}

/// UTC time with milliseconds, as `2026-12-09 10:12:33.123Z`.
fn now() -> String {
    let time = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}Z",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute(),
        time.second(),
        time.millisecond()
    )
}

/// Masks what may be a credential: JSON web tokens (`eyJ…`), bearer values and long runs of
/// token characters (the Music-User-Token is one). Catalog ids, paths and messages stay.
pub fn redact(message: &str) -> String {
    // Work line by line so an exported old log keeps the following entries.
    // ASCII folding preserves byte offsets, including after non-ASCII text.
    let mut cleaned = String::with_capacity(message.len());
    for line in message.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let cut = [
            "authorization:", "authorization=", "cookie:", "cookie=", "bearer ",
            "music-user-token", "media-user-token", "access_token", "developer_token",
            "api_key=", "api_secret=", "token=", "\"token\"", "\"cookie\"", "\"authorization\"",
            "\"mediausertoken\"", "\"developertoken\"", "\"accesstoken\"", "\"refreshtoken\"",
            "\"refresh_token\"", "\"apikey\"", "\"api_key\"", "\"apisecret\"", "\"api_secret\"",
            "\"password\"", "\"sessionkey\"", "\"session_key\"", "\"otp\"", "password=",
        ].iter().filter_map(|key| lower.find(key)).min().unwrap_or(line.len());
        for part in line[..cut].split_inclusive(char::is_whitespace) {
            let body = part.trim_end();
            let safe = body.split_once('?').filter(|(head, tail)| {
                head.contains('/') || tail.contains('=')
            }).map_or(body, |(head, _)| head);
            if let Some((_, address)) = safe.split_once("://")
                && (address.contains('@') || address.contains('#'))
            {
                cleaned.push_str("[redacted]");
            } else {
                cleaned.push_str(safe);
                if safe.len() != body.len() {
                    cleaned.push_str("[redacted]");
                }
            }
            cleaned.push_str(&part[body.len()..]);
        }
        if cut < line.len() {
            cleaned.push_str("[redacted]");
            if line.ends_with('\n') {
                cleaned.push('\n');
            }
        }
    }
    let message = cleaned.as_str();
    let mut out = String::with_capacity(message.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        // A token mixes cases and digits without the dots of a host or a file name, and
        // with at most a couple of slashes (base64); paths and URLs have dots or many parts.
        let tokenish = word.len() >= 40
            && !word.contains('.')
            && word.matches('/').count() <= 2
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_uppercase())
            && word.chars().any(|c| c.is_ascii_lowercase());
        if tokenish || word.starts_with("eyJ") && word.len() > 20 {
            out.push_str("[redacted]");
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in message.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=') {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Warnings and errors that libraries report through the `log` crate: wgpu's device loss and
/// validation errors, the network stack's failures.
fn install_library_logger() {
    struct Libraries;
    impl log::Log for Libraries {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Warn
        }
        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let count = LIBRARY_MESSAGES.fetch_add(1, Ordering::Relaxed);
            if count > MAX_LIBRARY_MESSAGES {
                return;
            }
            let level = if record.level() == log::Level::Error { Level::Error } else { Level::Warn };
            let message = if count == MAX_LIBRARY_MESSAGES {
                "too many library messages; the rest of this run's are left out".to_owned()
            } else {
                record.args().to_string()
            };
            write(level, record.target(), &message);
        }
        fn flush(&self) {}
    }
    static LOGGER: Libraries = Libraries;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

/// The process's memory, every half minute: a line each time it passes another gigabyte, and
/// an hourly one, so a crash after slow growth shows how it got there.
fn watch_memory() {
    let _ = std::thread::Builder::new().name("memory watch".into()).spawn(|| {
        let mut reported_gb = 0;
        let mut last_hourly = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(30));
            let Some((working, private)) = platform::memory() else { return };
            let gb = private >> 30;
            if gb > reported_gb {
                reported_gb = gb;
                warn("memory", format!("process now uses {} MB ({} MB resident)", private >> 20, working >> 20));
            } else if last_hourly.elapsed() >= Duration::from_secs(3600) {
                last_hourly = Instant::now();
                info("memory", format!("{} MB ({} MB resident)", private >> 20, working >> 20));
            }
        }
    });
}

/// Windows version, processor count and memory, for the head of each run.
pub fn system_summary() -> String {
    let threads = std::thread::available_parallelism().map_or(0, usize::from);
    format!("{}, {threads} threads, {} {}", platform::os_version(), std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(windows)]
mod platform {
    use super::FAULT_FILE;
    use std::io::Write;
    use windows::Win32::{
        Foundation::HMODULE,
        System::{
            Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter},
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                GetModuleFileNameW, GetModuleHandleExW,
            },
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            Threading::GetCurrentProcess,
        },
    };
    use windows::core::{PCWSTR, w};

    pub fn install() {
        // stderr of a release build went nowhere: what Rust prints before it aborts (out of
        // memory, stack overflow) and the libraries' own prints now reach the log.
        #[cfg(not(debug_assertions))]
        if let Some(file) = FAULT_FILE.get().and_then(|file| file.try_clone().ok()) {
            use std::os::windows::io::IntoRawHandle;
            use windows::Win32::{Foundation::HANDLE, System::Console::{STD_ERROR_HANDLE, SetStdHandle}};
            let handle = HANDLE(file.into_raw_handle());
            // SAFETY: a valid file handle, handed over (never closed) to the process's stderr.
            let _ = unsafe { SetStdHandle(STD_ERROR_HANDLE, handle) };
        }
        // SAFETY: the filter below only formats into the stack and writes to an open file.
        unsafe { SetUnhandledExceptionFilter(Some(fault)) };
    }

    /// A native fault nothing handled: its code, address and the module it is in, with the
    /// offset into it (a `.pdb` of the same build names the function). Formats on the stack
    /// and writes to a file opened at start: the heap may be what broke.
    unsafe extern "system" fn fault(info: *const EXCEPTION_POINTERS) -> i32 {
        let mut buffer = StackText::<1024>::new();
        // SAFETY: Windows passes valid exception pointers to the filter.
        let record = unsafe { info.as_ref().and_then(|info| info.ExceptionRecord.as_ref()) };
        let (code, address) = record.map_or((0, 0), |record| (record.ExceptionCode.0 as u32, record.ExceptionAddress as usize));
        let _ = write!(buffer, "\n[native fault] ERROR crash: exception 0x{code:08X} ({}) at 0x{address:X}", describe(code));
        let mut module = HMODULE::default();
        // SAFETY: looks up, without a reference, the module that holds `address`.
        let found = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(address as *const u16),
                &mut module,
            )
        }
        .is_ok();
        if found {
            let mut name = [0u16; 260];
            // SAFETY: a stack buffer and its length.
            let length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
            let _ = write!(buffer, " in ");
            for unit in char::decode_utf16(name[..length.min(name.len())].iter().copied()) {
                let _ = write!(buffer, "{}", unit.unwrap_or('?'));
            }
            let _ = write!(buffer, "+0x{:X}", address.wrapping_sub(module.0 as usize));
        }
        let _ = writeln!(buffer, ", thread {:?}", std::thread::current().id());
        if let Some(mut file) = FAULT_FILE.get() {
            let _ = file.write_all(buffer.bytes());
        }
        0 // EXCEPTION_CONTINUE_SEARCH: Windows Error Reporting still sees it.
    }

    fn describe(code: u32) -> &'static str {
        match code {
            0xC000_0005 => "access violation",
            0xC000_00FD => "stack overflow",
            0xC000_001D => "illegal instruction",
            0xC000_0094 => "integer division by zero",
            0xC000_0409 => "fast fail / stack buffer overrun",
            0xC000_0374 => "heap corruption",
            0xC000_0017 => "out of memory",
            0x8000_0003 => "breakpoint",
            0xE06D_7363 => "C++ exception",
            _ => "unknown",
        }
    }

    /// Text written into a fixed array: no allocation in the fault filter.
    struct StackText<const N: usize> {
        bytes: [u8; N],
        length: usize,
    }

    impl<const N: usize> StackText<N> {
        fn new() -> Self {
            Self { bytes: [0; N], length: 0 }
        }
        fn bytes(&self) -> &[u8] {
            &self.bytes[..self.length]
        }
    }

    impl<const N: usize> std::fmt::Write for StackText<N> {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            let room = N - self.length;
            let take = text.len().min(room);
            self.bytes[self.length..self.length + take].copy_from_slice(&text.as_bytes()[..take]);
            self.length += take;
            Ok(())
        }
    }

    use std::fmt::Write as _;

    pub fn memory() -> Option<(u64, u64)> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: the current process's pseudo-handle and a counters struct of the size given.
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), counters.cb) }.ok()?;
        Some((counters.WorkingSetSize as u64, counters.PrivateUsage as u64))
    }

    pub fn os_version() -> String {
        fn read(value: PCWSTR) -> Option<String> {
            let mut buffer = [0u16; 128];
            let mut size = (buffer.len() * 2) as u32;
            // SAFETY: NUL-terminated static names and a live buffer whose byte size is passed.
            let status = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                    value,
                    RRF_RT_REG_SZ,
                    None,
                    Some(buffer.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            (status.0 == 0).then(|| {
                let length = (size as usize / 2).min(buffer.len());
                String::from_utf16_lossy(&buffer[..length]).trim_end_matches('\0').to_owned()
            })
        }
        let name = read(w!("ProductName")).unwrap_or_else(|| "Windows".into());
        let display = read(w!("DisplayVersion")).unwrap_or_default();
        let build = read(w!("CurrentBuild")).unwrap_or_default();
        // Windows 11 still names itself 10 in ProductName; its builds start at 22000.
        let name = if build.parse::<u32>().is_ok_and(|build| build >= 22000) { name.replace("Windows 10", "Windows 11") } else { name };
        format!("{name} {display} (build {build})")
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn install() {}

    pub fn memory() -> Option<(u64, u64)> {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let mut fields = statm.split_whitespace().map(|field| field.parse::<u64>().ok());
        let (size, resident) = (fields.next()??, fields.next()??);
        Some((resident * 4096, size * 4096))
    }

    pub fn os_version() -> String {
        std::env::consts::OS.to_owned()
    }
}

/// A report to send: this run's and the previous log, and the system, zipped onto the
/// Desktop (or into the log folder). Returns the file written.
pub fn save_report() -> std::io::Result<PathBuf> {
    use zip::write::SimpleFileOptions;
    let stamp = now().replace([':', ' '], "-").trim_end_matches('Z').replace('.', "-");
    let name = format!("juniper-report-{}.zip", &stamp[..16.min(stamp.len())]);
    let desktop = std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Desktop")).filter(|desktop| desktop.is_dir());
    let target = desktop.unwrap_or_else(folder).join(name);
    let mut zip = zip::ZipWriter::new(File::create(&target)?);
    let options = SimpleFileOptions::default();
    let mut add = |name: &str, bytes: &[u8]| -> std::io::Result<()> {
        zip.start_file(name, options).map_err(std::io::Error::other)?;
        zip.write_all(bytes)
    };
    let system = format!(
        "Juniper Music {} ({})\n{}\nmemory now: {}\n",
        env!("CARGO_PKG_VERSION"),
        option_env!("JUNIPER_BUILD").unwrap_or("local build"),
        system_summary(),
        platform::memory().map_or("unknown".into(), |(working, private)| format!("{} MB ({} MB resident)", private >> 20, working >> 20)),
    );
    add("system.txt", system.as_bytes())?;
    for (name, path) in [("juniper.log", path()), ("juniper.old.log", old_path()), ("crash.log", crate::model::app_data().join("crash.log"))] {
        if let Ok(bytes) = std::fs::read(&path) {
            // Earlier logs were written before redaction existed: mask them on the way out.
            add(name, redact(&String::from_utf8_lossy(&bytes)).as_bytes())?;
        }
    }
    zip.finish().map_err(std::io::Error::other)?;
    info("app", format!("report saved to {}", target.display()));
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qa_private_fields_of_core_and_plugins_are_redacted() {
        for field in ["mediaUserToken", "developerToken", "password", "apiKey", "apiSecret", "accessToken", "refresh_token", "sessionKey", "otp"] {
            let line = format!("сбой {{\"{field}\":\"fixture42\"}}\nnext");
            let safe = redact(&line);
            assert!(!safe.contains("fixture42") && safe.ends_with("\nnext"), "{field}");
        }
    }

    #[test]
    fn query_strings_and_short_credentials_are_masked_on_every_line() {
        let report = redact("音楽 https://u:pw@host/a?x=hidden\nŁódź /a?y=hidden\n\
            COOKIE: a=hidden; b=hidden\nAuthorization: Bearer hidden\nbearer hidden\nok");
        assert!(!report.contains("hidden") && !report.contains("pw@"));
        assert!(report.contains("Łódź /a") && report.ends_with("\nok"));
    }

    #[test]
    fn credentials_never_reach_the_log() {
        let jwt = "eyJhbGciOiJFUzI1NiIsImtpZCI6IkFCQyJ9.eyJpc3MiOiJ4In0.c2lnbmF0dXJl";
        let user = "Ag8kL2pQ9xZr7Tm3Wn5Yb1Hc6Fd4Js0Gv8Ke2Lp7Qa9Rt3Uy5Io1Pe6Sa4Dz8Xc2Vb";
        for message in [
            format!("token {jwt} refused"),
            format!("Music-User-Token: {user}"),
            format!("header Bearer {jwt}"),
            format!("url ?media-user-token={user}&x=1"),
        ] {
            let redacted = redact(&message);
            assert!(!redacted.contains(&jwt[..20]) && !redacted.contains(&user[..20]), "{redacted}");
            assert!(redacted.contains("[redacted]"), "{redacted}");
        }
        // What diagnosing needs stays: ids, paths, statuses and words.
        let plain = "favorite POST api.music.apple.com/v1/me/favorites ids[songs]=1833555236: 411 Length Required";
        assert_eq!(redact(plain), plain);
        for kept in [
            r"C:\Users\name\AppData\Local\JuniperMusic\core\amcore-juniper.exe exited with 0xC0000005",
            "/home/user/.local/share/JuniperMusic/logs/juniper-report-2026-12-09-15-42.zip",
            "https://is1-ssl.mzstatic.com/image/thumb/Music221/v4/4f/3c/aa/4f3caa2e-0b6f-1c2d/196871234567.jpg/600x600bb.jpg",
            "commit 4f3caa2e0b6f1c2d9e8a7b6c5d4e3f2a1b0c9d8e",
        ] {
            assert_eq!(redact(kept), kept);
        }
    }

    #[test]
    fn timestamps_read_as_utc_dates() {
        let stamp = now();
        assert_eq!(stamp.len(), "2026-12-09 10:12:33.123Z".len(), "{stamp}");
        assert!(stamp.ends_with('Z') && stamp.as_bytes()[10] == b' ');
    }
}
