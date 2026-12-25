//! What the app does: opens the two files, keeps them in step, and runs the checks.
//! How it looks is in `app/view.rs`.

mod view;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, TextureHandle, TextureId, Vec2};
use serde::{Deserialize, Serialize};

use crate::compare::{self, Frame, Frames};
use crate::folders::{self, Matches, is_kind};
use crate::identify::{self, Answer, Place, Question, Scores};
use crate::mpv::{self, Lib, Player, Screen, Stills, Target, Use};
use crate::picture::Look;
use crate::sound::{self, Link, Verdict};
use crate::theme::{self, ThemeChoice};
use crate::titles::{self, Claim};
use crate::tmdb::{Choice, Client, Official, Part};
use crate::update::{Restart, Updater};

/// The window without files.
pub const EMPTY_SIZE: [f32; 2] = [480.0, 250.0];
const LOADED_SIZE: [f32; 2] = [660.0, 730.0];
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
    /// Look for a new version when the app starts, and install it.
    auto_update: bool,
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
            auto_update: true,
            size: LOADED_SIZE,
        }
    }
}

/// What a still picture is for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Shot(usize),
    /// For the comparison of A and B: which of the frames it asked for.
    Compare(usize),
    Search(Pass),
}

/// The steps of the search for the official pictures.
#[derive(Clone, Copy, PartialEq, Default)]
enum Pass {
    /// Keyframes only, which is fast. Most new shots start with one.
    #[default]
    Quick,
    /// Every two seconds or so, unless the first pass found what was expected.
    Thorough,
    /// All around the best places.
    Close,
    /// Where the other file, the same video, shows an official picture. Comes in between the
    /// others.
    Check,
}

/// What was found in the other file, to look for in this one.
struct Hint {
    picture: usize,
    /// The episodes that the other file is.
    numbers: Vec<u32>,
    /// How many frames are still to come.
    left: usize,
    /// The one of them that looks most like the picture.
    best: Option<(Place, Arc<image::RgbaImage>)>,
}

/// The official pictures of a whole season, or of a movie, which files are searched for.
struct Gallery {
    /// The show and the season. `None` for a movie.
    season: Option<(u64, u32)>,
    /// The movie is the only one.
    parts: Vec<Part>,
    /// For each picture, the index of its part.
    owners: Vec<usize>,
    /// For each part, whether it's put together from other episodes.
    mixed: Vec<bool>,
    looks: Vec<Look>,
    textures: Vec<TextureHandle>,
}

impl Gallery {
    fn new(ctx: &egui::Context, season: Option<(u64, u32)>, mut parts: Vec<Part>) -> Self {
        let (mut owners, mut looks, mut textures) = (Vec::new(), Vec::new(), Vec::new());
        for (owner, part) in parts.iter_mut().enumerate() {
            for picture in std::mem::take(&mut part.pictures) {
                owners.push(owner);
                looks.push(Look::new(&picture));
                textures.push(texture(ctx, &picture));
            }
        }
        // A picture that several episodes have, such as the show's logo, tells nothing.
        let shared: Vec<bool> = (0..looks.len())
            .map(|i| (0..looks.len()).any(|j| owners[i] != owners[j] && looks[i].likeness(&looks[j]) > 0.98))
            .collect();
        let mut keep = shared.iter().map(|s| !s);
        owners.retain(|_| keep.next().unwrap());
        let mut keep = shared.iter().map(|s| !s);
        looks.retain(|_| keep.next().unwrap());
        let mut keep = shared.iter().map(|s| !s);
        textures.retain(|_| keep.next().unwrap());
        let mixed = parts.iter().map(Part::is_mixed).collect();
        Self { season, parts, owners, mixed, looks, textures }
    }

    fn question<'a>(&'a self, expected: &'a [bool], duration: f64) -> Question<'a> {
        // Movies have no recaps.
        let recaps = self.season.is_some();
        Question { pictures: &self.owners, expected, mixed: &self.mixed, duration, recaps }
    }
}

/// The frame shown as the result of a search.
struct Best {
    place: Place,
    /// Which official picture.
    picture: usize,
    texture: TextureHandle,
}

/// A place, which official picture it shows, and its frame.
type Found = (Place, usize, Arc<image::RgbaImage>);

/// The search for the official pictures in one file.
struct Search {
    /// `None` while the season's pictures are being fetched.
    gallery: Option<Rc<Gallery>>,
    /// Which of the gallery's parts the file should be.
    expected: Vec<bool>,
    duration: f64,
    asked: usize,
    done: usize,
    scores: Scores,
    /// The frame that looks most like each picture. At the end only those that show it are kept.
    frames: Vec<Option<(Place, Arc<image::RgbaImage>)>>,
    best: Option<Best>,
    pass: Pass,
    /// Set when it's finished.
    answer: Option<Answer>,
    /// What was found in the other file, the same video, counts here too.
    shared: bool,
    hint: Option<Hint>,
}

impl Search {
    fn new(duration: f64) -> Self {
        Self {
            gallery: None,
            expected: Vec::new(),
            duration,
            asked: 0,
            done: 0,
            scores: Scores::default(),
            frames: Vec::new(),
            best: None,
            pass: Pass::Quick,
            answer: None,
            shared: false,
            hint: None,
        }
    }

    /// The official picture this one was recognized by and when it was there, if `other` can
    /// be spared a long search with that.
    fn clue(&self, other: &Search) -> Option<(Hint, f64)> {
        if other.answer.is_some() || other.hint.is_some() || !self.same_gallery(other) {
            return None;
        }
        let best = self.best.as_ref().filter(|b| b.place.score >= identify::FOUND)?;
        Some((Hint { picture: best.picture, numbers: self.sure_of()?, left: 0, best: None }, best.place.time))
    }

