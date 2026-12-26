//! All episodes of two folders, or of a single one, on one screen: a row for each, with
//! everything about it next to each other. The files are read a few at a time and closed again, because they can be on the
//! network. The row that's played has the videos themselves.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Layout, Pos2, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, Vec2, text::LayoutJob,
};

use super::comparison::*;
use super::view::{self, Line, small_button, thumbnail};
use super::*;
use crate::theme::p;
use crate::tmdb::Official;
use crate::{identify, widgets};

/// How many episodes are compared at the same time.
const AT_ONCE: usize = 2;
/// With more episodes than this, their snapshots are kept smaller.
const MANY: usize = 40;
/// Between the columns.
const GAP: f32 = 12.0;
const PADDING: f32 = 8.0;
/// The two lines under a picture.
const CAPTION: f32 = 36.0;
/// The slider and its buttons, under the row that's played.
const CONTROLS: f32 = 58.0;

/// Something that was clicked in a row.
enum Action {
    /// Play it, from this moment of A.
    Play(f64),
    /// Show another snapshot large.
    Shot(usize),
    /// Go there in the row that's played.
    Go(f64),
    /// Show this episode by itself.
    Open,
    Identify,
}

/// How wide everything is.
struct Columns {
    name: f32,
    picture: Vec2,
    /// The width of the picture of B. Nothing with a single folder.
    second: f32,
    shot: Vec2,
    checks: f32,
    official: Vec2,
}

impl Columns {
    /// The narrowest that everything can be read in. A smaller window scrolls sideways.
    fn least(single: bool) -> f32 {
        if single { 1060.0 } else { 1180.0 }
    }

    fn new(width: f32, single: bool) -> Self {
        let scale = (width / if single { 1200.0 } else { 1420.0 }).min(1.7);
        let wide = |w: f32| Vec2::new(w, w * 9.0 / 16.0) * scale;
        let picture = wide(200.0);
        let second = if single { 0.0 } else { picture.x };
        let mut columns = Self { name: 128.0, picture, second, shot: wide(70.0), checks: 0.0, official: wide(144.0) };
        columns.checks = width - columns.lefts()[5] - columns.official.x - PADDING;
        columns
    }

    fn shots(&self) -> f32 {
        16.0 + SHOTS as f32 * self.shot.x + (SHOTS - 1) as f32 * 4.0
    }

    /// Where the columns begin.
    fn lefts(&self) -> [f32; 6] {
        let mut x = PADDING + 4.0;
        let mut n = 0;
        self.widths().map(|width| {
            let left = x;
            // Without B there's no gap for it either.
            x += if n == 2 && self.second == 0.0 { 0.0 } else { width + GAP };
            n += 1;
            left
        })
    }

    fn widths(&self) -> [f32; 6] {
        [self.name, self.picture.x, self.second, self.shots(), self.checks, self.official.x]
    }

    fn row(&self) -> f32 {
        self.picture.y + CAPTION + 2.0 * PADDING
    }
}

impl App {
    /// Switches between all episodes on one screen and one by one.
    pub(super) fn show_all(&mut self, ctx: &egui::Context, all: bool) {
        if self.review.all == all {
            return;
        }
        self.review.all = all;
        if !self.review.single {
            self.settings.all = all;
        }
        self.review.show = true;
        self.message = None;
        if all {
            // Another file that was dropped on one side has no row.
            let pair = &self.review.matches.pairs[self.review.at];
            if !self.current.is_of(&pair.files) {
                self.leave_pair();
            }
        } else {
            // One by one, only the files that are shown are read. A single folder goes on later.
            self.review.identify &= self.review.single;
            for row in &mut self.review.rows {
                row.take_if(|r| !r.finished());
            }
            if self.empty() {
                self.open_pair(ctx, self.review.at);
            }
        }
        self.fit_window(ctx);
    }

    fn row(&self, i: usize) -> Option<&Comparison> {
        if self.is_open(i) { Some(&self.current) } else { self.review.rows.get(i)?.as_ref() }
    }

