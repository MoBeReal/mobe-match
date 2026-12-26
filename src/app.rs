//! What the app does: takes the files and folders, and keeps the comparisons of them going.
//! What is found out about two files is in `app/comparison.rs`, and how it all looks is in
//! `app/view.rs`. `app/season.rs` has all episodes of one or two folders on one screen.

mod comparison;
mod season;
mod view;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, TextureId, Vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};

use self::comparison::{Comparison, Tools};
use crate::folders::{self, Matches, is_kind};
use crate::mpv::{self, Lib, Screen, Target};
use crate::system;
use crate::theme::{self, ThemeChoice};
use crate::update::{Restart, Updater};

/// The window without files.
pub const EMPTY_SIZE: [f32; 2] = [480.0, 250.0];
const LOADED_SIZE: [f32; 2] = [660.0, 730.0];
/// With all episodes on one screen.
const WIDE_SIZE: [f32; 2] = [1440.0, 860.0];
/// The file types that can be dropped.
const VIDEOS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "mts", "webm", "mpg", "mpeg", "flv", "ogm", "ogv", "divx",
    "vob", "3gp", "asf", "rmvb",
];
const SUBTITLES: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "sup"];
const NAMES: [&str; 2] = ["A", "B"];

/// Saved between runs.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on_top: bool,
    subtitles: bool,
    /// Which file is heard: 0 for A, 1 for B.
    sound: Option<usize>,
    snapshots: bool,
    episode: bool,
    theme: ThemeChoice,
    tmdb_key: String,
    /// Look for a new version when the app starts, and install it.
    auto_update: bool,
    /// The size of the window with files open.
    size: [f32; 2],
    /// Compare all episodes of two folders on one screen, instead of one by one.
    all: bool,
    /// The size of the window with all episodes.
    wide_size: [f32; 2],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on_top: true,
            subtitles: false,
            sound: Some(0),
            snapshots: true,
            episode: true,
            theme: ThemeChoice::System,
            tmdb_key: String::new(),
            auto_update: true,
            size: LOADED_SIZE,
            all: false,
            wide_size: WIDE_SIZE,
        }
    }
}

/// Two folders whose episodes are compared, or one whose episodes are checked against the
/// official pictures. One by one or all on one screen.
#[derive(Default)]
struct Review {
    folders: [Option<PathBuf>; 2],
    /// Only the first folder, without another one to compare it with.
    single: bool,
    /// All episodes on one screen. A single folder begins that way, whatever the settings say.
    all: bool,
    /// Goes up when the folders change, so that late answers are ignored.
    request: u64,
    /// While the folders are being read.
    looking: bool,
    matches: Matches,
    /// Which of the pairs is open.
    at: usize,
    /// The files to begin with, instead of the first pair.
    first: Vec<PathBuf>,
    /// What was found out about each pair, except the one that's open. `None` until it's begun.
    rows: Vec<Option<Comparison>>,
    /// Look in all of them for the official pictures.
    identify: bool,
    /// Which rows can be seen. They go first.
    visible: std::ops::Range<usize>,
    /// Bring the open one into view.
    show: bool,
}

impl Review {
    /// Forgets the folders.
    fn end(&mut self) {
        *self = Self { request: self.request + 1, ..Self::default() };
    }

    /// The pair to open when the folders have been read.
    fn start(&self) -> usize {
        let is = |file: &PathBuf| self.first.contains(file);
        let pairs = || self.matches.pairs.iter();
        let both = pairs().position(|p| p.files.iter().flatten().all(is));
        both.or_else(|| pairs().position(|p| p.files.iter().flatten().any(is))).unwrap_or(0)
    }
}

