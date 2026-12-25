//! MoBe Match: puts two video files side by side, to see whether they are the same episode
//! or movie, and which one is right.

pub mod app;
pub mod compare;
pub mod folders;
pub mod identify;
pub mod mpv;
pub mod picture;
pub mod sound;
pub mod system;
pub mod theme;
pub mod titles;
pub mod tmdb;
pub mod update;
pub mod widgets;

pub const APP_NAME: &str = "MoBe Match";
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon256.png");