    fn row_mut(&mut self, i: usize) -> Option<&mut Comparison> {
        if self.is_open(i) { Some(&mut self.current) } else { self.review.rows.get_mut(i)?.as_mut() }
    }

    /// Whether this is the row with the videos.
    fn is_open(&self, i: usize) -> bool {
        i == self.review.at && !self.empty()
    }

    /// Goes on with the comparisons, and begins the next ones.
    pub(super) fn work_through(&mut self, ctx: &egui::Context) {
        for row in self.review.rows.iter_mut().flatten() {
            row.update(ctx, &self.settings);
            if !row.is_put_away() && row.finished() {
                row.put_away();
            }
        }
        let count = self.review.rows.len();
        // What's played goes before the rest.
        let most = if self.current.playing { 1 } else { AT_ONCE };
        let mut busy = (0..count).filter_map(|i| self.row(i)).filter(|r| !r.finished()).count();
        let visible = self.review.visible.clone();
        let order = || visible.clone().chain(0..count).filter(|i| *i < count);
        while busy < most {
            let Some(next) = order().find(|i| self.row(*i).is_none()) else { break };
            let mut row = Comparison::new(&self.tools);
            row.small = count > MANY;
            for (side, file) in self.review.matches.pairs[next].files.iter().enumerate() {
                if let Some(file) = file {
                    row.open(side, file, false);
                }
            }
            row.look_up_names(&self.settings.tmdb_key);
            self.review.rows[next] = Some(row);
            busy += 1;
        }
        // Which episodes they are comes last, because that takes the longest.
        while self.review.identify && busy < most {
            let ready = |r: &Comparison| !r.asked && r.finished() && r.can_identify();
            let Some(next) = order().find(|i| self.row(*i).is_some_and(ready)) else {
                let waiting = (0..count).any(|i| self.row(i).is_none_or(|r| r.looking_up()));
                self.review.identify = waiting || busy > 0;
                break;
            };
            let key = self.settings.tmdb_key.clone();
            if let Some(row) = self.row_mut(next) {
                row.identify(ctx, &key);
            }
            busy += 1;
        }
    }

    fn stop_identifying(&mut self) {
        self.review.identify = false;
        for row in self.review.rows.iter_mut().flatten().chain([&mut self.current]) {
            if row.searching() {
                row.stop_searches();
                row.asked = false;
            }
        }
    }

    /// How far it is and what came out, and the button to check which episodes they are.
    pub(super) fn all_summary(&mut self, ui: &mut Ui) {
        if self.review.single {
            self.single_summary(ui);
            return;
        }
        let count = self.review.rows.len();
        let rows = || (0..count).filter_map(|i| self.row(i));
        let compared: Vec<Compared> = rows().filter(|r| r.is_compared()).map(Comparison::compared).collect();
        let label = |ui: &mut Ui, text: String, color| ui.label(RichText::new(text).size(12.5).color(color));
        if compared.len() < count {
            ui.add(egui::Spinner::new().size(14.0));
            label(ui, format!("{} of {count} compared", compared.len()), p().text_2);
        } else {
            label(ui, format!("{count} compared"), p().text_2);
        }
        let number = |is: fn(&Compared) -> bool| compared.iter().filter(|c| is(c)).count();
        let wrong = |c: &Option<Conclusion>| matches!(c, Some(Conclusion::Other(_) | Conclusion::LikeOther(false)));
        for (number, text, color) in [
            (number(|c| matches!(c, Compared::Same(_))), "the same", p().success),
            (number(|c| *c == Compared::Different), "different", p().danger),
            (number(|c| *c == Compared::Unsure), "can't tell", p().warning),
            (rows().filter(|r| r.conclusions().iter().any(wrong)).count(), "with a wrong name", p().danger),
        ] {
            if number > 0 {
                label(ui, format!("·  {number} {text}"), color);
            }
        }
        let searching = self.review.identify || rows().any(Comparison::searching);
        if searching {
            let to_do = |r: &Comparison| r.searching() || (!r.asked && (r.can_identify() || r.looking_up()));
            let left = if self.review.identify {
                (0..count).filter(|i| self.row(*i).is_none_or(to_do)).count()
            } else {
                rows().filter(|r| r.searching()).count()
            };
            label(ui, format!("·  looking for the official pictures, {left} to go"), p().text_2);
            if small_button(ui, "Stop", false).clicked() {
                self.stop_identifying();
            }
        } else if rows().any(|r| !r.asked && r.can_identify()) {
            let hint = "Goes through all the files for the official pictures of the season, to see which episodes they are.\nThis can take minutes for each episode on the network. You can go on using the app.";
            if small_button(ui, "Are they the right ones?", true).on_hover_text(hint).clicked() {
                self.review.identify = true;
            }
        }
    }

