// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! `mobe-match.exe` opens the window. `mobe-match.exe "A.mkv" "B.mkv"` also opens the files.

use eframe::egui;
use mobe_match::{APP_NAME, ICON_PNG, app};

fn main() -> eframe::Result {
    let files = std::env::args_os().skip(1).map(Into::into).collect();
    let icon = image::load_from_memory(ICON_PNG).expect("the icon is a valid PNG").to_rgba8();
    let (width, height) = icon.dimensions();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size(app::EMPTY_SIZE)
            .with_min_inner_size(app::EMPTY_SIZE)
            .with_icon(egui::IconData { rgba: icon.into_raw(), width, height }),
        // The place is remembered, the size depends on whether files are open.
        persist_window: true,
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(app::App::new(cc, files)))))
}