    /// The answer after the last frame for the hint. The files are known to be the same video,
    /// so a certain match isn't needed: other colours or edges can make the same moment look
    /// too different for that. Then this file's answer is left to the other one.
    fn after_hint(&self, hint: &Hint, answer: Answer) -> Answer {
        if self.names(&answer).as_ref() == Some(&hint.numbers) {
            return answer;
        }
        Answer::Maybe(self.gallery.iter().map(|g| g.owners[hint.picture]).collect())
    }

    fn same_gallery(&self, other: &Search) -> bool {
        self.gallery.as_ref().zip(other.gallery.as_ref()).is_some_and(|(a, b)| Rc::ptr_eq(a, b))
    }

    /// What it comes to together with the search in another copy of the same video. `time`
    /// turns a time in that copy into one in this file.
    fn with(&self, other: &Search, time: impl Fn(f64) -> f64) -> Option<(Answer, Option<Found>)> {
        let gallery = self.gallery.as_ref()?;
        let mut scores = self.scores.clone();
        scores.add_all(&other.scores, &time);
        let question = gallery.question(&self.expected, self.duration);
        let answer = question.answer(&scores);
        let best = question.evidence(&scores, &answer).and_then(|(picture, _)| {
            let frame = |s: &Search| s.frames.get(picture)?.clone();
            let theirs = || frame(other).map(|(p, image)| (Place { time: time(p.time), ..p }, image));
            let (place, image) = frame(self).or_else(theirs)?;
            Some((place, picture, image))
        });
        Some((answer, best))
    }

    fn part(&self, index: usize) -> Option<&Part> {
        self.gallery.as_ref()?.parts.get(index)
    }

    /// The numbers of the episodes.
    fn numbers(&self, parts: &[usize]) -> Vec<u32> {
        parts.iter().filter_map(|p| Some(self.part(*p)?.number)).collect()
    }

    /// The numbers of the episodes the answer names, if it's sure.
    fn sure_of(&self) -> Option<Vec<u32>> {
        self.names(self.answer.as_ref()?)
    }

    fn names(&self, answer: &Answer) -> Option<Vec<u32>> {
        match answer {
            Answer::Right => {
                let parts: Vec<usize> = (0..self.expected.len()).filter(|p| self.expected[*p]).collect();
                Some(self.numbers(&parts))
            }
            Answer::Other(part) => Some(self.numbers(&[*part])),
            _ => None,
        }
    }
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

/// Two folders that are gone through episode by episode.
#[derive(Default)]
struct Review {
    folders: [Option<PathBuf>; 2],
    /// Goes up when the folders change, so that late answers are ignored.
    request: u64,
    /// While the folders are being read.
    looking: bool,
    matches: Matches,
    /// Which of the pairs is open.
    at: usize,
    /// The files to begin with, instead of the first pair.
    first: Vec<PathBuf>,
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
        let both = pairs().position(|p| p.files.iter().all(is));
        both.or_else(|| pairs().position(|p| p.files.iter().any(is))).unwrap_or(0)
    }
}

enum Message {
    /// What the two folders have in common. With the number of the request.
    Folders(u64, Result<Matches, String>),
    /// How far apart the two files are, or why that can't be told. With the generation it's for.
    Sound(u64, Result<Verdict, String>),
    /// The comparison of the pictures needs the frames at these times in A and in B.
    Frames(u64, [Vec<f64>; 2]),
    Pictures(u64, Result<compare::Verdict, String>),
    /// For these sides, each with the number of its request.
    Official([Option<u64>; 2], Box<Result<Official, String>>),
    /// The episodes of a season of a show.
    Season((u64, u32), Result<Vec<Part>, String>),
}

/// What a file should be.
#[derive(Clone)]
enum Episode {
    Nothing,
    Loading,
    Failed(String),
    Found(Arc<Official>, Vec<TextureHandle>),
}

/// A check of the two files against each other, in the background.
enum Check<V> {
    Waiting,
    Running,
    Done(Result<V, String>),
}

/// What the checks say together.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Compared {
    Same(Link),
    Different,
    Unsure,
}

/// A frame for the comparison of the pictures: the side, which of the requests, and when.
type Taken = (usize, usize, f64, image::RgbaImage);

