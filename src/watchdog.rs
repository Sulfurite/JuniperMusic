//! Monitors the main window from a dedicated thread and recovers from prolonged UI freezes.
//!
//! Before forcing a restart on a frozen window, the watchdog writes a minidump next to
//! `crash.log`, flushes `juniper.log` to disk, and enforces a restart-rate limit so a
//! startup freeze cannot enter an infinite restart loop. Normal shutdown disarms the hang
//! detector and exits cleanly without `TerminateProcess`.

use std::sync::atomic::{AtomicBool, Ordering};

/// Consecutive unresponsive checks (every [`PERIOD_MS`]) before restarting: 30 seconds.
#[cfg(any(windows, test))]
const HUNG_CHECKS: u32 = 20;
#[cfg(windows)]
const PERIOD_MS: u64 = 1_500;
/// Avoid restarting while physical memory is nearly exhausted.
#[cfg(any(windows, test))]
const NEEDED_MEMORY: u64 = 1 << 30;
/// Maximum automatic hang restarts allowed within [`RESTART_WINDOW_SECS`].
#[cfg(any(windows, test))]
const MAX_AUTO_RESTARTS: usize = 3;
/// Sliding window for automatic restart rate limiting: 10 minutes.
#[cfg(any(windows, test))]
const RESTART_WINDOW_SECS: i64 = 600;
/// Grace period after system resume or a clock jump before hang checks count again.
#[cfg(windows)]
const RESUME_GRACE_MS: u64 = 15_000;
/// Elapsed jump between periodic ticks treated as a system sleep/wake transition.
#[cfg(windows)]
const SLEEP_JUMP_MS: u64 = 5_000;
/// Maximum number of `hang-*.dmp` minidump files retained beside `crash.log`.
#[cfg(any(windows, test))]
const MAX_DUMPS: usize = 3;

/// Flag passed to a replacement process so it waits for the previous PID to exit.
#[cfg(any(windows, test))]
const RESTART_AFTER: &str = "--restart-after";
/// Flag carrying recent automatic restart timestamps (Unix seconds, comma-separated).
#[cfg(any(windows, test))]
const RESTART_HISTORY: &str = "--restart-history";

/// Set during orderly shutdown so the watchdog never fires.
static DISARMED: AtomicBool = AtomicBool::new(false);
/// True when this process was launched by the watchdog (`--restart-after <pid>`).
static RESTARTED: AtomicBool = AtomicBool::new(false);

/// Disarms hang recovery once the application begins shutting down normally.
pub fn disarm() {
    DISARMED.store(true, Ordering::SeqCst);
}

/// True when this process was spawned by the watchdog after a UI freeze.
pub fn restarted() -> bool {
    RESTARTED.load(Ordering::SeqCst)
}

/// Parses `--restart-after <pid>` and `--restart-history <ts,...>` from command-line arguments.
#[cfg(any(windows, test))]
fn parse_restart_args(args: impl IntoIterator<Item = String>) -> (Option<u32>, Vec<i64>) {
    let mut wait_pid: Option<u32> = None;
    let mut history = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == RESTART_AFTER {
            wait_pid = args.next().and_then(|pid| pid.parse::<u32>().ok());
        } else if arg == RESTART_HISTORY
            && let Some(raw) = args.next()
        {
            history = RestartLimiter::parse(&raw);
        }
    }
    (wait_pid, history)
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Hang {
    checks: u32,
}

#[cfg(any(windows, test))]
impl Hang {
    fn reset(&mut self) {
        self.checks = 0;
    }

    /// True once the window has failed [`HUNG_CHECKS`] checks in a row with enough memory free.
    fn should_restart(&mut self, answered: bool, free_memory: u64) -> bool {
        self.checks = if answered { 0 } else { self.checks.saturating_add(1) };
        self.checks >= HUNG_CHECKS && free_memory >= NEEDED_MEMORY
    }
}

/// Tracks automatic hang restarts in a sliding window to prevent infinite restart loops.
#[cfg(any(windows, test))]
struct RestartLimiter;

