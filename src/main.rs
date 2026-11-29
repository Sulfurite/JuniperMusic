#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod art;
mod catalog;
mod core;
mod engine;
mod login;
mod lyrics;
mod model;
mod release;
mod session;
mod skin;
mod ui;

use eframe::egui;
use model::{APP_NAME, Settings, settings_path};

fn main() -> eframe::Result {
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