pub struct App {
    settings: Settings,
    applied_dark: Option<bool>,
    applied_on_top: Option<bool>,
    tools: Rc<Tools>,
    /// The two files that are open to be watched.
    current: Comparison,
    review: Review,
    /// What the players draw in. Made once, because egui keeps the textures.
    targets: [Option<(Target, TextureId)>; 2],
    /// What two folders have in common, with the number of the request.
    tx: Sender<(u64, Result<Matches, String>)>,
    rx: Receiver<(u64, Result<Matches, String>)>,
    /// Files and folders chosen with the file dialog, and the side they are for.
    chosen: Arc<Mutex<Vec<(usize, PathBuf)>>>,
    /// From the command line; opened once the window is there.
    waiting: Vec<PathBuf>,
    started: bool,
    message: Option<String>,
    window: Option<RawWindowHandle>,
    /// When the app last gave the window another size.
    resized: Instant,
    show_settings: bool,
    /// `None` if the app can't tell where its own file is.
    updater: Option<Updater>,
    restart: Restart,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        files: Vec<PathBuf>,
        updater: Option<Updater>,
        restart: Restart,
    ) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        std::thread::spawn(mpv::clean_up);
        if let Some(updater) = &updater {
            updater.clean_up();
            // Builds made while working on the app stay what they are.
            if settings.auto_update && (cfg!(not(debug_assertions)) || std::env::var_os("MOBE_MATCH_UPDATES").is_some())
            {
                updater.start(&cc.egui_ctx);
            }
        }
        let (tx, rx) = channel();
        let screen = Screen {
            gl: cc.gl.clone().expect("the window is drawn with OpenGL"),
            get_proc_address: {
                let get = cc.get_proc_address.clone().expect("the window is drawn with OpenGL");
                Arc::new(move |name| get(name))
            },
            ctx: cc.egui_ctx.clone(),
        };
        let tools = Tools::new(Lib::load(), screen);
        Self {
            settings,
            applied_dark: None,
            applied_on_top: None,
            current: Comparison::new(&tools),
            tools,
            review: Review::default(),
            targets: [None, None],
            tx,
            rx,
            chosen: Arc::default(),
            waiting: files,
            started: false,
            message: None,
            window: cc.window_handle().ok().map(|w| w.as_raw()),
            resized: Instant::now(),
            show_settings: false,
            updater,
            restart,
        }
    }

    // ----- files -----

    fn empty(&self) -> bool {
        self.current.empty()
    }

    /// Whether there is nothing to reset.
    fn idle(&self) -> bool {
        self.empty() && self.review.folders.iter().all(Option::is_none)
    }

    /// Whether all episodes of the folders are shown on one screen.
    fn showing_all(&self) -> bool {
        self.review.all && !self.review.matches.pairs.is_empty()
    }

    /// Files or folders that were dropped or chosen. `on` is the side under the mouse.
    fn take_files(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, on: Option<usize>) {
        self.message = None;
        let (folders, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| p.is_dir());
        if !folders.is_empty() {
            self.take_folders(folders, files, on);
            return;
        }
        let (videos, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| is_kind(p, VIDEOS));
        if videos.len() == 1 && self.showing_all() {
            self.message = Some("Open an episode first, then drop another file next to it.".into());
            return;
        }
        // One other file can be tried in the middle of a season, which then goes on.
        if videos.len() > 1 || (videos.len() == 1 && self.review.matches.pairs.is_empty()) {
            self.review.end();
        }
        match videos.as_slice() {
            [] => {}
            [one] => {
                // On the side it was dropped on; otherwise on the free one.
                let free = self.current.sides.iter().position(Option::is_none);
                match on.or(free) {
                    Some(side) => self.open(ctx, side, one),
                    None => self.message = Some("Drop the file on the side you want to replace.".into()),
                }
            }
            [first, second, rest @ ..] => {
                self.open(ctx, 0, first);
                self.open(ctx, 1, second);
                if !rest.is_empty() {
                    self.message = Some("Only the first two files were opened.".into());
                }
            }
        }
        if !videos.is_empty() {
            self.current.look_up_names(&self.settings.tmdb_key);
        }
        for path in others {
            if is_kind(&path, SUBTITLES) {
                let side = on.or(if self.current.sides[0].is_some() { Some(0) } else { Some(1) });
                let player = |s: usize| self.current.sides[s].as_ref()?.player.as_ref();
                if let Some(player) = side.and_then(player) {
                    player.add_subtitles(&path);
                    self.settings.subtitles = true;
                    self.current.show_subtitles(true);
                } else {
                    self.message = Some("Drop the video first, then its subtitles.".into());
                }
            } else {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.message = Some(format!("\"{name}\" isn't a video file."));
            }
        }
    }

    /// Folders that were dropped or chosen. With one for each side, their episodes are compared.
    /// One by one, that begins with the one that `first` is of.
    fn take_folders(&mut self, folders: Vec<PathBuf>, first: Vec<PathBuf>, on: Option<usize>) {
        let chosen = &mut self.review.folders;
        match folders.as_slice() {
            [] => return,
            [one] => {
                let Some(side) = on.or(chosen.iter().position(Option::is_none)) else {
                    self.message = Some("Drop the folder on the side you want to replace.".into());
                    return;
                };
                if chosen[1 - side].as_ref() == Some(one) {
                    self.message = Some("That folder is already on the other side.".into());
                    return;
                }
                chosen[side] = Some(one.clone());
            }
            [a, b, rest @ ..] => {
                *chosen = [Some(a.clone()), Some(b.clone())];
                if !rest.is_empty() {
                    self.message = Some("Only the first two folders are compared.".into());
                }
            }
        }
        self.review.first = first;
        self.look_through();
    }

    /// The folder that was dropped, while the other one isn't there yet.
    fn lone_folder(&self) -> Option<usize> {
        match &self.review.folders {
            [Some(_), None] if !self.review.single => Some(0),
            [None, Some(_)] => Some(1),
            _ => None,
        }
    }

    /// Goes on with this folder only: its episodes are checked against the official pictures.
    fn check_alone(&mut self, side: usize) {
        self.message = None;
        self.review.folders = [self.review.folders[side].take(), None];
        self.review.single = true;
        self.look_through();
    }

    /// Reads the folders, in the background because they can be on the network.
    fn look_through(&mut self) {
        let folders = match &self.review.folders {
            [Some(a), Some(b)] => (a.clone(), Some(b.clone())),
            [Some(a), None] if self.review.single => (a.clone(), None),
            // Without files, the window itself asks for the other one.
            [Some(_), None] | [None, Some(_)] if !self.empty() || self.showing_all() => {
                let other = usize::from(self.review.folders[0].is_some());
                self.message = Some(format!("Now drop the folder to compare it with on {}.", NAMES[other]));
                return;
            }
            _ => return,
        };
        self.review.single = folders.1.is_none();
        self.review.request += 1;
        self.review.looking = true;
        let (tx, ctx, request) = (self.tx.clone(), self.tools.screen.ctx.clone(), self.review.request);
        std::thread::spawn(move || {
            let result = match folders {
                (a, Some(b)) => folders::compare(&[a, b], VIDEOS),
                (a, None) => folders::episodes(&a, VIDEOS),
            };
            let _ = tx.send((request, result));
            ctx.request_repaint();
        });
    }

    fn looked_through(&mut self, ctx: &egui::Context, result: Result<Matches, String>) {
        self.review.looking = false;
        // The open pair stays, but without a place in the list.
        self.review.matches = Matches::default();
        self.review.rows.clear();
        self.review.identify = false;
        match result {
            Err(e) => {
                self.message = Some(e);
                self.review.single = false;
            }
            Ok(matches) if matches.pairs.is_empty() => {
                let single = std::mem::take(&mut self.review.single);
                let what = if single { "No episode was found in the folder" } else { "No episode is in both folders" };
                self.message = Some(format!("{what}, going by names such as S01E01."));
            }
            Ok(matches) => {
                self.review.rows.resize_with(matches.pairs.len(), || None);
                self.review.matches = matches;
                // Checking them is all there is to do with one folder, so that begins right away.
                self.review.identify = self.review.single;
                self.review.all = self.review.single || self.settings.all;
                let message = self.message.take();
                if self.review.all {
                    self.current = Comparison::new(&self.tools);
                    self.review.at = 0;
                    self.review.show = true;
                    self.fit_window(ctx);
                } else {
                    self.open_pair(ctx, self.review.start());
                }
                self.message = self.message.take().or(message);
            }
        }
    }

    /// Opens an episode of the folders.
    fn open_pair(&mut self, ctx: &egui::Context, at: usize) {
        let Some(pair) = self.review.matches.pairs.get(at) else { return };
        let files = pair.files.clone();
        self.message = None;
        let was_empty = self.empty();
        self.leave_pair();
        self.review.at = at;
        self.review.show = true;
        // What is already known about it stays.
        if let Some(known) = self.review.rows[at].take() {
            self.current = known;
            self.current.watch();
        } else {
            for (side, file) in files.iter().enumerate() {
                if let Some(file) = file {
                    self.current.open(side, file, true);
                }
            }
            self.current.look_up_names(&self.settings.tmdb_key);
        }
        if was_empty && !self.review.all {
            self.fit_window(ctx);
        }
    }

    /// Closes the videos of the open pair, and keeps what was found out about it.
    fn leave_pair(&mut self) {
        let mut left = std::mem::replace(&mut self.current, Comparison::new(&self.tools));
        let at = self.review.at;
        // Not when another file was dropped on one side.
        if !self.review.matches.pairs.get(at).is_some_and(|p| left.is_of(&p.files)) {
            return;
        }
        if left.finished() {
            left.put_away();
        } else if self.review.all {
            left.unwatch();
        } else {
            return;
        }
        self.review.rows[at] = Some(left);
    }

    fn open(&mut self, ctx: &egui::Context, side: usize, path: &std::path::Path) {
        let was_empty = self.empty();
        self.current.open(side, path, true);
        if was_empty && !self.empty() {
            self.fit_window(ctx);
        }
    }

    /// Gives the window the size it had the last time it showed the same kind of thing.
    fn fit_window(&mut self, ctx: &egui::Context) {
        let all = self.showing_all();
        let size = if all { self.settings.wide_size } else { self.settings.size };
        let size = Vec2::from(size).max(Vec2::new(520.0, 420.0));
        let (monitor, window) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect));
        let size = monitor.filter(|m| m.x > 0.0 && m.y > 0.0).map_or(size, |m| size.min(m * 0.92));
        self.resize(ctx, size);
        // A much larger window can end up partly outside the screen. Another screen than the
        // first one is left alone, because its place isn't known.
        if let (true, Some(monitor), Some(window)) = (all, monitor, window)
            && window.min.x >= 0.0
            && window.min.y >= 0.0
            && window.min.x < monitor.x
            && window.min.y < monitor.y
        {
            let room = (monitor - size - Vec2::new(16.0, 72.0)).max(Vec2::ZERO);
            let place = window.min.min(room.to_pos2());
            if place != window.min {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(place));
            }
        }
    }

    fn resize(&mut self, ctx: &egui::Context, size: Vec2) {
        self.resized = Instant::now();
        // While it's maximized or snapped, Windows keeps an earlier size for it, and would
        // give it that one back as soon as it's moved.
        system::unsnap(self.window);
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    /// Back to the start: no files. Nothing on the disk changes.
    fn reset(&mut self, ctx: &egui::Context) {
        if self.idle() {
            return;
        }
        self.review.end();
        self.current = Comparison::new(&self.tools);
        self.message = None;
        self.resize(ctx, EMPTY_SIZE.into());
    }

    /// Closes the app and starts the new version with the same files.
    fn restart(&mut self, ctx: &egui::Context) {
        let Some(updater) = &self.updater else { return };
        // A single file always opens as A.
        let files = self.current.sides.iter().flatten().map(|s| s.path.clone());
        let reviewing = !self.review.matches.pairs.is_empty();
        let folders = self.review.folders.iter().flatten().filter(|_| reviewing).cloned();
        self.restart.ask(updater.program(), folders.chain(files).collect());
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    // ----- background work -----

    /// Takes in what the players and the other threads have to say.
    fn update(&mut self, ctx: &egui::Context) {
        // The last size and place are remembered, but the app starts without files, so small.
        if !std::mem::replace(&mut self.started, true) && !self.waiting.iter().any(|p| !p.is_dir()) {
            self.resize(ctx, EMPTY_SIZE.into());
        }
        if !self.waiting.is_empty() {
            let files = std::mem::take(&mut self.waiting);
            self.take_files(ctx, files, None);
            // There is no other one to wait for.
            if let Some(side) = self.lone_folder() {
                self.check_alone(side);
            }
        }
        let chosen = std::mem::take(&mut *self.chosen.lock().unwrap());
        for (side, path) in chosen {
            self.take_files(ctx, vec![path], Some(side));
        }

        while let Ok((request, result)) = self.rx.try_recv() {
            if request == self.review.request {
                self.looked_through(ctx, result);
            }
        }
        self.current.update(ctx, &self.settings);
        if self.showing_all() {
            self.work_through(ctx);
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dark = match self.settings.theme {
            ThemeChoice::System => ctx.system_theme() == Some(egui::Theme::Dark),
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        };
        if self.applied_dark != Some(dark) {
            theme::apply_style(&ctx, dark);
            self.applied_dark = Some(dark);
        }
        if self.applied_on_top != Some(self.settings.on_top) {
            self.applied_on_top = Some(self.settings.on_top);
            let level = if self.settings.on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }
        self.update(&ctx);
        self.keyboard(&ctx);
        self.view(ui, frame);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The players draw with the window's OpenGL, so they go first.
        self.review.end();
        self.current = Comparison::new(&self.tools);
        for (target, _) in self.targets.iter_mut().filter_map(Option::take) {
            target.free(false);
        }
    }
}