    /// The same for a single folder, where the official pictures are all there is to go by.
    fn single_summary(&mut self, ui: &mut Ui) {
        let label = |ui: &mut Ui, text: String, color| ui.label(RichText::new(text).size(12.5).color(color));
        if self.settings.tmdb_key.trim().is_empty() {
            label(ui, "To check the episodes, the app needs a free TMDB key.".into(), p().warning);
            if small_button(ui, "Add TMDB key…", true).clicked() {
                self.show_settings = true;
            }
            return;
        }
        let count = self.review.rows.len();
        let rows = || (0..count).filter_map(|i| self.row(i));
        let (mut right, mut wrong, mut unsure, mut failed) = (0, 0, 0, 0);
        for row in rows() {
            match &row.conclusions()[0] {
                Some(Conclusion::Right) => right += 1,
                Some(Conclusion::Other(_)) => wrong += 1,
                Some(_) => unsure += 1,
                None if row.finished() && !row.looking_up() && !row.can_identify() => failed += 1,
                None => {}
            }
        }
        let done = right + wrong + unsure + failed;
        let busy = self.review.identify || rows().any(Comparison::searching);
        if busy {
            ui.add(egui::Spinner::new().size(14.0));
        }
        let text = if done < count { format!("{done} of {count} done") } else { format!("{count} done") };
        label(ui, text, p().text_2);
        for (number, text, color) in [
            (right, "right", p().success),
            (wrong, "with a wrong name", p().danger),
            (unsure, "can't tell", p().warning),
            (failed, "can't be checked", p().warning),
        ] {
            if number > 0 {
                label(ui, format!("·  {number} {text}"), color);
            }
        }
        let left = rows().any(Comparison::unanswered) || count > rows().count();
        // What TMDB didn't answer. That can have been the network.
        let missing = rows().any(Comparison::not_found);
        if busy {
            if small_button(ui, "Stop", false).clicked() {
                self.stop_identifying();
            }
        } else if left || missing {
            let label = if left { "Check the rest" } else { "Try again" };
            let hint = "Goes on looking for the official pictures in the files that have no answer yet.\nThis can take minutes for each episode on the network. You can go on using the app.";
            if small_button(ui, label, true).on_hover_text(hint).clicked() {
                let key = self.settings.tmdb_key.clone();
                for i in 0..count {
                    let Some(row) = self.row_mut(i) else { continue };
                    if row.unanswered() {
                        row.asked = false;
                    } else if row.not_found() {
                        row.named = [None, None];
                        row.look_up_names(&key);
                    }
                }
                self.review.identify = true;
            }
        }
    }