#[cfg(any(windows, test))]
impl RestartLimiter {
    fn parse(raw: &str) -> Vec<i64> {
        raw.split(',')
            .filter_map(|part| part.trim().parse::<i64>().ok())
            .filter(|&ts| ts > 0)
            .collect()
    }

    fn format(timestamps: &[i64]) -> String {
        timestamps.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
    }

    /// Keeps entries within [`RESTART_WINDOW_SECS`] of `now_secs` and appends `now_secs` if
    /// another automatic restart is permitted; returns `None` once the limit is reached.
    fn record_if_allowed(history: &[i64], now_secs: i64) -> Option<Vec<i64>> {
        let cutoff = now_secs.saturating_sub(RESTART_WINDOW_SECS);
        let mut recent: Vec<i64> = history
            .iter()
            .copied()
            .filter(|&ts| ts >= cutoff && ts <= now_secs.saturating_add(60))
            .collect();
        if recent.len() >= MAX_AUTO_RESTARTS {
            return None;
        }
        recent.push(now_secs);
        Some(recent)
    }
}

/// Removes older `hang-*.dmp` files in `folder`, keeping at most `keep` newest dumps.
#[cfg(any(windows, test))]
fn prune_old_dumps(folder: &std::path::Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut dumps: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("hang-") && name.ends_with(".dmp"))
        })
        .collect();
    dumps.sort();
    let remove = dumps.len().saturating_sub(keep);
    for old in dumps.into_iter().take(remove) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(windows)]
pub use windows_watchdog::{
    notify_power_suspended, register_window, start, unregister_window, wait_for_previous,
};

#[cfg(windows)]
mod windows_watchdog {
    use super::{
        DISARMED, MAX_DUMPS, PERIOD_MS, RESTART_AFTER, RESTART_HISTORY, RESTARTED,
        RESUME_GRACE_MS, SLEEP_JUMP_MS, Hang, RestartLimiter, parse_restart_args, prune_old_dumps,
    };
    use std::{
        fs::File,
        os::windows::io::AsRawHandle,
        path::PathBuf,
        sync::{
            OnceLock,
            atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
        },
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use windows::{
        Win32::{
            Foundation::{CloseHandle, FreeLibrary, HANDLE, HWND, LPARAM, WPARAM},
            System::{
                LibraryLoader::{GetProcAddress, LoadLibraryW},
                SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
                Threading::{
                    GetCurrentProcess, OpenProcess, PROCESS_SYNCHRONIZE, TerminateProcess, WaitForSingleObject,
                },
            },
            UI::{
                Input::KeyboardAndMouse::IsWindowEnabled,
                WindowsAndMessaging::{
                    EnumWindows, GW_OWNER, GetLastActivePopup, GetWindow, GetWindowThreadProcessId,
                    IsIconic, IsWindow, IsWindowVisible, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL,
                },
            },
        },
        core::{BOOL, s, w},
    };

    /// Cached main `HWND`, registered by the window layer to avoid periodic `EnumWindows` scans.
    static CACHED_HWND: AtomicIsize = AtomicIsize::new(0);
    /// True while the system has signalled `PBT_APMSUSPEND`.
    static POWER_SUSPENDED: AtomicBool = AtomicBool::new(false);
    /// Milliseconds since [`EPOCH`] until which hang checks remain paused after power resume.
    static RESUME_GRACE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    /// Automatic restart timestamps inherited from the process that spawned this one.
    static INHERITED_HISTORY: OnceLock<Vec<i64>> = OnceLock::new();

    fn monotonic_ms() -> u64 {
        EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn unix_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs() as i64)
    }

    /// Registers the main window handle so the watchdog does not need to enumerate windows.
    pub fn register_window(hwnd: isize) {
        CACHED_HWND.store(hwnd, Ordering::Release);
    }

    /// Clears the cached handle when the main window is destroyed.
    pub fn unregister_window() {
        CACHED_HWND.store(0, Ordering::Release);
    }

