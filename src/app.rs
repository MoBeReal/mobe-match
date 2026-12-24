//! What the app does: opens the two files, keeps them in step, and runs the checks.
//! How it looks is in `app/view.rs`.

mod view;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, TextureHandle, TextureId, Vec2};
use serde::{Deserialize, Serialize};

use crate::mpv::{self, Lib, Player, Screen, Stills, Target, Use};
use crate::picture::{self, Look};
use crate::sound::{self, Link, Verdict};
use crate::theme::{self, ThemeChoice};
use crate::titles::{self, Claim};
use crate::tmdb::{Choice, Client, Official};

/// The window without files.
pub const EMPTY_SIZE: [f32; 2] = [480.0, 250.0];
const LOADED_SIZE: [f32; 2] = [660.0, 700.0];
/// Snapshots per file.
const SHOTS: usize = 6;
/// Twice the size of the still pictures.
const STILL_SIZE: [u32; 2] = [640, 360];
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
    /// The size of the window with files open.
    size: [f32; 2],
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
            size: LOADED_SIZE,
        }
    }
}

/// What a still picture is for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Shot(usize),
    Search(Pass),
}

/// The steps of the search for the official pictures.
#[derive(Clone, Copy, PartialEq, Default)]
enum Pass {
    /// Keyframes only, which is fast. Most new shots start with one.
    #[default]
    Quick,
    /// Every two seconds or so, when the first pass found nothing.
    Thorough,
    /// All around the best places.
    Close,
}

/// The frame that looks most like an official picture.
struct Best {
    score: f32,
    time: f64,
    /// Which official picture.
    picture: usize,
    texture: TextureHandle,
}

#[derive(Default)]
struct Search {
    asked: usize,
    done: usize,
    /// The best scores so far and their times.
    top: Vec<(f32, f64)>,
    best: Option<Best>,
    pass: Pass,
    finished: bool,
}

/// One of the two files.
struct Side {
    path: PathBuf,
    name: String,
    bytes: u64,
    claim: Claim,
    player: Player,
    /// Set once the file is open and its first picture is there.
    started: bool,
    stills: Option<Stills<Purpose>>,
    shots: [Option<TextureHandle>; SHOTS],
    subtitle: Option<i64>,
    /// Subtitle tracks there were the last time; a new one was dropped on the file.
    subtitle_count: usize,
    search: Option<Search>,
}

enum Message {
    /// How far apart the two files are, or why that can't be told.
    Sound(Result<Verdict, String>),
    Official(Box<Result<Official, String>>),
}

enum Episode {
    Nothing,
    Loading,
    Failed(String),
    Found(Box<Official>, Vec<TextureHandle>, Arc<Vec<Look>>),
}

/// The background check of the soundtracks.
enum Check {
    Waiting,
    Running,
    Done(Result<Verdict, String>),
}