    /// The rows.
    pub(super) fn season(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let area = ui.available_rect_before_wrap();
        let (hovering, on) = self.take_dropped(&ctx, area.center().x);
        // The folders can have been replaced by files.
        if !self.showing_all() {
            return;
        }
        ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
            // Room for the scroll bar at the right.
            let single = self.review.single;
            let width = ui.available_width().max(Columns::least(single));
            let columns = Columns::new(width - 12.0, single);
            ui.set_width(width);
            self.headings(ui, &columns);
            let open = (!self.empty()).then_some(self.review.at);
            let count = self.review.rows.len();
            let height = columns.row();
            let top = |i: usize| i as f32 * (height + 6.0) + if open.is_some_and(|o| i > o) { CONTROLS } else { 0.0 };
            let mut rows = ScrollArea::vertical().auto_shrink(false);
            // New folders begin at the top.
            if open.is_none() && std::mem::take(&mut self.review.show) {
                rows = rows.vertical_scroll_offset(0.0);
            }
            rows.show_viewport(ui, |ui, seen| {
                ui.set_height(top(count));
                let origin = ui.max_rect().min;
                let width = ui.available_width() - 12.0;
                let rect = |i: usize| {
                    let extra = if open == Some(i) { CONTROLS } else { 0.0 };
                    Rect::from_min_size(origin + Vec2::new(0.0, top(i)), Vec2::new(width, height + extra))
                };
                let visible = |i: &usize| top(*i) < seen.max.y && top(*i + 1) > seen.min.y;
                let first = (0..count).find(visible).unwrap_or(0);
                self.review.visible = first..(first..count).take_while(visible).last().map_or(first, |l| l + 1);
                if std::mem::take(&mut self.review.show) {
                    ui.scroll_to_rect(rect(self.review.at), None);
                }
                let mut clicked = None;
                for i in self.review.visible.clone() {
                    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("row", i)).max_rect(rect(i)));
                    if let Some(action) = self.one_row(&mut ui, frame, i, &columns) {
                        clicked = Some((i, action));
                    }
                }
                if let Some((i, action)) = clicked {
                    self.act(&ctx, i, action);
                }
            });
        });
        // Folders can be replaced by dropping another one.
        if hovering > 0 {
            for (i, name) in NAMES.iter().enumerate() {
                if hovering > 1 || on == Some(i) {
                    let half = Vec2::new(area.width() / 2.0, area.height());
                    let half = Rect::from_min_size(area.min + Vec2::new(i as f32 * half.x, 0.0), half).shrink(4.0);
                    ui.painter().rect_filled(half, CornerRadius::same(12), Color32::from_black_alpha(150));
                    let line = Stroke::new(3.0, p().accent);
                    ui.painter().rect_stroke(half, CornerRadius::same(12), line, StrokeKind::Inside);
                    let text = match (self.review.single, i) {
                        _ if hovering > 1 => format!("Folder {name}"),
                        (true, 0) => "Check this folder instead".into(),
                        (true, _) => "Compare with this folder".into(),
                        (false, _) => format!("Replace folder {name}"),
                    };
                    let font = theme::semibold(18.0);
                    ui.painter().text(half.center(), Align2::CENTER_CENTER, text, font, Color32::WHITE);
                }
            }
        }
    }

    fn act(&mut self, ctx: &egui::Context, i: usize, action: Action) {
        match action {
            Action::Play(time) => {
                self.open_pair(ctx, i);
                self.current.play_from(time);
            }
            Action::Go(time) => self.current.go(time, true),
            Action::Shot(shot) => {
                if let Some(row) = self.row_mut(i) {
                    row.shot = shot;
                }
            }
            Action::Open => {
                if !self.is_open(i) {
                    self.open_pair(ctx, i);
                }
                self.show_all(ctx, false);
            }
            Action::Identify => {
                let key = self.settings.tmdb_key.clone();
                if let Some(row) = self.row_mut(i) {
                    row.identify(ctx, &key);
                }
            }
        }
    }

    /// What the columns are.
    fn headings(&mut self, ui: &mut Ui, columns: &Columns) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        let folder = |i: usize| {
            let name = self.review.folders[i].as_ref().map(|f| folders::name(f)).unwrap_or_default();
            if self.review.single { name } else { format!("{}: {name}", NAMES[i]) }
        };
        let titles = ["Episode".into(), folder(0), folder(1), "Snapshots".into(), "Checks".into(), "Official".into()];
        let no_key = self.settings.tmdb_key.trim().is_empty();
        for (n, ((title, left), width)) in titles.iter().zip(columns.lefts()).zip(columns.widths()).enumerate() {
            if n == 2 && self.review.single {
                continue;
            }
            let place = Rect::from_min_size(rect.min + Vec2::new(left, 0.0), Vec2::new(width, rect.height()));
            if n == 5 && no_key && !self.review.single {
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
                let hint = "With a free TMDB key you see the official title and pictures here.";
                if small_button(&mut ui, "Add TMDB key…", true).on_hover_text(hint).clicked() {
                    self.show_settings = true;
                }
                continue;
            }
            let text = widgets::truncated(ui, title, theme::semibold(12.5), p().text_2, width);
            ui.painter().galley(place.left_center() - Vec2::new(0.0, text.size().y / 2.0), text, p().text_2);
            if let Some(folder) = n.checked_sub(1).and_then(|n| self.review.folders.get(n)?.as_ref()) {
                let response = ui.interact(place, ui.scope_id().with(("folder", n)), Sense::hover());
                response.on_hover_text(folder.display().to_string());
            }
        }
    }

    fn one_row(&mut self, ui: &mut Ui, frame: &mut eframe::Frame, i: usize, columns: &Columns) -> Option<Action> {
        let open = self.is_open(i);
        let rect = ui.max_rect();
        let row = self.row(i);
        let single = self.review.single;
        let finding = row.map(|r| if single { self.single_finding(r) } else { r.finding() });
        let answers = row.map(Comparison::answers).unwrap_or_default();
        // The colour at the left tells what came out, also from far away.
        let line = if open { Stroke::new(1.5, p().accent) } else { Stroke::new(1.0, p().border) };
        ui.painter().rect(rect, CornerRadius::same(10), p().sidebar_bg, line, StrokeKind::Inside);
        let wrong = answers.iter().flatten().find(|a| a.fg == p().danger).map(|a| a.fg);
        let alone = answers[0].as_ref().filter(|_| single).map(|a| a.fg);
        let color =
            wrong.or(alone).or(finding.as_ref().map(|f| f.2)).filter(|c| *c != p().text_2).unwrap_or(p().border);
        let edge = Rect::from_min_size(rect.min + Vec2::new(4.0, 10.0), Vec2::new(3.0, columns.row() - 20.0));
        ui.painter().rect_filled(edge, CornerRadius::same(2), color);

        let lefts = columns.lefts().map(|x| rect.left() + x);
        let top = rect.top() + PADDING;
        let inner = columns.row() - 2.0 * PADDING;
        let column = |n: usize, width: f32| Rect::from_min_size(Pos2::new(lefts[n], top), Vec2::new(width, inner));

        let mut action = self.name_column(ui, i, column(0, columns.name));
        for side in 0..if single { 1 } else { 2 } {
            let place = column(1 + side, columns.picture.x);
            let picture = Rect::from_min_size(place.min, columns.picture);
            if open {
                self.video(ui, frame, side, picture, false);
            } else if let Some(time) = self.still(ui, i, side, picture) {
                action = Some(Action::Play(time));
            }
            let caption = Rect::from_min_max(picture.left_bottom() + Vec2::new(0.0, 3.0), place.max);
            if let Some(row) = self.row(i) {
                view::short_caption(ui, row, side, caption);
            } else if let Some(file) = &self.review.matches.pairs[i].files[side] {
                let name = folders::name(file);
                let name = widgets::truncated(ui, &name, theme::semibold(12.5), p().text_2, caption.width());
                ui.painter().galley(caption.min, name, p().text_2);
            }
        }
        if let Some(row) = self.row(i) {
            action = shots_column(ui, row, open, column(3, columns.shots()), columns.shot).or(action);
            official_column(ui, row, column(5, columns.official.x), columns.official);
        }
        // The answer about a single file is all there is to say.
        let finding = finding.filter(|_| !single || answers[0].is_none());
        checks_column(ui, self.row(i), finding, answers, column(4, columns.checks));
        if open {
            let place = Rect::from_min_max(Pos2::new(lefts[0], top + inner), rect.max - Vec2::new(PADDING, 4.0));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
            ui.spacing_mut().item_spacing.y = 4.0;
            self.timeline(&mut ui);
        }
        action
    }

    /// How far the check of a file of a single folder is, or why there is none.
    fn single_finding(&self, row: &Comparison) -> (String, Color32, Color32) {
        let plain = |text: &str| (text.to_owned(), p().field_bg, p().text_2);
        let problem = |text: String| (text, p().warning_bg, p().warning);
        let failed = row.sides.iter().flatten().any(|s| s.state().error.is_some());
        if failed {
            return problem("This file can't be played.".into());
        }
        if row.searching() {
            return plain("Looking for the official pictures in it…");
        }
        if !row.finished() {
            return plain("Opening the file…");
        }
        match &row.episodes[0] {
            Episode::Nothing => plain("Not checked: there is no TMDB key yet."),
            Episode::Loading => plain("Asking TMDB…"),
            Episode::Failed(_) => problem("Can't be checked without the official episode.".into()),
            Episode::Found(..) if !row.can_identify() => {
                problem("Can't be checked: its pictures can't be read.".into())
            }
            Episode::Found(..) if self.review.identify && !row.asked => plain("Waiting to be checked…"),
            Episode::Found(..) => plain("Not checked yet."),
        }
    }

    /// Which episode it is, and the buttons for it.
    fn name_column(&self, ui: &mut Ui, i: usize, rect: Rect) -> Option<Action> {
        let mut action = None;
        let row = self.row(i);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(&self.review.matches.pairs[i].label).font(theme::semibold(15.0)));
        if let Some(official) = row.and_then(official) {
            let name = wrapped(&ui, &official.name, FontId::proportional(12.5), p().text, rect.width(), 3);
            ui.label(name).on_hover_text(&official.name);
            if let Some(minutes) = official.minutes {
                ui.label(RichText::new(format!("{minutes} min")).size(12.0).color(p().text_2));
            }
        }
        let buttons = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 24.0), rect.max);
        let layout = Layout::left_to_right(egui::Align::Center);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(buttons).layout(layout));
        ui.spacing_mut().item_spacing.x = 4.0;
        if small_button(&mut ui, "Open", false).on_hover_text("Show this episode by itself, larger").clicked() {
            action = Some(Action::Open);
        }
        if let Some(row) = row
            && row.unanswered()
            && !self.review.identify
        {
            let hint = "Is it the right one? Looks in the video for the official pictures of the season.\nThis can take minutes for a big file on the network.";
            if small_button(&mut ui, "Right one?", true).on_hover_text(hint).clicked() {
                action = Some(Action::Identify);
            }
        }
        action
    }

    /// A snapshot where the video will be. Returns its time when it's clicked.
    fn still(&self, ui: &mut Ui, i: usize, side: usize, rect: Rect) -> Option<f64> {
        let row = self.row(i);
        let file = row.and_then(|r| r.sides[side].as_ref());
        let response = ui
            .interact(rect, ui.scope_id().with(("still", side)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        let texture = file.zip(row).and_then(|(f, r)| f.shots[r.shot].as_ref());
        if let Some(texture) = texture {
            view::fit(&painter, texture, rect);
        } else {
            let gray = Color32::from_gray(150);
            let text = match (file.and_then(|f| f.state().error.as_ref()), file) {
                (Some(error), _) => format!("This file can't be played: {error}"),
                (None, Some(_)) => "Opening…".into(),
                (None, None) => "Waiting…".into(),
            };
            let text = wrapped(ui, &text, FontId::proportional(12.0), gray, rect.width() - 16.0, 3);
            painter.galley(rect.center() - text.size() / 2.0, text, gray);
        }
        if !self.review.single {
            view::badge(&painter, rect, NAMES[side]);
        }
        if response.hovered() {
            painter.circle_filled(rect.center(), 20.0, Color32::from_black_alpha(170));
            let points = [Vec2::new(-6.0, -9.0), Vec2::new(-6.0, 9.0), Vec2::new(10.0, 0.0)];
            let points = points.map(|v| rect.center() + v).to_vec();
            painter.add(egui::Shape::convex_polygon(points, Color32::WHITE, Stroke::NONE));
        }
        let hint = if self.review.single { "Play it here" } else { "Play both here" };
        let clicked = response.on_hover_text(hint).clicked();
        clicked.then(|| row.map_or(0.0, |r| r.shot_times()[r.shot]))
    }
}

fn official(row: &Comparison) -> Option<&Official> {
    match &row.episodes[row.shown().0] {
        Episode::Found(official, _) => Some(official),
        _ => None,
    }
}

/// The snapshots of A, and under them those of B at the same moments.
fn shots_column(ui: &mut Ui, row: &Comparison, open: bool, rect: Rect, size: Vec2) -> Option<Action> {
    let mut action = None;
    let times = row.shot_times();
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.spacing_mut().item_spacing = Vec2::splat(4.0);
    let both = row.sides.iter().all(Option::is_some);
    for (name, side) in NAMES.iter().zip(&row.sides) {
        let Some(side) = side else { continue };
        ui.horizontal(|ui| {
            let (letter, _) = ui.allocate_exact_size(Vec2::new(12.0, size.y), Sense::hover());
            if both {
                ui.painter().text(letter.center(), Align2::CENTER_CENTER, name, theme::semibold(12.0), p().text_2);
            }
            for (shot, (time, texture)) in times.iter().zip(&side.shots).enumerate() {
                let hint = if open { "Go there" } else { "Show it large" };
                let response = thumbnail(ui, texture.as_ref(), size, None);
                if !open && row.shot == shot && texture.is_some() {
                    let line = Stroke::new(1.5, p().accent);
                    ui.painter().rect_stroke(response.rect, CornerRadius::same(4), line, StrokeKind::Inside);
                }
                if response.on_hover_text(format!("{}\n{hint}", clock(*time))).clicked() {
                    action = Some(if open { Action::Go(*time) } else { Action::Shot(shot) });
                }
            }
        });
    }
    found_row(&mut ui, row, size);
    action
}

/// What the checks found, in as many lines as there is room for.
fn checks_column(
    ui: &mut Ui,
    row: Option<&Comparison>,
    finding: Option<(String, Color32, Color32)>,
    answers: [Option<Line>; 2],
    rect: Rect,
) {
    let mut lines: Vec<Line> = Vec::new();
    match finding {
        Some(finding) => lines.push(finding.into()),
        None if row.is_none() => lines.push((String::from("Waiting…"), p().field_bg, p().text_2).into()),
        None => {}
    }
    if let Some(problem) = row.and_then(|r| r.problem.clone()) {
        lines.push((problem, p().warning_bg, p().warning).into());
    }
    // When the checks disagree, both say the same.
    let conflict = row.is_some_and(|r| r.conclusions().contains(&Some(Conclusion::Conflict)));
    lines.extend(answers.into_iter().flatten().take(if conflict { 1 } else { 2 }));
    let font = theme::semibold(12.5);
    // The first ones may take more, as long as two rows of text are left for each of the others.
    let (row_height, others) = (15.0, lines.len().saturating_sub(1));
    let most = |n: usize, top: f32| {
        let room = rect.bottom() - top - (others - n) as f32 * (2.0 * row_height + 14.0);
        (((room - 10.0) / row_height) as usize).max(1)
    };
    let mut top = rect.top();
    for (n, line) in lines.into_iter().enumerate() {
        let text = wrapped(ui, &line.text, font.clone(), line.fg, rect.width() - 16.0, most(n, top));
        let place = Rect::from_min_size(Pos2::new(rect.left(), top), Vec2::new(rect.width(), text.size().y + 10.0));
        ui.painter().rect_filled(place, CornerRadius::same(7), line.bg);
        ui.painter().galley(place.min + Vec2::new(8.0, 5.0), text, line.fg);
        let response = ui.interact(place, ui.scope_id().with(("check", n)), Sense::hover());
        response.on_hover_text(line.more());
        top = place.bottom() + 4.0;
    }
}

/// The official picture: the one that a file was recognized by, once there is one.
fn official_column(ui: &mut Ui, row: &Comparison, rect: Rect, size: Vec2) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.spacing_mut().item_spacing = Vec2::new(4.0, 3.0);
    let small = |text: &str, color| egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap();
    let (side, shown) = row.shown();
    let (official, textures) = match &row.episodes[side] {
        Episode::Nothing => return,
        Episode::Loading => {
            ui.add(small("Asking TMDB…", p().text_2));
            return;
        }
        Episode::Failed(problem) => {
            ui.add(small(problem, p().warning));
            return;
        }
        Episode::Found(official, textures) => (official, textures),
    };
    let mut searches = (0..2).filter(|i| shown[*i]).filter_map(|i| row.sides[i].as_ref()?.search.as_ref());
    let matched = searches.find_map(|s| {
        let picture = s.best.as_ref().filter(|b| b.place.score >= identify::FOUND)?.picture;
        let gallery = s.gallery.as_ref()?;
        let number = gallery
            .season
            .map(|(_, season)| format!("Official S{season:02}E{:02}", gallery.parts[gallery.owners[picture]].number));
        Some((&gallery.textures[picture], number.unwrap_or("Official".into())))
    });
    let label = matched.as_ref().map_or("Official", |m| &m.1);
    let texture = matched.as_ref().map(|m| m.0).or(textures.first());
    let label = if texture.is_some() { label } else { "No official picture" };
    let about = format!("{}\n{}", official.name, official.overview);
    thumbnail(&mut ui, texture, size, Some((label, p().accent))).on_hover_text(about);
}