    /// Called from the window subclass on `WM_POWERBROADCAST` suspend/resume notifications.
    pub fn notify_power_suspended(suspended: bool) {
        POWER_SUSPENDED.store(suspended, Ordering::SeqCst);
        if !suspended {
            RESUME_GRACE_UNTIL_MS.store(monotonic_ms().saturating_add(RESUME_GRACE_MS), Ordering::SeqCst);
        }
    }

    /// Waits for a previous Juniper process to exit after a restart and loads any inherited
    /// auto-restart history.
    pub fn wait_for_previous() {
        let (wait_pid, history) = parse_restart_args(std::env::args().skip(1));
        let _ = INHERITED_HISTORY.set(history);
        let Some(pid) = wait_pid else { return };
        RESTARTED.store(true, Ordering::SeqCst);
        if pid == std::process::id() {
            return;
        }
        // SAFETY: the handle is only waited on and closed. An already exited process fails to open.
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                WaitForSingleObject(process, 10_000);
                let _ = CloseHandle(process);
            }
        }
    }

    pub fn start() {
        let _ = EPOCH.get_or_init(Instant::now);
        let spawned = thread::Builder::new().name("watchdog".into()).spawn(watch);
        if let Err(error) = spawned {
            crate::journal::warn("watchdog", format!("not started: {error}"));
        }
    }

    fn watch() {
        let mut hang = Hang::default();
        let mut last_mono = Instant::now();
        let mut last_wall = SystemTime::now();
        loop {
            thread::sleep(Duration::from_millis(PERIOD_MS));
            if DISARMED.load(Ordering::SeqCst) {
                return;
            }
            let now_mono = Instant::now();
            let now_wall = SystemTime::now();
            let mono_jump = now_mono.saturating_duration_since(last_mono).as_millis() as u64 > SLEEP_JUMP_MS;
            let wall_jump = match now_wall.duration_since(last_wall) {
                Ok(delta) => delta.as_millis() as u64 > SLEEP_JUMP_MS,
                Err(_) => true,
            };
            last_mono = now_mono;
            last_wall = now_wall;

            if mono_jump || wall_jump {
                RESUME_GRACE_UNTIL_MS.store(monotonic_ms().saturating_add(RESUME_GRACE_MS), Ordering::SeqCst);
                hang.reset();
                continue;
            }
            if POWER_SUSPENDED.load(Ordering::SeqCst)
                || monotonic_ms() < RESUME_GRACE_UNTIL_MS.load(Ordering::SeqCst)
            {
                hang.reset();
                continue;
            }

            let Some(target) = probe_target() else {
                hang.reset();
                continue;
            };
            if hang.should_restart(answers(target), free_memory()) {
                handle_hang();
                return;
            }
        }
    }

    /// Returns the window to probe, or `None` when the window is hidden, minimized, or blocked
    /// by a modal dialog that does not expose a probeable popup.
    fn probe_target() -> Option<HWND> {
        let hwnd = current_window()?;
        // SAFETY: `hwnd` was validated with `IsWindow` inside `current_window`.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            if !IsWindowEnabled(hwnd).as_bool() {
                // A modal dialog owns input; probe its active popup if visible and enabled.
                let popup = GetLastActivePopup(hwnd);
                if popup != hwnd
                    && !popup.is_invalid()
                    && IsWindow(Some(popup)).as_bool()
                    && IsWindowVisible(popup).as_bool()
                    && IsWindowEnabled(popup).as_bool()
                {
                    return Some(popup);
                }
                return None;
            }
        }
        Some(hwnd)
    }

    fn current_window() -> Option<HWND> {
        let cached = CACHED_HWND.load(Ordering::Acquire);
        if cached != 0 {
            let hwnd = HWND(cached as *mut _);
            // SAFETY: checks whether the cached HWND is still a valid live window.
            if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                return Some(hwnd);
            }
            CACHED_HWND.store(0, Ordering::Release);
        }
        let found = find_main_window()?;
        CACHED_HWND.store(found.0 as isize, Ordering::Release);
        Some(found)
    }

    fn handle_hang() {
        let dump = write_hang_minidump();
        match &dump {
            Ok(path) => crate::journal::warn("watchdog", format!("window unresponsive; wrote minidump to {}", path.display())),
            Err(reason) => crate::journal::warn("watchdog", format!("window unresponsive; minidump unavailable: {reason}")),
        }

        let inherited = INHERITED_HISTORY.get().map_or(&[][..], Vec::as_slice);
        let Some(updated_history) = RestartLimiter::record_if_allowed(inherited, unix_secs()) else {
            crate::journal::error(
                "watchdog",
                "auto-restart limit reached (3 restarts within 10 minutes); leaving process for manual intervention",
            );
            crate::journal::flush();
            return;
        };

        crate::journal::warn("watchdog", "restarting after UI freeze");
        crate::journal::flush();
        let history_arg = RestartLimiter::format(&updated_history);
        let started = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .arg(RESTART_AFTER)
                .arg(std::process::id().to_string())
                .arg(RESTART_HISTORY)
                .arg(&history_arg)
                .spawn()
        });
        match started {
            // SAFETY: ends the frozen process immediately; child processes bound to the
            // process Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) exit with it.
            Ok(_) => unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 0);
            },
            Err(error) => {
                crate::journal::error("watchdog", format!("could not restart: {error}"));
                crate::journal::flush();
            }
        }
    }

    /// Writes a compact minidump with thread stacks beside `crash.log` via `dbghelp.dll`.
    fn write_hang_minidump() -> Result<PathBuf, String> {
        type MiniDumpWriteDumpFn = unsafe extern "system" fn(
            HANDLE,
            u32,
            HANDLE,
            u32,
            *const core::ffi::c_void,
            *const core::ffi::c_void,
            *const core::ffi::c_void,
        ) -> BOOL;

        // MiniDumpNormal (0x0000) | MiniDumpWithThreadInfo (0x1000)
        const DUMP_TYPE: u32 = 0x0000_1000;

        let folder = crate::model::app_data();
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let now = time::OffsetDateTime::now_utc();
        let name = format!(
            "hang-{:04}{:02}{:02}-{:02}{:02}{:02}.dmp",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
        );
        let path = folder.join(name);
        let file = File::create(&path).map_err(|error| error.to_string())?;

        // SAFETY: dynamically loads dbghelp.dll and invokes MiniDumpWriteDump with valid handles.
        let ok = unsafe {
            let module = LoadLibraryW(w!("dbghelp.dll")).map_err(|error| error.to_string())?;
            let result = match GetProcAddress(module, s!("MiniDumpWriteDump")) {
                Some(symbol) => {
                    let write_dump: MiniDumpWriteDumpFn = std::mem::transmute(symbol);
                    write_dump(
                        GetCurrentProcess(),
                        std::process::id(),
                        HANDLE(file.as_raw_handle()),
                        DUMP_TYPE,
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                    )
                    .as_bool()
                }
                None => false,
            };
            let _ = FreeLibrary(module);
            result
        };
        let _ = file.sync_all();
        drop(file);
        if !ok {
            let _ = std::fs::remove_file(&path);
            return Err("MiniDumpWriteDump returned false".into());
        }
        prune_old_dumps(&folder, MAX_DUMPS);
        Ok(path)
    }

    fn process_of(window: HWND) -> u32 {
        let mut pid = 0;
        // SAFETY: the pointer is valid for the duration of the call.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        pid
    }

    fn find_main_window() -> Option<HWND> {
        unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> BOOL {
            // SAFETY: `found` points to the stack `Option<HWND>` alive while EnumWindows runs.
            unsafe {
                let unowned = match GetWindow(window, GW_OWNER) {
                    Ok(owner) => owner.is_invalid(),
                    Err(_) => true,
                };
                let ours = process_of(window) == std::process::id() && IsWindowVisible(window).as_bool() && unowned;
                if ours {
                    *(found.0 as *mut Option<HWND>) = Some(window);
                }
                BOOL::from(!ours)
            }
        }
        let mut found: Option<HWND> = None;
        // SAFETY: the callback only writes through the pointer to `found`.
        // Stopping enumeration early returns an error, so the return value is ignored.
        let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut found) as isize)) };
        found
    }

    fn answers(window: HWND) -> bool {
        // SAFETY: WM_NULL carries no payload and has no side effects.
        let result = unsafe { SendMessageTimeoutW(window, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 500, None) };
        result.0 != 0
    }

    fn free_memory() -> u64 {
        let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: `dwLength` is initialized to the struct size as required by Win32.
        match unsafe { GlobalMemoryStatusEx(&mut status) } {
            Ok(()) => status.ullAvailPhys,
            Err(_) => u64::MAX,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_only_after_a_long_silence_with_memory_free() {
        let mut hang = Hang::default();
        for _ in 1..HUNG_CHECKS {
            assert!(!hang.should_restart(false, NEEDED_MEMORY));
        }
        assert!(!hang.should_restart(false, NEEDED_MEMORY - 1), "low memory delays restart");
        assert!(hang.should_restart(false, NEEDED_MEMORY));
        assert!(!hang.should_restart(true, NEEDED_MEMORY), "window recovered");
        assert!(!hang.should_restart(false, NEEDED_MEMORY), "counter resets after recovery");
        hang.reset();
        assert_eq!(hang.checks, 0);
    }

    #[test]
    fn restart_limiter_stops_infinite_loops_and_resets_after_cooldown() {
        let t0 = 1_700_000_000;
        let h1 = RestartLimiter::record_if_allowed(&[], t0).unwrap();
        assert_eq!(h1, vec![t0]);
        let h2 = RestartLimiter::record_if_allowed(&h1, t0 + 35).unwrap();
        let h3 = RestartLimiter::record_if_allowed(&h2, t0 + 70).unwrap();
        assert_eq!(h3.len(), MAX_AUTO_RESTARTS);
        assert!(RestartLimiter::record_if_allowed(&h3, t0 + 105).is_none(), "4th restart within 10 min is blocked");
        // After the first entry ages out of the sliding window, restarting is allowed again.
        let h4 = RestartLimiter::record_if_allowed(&h3, t0 + RESTART_WINDOW_SECS + 1).unwrap();
        assert_eq!(h4, vec![t0 + 35, t0 + 70, t0 + RESTART_WINDOW_SECS + 1]);
    }

    #[test]
    fn restart_history_round_trips_and_ignores_garbage() {
        let parsed = RestartLimiter::parse("1700000000,bad,-5,0, 1700000060 ");
        assert_eq!(parsed, vec![1_700_000_000, 1_700_000_060]);
        assert_eq!(RestartLimiter::format(&parsed), "1700000000,1700000060");
    }

    #[test]
    fn restart_args_parse_pid_and_history() {
        let (pid, history) = parse_restart_args(
            ["--restart-after", "4242", "--restart-history", "1700000000,1700000060"]
                .into_iter()
                .map(str::to_owned),
        );
        assert_eq!(pid, Some(4242));
        assert_eq!(history, vec![1_700_000_000, 1_700_000_060]);
        assert_eq!(parse_restart_args(Vec::<String>::new()), (None, Vec::new()));
    }

    #[test]
    fn old_hang_dumps_are_rotated_to_cap() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "hang-20261226-100000.dmp",
            "hang-20261226-100100.dmp",
            "hang-20261226-100200.dmp",
            "hang-20261226-100300.dmp",
            "hang-20261226-100400.dmp",
            "crash.log",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        prune_old_dumps(dir.path(), MAX_DUMPS);
        let mut remaining: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        remaining.sort();
        assert_eq!(
            remaining,
            vec![
                "crash.log",
                "hang-20261226-100200.dmp",
                "hang-20261226-100300.dmp",
                "hang-20261226-100400.dmp",
            ]
        );
    }
}