pub struct App {
    settings: Settings,
    applied_dark: Option<bool>,
    applied_on_top: Option<bool>,
    lib: Result<Arc<Lib>, String>,
    screen: Screen,
    sides: [Option<Side>; 2],
    review: Review,
    /// What the players draw in. Made once, because egui keeps the textures.
    targets: [Option<(Target, TextureId)>; 2],
    /// Where the comparison is, in A's time.
    now: f64,
    link: Link,
    /// The user moved B against A, so the checks leave it alone.
    link_by_hand: bool,
    playing: bool,
    /// The last time the two were brought back in step while playing.
    corrected: Instant,
    /// When to go to the exact place, after quick jumps.
    settle: Option<Instant>,
    check: Check<Verdict>,
    /// Compares the pictures, when the sound isn't the same.
    pictures: Check<compare::Verdict>,
    /// Where the frames for that go, while it's running.
    frames: Option<Sender<Taken>>,
    cancel: Arc<AtomicBool>,
    /// Goes up when the files change, so that late answers are ignored.
    generation: u64,
    /// What each file should be. Usually the same for both.
    episodes: [Episode; 2],
    episode_generations: [u64; 2],
    /// What was last read from the names, so that it's only looked up when that changes.
    named: [Option<Claim>; 2],
    /// The side whose official episode is shown, if they differ.
    focus: usize,
    /// The seasons fetched last.
    galleries: Vec<Rc<Gallery>>,
    /// The season being fetched, and how to stop that.
    fetching: Option<((u64, u32), Arc<AtomicBool>)>,
    /// The fields to look something else up.
    editing: bool,
    edit: (String, String, String, String),
    tx: Sender<Message>,
    rx: Receiver<Message>,
    /// Files and folders chosen with the file dialog, and the side they are for.
    chosen: Arc<Mutex<Vec<(usize, PathBuf)>>>,
    /// From the command line; opened once the window is there.
    waiting: Vec<PathBuf>,
    started: bool,
    message: Option<String>,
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
        Self {
            settings,
            applied_dark: None,
            applied_on_top: None,
            lib: Lib::load(),
            screen,
            sides: [None, None],
            review: Review::default(),
            targets: [None, None],
            now: 0.0,
            link: Link::default(),
            link_by_hand: false,
            playing: false,
            corrected: Instant::now(),
            settle: None,
            check: Check::Waiting,
            pictures: Check::Waiting,
            frames: None,
            cancel: Arc::default(),
            generation: 0,
            episodes: [Episode::Nothing, Episode::Nothing],
            episode_generations: [0, 0],
            named: [None, None],
            focus: 0,
            galleries: Vec::new(),
            fetching: None,
            editing: false,
            edit: Default::default(),
            tx,
            rx,
            chosen: Arc::default(),
            waiting: files,
            started: false,
            message: None,
            show_settings: false,
            updater,
            restart,
        }
    }

    // ----- files -----

    fn empty(&self) -> bool {
        self.sides.iter().all(Option::is_none)
    }

    /// Whether there is nothing to reset.
    fn idle(&self) -> bool {
        self.empty() && self.review.folders.iter().all(Option::is_none)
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
        // One other file can be tried in the middle of a season, which then goes on.
        if videos.len() > 1 || (videos.len() == 1 && self.review.matches.pairs.is_empty()) {
            self.review.end();
        }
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
        if !videos.is_empty() {
            self.look_up_names();
        }
        for path in others {
            if is_kind(&path, SUBTITLES) {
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

    /// Folders that were dropped or chosen. With one for each side, their episodes are compared
    /// one by one, beginning with the one that `first` is of.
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

    /// Reads the two folders, in the background because they can be on the network.
    fn look_through(&mut self) {
        let folders = match &self.review.folders {
            [Some(a), Some(b)] => [a.clone(), b.clone()],
            // Without files, the window itself asks for the other one.
            [Some(_), None] | [None, Some(_)] if !self.empty() => {
                let other = usize::from(self.review.folders[0].is_some());
                self.message = Some(format!("Now drop the folder to compare it with on {}.", NAMES[other]));
                return;
            }
            _ => return,
        };
        self.review.request += 1;
        self.review.looking = true;
        let (tx, ctx, request) = (self.tx.clone(), self.screen.ctx.clone(), self.review.request);
        std::thread::spawn(move || {
            let _ = tx.send(Message::Folders(request, folders::compare(&folders, VIDEOS)));
            ctx.request_repaint();
        });
    }

    fn looked_through(&mut self, ctx: &egui::Context, result: Result<Matches, String>) {
        self.review.looking = false;
        self.review.matches = Matches::default();
        match result {
            Err(e) => self.message = Some(e),
            Ok(matches) if matches.pairs.is_empty() => {
                self.message = Some("No episode is in both folders, going by names such as S01E01.".into());
            }
            Ok(matches) => {
                self.review.matches = matches;
                let message = self.message.take();
                self.open_pair(ctx, self.review.start());
                self.message = self.message.take().or(message);
            }
        }
    }

    /// Opens an episode of the two folders on both sides.
    fn open_pair(&mut self, ctx: &egui::Context, at: usize) {
        let Some(pair) = self.review.matches.pairs.get(at) else { return };
        let [a, b] = pair.files.clone();
        self.review.at = at;
        self.message = None;
        self.close(1);
        self.now = 0.0;
        self.settle = None;
        self.editing = false;
        self.open(ctx, 0, &a);
        self.open(ctx, 1, &b);
        self.look_up_names();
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
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Takes a file away, and what depends on both.
    fn close(&mut self, side: usize) {
        self.sides[side] = None;
        self.named[side] = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.generation += 1;
        self.check = Check::Waiting;
        self.pictures = Check::Waiting;
        self.frames = None;
        self.link = Link::default();
        self.link_by_hand = false;
        self.playing = false;
        for side in self.sides.iter_mut().flatten() {
            side.player.set_paused(true);
            if let Some(stills) = &mut side.stills {
                stills.forget(|p| matches!(p, Purpose::Compare(_)));
            }
            // With another file next to it, the snapshots may be of other moments.
            if side.started {
                Self::ask_shots(side, |_| None);
            }
        }
    }

    /// Back to the start: no files. Nothing on the disk changes.
    fn reset(&mut self, ctx: &egui::Context) {
        if self.idle() {
            return;
        }
        self.review.end();
        self.close(0);
        self.close(1);
        self.now = 0.0;
        self.settle = None;
        self.message = None;
        self.look_up_names();
        self.stop_searches();
        self.editing = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(EMPTY_SIZE.into()));
    }

    /// Closes the app and starts the new version with the same files.
    fn restart(&mut self, ctx: &egui::Context) {
        let Some(updater) = &self.updater else { return };
        // A single file always opens as A.
        let files = self.sides.iter().flatten().map(|s| s.path.clone());
        let reviewing = !self.review.matches.pairs.is_empty();
        let folders = self.review.folders.iter().flatten().filter(|_| reviewing).cloned();
        self.restart.ask(updater.program(), folders.chain(files).collect());
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
        if !std::mem::replace(&mut self.started, true) && !self.waiting.iter().any(|p| !p.is_dir()) {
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
        self.take_messages(ctx);
        self.share_searches(ctx);
    }

    fn take_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Folders(request, result) if request == self.review.request => {
                    self.looked_through(ctx, result);
                }
                Message::Sound(generation, result) if generation == self.generation => self.sound_checked(result),
                Message::Frames(generation, times) if generation == self.generation => self.ask_frames(times),
                Message::Pictures(generation, result) if generation == self.generation => self.pictures_checked(result),
                Message::Official(requests, result) => {
                    let episode = match *result {
                        Err(e) => Episode::Failed(e),
                        Ok(official) => {
                            let textures = official.pictures.iter().map(|p| texture(ctx, p)).collect();
                            Episode::Found(Arc::new(official), textures)
                        }
                    };
                    for (i, request) in requests.into_iter().enumerate() {
                        if request == Some(self.episode_generations[i]) {
                            self.episodes[i] = episode.clone();
                        }
                    }
                }
                Message::Season(season, result) => self.season_fetched(ctx, season, result),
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
            let _ = tx.send(Message::Sound(generation, result));
            ctx.request_repaint();
        });
    }

    fn sound_checked(&mut self, result: Result<Verdict, String>) {
        if let Ok(Verdict::Same(link)) = &result
            && !self.link_by_hand
        {
            self.set_link(*link);
        }
        // Copies in different languages have the same pictures.
        if !matches!(result, Ok(Verdict::Same(_))) {
            self.start_pictures();
        }
        self.check = Check::Done(result);
    }

    fn start_pictures(&mut self) {
        let [Some(a), Some(b)] = &self.sides else { return };
        if !(a.player.has_video() && b.player.has_video()) {
            return;
        }
        self.pictures = Check::Running;
        let lengths = [a, b].map(|s| s.player.state.duration);
        let (frames, taken) = channel();
        self.frames = Some(frames);
        let (tx, ctx, generation) = (self.tx.clone(), self.screen.ctx.clone(), self.generation);
        std::thread::spawn(move || {
            // Frames are taken where the window is drawn, so they are asked for from there.
            let read = |times: [Vec<f64>; 2]| {
                let counts = times.each_ref().map(Vec::len);
                let _ = tx.send(Message::Frames(generation, times));
                ctx.request_repaint();
                receive(&taken, counts)
            };
            let rates = sound::rates(lengths[0], lengths[1], 0.03);
            let result = compare::compare(lengths, &rates, read);
            let _ = tx.send(Message::Pictures(generation, result));
            ctx.request_repaint();
        });
    }

    fn ask_frames(&mut self, times: [Vec<f64>; 2]) {
        for (side, times) in self.sides.iter_mut().zip(times) {
            if let Some(stills) = side.as_mut().and_then(|s| s.stills.as_mut()) {
                stills.ask_first(times.into_iter().enumerate().map(|(i, time)| (Purpose::Compare(i), time)));
            }
        }
    }

    fn pictures_checked(&mut self, result: Result<compare::Verdict, String>) {
        self.frames = None;
        if let Ok(compare::Verdict::Same(link)) = &result
            && !self.link_by_hand
        {
            self.set_link(*link);
        }
        self.pictures = Check::Done(result);
    }

    /// What the sound and the pictures say together.
    fn compared(&self) -> Compared {
        together(&self.check, &self.pictures)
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

    /// The offset the checks found, if it isn't the one in use.
    fn suggested_link(&self) -> Option<Link> {
        match self.compared() {
            Compared::Same(link) if (link.offset - self.link.offset).abs() > 0.02 => Some(link),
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
        // The pictures already there stay until the new ones replace them, so that the row doesn't
        // flicker. They come before a search, or the old ones would stay for as long as that takes.
        let wanted: Vec<_> = (0..SHOTS).filter_map(|shot| Some((Purpose::Shot(shot), time(shot)?))).collect();
        stills.ask_first(wanted.into_iter());
    }

    fn take_stills(&mut self, ctx: &egui::Context) {
        // Without frames the comparison can't go on.
        if self.sides.iter().flatten().any(|s| s.stills.as_ref().is_none_or(Stills::failed)) {
            self.frames = None;
        }
        for (i, side) in self.sides.iter_mut().enumerate() {
            let Some(side) = side else { continue };
            let Some(stills) = &mut side.stills else { continue };
            if let Some(still) = stills.poll() {
                match still.tag {
                    Purpose::Shot(shot) => side.shots[shot] = Some(texture(ctx, &still.image)),
                    Purpose::Compare(request) => {
                        if let Some(frames) = &self.frames {
                            let _ = frames.send((i, request, still.time, still.image));
                        }
                    }
                    Purpose::Search(pass) => searched(side, ctx, still.image, still.time, pass),
                }
            }
            if side.stills.as_ref().is_some_and(Stills::working) {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    // ----- the official episode -----

    /// Looks up what the names say, for the files that are new.
    fn look_up_names(&mut self) {
        let mut wanted: [Option<Claim>; 2] = [None, None];
        for (i, wanted) in wanted.iter_mut().enumerate() {
            let claim = self.claim(i);
            if claim.is_some() && claim == self.named[i] {
                continue;
            }
            self.named[i] = claim.clone();
            // The other file, or the one that was here before, can have the same name.
            let known = self.episodes.iter().find(|e| match e {
                Episode::Found(official, _) => Some(&official.asked) == claim.as_ref(),
                _ => false,
            });
            let known = known.cloned();
            self.set_episode(i, known.clone().unwrap_or(Episode::Nothing));
            if known.is_none() {
                *wanted = claim;
            }
        }
        match wanted {
            [Some(a), Some(b)] if a == b => self.look_up([true, true], a, None),
            [a, b] => {
                if let Some(a) = a {
                    self.look_up([true, false], a, None);
                }
                if let Some(b) = b {
                    self.look_up([false, true], b, None);
                }
            }
        }
    }

    /// What a file should be, by its own name, or by the other's if its own says too little.
    fn claim(&self, side: usize) -> Option<Claim> {
        let own = &self.sides[side].as_ref()?.claim;
        let other = self.sides[1 - side].as_ref().map(|s| &s.claim).filter(|c| !c.is_empty());
        expected(own, other).cloned()
    }

    fn set_episode(&mut self, side: usize, episode: Episode) {
        self.episode_generations[side] += 1;
        self.episodes[side] = episode;
        if let Some(side) = &mut self.sides[side] {
            stop_search(side);
        }
    }

    fn look_up(&mut self, sides: [bool; 2], claim: Claim, pick: Option<Choice>) {
        let ready = !self.settings.tmdb_key.trim().is_empty();
        let mut requests = [None, None];
        for i in (0..2).filter(|i| sides[*i]) {
            self.set_episode(i, if ready { Episode::Loading } else { Episode::Nothing });
            requests[i] = Some(self.episode_generations[i]);
        }
        if !ready {
            return;
        }
        let client = Client::new(&self.settings.tmdb_key);
        let (tx, ctx) = (self.tx.clone(), self.screen.ctx.clone());
        std::thread::spawn(move || {
            let result = client.look_up(&claim, pick);
            let _ = tx.send(Message::Official(requests, Box::new(result)));
            ctx.request_repaint();
        });
    }

    /// Whether both files should be the same episode or movie.
    fn same_expected(&self) -> bool {
        match &self.episodes {
            [Episode::Found(a, _), Episode::Found(b, _)] => a.is_same(b),
            [Episode::Found(..), _] | [_, Episode::Found(..)] => false,
            _ => self.named[0] == self.named[1],
        }
    }

    /// The side whose official episode is shown, and the sides it's for.
    fn shown(&self) -> (usize, [bool; 2]) {
        let open = self.sides.each_ref().map(Option::is_some);
        if open == [true, true] && self.same_expected() {
            return (0, open);
        }
        let focus = if open[self.focus] { self.focus } else { 1 - self.focus };
        (focus, [focus == 0, focus == 1])
    }

    // ----- which episode it really is -----

    /// Goes through the files to find the frames that look like the official pictures.
    fn identify(&mut self, ctx: &egui::Context) {
        self.stop_searches();
        // Two copies of a movie are searched for the same pictures.
        let mut movie: Option<(u64, Rc<Gallery>)> = None;
        for i in 0..2 {
            let Episode::Found(official, _) = &self.episodes[i] else { continue };
            let Some(side) = self.sides[i].as_mut().filter(|s| s.started) else { continue };
            if side.stills.as_ref().is_none_or(Stills::failed) {
                continue;
            }
            side.search = Some(Search::new(side.player.state.duration));
            if official.claim.episode.is_none() {
                let known = movie.take().filter(|m| m.0 == official.chosen);
                let (_, gallery) = movie.insert(
                    known.unwrap_or_else(|| (official.chosen, Rc::new(Gallery::new(ctx, None, vec![official.part()])))),
                );
                start_search(side, gallery.clone(), |_| true);
            }
        }
        self.next_season();
    }

    /// Starts the searches whose season is there, and fetches the next one that isn't.
    fn next_season(&mut self) {
        for i in 0..2 {
            let Episode::Found(official, _) = &self.episodes[i] else { continue };
            let Some((season, number)) = official.claim.episode else { continue };
            let Some(side) = &mut self.sides[i] else { continue };
            if side.search.as_ref().is_none_or(|s| s.gallery.is_some()) {
                continue;
            }
            let wanted = (official.chosen, season);
            // Of a very long season only the part around the episode was fetched.
            let known =
                self.galleries.iter().find(|g| g.season == Some(wanted) && g.parts.iter().any(|p| p.number == number));
            if let Some(gallery) = known {
                let claim = official.claim.clone();
                start_search(side, gallery.clone(), |number| claim.holds(number));
                continue;
            }
            if self.fetching.is_some() {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.fetching = Some((wanted, cancel.clone()));
            let client = Client::new(&self.settings.tmdb_key);
            let official = official.clone();
            let (tx, ctx) = (self.tx.clone(), self.screen.ctx.clone());
            std::thread::spawn(move || {
                let mut result = client.season(wanted.0, season, number, &cancel);
                // TMDB's list can lack an episode that has a page of its own.
                if let Ok(parts) = &mut result
                    && !parts.iter().any(|p| p.number == number)
                {
                    parts.push(official.part());
                }
                if !cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(Message::Season(wanted, result));
                    ctx.request_repaint();
                }
            });
        }
    }

    fn season_fetched(&mut self, ctx: &egui::Context, season: (u64, u32), result: Result<Vec<Part>, String>) {
        // An answer that was sent just before it was stopped.
        if self.fetching.take_if(|f| f.0 == season).is_none() {
            return;
        }
        match result {
            Ok(parts) => {
                self.galleries.insert(0, Rc::new(Gallery::new(ctx, Some(season), parts)));
                self.galleries.truncate(3);
                self.next_season();
            }
            Err(e) => {
                self.stop_searches();
                self.message = Some(e);
            }
        }
    }

    fn stop_searches(&mut self) {
        self.sides.iter_mut().flatten().for_each(stop_search);
        if let Some((_, cancel)) = self.fetching.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn searching(&self) -> bool {
        self.sides.iter().flatten().any(|s| s.search.as_ref().is_some_and(|s| s.answer.is_none()))
    }

    /// When one file is recognized, the other one, the same video, is checked at that moment
    /// first. Once both files have been searched and turn out to be the same video, but the answers
    /// differ or neither is sure, what was found in one counts for both. A picture can be
    /// missed in one of them.
    fn share_searches(&mut self, ctx: &egui::Context) {
        let Compared::Same(link) = self.compared() else { return };
        let [Some(a), Some(b)] = &mut self.sides else { return };
        check_like(a, b, |time| link.to_a(time));
        check_like(b, a, |time| link.to_b(time));
        if let (Some(a), Some(b)) = (&mut a.search, &mut b.search) {
            share(ctx, a, b, link);
        }
    }

    /// What the search says about each file, taking into account whether they are the same.
    fn conclusions(&self) -> [Option<Conclusion>; 2] {
        let of = |i: usize| {
            let search = self.sides[i].as_ref()?.search.as_ref()?;
            let Episode::Found(official, _) = &self.episodes[i] else { return None };
            Some((search, official))
        };
        let own = |i: usize| {
            let (search, official) = of(i)?;
            Some(match search.answer.as_ref()? {
                Answer::Right => Conclusion::Right,
                Answer::Other(part) => Conclusion::Other(search.part(*part)?.number),
                Answer::Maybe(parts) => Conclusion::Maybe(search.numbers(parts)),
                Answer::Unknown if official.pictures.is_empty() => Conclusion::NoPictures,
                Answer::Unknown => Conclusion::Unknown,
            })
        };
        let mut all = [own(0), own(1)];
        let [Some(a), Some(b)] = [of(0), of(1)] else { return all };
        // Only within one season, or for one movie, can the two be compared.
        let place = |o: &Official| (o.chosen, o.claim.episode.map(|e| e.0));
        let comparable = place(a.1) == place(b.1);
        match (self.compared(), a.0.sure_of(), b.0.sure_of()) {
            (Compared::Same(_), Some(x), Some(y)) if !comparable || !x.iter().any(|n| y.contains(n)) => {
                all = [Some(Conclusion::Conflict), Some(Conclusion::Conflict)];
            }
            (Compared::Different, Some(x), Some(y)) if comparable && x == y => {
                all = [Some(Conclusion::Conflict), Some(Conclusion::Conflict)];
            }
            // What's known about one is true for the other.
            (Compared::Same(_), Some(x), None) if all[1].is_some() => {
                all[1] = Some(Conclusion::LikeOther(comparable && is_right(&x, b.1)));
            }
            (Compared::Same(_), None, Some(y)) if all[0].is_some() => {
                all[0] = Some(Conclusion::LikeOther(comparable && is_right(&y, a.1)));
            }
            _ => {}
        }
        all
    }
}

/// The same pictures count for more than another sound, which can be another language.
fn together(sound: &Check<Verdict>, pictures: &Check<compare::Verdict>) -> Compared {
    match (sound, pictures) {
        (Check::Done(Ok(Verdict::Same(link))), _) => Compared::Same(*link),
        (_, Check::Done(Ok(compare::Verdict::Same(link)))) => Compared::Same(*link),
        (Check::Done(Ok(Verdict::Different)), _) => Compared::Different,
        (_, Check::Done(Ok(compare::Verdict::Different))) => Compared::Different,
        _ => Compared::Unsure,
    }
}

/// Waits for this many frames from A and from B.
fn receive(taken: &Receiver<Taken>, counts: [usize; 2]) -> Result<Frames, String> {
    let mut frames = counts.map(|count| (0..count).map(|_| None).collect::<Vec<Option<Frame>>>());
    for _ in 0..counts[0] + counts[1] {
        let (side, request, time, image) = taken.recv().map_err(|_| "the pictures can't be read")?;
        frames[side][request] = Some(Frame { time, look: Look::new(&image) });
    }
    Ok(frames.map(|side| side.into_iter().flatten().collect()))
}

/// What a file turned out to be.
#[derive(Debug, PartialEq)]
enum Conclusion {
    Right,
    /// This episode of the season instead.
    Other(u32),
    Maybe(Vec<u32>),
    /// The other file is known, and this one is the same. Whether that makes it right.
    LikeOther(bool),
    Unknown,
    /// TMDB has no pictures of the expected episode, and it's none of the others.
    NoPictures,
    /// Comparing the two files says something else than the official pictures.
    Conflict,
}

/// Whether the file with these episodes is what it should be.
fn is_right(numbers: &[u32], official: &Official) -> bool {
    official.claim.episode.is_none() || numbers.iter().any(|n| official.claim.holds(*n))
}

/// The claim to go by: a file's own, unless the other says which episode it is and this one
/// doesn't.
fn expected<'a>(own: &'a Claim, other: Option<&'a Claim>) -> Option<&'a Claim> {
    let clearer = other.filter(|o| o.is_series() && !own.is_series() && own.year.is_none() && own.tmdb.is_none());
    clearer.or(Some(own).filter(|c| !c.is_empty())).or(other)
}

fn stop_search(side: &mut Side) {
    side.search = None;
    if let Some(stills) = &mut side.stills {
        stills.forget(|p| matches!(p, Purpose::Search(_)));
    }
}

fn start_search(side: &mut Side, gallery: Rc<Gallery>, expected: impl Fn(u32) -> bool) {
    let (Some(search), Some(stills)) = (&mut side.search, &mut side.stills) else { return };
    search.expected = gallery.parts.iter().map(|p| expected(p.number)).collect();
    search.frames.resize_with(gallery.looks.len(), || None);
    if gallery.looks.is_empty() {
        search.answer = Some(Answer::Unknown);
    } else {
        search.asked = ask_through(stills, search.duration, 500.0, Pass::Quick);
    }
    search.gallery = Some(gallery);
}

/// Looks in a file for the picture that the other one, the same video, was recognized by.
/// `time` turns a time in the other one into one in this file.
fn check_like(side: &mut Side, other: &Side, time: impl Fn(f64) -> f64) {
    let (Some(search), Some(stills), Some(known)) = (&mut side.search, &mut side.stills, &other.search) else { return };
    let Some((mut hint, there)) = known.clue(search) else { return };
    let around = times_around(time(there), search.duration);
    hint.left = around.len();
    search.hint = Some(hint);
    stills.ask_first(around.into_iter().map(|time| (Purpose::Search(Pass::Check), time)));
}

/// The moment itself, and then every half second up to three seconds away from it, the nearest
/// ones first.
fn times_around(time: f64, duration: f64) -> Vec<f64> {
    let steps = (1..=6).flat_map(|i| [i as f64 * -0.5, i as f64 * 0.5]);
    std::iter::once(0.0).chain(steps).map(|step| time + step).filter(|t| (0.0..duration).contains(t)).collect()
}

/// Gives both searches the answer that follows from what was found in either file.
fn share(ctx: &egui::Context, a: &mut Search, b: &mut Search, link: Link) {
    let done = |s: &Search| s.answer.is_some() && !s.shared;
    if !(a.same_gallery(b) && done(a) && done(b)) {
        return;
    }
    // When only one is sure, or they agree, that's the answer for both already.
    match (a.sure_of(), b.sure_of()) {
        (Some(x), Some(y)) if x != y => {}
        (None, None) => {}
        _ => return,
    }
    let together = [a.with(b, |time| link.to_a(time)), b.with(a, |time| link.to_b(time))];
    for (search, together) in [a, b].into_iter().zip(together) {
        let Some((answer, best)) = together else { continue };
        search.answer = Some(answer);
        if let Some((place, picture, image)) = best {
            search.best = Some(Best { place, picture, texture: texture(ctx, &image) });
        }
        search.shared = true;
    }
}

/// Asks for frames from the whole file: every two seconds, or `most` of them for a long one.
fn ask_through(stills: &mut Stills<Purpose>, duration: f64, most: f64, pass: Pass) -> usize {
    let step = (duration / most).max(2.0);
    let count = ((duration / step) as usize).max(1);
    for i in 0..count {
        stills.ask(Purpose::Search(pass), (i as f64 + 0.5) * step, pass != Pass::Quick);
    }
    count
}

/// Takes in one frame of the search, and starts the next pass when this one is done.
fn searched(side: &mut Side, ctx: &egui::Context, image: image::RgbaImage, time: f64, pass: Pass) {
    let (Some(search), Some(stills)) = (&mut side.search, &mut side.stills) else { return };
    let current = pass == search.pass || pass == Pass::Check;
    let Some(gallery) = search.gallery.clone().filter(|_| current && search.answer.is_none()) else {
        return;
    };
    if pass != Pass::Check {
        search.done += 1;
    } else if let Some(hint) = &mut search.hint {
        hint.left = hint.left.saturating_sub(1);
    }
    let look = Look::new(&image);
    let image = Arc::new(image);
    let (mut top, mut sure) = (0.0f32, false);
    for (picture, official) in gallery.looks.iter().enumerate() {
        let score = official.likeness(&look);
        search.scores.add(picture, score, time);
        if let Some(hint) = search.hint.as_mut().filter(|h| pass == Pass::Check && h.picture == picture)
            && hint.best.as_ref().is_none_or(|(before, _)| score > before.score)
        {
            hint.best = Some((Place { score, time }, image.clone()));
        }
        let frame = &mut search.frames[picture];
        let (place, question) = (Place { score, time }, gallery.question(&search.expected, search.duration));
        if frame.as_ref().is_none_or(|(before, _)| question.compare(&place, before).is_gt()) {
            *frame = Some((place, image.clone()));
        }
        // Something to look at in the meantime.
        if score > top && search.best.as_ref().is_none_or(|b| score > b.place.score) {
            top = score;
            search.best = Some(Best { place, picture, texture: texture(ctx, &image) });
        }
        // Nothing can beat this one by much.
        sure |= score > 0.985 && search.expected[gallery.owners[picture]];
    }
    let answer = gallery.question(&search.expected, search.duration).answer(&search.scores);
    // Only the expected episode can be found early. For another one all the pictures count.
    let sure = sure && answer == Answer::Right;
    // The other file is recognized and this one is the same video, so there is no need to go on.
    let checked = search.hint.as_ref().filter(|hint| pass == Pass::Check && hint.left == 0 && !sure);
    let answer = match checked {
        Some(hint) => search.after_hint(hint, answer),
        None => answer,
    };
    let checked = checked.and_then(|hint| Some((hint.picture, hint.best.clone()?)));
    let finished = sure || checked.is_some();
    if !finished && (pass == Pass::Check || search.done < search.asked) {
        return;
    }
    let finished = finished || pass == Pass::Close;
    stills.forget(|p| matches!(p, Purpose::Search(pass) if finished || *pass != Pass::Check));
    search.done = 0;
    if finished {
        let evidence = || {
            let question = gallery.question(&search.expected, search.duration);
            let (picture, _) = question.evidence(&search.scores, &answer)?;
            Some((picture, search.frames[picture].clone()?))
        };
        search.best = checked.or_else(evidence).map(|(picture, (place, image))| Best {
            place,
            picture,
            texture: texture(ctx, &image),
        });
        for frame in &mut search.frames {
            frame.take_if(|(place, _)| place.score < identify::FOUND);
        }
        search.answer = Some(answer);
    } else if pass == Pass::Quick && answer != Answer::Right {
        // Also when it looks like another episode: the keyframes can miss the expected one.
        search.pass = Pass::Thorough;
        search.asked = ask_through(stills, search.duration, 1800.0, Pass::Thorough);
    } else {
        search.pass = Pass::Close;
        let places = gallery.question(&search.expected, search.duration).best_places(&search.scores);
        for time in &places {
            for i in 0..14 {
                stills.ask(Purpose::Search(Pass::Close), (time - 1.5 + i as f64 * 0.5).max(0.0), true);
            }
        }
        search.asked = places.len() * 14;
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

    #[test]
    fn sound_and_pictures_together() {
        let link = Link { offset: 2.0, rate: 1.0 };
        let sound = |verdict| Check::Done(Ok(verdict));
        let pictures = |verdict| Check::Done(Ok(verdict));
        let dubbed = || sound(Verdict::Unsure(sound::OTHER_LANGUAGE));
        assert_eq!(together(&sound(Verdict::Same(link)), &Check::Waiting), Compared::Same(link));
        assert_eq!(together(&dubbed(), &Check::Running), Compared::Unsure);
        assert_eq!(together(&dubbed(), &pictures(compare::Verdict::Same(link))), Compared::Same(link));
        assert_eq!(together(&dubbed(), &pictures(compare::Verdict::Different)), Compared::Different);
        // A track with the wrong language in its name.
        let other = || sound(Verdict::Different);
        assert_eq!(together(&other(), &pictures(compare::Verdict::Same(link))), Compared::Same(link));
        assert_eq!(together(&other(), &pictures(compare::Verdict::Unsure("why"))), Compared::Different);
    }

    #[test]
    fn searches_in_the_same_video() {
        let ctx = egui::Context::default();
        let picture = |seed: u32| {
            image::RgbaImage::from_fn(64, 36, |x, y| {
                let v = (x * seed * 7 + y * (seed + 3) * 5) as u8;
                image::Rgba([v, v, v, 255])
            })
        };
        let part =
            |number| Part { number, name: String::new(), overview: String::new(), pictures: vec![picture(number)] };
        let gallery = Rc::new(Gallery::new(&ctx, Some((8, 2)), vec![part(1), part(2)]));
        assert_eq!(gallery.owners, [0, 1]);
        let search = |found: usize, score: f32, time: f64, answer: Answer| {
            let mut search = Search::new(1740.0);
            search.gallery = Some(gallery.clone());
            search.expected = vec![true, false];
            search.scores.add(found, score, time);
            search.frames = vec![None, None];
            search.frames[found] = Some((Place { score, time }, Arc::new(picture(9))));
            search.answer = Some(answer);
            search
        };
        // B starts 10 seconds later. The expected picture was only found there.
        let link = Link { offset: 10.0, rate: 1.0 };
        let mut a = search(1, 0.955, 1500.0, Answer::Other(1));
        let mut b = search(0, 0.99, 493.0, Answer::Right);
        share(&ctx, &mut a, &mut b, link);
        for (search, time) in [(&a, 483.0), (&b, 493.0)] {
            assert_eq!(search.answer, Some(Answer::Right));
            let best = search.best.as_ref().unwrap();
            assert_eq!((best.picture, best.place), (0, Place { score: 0.99, time }));
        }
        // One that's sure isn't made less sure by the other.
        let mut a = search(1, 0.99, 1500.0, Answer::Maybe(vec![0, 1]));
        let mut b = search(0, 0.99, 493.0, Answer::Right);
        share(&ctx, &mut a, &mut b, link);
        assert_eq!((a.answer.clone(), b.answer.clone()), (Some(Answer::Maybe(vec![0, 1])), Some(Answer::Right)));
        // While A is still being searched, it's checked for what B was recognized by.
        let mut a = search(1, 0.99, 1500.0, Answer::Unknown);
        a.answer = None;
        assert!(b.clue(&a).is_none());
        b.best =
            Some(Best { place: Place { score: 0.99, time: 493.0 }, picture: 0, texture: texture(&ctx, &picture(9)) });
        let (hint, time) = b.clue(&a).unwrap();
        assert_eq!((hint.picture, hint.numbers.as_slice(), time), (0, [1].as_slice(), 493.0));
        // The check settles it, also when the picture is hardly recognized here.
        assert_eq!(a.after_hint(&hint, Answer::Right), Answer::Right);
        for unclear in [Answer::Unknown, Answer::Other(1), Answer::Maybe(vec![1])] {
            assert_eq!(a.after_hint(&hint, unclear), Answer::Maybe(vec![0]));
        }
        // Only once.
        a.hint = Some(hint);
        assert!(b.clue(&a).is_none());
        assert_eq!(times_around(1.0, 2.0), [1.0, 0.5, 1.5, 0.0]);
        // Not before both are finished.
        let mut a = search(1, 0.955, 1500.0, Answer::Other(1));
        let mut b = search(0, 0.99, 493.0, Answer::Right);
        b.answer = None;
        share(&ctx, &mut a, &mut b, link);
        assert_eq!(a.answer, Some(Answer::Other(1)));
    }

    #[test]
    fn which_name_counts() {
        let claim = |name: &str| titles::read(Path::new(name));
        let (five, six) = (claim("Show S02E05.mkv"), claim("Show S02E06.mkv"));
        let (movie, unclear) = (claim("A Movie (2010).mkv"), claim("abc123.mkv"));
        assert_eq!(expected(&six, Some(&five)), Some(&six));
        assert_eq!(expected(&movie, Some(&five)), Some(&movie));
        assert_eq!(expected(&unclear, Some(&five)), Some(&five));
        assert_eq!(expected(&unclear, Some(&movie)), Some(&unclear));
        assert_eq!(expected(&unclear, None), Some(&unclear));
        let (dated, tagged) = (claim("Show 2026-12-24.mkv"), claim("abc123 {tmdb-5}.mkv"));
        assert_eq!(expected(&unclear, Some(&dated)), Some(&dated));
        assert_eq!(expected(&dated, Some(&five)), Some(&dated));
        assert_eq!(expected(&tagged, Some(&five)), Some(&tagged));
        assert_eq!(expected(&Claim::default(), Some(&movie)), Some(&movie));
        assert_eq!(expected(&Claim::default(), None), None);
    }
}
