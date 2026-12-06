#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
#[cfg(feature = "dioxus-app")]
mod artist_data;
mod catalog;
mod core;
#[cfg(feature = "dioxus-app")]
mod crash;
#[cfg(any(feature = "dioxus-app", test))]
mod credentials;
#[cfg(all(feature = "blitz-ui", feature = "dioxus-ui"))]
compile_error!("Select either blitz-ui or dioxus-ui as the desktop renderer");
#[cfg(feature = "dioxus-app")]
mod desktop;
mod discord;
mod engine;
#[cfg(feature = "legacy-ui")]
mod login;
mod lyrics;
mod model;
mod motion;
mod radio;
mod release;
mod session;
#[cfg(feature = "dioxus-app")]
mod spotify;
#[cfg(feature = "legacy-ui")]
mod skin;
#[cfg(feature = "legacy-ui")]
mod ui;
#[cfg(feature = "dioxus-app")]
mod yandex;
#[cfg(feature = "dioxus-app")]
mod youtube;

#[cfg(feature = "legacy-ui")]
use eframe::egui;
#[cfg(feature = "legacy-ui")]
use model::{APP_NAME, Settings, settings_path};

#[cfg(feature = "legacy-ui")]
fn run_legacy() -> eframe::Result {
    let settings_file = settings_path();
    let settings = Settings::load(&settings_file);
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/juniper.png"))
        .expect("Juniper window icon");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_icon(icon)
            .with_decorations(false)
            .with_inner_size(settings.window)
            .with_min_inner_size([650.0, 500.0]),
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |context| Ok(Box::new(ui::Juniper::new(context, settings, settings_file)))),
    )
}

#[cfg(feature = "dioxus-app")]
fn main() {
    #[cfg(feature = "youtube-video")]
    if let Some((id, title)) = youtube::player::requested() {
        youtube::player::run(&id, &title);
        return;
    }
    #[cfg(feature = "legacy-ui")]
    if std::env::args_os().any(|arg| arg == "--legacy-ui") {
        run_legacy().expect("start legacy interface");
        return;
    }
    let _run = crash::record();
    desktop::launch();
}

#[cfg(all(feature = "legacy-ui", not(feature = "dioxus-app")))]
fn main() -> eframe::Result {
    run_legacy()
}
