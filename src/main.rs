#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
mod artist_data;
mod catalog;
mod core;
mod credentials;
mod desktop;
mod discord;
mod engine;
mod listen_together;
mod i18n;
mod instance;
mod journal;
mod lyrics;
mod model;
mod motion;
mod radio;
mod release;
mod session;
mod spotify;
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
    #[cfg(windows)]
    watchdog::spawn_if_requested();
}

