//! What the app asks of Windows itself.

use std::path::Path;
use std::process::Command;

use eframe::egui::{self, Pos2};

/// Opens the file's folder with the file selected.
pub fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer wants the quotes around the path only, not around the whole argument.
        let mut select = std::ffi::OsString::from("/select,\"");
        select.push(path);
        select.push("\"");
        let _ = Command::new("explorer").raw_arg(select).spawn();
    }
    #[cfg(not(windows))]
    let _ = Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
}

/// Where the mouse is in the window. While files are dragged in from Explorer, Windows
/// doesn't tell the window that the mouse moves, so it has to be asked.
pub fn mouse(ctx: &egui::Context) -> Option<Pos2> {
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point) }.ok()?;
        let window = ctx.input(|i| i.viewport().inner_rect)?;
        let scale = ctx.pixels_per_point();
        Some((Pos2::new(point.x as f32 / scale, point.y as f32 / scale) - window.min).to_pos2())
    }
    #[cfg(not(windows))]
    ctx.input(|i| i.pointer.latest_pos())
}
