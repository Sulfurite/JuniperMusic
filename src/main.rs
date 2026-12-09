#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
mod artist_data;
mod catalog;
mod core;
mod crash;
mod credentials;
mod desktop;
mod discord;
mod engine;
mod listen_together;
mod i18n;
mod lyrics;
mod model;
mod motion;
mod music_video;
mod radio;
mod release;
mod session;
mod spotify;
mod yandex;

fn main() {
    let _run = crash::record();
    desktop::launch();
}

