#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
mod artist_data;
mod audio_eq;
mod catalog;
mod cloud_upload;
mod core;
mod covers;
mod credentials;
mod desktop;
mod discord;
mod engine;
mod file_dialog;
mod listen_together;
mod i18n;
mod instance;
mod journal;
mod lyrics;
mod model;
mod motion;
mod offline;
mod queue_smart;
mod radio;
mod release;
mod session;
mod signal_path;
mod spotify;
mod stats;
mod update;
mod watchdog;
mod yandex;

fn main() {
    #[cfg(windows)]
    if update::handle_startup() {
        return;
    }
    #[cfg(windows)]
    watchdog::wait_for_previous();
    // A second launch brings the open window forward instead of opening another.
    if !instance::claim() {
        return;
    }
    let run = journal::start();
    #[cfg(windows)]
    watchdog::start();
    desktop::launch();
    drop(run);
}

