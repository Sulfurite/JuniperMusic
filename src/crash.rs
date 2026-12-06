//! A release build has no console, so a panic would close the window without a trace.
//! Every panic, and how each run ended, is written to `crash.log` in the app data folder.

use std::{
    backtrace::Backtrace,
    fs::OpenOptions,
    io::Write,
    panic,
    sync::atomic::{AtomicBool, Ordering},
};

const MAX_LOG: u64 = 512 * 1024;

/// Dropped when the event loop returns; a run that ends without `exit` in the log was killed.
pub struct Run;

pub fn record() -> Run {
    let path = crate::model::app_data().join("crash.log");
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > MAX_LOG) {
        _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    write(&format!("start {} pid {}", env!("CARGO_PKG_VERSION"), std::process::id()));
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // A panic while a backtrace is being captured must not recurse.
        static WRITING: AtomicBool = AtomicBool::new(false);
        if !WRITING.swap(true, Ordering::SeqCst) {
            let thread = std::thread::current();
            write(&format!(
                "panic in {}: {info}\n{}",
                thread.name().unwrap_or("unnamed thread"),
                Backtrace::force_capture()
            ));
            WRITING.store(false, Ordering::SeqCst);
        }
        default(info);
    }));
    Run
}

/// Records a failure that did not crash but needs diagnosing. Never pass tokens or keys.
pub fn note(message: &str) {
    write(&format!("note {message}"));
}

impl Drop for Run {
    fn drop(&mut self) {
        write(if std::thread::panicking() { "exit after panic" } else { "exit" });
    }
}

fn write(message: &str) {
    let folder = crate::model::app_data();
    _ = std::fs::create_dir_all(&folder);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(folder.join("crash.log")) {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        _ = writeln!(file, "[{time}] {message}");
    }
}