pub struct App {
    settings: Settings,
    applied_dark: Option<bool>,
    applied_on_top: Option<bool>,
    lib: Result<Arc<Lib>, String>,
    screen: Screen,
    sides: [Option<Side>; 2],
    /// What the players draw in. Made once, because egui keeps the textures.
    targets: [Option<(Target, TextureId)>; 2],
    /// Where the comparison is, in A's time.
    now: f64,
    link: Link,
    /// The user moved B against A, so the sound check leaves it alone.
    link_by_hand: bool,
    playing: bool,
    /// The last time the two were brought back in step while playing.
    corrected: Instant,
    /// When to go to the exact place, after quick jumps.
    settle: Option<Instant>,
    check: Check,
    cancel: Arc<AtomicBool>,
    /// Goes up when the files change, so that late answers are ignored.
    generation: u64,
    episode: Episode,
    episode_generation: u64,
    /// The fields to look something else up.
    editing: bool,
    edit: (String, String, String, String),
    tx: Sender<(u64, Message)>,
    rx: Receiver<(u64, Message)>,
    /// Files chosen with the file dialog, and the side they are for.
    chosen: Arc<Mutex<Vec<(usize, PathBuf)>>>,
    /// From the command line; opened once the window is there.
    waiting: Vec<PathBuf>,
    started: bool,
    message: Option<String>,
    show_settings: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        std::thread::spawn(mpv::clean_up);
        let (tx, rx) = channel();
        let screen = Screen {
            gl: cc.gl.clone().expect("the window is drawn with OpenGL"),
            get_proc_address: {
                let get = cc.get_proc_address.clone().expect("the window is drawn with OpenGL");
                Arc::new(move |name| get(name))
            },
            ctx: cc.egui_ctx.clone(),
        };
        Self {
            settings,
            applied_dark: None,
            applied_on_top: None,
            lib: Lib::load(),
            screen,
            sides: [None, None],
            targets: [None, None],
            now: 0.0,
            link: Link::default(),
            link_by_hand: false,
            playing: false,
            corrected: Instant::now(),
            settle: None,
            check: Check::Waiting,
            cancel: Arc::default(),
            generation: 0,
            episode: Episode::Nothing,
            episode_generation: 0,
            editing: false,
            edit: Default::default(),
            tx,
            rx,
            chosen: Arc::default(),
            waiting: files,
            started: false,
            message: None,
            show_settings: false,
        }
    }

    // ----- files -----

    fn empty(&self) -> bool {
        self.sides.iter().all(Option::is_none)
    }

    /// Files that were dropped or chosen. `on` is the side under the mouse.
    fn take_files(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, on: Option<usize>) {
        self.message = None;
        let is = |path: &Path, kinds: &[&str]| {
            path.extension().is_some_and(|e| kinds.contains(&e.to_string_lossy().to_lowercase().as_str()))
        };
        let (videos, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| is(p, VIDEOS) && !p.is_dir());
        match videos.as_slice() {
            [] => {}
            [one] => {
                // On the side it was dropped on; otherwise on the free one.
                let free = self.sides.iter().position(Option::is_none);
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
        for path in others {
            if is(&path, SUBTITLES) {
                let side = on.or(if self.sides[0].is_some() { Some(0) } else { Some(1) });
                if let Some(side) = side.and_then(|s| self.sides[s].as_mut()) {
                    side.player.add_subtitles(&path);
                    self.settings.subtitles = true;
                    self.sides.iter().flatten().for_each(|s| s.player.show_subtitles(true));
                } else {
                    self.message = Some("Drop the video first, then its subtitles.".into());
                }
            } else {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.message = Some(format!("\"{name}\" isn't a video file."));
            }
        }
    }

    fn open(&mut self, ctx: &egui::Context, side: usize, path: &Path) {
        let Ok(lib) = &self.lib else { return };
        let was_empty = self.empty();
        let lib = lib.clone();
        self.close(side);
        match Player::new(&lib, &self.screen, path, Use::Watch) {
            Ok(player) => {
                self.sides[side] = Some(Side {
                    name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    bytes: 0,
                    claim: titles::read(path),
                    path: path.to_owned(),
                    player,
                    started: false,
                    stills: None,
                    shots: Default::default(),
                    subtitle: None,
                    subtitle_count: 0,
                    search: None,
                });
                if was_empty {
                    let size = Vec2::from(self.settings.size).max(Vec2::new(520.0, 420.0));
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                }
                self.look_up_if_new();
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Takes a file away, and what depends on both.
    fn close(&mut self, side: usize) {
        self.sides[side] = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.generation += 1;
        self.check = Check::Waiting;
        self.link = Link::default();
        self.link_by_hand = false;
        self.playing = false;
        for side in self.sides.iter_mut().flatten() {
            side.player.set_paused(true);
            // With another file next to it, the snapshots may be of other moments.
            if side.started {
                Self::ask_shots(side, |_| None);
            }
        }
    }

    /// Back to the start: no files. Nothing on the disk changes.
    fn reset(&mut self, ctx: &egui::Context) {
        if self.empty() {
            return;
        }
        self.close(0);
        self.close(1);
        self.now = 0.0;
        self.settle = None;
        self.message = None;
        self.episode = Episode::Nothing;
        self.episode_generation += 1;
        self.editing = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(EMPTY_SIZE.into()));
    }

    // ----- time -----

    /// Where a side should be for the current place.
    fn place(&self, side: usize) -> f64 {
        if side == 0 { self.now } else { self.link.to_b(self.now) }
    }

    /// The first and the last moment in either file, in A's time.
    fn range(&self) -> (f64, f64) {
        let (mut from, mut to) = (f64::MAX, 0.0f64);
        for (i, side) in self.sides.iter().enumerate() {
            let Some(side) = side else { continue };
            let end = side.player.state.duration;
            let (a, b) = if i == 0 { (0.0, end) } else { (self.link.to_a(0.0), self.link.to_a(end)) };
            from = from.min(a);
            to = to.max(b);
        }
        if from > to { (0.0, 1.0) } else { (from, to.max(from + 1.0)) }
    }

    /// Moves both files. Quick jumps go to the nearest keyframe first and to the exact place
    /// once the user stops.
    fn go(&mut self, time: f64, exact: bool) {
        let (from, to) = self.range();
        self.now = time.clamp(from, to);
        self.settle = (!exact).then(|| Instant::now() + Duration::from_millis(180));
        for i in 0..2 {
            let place = self.place(i);
            if let Some(side) = &mut self.sides[i] {
                side.player.seek(place, exact);
            }
        }
    }

    /// Moves one file against the other.
    fn shift(&mut self, side: usize, seconds: f64) {
        self.link_by_hand = true;
        if side == 0 {
            // A moves and B stays where it is.
            self.link.offset -= seconds * self.link.rate;
            self.now += seconds;
        } else {
            self.link.offset += seconds;
        }
        let place = self.place(side);
        if let Some(side) = &mut self.sides[side] {
            side.player.seek(place, false);
        }
        self.settle = Some(Instant::now() + Duration::from_millis(180));
    }

    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        if playing {
            self.go(self.now, true);
        }
        for side in self.sides.iter().flatten() {
            side.player.set_paused(!playing);
        }
    }

    /// While playing, the time comes from the file that's heard, and the other follows.
    fn follow(&mut self) {
        if !self.playing {
            return;
        }
        let ok = |side: &Option<Side>| side.as_ref().is_some_and(|s| !s.player.busy() && !s.player.state.at_end);
        let heard = self.settings.sound.unwrap_or(0);
        let lead = [heard, 1 - heard].into_iter().find(|i| ok(&self.sides[*i]));
        let Some(lead) = lead else {
            if self.sides.iter().flatten().all(|s| s.player.state.at_end) {
                self.set_playing(false);
            }
            return;
        };
        let time = self.sides[lead].as_ref().unwrap().player.state.time;
        self.now = if lead == 0 { time } else { self.link.to_a(time) };
        let other = 1 - lead;
        if ok(&self.sides[other]) && self.corrected.elapsed() > Duration::from_secs(3) {
            let place = self.place(other);
            let side = self.sides[other].as_mut().unwrap();
            if (side.player.state.time - place).abs() > 0.3 && place > 0.0 && place < side.player.state.duration {
                side.player.seek(place + 0.1, true);
                self.corrected = Instant::now();
            }
        }
    }

    // ----- background work -----

    /// Takes in what the players and the other threads have to say.
    fn update(&mut self, ctx: &egui::Context) {
        // The last size and place are remembered, but the app starts without files, so small.
        if !std::mem::replace(&mut self.started, true) && self.waiting.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(EMPTY_SIZE.into()));
        }
        if !self.waiting.is_empty() {
            let files = std::mem::take(&mut self.waiting);
            self.take_files(ctx, files, None);
        }
        let chosen = std::mem::take(&mut *self.chosen.lock().unwrap());
        for (side, path) in chosen {
            self.take_files(ctx, vec![path], Some(side));
        }

        for i in 0..2 {
            let place = self.place(i);
            let link = self.link;
            let Some(side) = &mut self.sides[i] else { continue };
            side.player.poll();
            if side.player.state.ready && !side.started && side.player.state.duration > 0.0 {
                side.started = true;
                side.bytes = std::fs::metadata(&side.path).map(|m| m.len()).unwrap_or(0);
                side.player.set_muted(self.settings.sound != Some(i));
                side.player.show_subtitles(self.settings.subtitles);
                side.subtitle = usual_subtitle(side);
                side.player.choose("sid", side.subtitle);
                side.subtitle_count = subtitles(side).count();
                side.player.seek(place, true);
                if let Ok(lib) = &self.lib {
                    side.stills = Stills::new(lib, &self.screen, &side.path, STILL_SIZE).ok();
                }
                self.ask_all_shots(link);
                self.start_check();
                continue;
            }
            // Subtitles dropped on the window become a new track.
            let count = subtitles(side).count();
            if side.started && count > side.subtitle_count {
                side.subtitle = subtitles(side).last().map(|t| t.id);
            }
            if side.started {
                side.subtitle_count = count;
            }
        }
        self.follow();
        if let Some(at) = self.settle {
            let now = Instant::now();
            if now >= at {
                self.go(self.now, true);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        self.take_stills(ctx);
        while let Ok((generation, message)) = self.rx.try_recv() {
            match message {
                Message::Sound(result) if generation == self.generation => self.sound_checked(result),
                Message::Official(result) if generation == self.episode_generation => {
                    for side in self.sides.iter_mut().flatten() {
                        stop_search(side);
                    }
                    self.episode = match *result {
                        Err(e) => Episode::Failed(e),
                        Ok(official) => {
                            let looks = official.pictures.iter().map(Look::new).collect();
                            let textures = official.pictures.iter().map(|p| texture(ctx, p)).collect();
                            Episode::Found(Box::new(official), textures, Arc::new(looks))
                        }
                    };
                }
                _ => {}
            }
        }
    }

    fn start_check(&mut self) {
        let [Some(a), Some(b)] = &self.sides else { return };
        let Ok(lib) = &self.lib else { return };
        if !(a.started && b.started && matches!(self.check, Check::Waiting)) {
            return;
        }
        self.check = Check::Running;
        let source = |s: &Side| sound::source(&s.path, s.player.state.duration, &s.player.state.tracks);
        let (a, b, lib) = (source(a), source(b), lib.clone());
        let (tx, ctx, cancel, generation) =
            (self.tx.clone(), self.screen.ctx.clone(), self.cancel.clone(), self.generation);
        std::thread::spawn(move || {
            let result = sound::compare(&lib, &a, &b, &cancel);
            let _ = tx.send((generation, Message::Sound(result)));
            ctx.request_repaint();
        });
    }

    fn sound_checked(&mut self, result: Result<Verdict, String>) {
        if let Ok(Verdict::Same(link)) = &result
            && !self.link_by_hand
        {
            self.set_link(*link);
        }
        self.check = Check::Done(result);
    }

    fn set_link(&mut self, link: Link) {
        let moved = (self.link.offset - link.offset).abs() > 0.3 || self.link.rate != link.rate;
        self.link = link;
        self.link_by_hand = false;
        if moved {
            self.go(self.now, true);
            self.ask_all_shots(link);
        }
    }

    /// The offset the sound check found, if it isn't the one in use.
    fn suggested_link(&self) -> Option<Link> {
        match &self.check {
            Check::Done(Ok(Verdict::Same(link))) if (link.offset - self.link.offset).abs() > 0.02 => Some(*link),
            _ => None,
        }
    }

    /// The moments of the snapshots, in A's time: spread over what both files have.
    fn shot_times(&self) -> [f64; SHOTS] {
        let length = |s: &Option<Side>| s.as_ref().filter(|s| s.started).map(|s| s.player.state.duration);
        let (mut from, mut to) = match (length(&self.sides[0]), length(&self.sides[1])) {
            (Some(a), Some(b)) => (self.link.to_a(0.0).max(0.0), a.min(self.link.to_a(b))),
            (Some(a), None) => (0.0, a),
            (None, Some(b)) => (0.0, b),
            (None, None) => (0.0, 0.0),
        };
        if to <= from {
            (from, to) = (0.0, length(&self.sides[0]).unwrap_or(0.0));
        }
        std::array::from_fn(|i| from + (to - from) * (i as f64 + 0.5) / SHOTS as f64)
    }

    fn ask_all_shots(&mut self, link: Link) {
        let times = self.shot_times();
        for (i, side) in self.sides.iter_mut().enumerate() {
            if let Some(side) = side {
                Self::ask_shots(side, |shot| Some(if i == 0 { times[shot] } else { link.to_b(times[shot]) }));
            }
        }
    }

    fn ask_shots(side: &mut Side, time: impl Fn(usize) -> Option<f64>) {
        let Some(stills) = &mut side.stills else { return };
        stills.forget(|p| matches!(p, Purpose::Shot(_)));
        for shot in 0..SHOTS {
            if let Some(time) = time(shot) {
                side.shots[shot] = None;
                stills.ask(Purpose::Shot(shot), time, true);
            }
        }
    }

    fn take_stills(&mut self, ctx: &egui::Context) {
        let looks = match &self.episode {
            Episode::Found(_, _, looks) => looks.clone(),
            _ => Arc::default(),
        };
        for side in self.sides.iter_mut().flatten() {
            let Some(stills) = &mut side.stills else { continue };
            if let Some(still) = stills.poll() {
                match still.tag {
                    Purpose::Shot(shot) => side.shots[shot] = Some(texture(ctx, &still.image)),
                    Purpose::Search(pass) => searched(side, ctx, &looks, &still.image, still.time, pass),
                }
            }
            if side.stills.as_ref().is_some_and(Stills::working) {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    // ----- the official episode -----

    /// Looks up what the names say, unless that's shown already.
    fn look_up_if_new(&mut self) {
        let Some(claim) = self.claim() else { return };
        let same = match &self.episode {
            Episode::Found(official, ..) => official.claim == claim,
            _ => false,
        };
        if !same {
            self.look_up(claim, None);
        }
    }

    /// What the names say the video is: A's, or B's if A's name says nothing useful.
    fn claim(&self) -> Option<Claim> {
        let claims: Vec<&Claim> = self.sides.iter().flatten().map(|s| &s.claim).collect();
        let good = claims.iter().find(|c| c.episode.is_some() && !c.title.is_empty());
        good.or(claims.iter().find(|c| !c.title.is_empty())).map(|c| (*c).clone())
    }

    fn look_up(&mut self, claim: Claim, pick: Option<Choice>) {
        let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        self.edit = (
            claim.title.clone(),
            number(claim.year),
            number(claim.episode.map(|e| e.0)),
            number(claim.episode.map(|e| e.1)),
        );
        self.episode_generation += 1;
        if self.settings.tmdb_key.trim().is_empty() {
            self.episode = Episode::Nothing;
            return;
        }
        self.episode = Episode::Loading;
        let client = Client::new(&self.settings.tmdb_key);
        let (tx, ctx, generation) = (self.tx.clone(), self.screen.ctx.clone(), self.episode_generation);
        std::thread::spawn(move || {
            let result = client.look_up(&claim, pick);
            let _ = tx.send((generation, Message::Official(Box::new(result))));
            ctx.request_repaint();
        });
    }

    /// Goes through both files to find the frames that look like the official pictures.
    fn search_pictures(&mut self) {
        for side in self.sides.iter_mut().flatten() {
            stop_search(side);
            let Some(stills) = side.stills.as_mut().filter(|s| !s.failed()) else { continue };
            let asked = ask_through(stills, side.player.state.duration, 500.0, Pass::Quick);
            side.search = Some(Search { asked, ..Search::default() });
        }
    }

    fn searching(&self) -> bool {
        self.sides.iter().flatten().any(|s| s.search.as_ref().is_some_and(|s| !s.finished))
    }
}

fn stop_search(side: &mut Side) {
    side.search = None;
    if let Some(stills) = &mut side.stills {
        stills.forget(|p| matches!(p, Purpose::Search(_)));
    }
}

/// Asks for frames from the whole file: every two seconds, or `most` of them for a long one.
fn ask_through(stills: &mut Stills<Purpose>, duration: f64, most: f64, pass: Pass) -> usize {
    let step = (duration / most).max(2.0);
    let count = (duration / step) as usize;
    for i in 0..count {
        stills.ask(Purpose::Search(pass), (i as f64 + 0.5) * step, pass != Pass::Quick);
    }
    count
}

/// Takes in one frame of the search, and starts the next pass when this one is done.
fn searched(side: &mut Side, ctx: &egui::Context, looks: &[Look], image: &image::RgbaImage, time: f64, pass: Pass) {
    let (Some(search), Some(stills)) = (&mut side.search, &mut side.stills) else { return };
    if search.pass != pass {
        return;
    }
    search.done += 1;
    let look = Look::new(image);
    let scores = looks.iter().enumerate().map(|(i, l)| (i, l.likeness(&look)));
    let Some((picture, score)) = scores.max_by(|a, b| a.1.total_cmp(&b.1)) else { return };
    if search.best.as_ref().is_none_or(|b| score > b.score) {
        search.best = Some(Best { score, time, picture, texture: texture(ctx, image) });
    }
    if pass != Pass::Close {
        // The best few places, at least five seconds apart.
        match search.top.iter_mut().find(|t| (t.1 - time).abs() < 5.0) {
            Some(near) if near.0 < score => *near = (score, time),
            Some(_) => {}
            None => search.top.push((score, time)),
        }
        search.top.sort_by(|a, b| b.0.total_cmp(&a.0));
        search.top.truncate(4);
    }
    // Nothing can beat this one by much.
    let sure = score > 0.985;
    if search.done < search.asked && !sure {
        return;
    }
    stills.forget(|p| matches!(p, Purpose::Search(_)));
    search.done = 0;
    if pass == Pass::Close || sure {
        search.finished = true;
    } else if pass == Pass::Quick && !is_found(&search.best) {
        search.pass = Pass::Thorough;
        search.asked = ask_through(stills, side.player.state.duration, 1800.0, Pass::Thorough);
    } else {
        search.pass = Pass::Close;
        for (_, time) in &search.top {
            for i in 0..14 {
                stills.ask(Purpose::Search(Pass::Close), (time - 1.5 + i as f64 * 0.5).max(0.0), true);
            }
        }
        search.asked = search.top.len() * 14;
    }
}

fn subtitles(side: &Side) -> impl Iterator<Item = &crate::mpv::Track> {
    side.player.state.tracks.iter().filter(|t| t.kind == "sub")
}

/// Files next to the video come first, then the video's own subtitles. "Forced" ones, which
/// only translate a few signs, come last.
fn usual_subtitle(side: &Side) -> Option<i64> {
    subtitles(side).max_by_key(|t| (t.external, !t.forced, t.default, -t.id)).map(|t| t.id)
}

fn texture(ctx: &egui::Context, image: &image::RgbaImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    ctx.load_texture("still", image, egui::TextureOptions::LINEAR)
}

/// Whether a file's length is far from the official one. TMDB's lengths are rounded, and
/// often include time for advertisements.
fn odd_length(seconds: f64, official: Option<u32>) -> bool {
    official.is_some_and(|m| {
        let official = m as f64 * 60.0;
        (seconds - official).abs() > (official * 0.25).max(240.0)
    })
}

fn clock(seconds: f64) -> String {
    let sign = if seconds < -0.5 { "-" } else { "" };
    let s = seconds.abs().round() as u64;
    if s >= 3600 {
        format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{sign}{}:{:02}", s / 60, s % 60)
    }
}

/// Whether the frame found is the official picture.
fn is_found(best: &Option<Best>) -> bool {
    best.as_ref().is_some_and(|b| b.score >= picture::FOUND)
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
        self.cancel.store(true, Ordering::Relaxed);
        // The players draw with the window's OpenGL, so they go first.
        self.sides = [None, None];
        for (target, _) in self.targets.iter_mut().filter_map(Option::take) {
            target.free(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_clock() {
        assert!(!odd_length(43.0 * 60.0, Some(44)));
        assert!(!odd_length(43.0 * 60.0, Some(55)));
        assert!(odd_length(22.0 * 60.0, Some(44)));
        assert!(!odd_length(22.0 * 60.0, None));
        assert_eq!(clock(3661.2), "1:01:01");
        assert_eq!(clock(-12.0), "-0:12");
        assert_eq!(clock(0.2), "0:00");
    }
}