/// Under the snapshots: the frame of each file that looks most like an official picture.
fn found_row(ui: &mut Ui, row: &Comparison, size: Vec2) {
    let searches = || row.sides.iter().enumerate().filter_map(|(i, s)| Some((i, s.as_ref()?.search.as_ref()?)));
    if searches().next().is_none() {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(12.0 + 4.0);
        for (i, search) in searches() {
            let (text, color) = view::progress(search);
            let (label, file) = if row.sides.iter().all(Option::is_some) {
                (format!("{}: {}", NAMES[i], short_progress(search)), NAMES[i])
            } else {
                (short_progress(search), "the file")
            };
            let texture = search.best.as_ref().map(|b| &b.texture);
            thumbnail(ui, texture, size, Some((&label, color)))
                .on_hover_text(format!("The frame of {file} that looks most like an official picture\n{text}"));
        }
        ui.label(RichText::new("Most like the official picture").size(12.0).color(p().text_2));
    });
}

/// How far a search is, or where the frame it ended with is, in a few letters.
fn short_progress(search: &Search) -> String {
    match &search.best {
        _ if search.answer.is_none() => format!("{}%", search.done * 100 / search.asked.max(1)),
        Some(best) => clock(best.place.time),
        None => "nothing".into(),
    }
}

/// Text in at most `rows` lines.
fn wrapped(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width.max(10.0));
    job.wrap.max_rows = rows;
    ui.fonts_mut(|f| f.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit() {
        for single in [false, true] {
            for width in [Columns::least(single), 1420.0, 1900.0, 2500.0, 3800.0] {
                let columns = Columns::new(width, single);
                let end = columns.lefts()[5] + columns.official.x + PADDING;
                assert!((end - width).abs() < 0.1, "{width}: {end}");
                assert!(columns.checks > 120.0, "{width}: {}", columns.checks);
            }
        }
    }
}
