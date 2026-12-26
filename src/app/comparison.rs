//! Two files that are compared: their players, the checks, and what TMDB says about them.
//! The window has one that's shown, and one for each episode when all of the folders are on one
//! screen. There can also be only one file, which is then checked against TMDB.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, TextureHandle};

use super::Settings;
use crate::compare::{self, Frame, Frames};
use crate::identify::{self, Answer, Place, Question, Scores};
use crate::mpv::{Lib, Player, Screen, State, Stills, Use};
use crate::picture::Look;
use crate::sound::{self, Link, Verdict};
use crate::titles::{self, Claim};
use crate::tmdb::{Choice, Client, Official, Part};

/// Snapshots per file.
pub(super) const SHOTS: usize = 6;
/// Twice the size of the still pictures.
pub(super) const STILL_SIZE: [u32; 2] = [640, 360];

/// What a still picture is for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Purpose {
    Shot(usize),
    /// For the comparison of A and B: which of the frames it asked for.
    Compare(usize),
    Search(Pass),
}

/// The steps of the search for the official pictures.
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Pass {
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
pub(super) struct Hint {
    pub(super) picture: usize,
    /// The episodes that the other file is.
    pub(super) numbers: Vec<u32>,
    /// How many frames are still to come.
    pub(super) left: usize,
    /// The one of them that looks most like the picture.
    pub(super) best: Option<(Place, Arc<image::RgbaImage>)>,
}

/// The official pictures of a whole season, or of a movie, which files are searched for.
pub(super) struct Gallery {
    /// The show and the season. `None` for a movie.
    pub(super) season: Option<(u64, u32)>,
    /// The movie is the only one.
    pub(super) parts: Vec<Part>,
    /// For each picture, the index of its part.
    pub(super) owners: Vec<usize>,
    /// For each part, whether it's put together from other episodes.
    pub(super) mixed: Vec<bool>,
    pub(super) looks: Vec<Look>,
    pub(super) textures: Vec<TextureHandle>,
}

impl Gallery {
    pub(super) fn new(ctx: &egui::Context, season: Option<(u64, u32)>, mut parts: Vec<Part>) -> Self {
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

    pub(super) fn question<'a>(&'a self, expected: &'a [bool], duration: f64) -> Question<'a> {
        // Movies have no recaps.
        let recaps = self.season.is_some();
        Question { pictures: &self.owners, expected, mixed: &self.mixed, duration, recaps }
    }
}

/// The frame shown as the result of a search.
pub(super) struct Best {
    pub(super) place: Place,
    /// Which official picture.
    pub(super) picture: usize,
    pub(super) texture: TextureHandle,
}

/// A place, which official picture it shows, and its frame.
pub(super) type Found = (Place, usize, Arc<image::RgbaImage>);

/// The search for the official pictures in one file.
pub(super) struct Search {
    /// `None` while the season's pictures are being fetched.
    pub(super) gallery: Option<Rc<Gallery>>,
    /// Which of the gallery's parts the file should be.
    pub(super) expected: Vec<bool>,
    pub(super) duration: f64,
    pub(super) asked: usize,
    pub(super) done: usize,
    pub(super) scores: Scores,
    /// The frame that looks most like each picture. At the end only those that show it are kept.
    pub(super) frames: Vec<Option<(Place, Arc<image::RgbaImage>)>>,
    pub(super) best: Option<Best>,
    pub(super) pass: Pass,
    /// Set when it's finished.
    pub(super) answer: Option<Answer>,
    /// What was found in the other file, the same video, counts here too.
    pub(super) shared: bool,
    pub(super) hint: Option<Hint>,
}

impl Search {
    pub(super) fn new(duration: f64) -> Self {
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
    pub(super) fn clue(&self, other: &Search) -> Option<(Hint, f64)> {
        if other.answer.is_some() || other.hint.is_some() || !self.same_gallery(other) {
            return None;
        }
        let best = self.best.as_ref().filter(|b| b.place.score >= identify::FOUND)?;
        Some((Hint { picture: best.picture, numbers: self.sure_of()?, left: 0, best: None }, best.place.time))
    }

    /// The answer after the last frame for the hint. The files are known to be the same video,
    /// so a certain match isn't needed: other colours or edges can make the same moment look
    /// too different for that. Then this file's answer is left to the other one.
    pub(super) fn after_hint(&self, hint: &Hint, answer: Answer) -> Answer {
        if self.names(&answer).as_ref() == Some(&hint.numbers) {
            return answer;
        }
        Answer::Maybe(self.gallery.iter().map(|g| g.owners[hint.picture]).collect())
    }

    pub(super) fn same_gallery(&self, other: &Search) -> bool {
        self.gallery.as_ref().zip(other.gallery.as_ref()).is_some_and(|(a, b)| Rc::ptr_eq(a, b))
    }

    /// What it comes to together with the search in another copy of the same video. `time`
    /// turns a time in that copy into one in this file.
    pub(super) fn with(&self, other: &Search, time: impl Fn(f64) -> f64) -> Option<(Answer, Option<Found>)> {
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

    pub(super) fn part(&self, index: usize) -> Option<&Part> {
        self.gallery.as_ref()?.parts.get(index)
    }

    /// The numbers of the episodes.
    pub(super) fn numbers(&self, parts: &[usize]) -> Vec<u32> {
        parts.iter().filter_map(|p| Some(self.part(*p)?.number)).collect()
    }

    /// The numbers of the episodes the answer names, if it's sure.
    pub(super) fn sure_of(&self) -> Option<Vec<u32>> {
        self.names(self.answer.as_ref()?)
    }

    pub(super) fn names(&self, answer: &Answer) -> Option<Vec<u32>> {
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
pub(super) struct Side {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) bytes: u64,
    pub(super) claim: Claim,
    /// Shows the video, if it's to be watched.
    pub(super) player: Option<Player>,
    /// The player has been told what to show.
    watched: bool,
    /// Set once the file is open and its first picture is there.
    pub(super) started: bool,
    /// What was known when the file was closed.
    last: State,
    pub(super) stills: Option<Stills<Purpose>>,
    pub(super) shots: [Option<TextureHandle>; SHOTS],
    pub(super) subtitle: Option<i64>,
    /// Subtitle tracks there were the last time; a new one was dropped on the file.
    pub(super) subtitle_count: usize,
    pub(super) search: Option<Search>,
}

impl Side {
    pub(super) fn state(&self) -> &State {
        let stills = || self.stills.as_ref().map(Stills::state);
        let open = self.player.as_ref().map(|p| &p.state).or_else(stills);
        // While a file is opened again, what was known about it still holds.
        let known = |s: &&State| !self.started || s.error.is_some() || (s.ready && s.duration > 0.0);
        open.filter(known).unwrap_or(&self.last)
    }

    pub(super) fn has_video(&self) -> bool {
        self.state().has_video()
    }

    pub(super) fn seek(&mut self, time: f64, exact: bool) {
        if let Some(player) = &mut self.player {
            player.seek(time, exact);
        }
    }

    /// What takes the still pictures. The file is opened for it if it isn't open yet.
    fn stills(&mut self, tools: &Tools) -> Option<&mut Stills<Purpose>> {
        if self.stills.is_none()
            && let Ok(lib) = &tools.lib
        {
            self.stills = Stills::new(lib, &tools.screen, &self.path, STILL_SIZE).ok();
        }
        self.stills.as_mut()
    }

    /// Whether there's still something to be read from the file.
    fn busy(&self) -> bool {
        let state = self.state();
        // Without a length nothing can be compared.
        if state.error.is_some() || (state.ready && state.duration <= 0.0) {
            return false;
        }
        !self.started
            || self.stills.as_ref().is_some_and(Stills::working)
            || self.search.as_ref().is_some_and(|s| s.answer.is_none())
    }
}

/// What all comparisons use.
pub(super) struct Tools {
    pub(super) lib: Result<Arc<Lib>, String>,
    pub(super) screen: Screen,
    seasons: RefCell<Seasons>,
}

impl Tools {
    pub(super) fn new(lib: Result<Arc<Lib>, String>, screen: Screen) -> Rc<Self> {
        Rc::new(Self { lib, screen, seasons: RefCell::default() })
    }
}

/// The official pictures of whole seasons. The episodes of a season are all searched for the
/// same ones, so they are only fetched once.
#[derive(Default)]
struct Seasons {
    /// The ones fetched last.
    galleries: Vec<Rc<Gallery>>,
    /// The one being fetched, and whether that was stopped.
    fetching: Option<Fetch>,
}

/// The show and the season, and how to stop it.
type Fetch = ((u64, u32), Arc<AtomicBool>);

pub(super) enum Message {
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
pub(super) enum Episode {
    Nothing,
    Loading,
    Failed(String),
    Found(Arc<Official>, Vec<TextureHandle>),
}

/// A check of the two files against each other, in the background.
pub(super) enum Check<V> {
    Waiting,
    Running,
    Done(Result<V, String>),
}

/// What the checks say together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Compared {
    Same(Link),
    Different,
    Unsure,
}

/// A frame for the comparison of the pictures: the side, which of the requests, and when.
pub(super) type Taken = (usize, usize, f64, image::RgbaImage);

/// Up to two files, and what was found out about them.
pub(super) struct Comparison {
    tools: Rc<Tools>,
    pub(super) sides: [Option<Side>; 2],
    /// Play both as soon as they are open.
    play: bool,
    /// Where the comparison is, in A's time.
    pub(super) now: f64,
    pub(super) link: Link,
    /// The user moved B against A, so the checks leave it alone.
    link_by_hand: bool,
    pub(super) playing: bool,
    /// The last time the two were brought back in step while playing.
    corrected: Instant,
    /// When to go to the exact place, after quick jumps.
    settle: Option<Instant>,
    pub(super) check: Check<Verdict>,
    /// Compares the pictures, when the sound isn't the same.
    pub(super) pictures: Check<compare::Verdict>,
    /// Where the frames for that go, while it's running.
    frames: Option<Sender<Taken>>,
    cancel: Arc<AtomicBool>,
    /// Goes up when the files change, so that late answers are ignored.
    generation: u64,
    /// What each file should be. Usually the same for both.
    pub(super) episodes: [Episode; 2],
    episode_generations: [u64; 2],
    /// What was last read from the names, so that it's only looked up when that changes.
    pub(super) named: [Option<Claim>; 2],
    /// The side whose official episode is shown, if they differ.
    pub(super) focus: usize,
    /// The season that this one is fetching.
    fetching: Option<Fetch>,
    /// The fields to look something else up.
    pub(super) editing: bool,
    pub(super) edit: (String, String, String, String),
    tx: Sender<Message>,
    rx: Receiver<Message>,
    /// What went wrong, to be shown.
    pub(super) problem: Option<String>,
    /// Keeps smaller snapshots, when there are very many comparisons.
    pub(super) small: bool,
    /// Whether the official pictures have been looked for.
    pub(super) asked: bool,
    /// Which of the snapshots is shown large among the other episodes.
    pub(super) shot: usize,
}

impl Drop for Comparison {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.stop_fetching();
    }
}

impl Comparison {
    pub(super) fn new(tools: &Rc<Tools>) -> Self {
        let (tx, rx) = channel();
        Self {
            tools: tools.clone(),
            sides: [None, None],
            play: false,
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
            fetching: None,
            editing: false,
            edit: Default::default(),
            tx,
            rx,
            problem: None,
            small: false,
            asked: false,
            shot: SHOTS / 2 - 1,
        }
    }

    pub(super) fn empty(&self) -> bool {
        self.sides.iter().all(Option::is_none)
    }

    /// Whether these are the files.
    pub(super) fn is_of(&self, files: &[Option<PathBuf>; 2]) -> bool {
        self.sides.iter().zip(files).all(|(side, file)| side.as_ref().map(|s| &s.path) == file.as_ref())
    }

    /// Opens a file, to be watched or only to be checked.
    pub(super) fn open(&mut self, side: usize, path: &Path, watch: bool) {
        if self.tools.lib.is_err() {
            return;
        }
        self.close(side);
        let mut new = Side {
            name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            bytes: 0,
            claim: titles::read(path),
            path: path.to_owned(),
            player: None,
            watched: false,
            started: false,
            last: State::default(),
            stills: None,
            shots: Default::default(),
            subtitle: None,
            subtitle_count: 0,
            search: None,
        };
        if watch {
            match self.player(path) {
                Ok(player) => new.player = Some(player),
                Err(e) => {
                    self.problem = Some(e);
                    return;
                }
            }
        } else if new.stills(&self.tools).is_none() {
            new.last.error = Some("it can't be opened".into());
        }
        self.sides[side] = Some(new);
    }

    fn player(&self, path: &Path) -> Result<Player, String> {
        Player::new(self.tools.lib.as_ref()?, &self.tools.screen, path, Use::Watch)
    }

    /// Opens the videos to be watched, of files that so far were only checked.
    pub(super) fn watch(&mut self) {
        self.problem = None;
        for i in 0..2 {
            let Some(path) = self.sides[i].as_ref().filter(|s| s.player.is_none()).map(|s| s.path.clone()) else {
                continue;
            };
            match self.player(&path) {
                Ok(player) => {
                    let side = self.sides[i].as_mut().unwrap();
                    (side.player, side.watched) = (Some(player), false);
                }
                Err(e) => self.problem = Some(e),
            }
        }
    }

    pub(super) fn show_subtitles(&self, show: bool) {
        self.sides.iter().flatten().filter_map(|s| s.player.as_ref()).for_each(|p| p.show_subtitles(show));
    }

    /// Closes the videos. The checks go on.
    pub(super) fn unwatch(&mut self) {
        self.playing = false;
        self.play = false;
        self.settle = None;
        self.editing = false;
        let tools = self.tools.clone();
        for side in self.sides.iter_mut().flatten() {
            side.last = side.state().clone();
            // A file that wasn't open yet still has to be.
            if side.player.take().is_some() && !side.started && side.last.error.is_none() {
                side.stills(&tools);
            }
        }
    }

    /// Whether everything that was asked for is done.
    pub(super) fn finished(&self) -> bool {
        let failed = |s: &Side| s.state().error.is_some() || (s.state().ready && s.state().duration <= 0.0);
        let sides = || self.sides.iter().flatten();
        !sides().any(Side::busy)
            && !matches!(self.check, Check::Running)
            && !matches!(self.pictures, Check::Running)
            // A single file has nothing to be compared with.
            && (sides().count() == 1 || sides().any(failed) || !matches!(self.check, Check::Waiting))
    }

    /// Whether the two were compared, also if that failed.
    pub(super) fn is_compared(&self) -> bool {
        let running = matches!(self.check, Check::Running) || matches!(self.pictures, Check::Running);
        !running && (matches!(self.check, Check::Done(_)) || self.finished())
    }

    /// Closes the files and keeps what was found. They are opened again when that's needed.
    pub(super) fn put_away(&mut self) {
        self.unwatch();
        for side in self.sides.iter_mut().flatten() {
            side.last = side.state().clone();
            side.stills = None;
            side.search.take_if(|s| s.answer.is_none());
            if let Some(search) = &mut side.search {
                search.frames.iter_mut().for_each(|f| *f = None);
            }
        }
    }

    pub(super) fn is_put_away(&self) -> bool {
        self.sides.iter().flatten().all(|s| s.player.is_none() && s.stills.is_none())
    }

    /// Whether what TMDB says about the files is still to come.
    pub(super) fn looking_up(&self) -> bool {
        self.episodes.iter().any(|e| matches!(e, Episode::Loading))
    }

    /// Takes a file away, and what depends on both.
    pub(super) fn close(&mut self, side: usize) {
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
            if let Some(player) = &side.player {
                player.set_paused(true);
            }
            if let Some(stills) = &mut side.stills {
                stills.forget(|p| matches!(p, Purpose::Compare(_)));
            }
            // With another file next to it, the snapshots may be of other moments.
            if side.started {
                Self::ask_shots(&self.tools, side, |_| None);
            }
        }
    }

    // ----- time -----

    /// Where a side should be for the current place.
    pub(super) fn place(&self, side: usize) -> f64 {
        if side == 0 { self.now } else { self.link.to_b(self.now) }
    }

    /// The first and the last moment in either file, in A's time.
    pub(super) fn range(&self) -> (f64, f64) {
        let (mut from, mut to) = (f64::MAX, 0.0f64);
        for (i, side) in self.sides.iter().enumerate() {
            let Some(side) = side else { continue };
            let end = side.state().duration;
            let (a, b) = if i == 0 { (0.0, end) } else { (self.link.to_a(0.0), self.link.to_a(end)) };
            from = from.min(a);
            to = to.max(b);
        }
        if from > to { (0.0, 1.0) } else { (from, to.max(from + 1.0)) }
    }

    /// Moves both files. Quick jumps go to the nearest keyframe first and to the exact place
    /// once the user stops.
    pub(super) fn go(&mut self, time: f64, exact: bool) {
        let (from, to) = self.range();
        self.now = time.clamp(from, to);
        self.settle = (!exact).then(|| Instant::now() + Duration::from_millis(180));
        for i in 0..2 {
            let place = self.place(i);
            if let Some(side) = &mut self.sides[i] {
                side.seek(place, exact);
            }
        }
    }

    /// Moves one file against the other.
    pub(super) fn shift(&mut self, side: usize, seconds: f64) {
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
            side.seek(place, false);
        }
        self.settle = Some(Instant::now() + Duration::from_millis(180));
    }

    /// Plays both from here once they are open.
    pub(super) fn play_from(&mut self, time: f64) {
        self.now = time;
        self.play = true;
    }

    pub(super) fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        if playing {
            self.go(self.now, true);
        }
        for player in self.sides.iter().flatten().filter_map(|s| s.player.as_ref()) {
            player.set_paused(!playing);
        }
    }

    /// While playing, the time comes from the file that's heard, and the other follows.
    pub(super) fn follow(&mut self, heard: usize) {
        if !self.playing {
            return;
        }
        let ok = |side: &Option<Side>| {
            side.as_ref().and_then(|s| s.player.as_ref()).is_some_and(|p| !p.busy() && !p.state.at_end)
        };
        let lead = [heard, 1 - heard].into_iter().find(|i| ok(&self.sides[*i]));
        let Some(lead) = lead else {
            if self.sides.iter().flatten().all(|s| s.state().at_end) {
                self.set_playing(false);
            }
            return;
        };
        let time = self.sides[lead].as_ref().unwrap().state().time;
        self.now = if lead == 0 { time } else { self.link.to_a(time) };
        let other = 1 - lead;
        if ok(&self.sides[other]) && self.corrected.elapsed() > Duration::from_secs(3) {
            let place = self.place(other);
            let side = self.sides[other].as_mut().unwrap();
            if (side.state().time - place).abs() > 0.3 && place > 0.0 && place < side.state().duration {
                side.seek(place + 0.1, true);
                self.corrected = Instant::now();
            }
        }
    }

    // ----- background work -----

    /// Takes in what the players and the other threads have to say.
    pub(super) fn update(&mut self, ctx: &egui::Context, settings: &Settings) {
        for i in 0..2 {
            let place = self.place(i);
            let Some(side) = &mut self.sides[i] else { continue };
            if let Some(player) = &mut side.player {
                player.poll();
                if player.state.ready && !side.watched && player.state.duration > 0.0 {
                    side.watched = true;
                    player.set_muted(settings.sound != Some(i));
                    player.show_subtitles(settings.subtitles);
                    if !side.started {
                        side.subtitle = usual_subtitle(&player.state);
                    }
                    player.choose("sid", side.subtitle);
                    player.seek(place, true);
                    side.subtitle_count = subtitles(&player.state).count();
                }
                // Subtitles dropped on the window become a new track.
                let count = subtitles(&player.state).count();
                if side.watched && count > side.subtitle_count {
                    side.subtitle = subtitles(&player.state).last().map(|t| t.id);
                }
                if side.watched {
                    side.subtitle_count = count;
                }
            }
            let state = side.state();
            if state.ready && !side.started && state.duration > 0.0 {
                side.started = true;
                side.bytes = std::fs::metadata(&side.path).map(|m| m.len()).unwrap_or(0);
                side.stills(&self.tools);
                self.ask_all_shots(self.link);
                self.start_check();
                ctx.request_repaint();
            }
        }
        let open = |s: &Side| s.watched || s.state().error.is_some();
        if self.play && self.sides.iter().flatten().all(open) {
            self.play = false;
            self.set_playing(true);
        }
        self.follow(settings.sound.unwrap_or(0));
        if let Some(at) = self.settle {
            let now = Instant::now();
            if now >= at {
                self.go(self.now, true);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        self.take_stills(ctx);
        self.take_messages(ctx, &settings.tmdb_key);
        self.share_searches(ctx);
        if self.sides.iter().flatten().any(|s| s.search.as_ref().is_some_and(|s| s.gallery.is_none())) {
            self.next_season(&settings.tmdb_key);
            // Another comparison may be fetching it.
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    pub(super) fn take_messages(&mut self, ctx: &egui::Context, key: &str) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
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
                Message::Season(season, result) => self.season_fetched(ctx, season, result, key),
                _ => {}
            }
        }
    }

    pub(super) fn start_check(&mut self) {
        let [Some(a), Some(b)] = &self.sides else { return };
        let Ok(lib) = &self.tools.lib else { return };
        if !(a.started && b.started && matches!(self.check, Check::Waiting)) {
            return;
        }
        self.check = Check::Running;
        let source = |s: &Side| sound::source(&s.path, s.state().duration, &s.state().tracks);
        let (a, b, lib) = (source(a), source(b), lib.clone());
        let (tx, ctx, cancel, generation) =
            (self.tx.clone(), self.tools.screen.ctx.clone(), self.cancel.clone(), self.generation);
        std::thread::spawn(move || {
            let result = sound::compare(&lib, &a, &b, &cancel);
            let _ = tx.send(Message::Sound(generation, result));
            ctx.request_repaint();
        });
    }

    pub(super) fn sound_checked(&mut self, result: Result<Verdict, String>) {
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

    pub(super) fn start_pictures(&mut self) {
        let [Some(a), Some(b)] = &self.sides else { return };
        if !(a.has_video() && b.has_video()) {
            return;
        }
        self.pictures = Check::Running;
        let lengths = [a, b].map(|s| s.state().duration);
        let (frames, taken) = channel();
        self.frames = Some(frames);
        let (tx, ctx, generation) = (self.tx.clone(), self.tools.screen.ctx.clone(), self.generation);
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

    pub(super) fn ask_frames(&mut self, times: [Vec<f64>; 2]) {
        for (side, times) in self.sides.iter_mut().zip(times) {
            if let Some(stills) = side.as_mut().and_then(|s| s.stills.as_mut()) {
                stills.ask_first(times.into_iter().enumerate().map(|(i, time)| (Purpose::Compare(i), time)));
            }
        }
    }

    pub(super) fn pictures_checked(&mut self, result: Result<compare::Verdict, String>) {
        self.frames = None;
        if let Ok(compare::Verdict::Same(link)) = &result
            && !self.link_by_hand
        {
            self.set_link(*link);
        }
        self.pictures = Check::Done(result);
    }

    /// What the sound and the pictures say together.
    pub(super) fn compared(&self) -> Compared {
        together(&self.check, &self.pictures)
    }

    pub(super) fn set_link(&mut self, link: Link) {
        let moved = (self.link.offset - link.offset).abs() > 0.3 || self.link.rate != link.rate;
        self.link = link;
        self.link_by_hand = false;
        if moved {
            self.go(self.now, true);
            self.ask_all_shots(link);
        }
    }

    /// The offset the checks found, if it isn't the one in use.
    pub(super) fn suggested_link(&self) -> Option<Link> {
        match self.compared() {
            Compared::Same(link) if (link.offset - self.link.offset).abs() > 0.02 => Some(link),
            _ => None,
        }
    }

    /// The moments of the snapshots, in A's time: spread over what both files have.
    pub(super) fn shot_times(&self) -> [f64; SHOTS] {
        let length = |s: &Option<Side>| s.as_ref().filter(|s| s.started).map(|s| s.state().duration);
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

    pub(super) fn ask_all_shots(&mut self, link: Link) {
        let times = self.shot_times();
        for (i, side) in self.sides.iter_mut().enumerate() {
            if let Some(side) = side {
                Self::ask_shots(&self.tools, side, |shot| {
                    Some(if i == 0 { times[shot] } else { link.to_b(times[shot]) })
                });
            }
        }
    }

    pub(super) fn ask_shots(tools: &Tools, side: &mut Side, time: impl Fn(usize) -> Option<f64>) {
        let Some(stills) = side.stills(tools) else { return };
        stills.forget(|p| matches!(p, Purpose::Shot(_)));
        // The pictures already there stay until the new ones replace them, so that the row doesn't
        // flicker. They come before a search, or the old ones would stay for as long as that takes.
        let wanted: Vec<_> = (0..SHOTS).filter_map(|shot| Some((Purpose::Shot(shot), time(shot)?))).collect();
        stills.ask_first(wanted.into_iter());
    }

    pub(super) fn take_stills(&mut self, ctx: &egui::Context) {
        // Without frames the comparison can't go on.
        if self.sides.iter().flatten().any(|s| s.stills.as_ref().is_none_or(Stills::failed)) {
            self.frames = None;
        }
        for (i, side) in self.sides.iter_mut().enumerate() {
            let Some(side) = side else { continue };
            let Some(stills) = &mut side.stills else { continue };
            if let Some(still) = stills.poll() {
                match still.tag {
                    Purpose::Shot(shot) => {
                        let [w, h] = STILL_SIZE;
                        let image = if self.small {
                            image::imageops::thumbnail(&still.image, w / 4, h / 4)
                        } else {
                            still.image
                        };
                        side.shots[shot] = Some(texture(ctx, &image));
                    }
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
    pub(super) fn look_up_names(&mut self, key: &str) {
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
            [Some(a), Some(b)] if a == b => self.look_up([true, true], a, None, key),
            [a, b] => {
                if let Some(a) = a {
                    self.look_up([true, false], a, None, key);
                }
                if let Some(b) = b {
                    self.look_up([false, true], b, None, key);
                }
            }
        }
    }

    /// What a file should be, by its own name, or by the other's if its own says too little.
    pub(super) fn claim(&self, side: usize) -> Option<Claim> {
        let own = &self.sides[side].as_ref()?.claim;
        let other = self.sides[1 - side].as_ref().map(|s| &s.claim).filter(|c| !c.is_empty());
        expected(own, other).cloned()
    }

    pub(super) fn set_episode(&mut self, side: usize, episode: Episode) {
        self.episode_generations[side] += 1;
        self.episodes[side] = episode;
        if let Some(side) = &mut self.sides[side] {
            stop_search(side);
        }
    }

    pub(super) fn look_up(&mut self, sides: [bool; 2], claim: Claim, pick: Option<Choice>, key: &str) {
        let ready = !key.trim().is_empty();
        let mut requests = [None, None];
        for i in (0..2).filter(|i| sides[*i]) {
            self.set_episode(i, if ready { Episode::Loading } else { Episode::Nothing });
            requests[i] = Some(self.episode_generations[i]);
        }
        if !ready {
            return;
        }
        let client = Client::new(key);
        let (tx, ctx) = (self.tx.clone(), self.tools.screen.ctx.clone());
        std::thread::spawn(move || {
            let result = client.look_up(&claim, pick);
            let _ = tx.send(Message::Official(requests, Box::new(result)));
            ctx.request_repaint();
        });
    }

    /// Whether both files should be the same episode or movie.
    pub(super) fn same_expected(&self) -> bool {
        match &self.episodes {
            [Episode::Found(a, _), Episode::Found(b, _)] => a.is_same(b),
            [Episode::Found(..), _] | [_, Episode::Found(..)] => false,
            _ => self.named[0] == self.named[1],
        }
    }

    /// The side whose official episode is shown, and the sides it's for.
    pub(super) fn shown(&self) -> (usize, [bool; 2]) {
        let open = self.sides.each_ref().map(Option::is_some);
        if open == [true, true] && self.same_expected() {
            return (0, open);
        }
        let focus = if open[self.focus] { self.focus } else { 1 - self.focus };
        (focus, [focus == 0, focus == 1])
    }

    // ----- which episode it really is -----

    /// Goes through the files to find the frames that look like the official pictures.
    pub(super) fn identify(&mut self, ctx: &egui::Context, key: &str) {
        self.asked = true;
        self.problem = None;
        self.stop_searches();
        // Two copies of a movie are searched for the same pictures.
        let mut movie: Option<(u64, Rc<Gallery>)> = None;
        for i in 0..2 {
            let Episode::Found(official, _) = &self.episodes[i] else { continue };
            let Some(side) = self.sides[i].as_mut().filter(|s| s.started) else { continue };
            if side.stills(&self.tools).is_none_or(|s| s.failed()) {
                continue;
            }
            side.search = Some(Search::new(side.state().duration));
            if official.claim.episode.is_none() {
                let known = movie.take().filter(|m| m.0 == official.chosen);
                let (_, gallery) = movie.insert(
                    known.unwrap_or_else(|| (official.chosen, Rc::new(Gallery::new(ctx, None, vec![official.part()])))),
                );
                start_search(side, gallery.clone(), |_| true);
            }
        }
        self.next_season(key);
    }

    /// Starts the searches whose season is there, and fetches the next one that isn't.
    pub(super) fn next_season(&mut self, key: &str) {
        let tools = self.tools.clone();
        let mut seasons = tools.seasons.borrow_mut();
        for i in 0..2 {
            let Episode::Found(official, _) = &self.episodes[i] else { continue };
            let Some((season, number)) = official.claim.episode else { continue };
            let Some(side) = &mut self.sides[i] else { continue };
            if side.search.as_ref().is_none_or(|s| s.gallery.is_some()) {
                continue;
            }
            let wanted = (official.chosen, season);
            // Of a very long season only the part around the episode was fetched.
            let known = seasons
                .galleries
                .iter()
                .find(|g| g.season == Some(wanted) && g.parts.iter().any(|p| p.number == number));
            if let Some(gallery) = known {
                let claim = official.claim.clone();
                start_search(side, gallery.clone(), |number| claim.holds(number));
                continue;
            }
            // One at a time, also when it's for another comparison. That can be the same one.
            if seasons.fetching.as_ref().is_some_and(|(_, stopped)| !stopped.load(Ordering::Relaxed)) {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.fetching = Some((wanted, cancel.clone()));
            seasons.fetching = self.fetching.clone();
            let client = Client::new(key);
            let official = official.clone();
            let (tx, ctx) = (self.tx.clone(), self.tools.screen.ctx.clone());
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

    pub(super) fn season_fetched(
        &mut self,
        ctx: &egui::Context,
        season: (u64, u32),
        result: Result<Vec<Part>, String>,
        key: &str,
    ) {
        // An answer that was sent just before it was stopped.
        if self.fetching.take_if(|f| f.0 == season).is_none() {
            return;
        }
        self.tools.seasons.borrow_mut().fetching = None;
        match result {
            Ok(parts) => {
                let galleries = &mut self.tools.seasons.borrow_mut().galleries;
                galleries.insert(0, Rc::new(Gallery::new(ctx, Some(season), parts)));
                galleries.truncate(3);
            }
            Err(e) => {
                self.stop_searches();
                self.problem = Some(e);
                return;
            }
        }
        self.next_season(key);
    }

    pub(super) fn stop_searches(&mut self) {
        self.sides.iter_mut().flatten().for_each(stop_search);
        self.stop_fetching();
    }

    fn stop_fetching(&mut self) {
        if let Some((_, cancel)) = self.fetching.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Whether there is anything to look for in the files.
    pub(super) fn can_identify(&self) -> bool {
        self.sides.iter().zip(&self.episodes).any(|(side, episode)| {
            side.as_ref().is_some_and(|s| s.started && !s.stills.as_ref().is_some_and(Stills::failed))
                && match episode {
                    // The other episodes can have pictures when this one has none.
                    Episode::Found(official, _) => official.claim.episode.is_some() || !official.pictures.is_empty(),
                    _ => false,
                }
        })
    }

    /// Whether TMDB didn't have what the names say, or couldn't be asked.
    pub(super) fn not_found(&self) -> bool {
        self.episodes.iter().any(|e| matches!(e, Episode::Failed(_)))
    }

    /// Whether the official pictures can be looked for, and there's no answer from that yet. It
    /// can have been stopped, or the pictures couldn't be fetched.
    pub(super) fn unanswered(&self) -> bool {
        self.finished() && self.can_identify() && self.conclusions().iter().all(Option::is_none)
    }

    /// What was looked up for a side, or what its name says.
    pub(super) fn shown_claim(&self, side: usize) -> Claim {
        match &self.episodes[side] {
            // The show that was chosen, which can be another one than the name says.
            Episode::Found(official, _) => Claim { tmdb: Some(official.chosen), ..official.claim.clone() },
            _ => self.named[side].clone().unwrap_or_default(),
        }
    }

    pub(super) fn searching(&self) -> bool {
        self.sides.iter().flatten().any(|s| s.search.as_ref().is_some_and(|s| s.answer.is_none()))
    }

    /// When one file is recognized, the other one, the same video, is checked at that moment
    /// first. Once both files have been searched and turn out to be the same video, but the answers
    /// differ or neither is sure, what was found in one counts for both. A picture can be
    /// missed in one of them.
    pub(super) fn share_searches(&mut self, ctx: &egui::Context) {
        let Compared::Same(link) = self.compared() else { return };
        let [Some(a), Some(b)] = &mut self.sides else { return };
        check_like(a, b, |time| link.to_a(time));
        check_like(b, a, |time| link.to_b(time));
        if let (Some(a), Some(b)) = (&mut a.search, &mut b.search) {
            share(ctx, a, b, link);
        }
    }

    /// What the search says about each file, taking into account whether they are the same.
    pub(super) fn conclusions(&self) -> [Option<Conclusion>; 2] {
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
pub(super) fn together(sound: &Check<Verdict>, pictures: &Check<compare::Verdict>) -> Compared {
    match (sound, pictures) {
        (Check::Done(Ok(Verdict::Same(link))), _) => Compared::Same(*link),
        (_, Check::Done(Ok(compare::Verdict::Same(link)))) => Compared::Same(*link),
        (Check::Done(Ok(Verdict::Different)), _) => Compared::Different,
        (_, Check::Done(Ok(compare::Verdict::Different))) => Compared::Different,
        _ => Compared::Unsure,
    }
}

/// Waits for this many frames from A and from B.
pub(super) fn receive(taken: &Receiver<Taken>, counts: [usize; 2]) -> Result<Frames, String> {
    let mut frames = counts.map(|count| (0..count).map(|_| None).collect::<Vec<Option<Frame>>>());
    for _ in 0..counts[0] + counts[1] {
        let (side, request, time, image) = taken.recv().map_err(|_| "the pictures can't be read")?;
        frames[side][request] = Some(Frame { time, look: Look::new(&image) });
    }
    Ok(frames.map(|side| side.into_iter().flatten().collect()))
}

/// What a file turned out to be.
#[derive(Debug, PartialEq)]
pub(super) enum Conclusion {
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
pub(super) fn is_right(numbers: &[u32], official: &Official) -> bool {
    official.claim.episode.is_none() || numbers.iter().any(|n| official.claim.holds(*n))
}

/// The claim to go by: a file's own, unless the other says which episode it is and this one
/// doesn't.
pub(super) fn expected<'a>(own: &'a Claim, other: Option<&'a Claim>) -> Option<&'a Claim> {
    let clearer = other.filter(|o| o.is_series() && !own.is_series() && own.year.is_none() && own.tmdb.is_none());
    clearer.or(Some(own).filter(|c| !c.is_empty())).or(other)
}

pub(super) fn stop_search(side: &mut Side) {
    side.search = None;
    if let Some(stills) = &mut side.stills {
        stills.forget(|p| matches!(p, Purpose::Search(_)));
    }
}

pub(super) fn start_search(side: &mut Side, gallery: Rc<Gallery>, expected: impl Fn(u32) -> bool) {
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
pub(super) fn check_like(side: &mut Side, other: &Side, time: impl Fn(f64) -> f64) {
    let (Some(search), Some(stills), Some(known)) = (&mut side.search, &mut side.stills, &other.search) else { return };
    let Some((mut hint, there)) = known.clue(search) else { return };
    let around = times_around(time(there), search.duration);
    hint.left = around.len();
    search.hint = Some(hint);
    stills.ask_first(around.into_iter().map(|time| (Purpose::Search(Pass::Check), time)));
}

/// The moment itself, and then every half second up to three seconds away from it, the nearest
/// ones first.
pub(super) fn times_around(time: f64, duration: f64) -> Vec<f64> {
    let steps = (1..=6).flat_map(|i| [i as f64 * -0.5, i as f64 * 0.5]);
    std::iter::once(0.0).chain(steps).map(|step| time + step).filter(|t| (0.0..duration).contains(t)).collect()
}

/// Gives both searches the answer that follows from what was found in either file.
pub(super) fn share(ctx: &egui::Context, a: &mut Search, b: &mut Search, link: Link) {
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
pub(super) fn ask_through(stills: &mut Stills<Purpose>, duration: f64, most: f64, pass: Pass) -> usize {
    let step = (duration / most).max(2.0);
    let count = ((duration / step) as usize).max(1);
    for i in 0..count {
        stills.ask(Purpose::Search(pass), (i as f64 + 0.5) * step, pass != Pass::Quick);
    }
    count
}

/// Takes in one frame of the search, and starts the next pass when this one is done.
pub(super) fn searched(side: &mut Side, ctx: &egui::Context, image: image::RgbaImage, time: f64, pass: Pass) {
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

pub(super) fn subtitles(state: &State) -> impl Iterator<Item = &crate::mpv::Track> {
    state.tracks.iter().filter(|t| t.kind == "sub")
}

/// Files next to the video come first, then the video's own subtitles. "Forced" ones, which
/// only translate a few signs, come last.
pub(super) fn usual_subtitle(state: &State) -> Option<i64> {
    subtitles(state).max_by_key(|t| (t.external, !t.forced, t.default, -t.id)).map(|t| t.id)
}

pub(super) fn texture(ctx: &egui::Context, image: &image::RgbaImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    ctx.load_texture("still", image, egui::TextureOptions::LINEAR)
}

/// Whether a file's length is far from the official one. TMDB's lengths are rounded, and
/// often include time for advertisements.
pub(super) fn odd_length(seconds: f64, official: Option<u32>) -> bool {
    official.is_some_and(|m| {
        let official = m as f64 * 60.0;
        (seconds - official).abs() > (official * 0.25).max(240.0)
    })
}

pub(super) fn clock(seconds: f64) -> String {
    let sign = if seconds < -0.5 { "-" } else { "" };
    let s = seconds.abs().round() as u64;
    if s >= 3600 {
        format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{sign}{}:{:02}", s / 60, s % 60)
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
