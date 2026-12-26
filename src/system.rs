//! What the app asks of Windows itself.

use std::path::Path;
use std::process::Command;

use eframe::egui::{self, Pos2};
use raw_window_handle::RawWindowHandle;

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

/// Frees the window from the side or corner of the screen it was snapped to. Its size is then
/// the one from before that.
pub fn unsnap(window: Option<RawWindowHandle>) {
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
        let Some(RawWindowHandle::Win32(window)) = window else { return };
        let window = HWND(window.hwnd.get() as _);
        let size = |r: RECT| (r.right - r.left, r.bottom - r.top);
        let mut now = RECT::default();
        let mut kept = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            // Hidden while the app starts.
            if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || IsZoomed(window).as_bool() {
                return;
            }
            if GetWindowRect(window, &mut now).is_err() || GetWindowPlacement(window, &mut kept).is_err() {
                return;
            }
            // Only a snapped window has another size than the one that's kept for it.
            if size(now) != size(kept.rcNormalPosition) {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}
