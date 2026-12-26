//! What the window shows, from top to bottom: the buttons, the two videos, the slider, what
//! the checks found, the snapshots, and what TMDB says about the episode.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2,
};

use super::comparison::*;
use super::*;
use crate::identify::{self, Answer};
use crate::sound::{self, Link, Verdict};
use crate::theme::p;
use crate::titles::{self, Claim};
use crate::tmdb::{Choice, Official};
use crate::update::State;
use crate::{APP_NAME, compare, system, tmdb, widgets};

const WHITE: Color32 = Color32::WHITE;
const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };
const GAP: f32 = 8.0;
/// The button for a folder without another one.
const ALONE: &str = "Check only this folder";
const ALONE_HINT: &str = "Checks each episode against the official pictures on TMDB, to see whether it is what its name says.\nFor a season that you have only once.";

impl App {
    pub(super) fn keyboard(&mut self, ctx: &egui::Context) {
        if self.idle() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        let shift = ctx.input(|i| i.modifiers.shift);
        let popup = egui::Popup::is_any_open(ctx);
        if pressed(Key::Escape) && !popup {
            if self.show_settings {
                self.show_settings = false;
            } else if self.showing_all() {
                // Only the videos, not everything that was found out.
                self.leave_pair();
            } else {
                self.reset(ctx);
            }
            return;
        }
        if self.empty() {
            return;
        }
        if pressed(Key::N) && !popup {
            self.step(ctx, true);
        }
        if pressed(Key::P) && !popup {
            self.step(ctx, false);
        }
        for (key, seconds) in [
            (Key::ArrowLeft, -5.0),
            (Key::ArrowRight, 5.0),
            (Key::ArrowUp, 60.0),
            (Key::ArrowDown, -60.0),
            (Key::PageUp, -300.0),
            (Key::PageDown, 300.0),
        ] {
            if pressed(key) && !popup {
                let seconds: f64 = if shift { seconds / 5.0 } else { seconds };
                self.current.go(self.current.now + seconds, false);
            }
        }
        if pressed(Key::Comma) {
            self.current.go(self.current.now - 1.0 / 24.0, true);
        }
        if pressed(Key::Period) {
            self.current.go(self.current.now + 1.0 / 24.0, true);
        }
        if pressed(Key::Space) {
            self.current.set_playing(!self.current.playing);
        }
        if pressed(Key::S) {
            self.toggle_subtitles();
        }
    }

    /// To the next episode that's in both folders, or the one before.
    fn step(&mut self, ctx: &egui::Context, forward: bool) {
        let at = self.review.at;
        if let Some(at) = if forward { Some(at + 1) } else { at.checked_sub(1) } {
            self.open_pair(ctx, at);
        }
    }

    fn toggle_subtitles(&mut self) {
        self.settings.subtitles = !self.settings.subtitles;
        self.current.show_subtitles(self.settings.subtitles);
    }

    pub(super) fn view(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("bar")
            .frame(Frame::new().fill(p().sidebar_bg).inner_margin(Margin::symmetric(8, 5)))
            .show(ui, |ui| self.bar(ui));
        egui::CentralPanel::default().frame(Frame::new().fill(p().app_bg).inner_margin(10.0)).show(ui, |ui| {
            if let Err(problem) = &self.tools.lib {
                engine_missing(ui, problem);
                return;
            }
            // Not while the window is still getting another size.
            if (!self.empty() || self.showing_all()) && self.resized.elapsed() > Duration::from_secs(1) {
                let size = ui.ctx().content_rect().size();
                if size.x > EMPTY_SIZE[0] + 20.0 && size.y > EMPTY_SIZE[1] + 20.0 {
                    *(if self.showing_all() { &mut self.settings.wide_size } else { &mut self.settings.size }) =
                        size.into();
                }
            }
            self.content(ui, frame);
        });
        self.settings_window(&ctx);
    }

    /// The buttons at the top.
    fn bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let on = self.settings.on_top;
            let hint = if on { "Stays on top of other windows" } else { "Doesn't stay on top of other windows" };
            if toggle(ui, "📌", on, hint).clicked() {
                self.settings.on_top = !on;
            }
            if !self.empty() {
                if toggle(ui, "Subtitles", self.settings.subtitles, "Show or hide the subtitles (S)").clicked() {
                    self.toggle_subtitles();
                }
                ui.label(RichText::new("Sound").size(12.0).color(p().text_2));
                for (value, label) in [(Some(0), "A"), (Some(1), "B"), (None, "Off")] {
                    let hint = value.map_or("No sound".into(), |v| format!("Hear {}", NAMES[v]));
                    if toggle(ui, label, self.settings.sound == value, &hint).clicked() {
                        self.settings.sound = value;
                        for (i, side) in self.current.sides.iter().enumerate() {
                            if let Some(player) = side.as_ref().and_then(|s| s.player.as_ref()) {
                                player.set_muted(value != Some(i));
                            }
                        }
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle(ui, "⚙", self.show_settings, "Settings").clicked() {
                    self.show_settings = !self.show_settings;
                }
                if !self.idle()
                    && small_button(ui, "Reset", true).on_hover_text("Close both files and start again (Esc)").clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.reset(&ctx);
                }
                // Left of the others, so that they don't move when it appears.
                if let Some(State::Ready(version)) = self.updater.as_ref().map(Updater::state) {
                    let hint = format!(
                        "Version {version} is installed. Click to restart the app with it now, with the same files. \
                         Otherwise it's used the next time you start the app."
                    );
                    if small_button(ui, "Update", true).on_hover_text(hint).clicked() {
                        let ctx = ui.ctx().clone();
                        self.restart(&ctx);
                    }
                }
            });
        });
    }

    fn content(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let empty = self.empty();
        if self.showing_all() || (!empty && !self.review.matches.pairs.is_empty()) {
            self.pairs_row(ui);
        }
        if self.showing_all() {
            self.season(ui, frame);
            // A message goes over the rows, at the bottom, so that they don't move.
            let looking = self.review.looking.then(|| self.looking());
            if let Some(text) = looking.or(self.message.as_deref()) {
                let area = ui.max_rect();
                let text = widgets::truncated(ui, text, theme::semibold(13.0), p().text, area.width() - 40.0);
                let place = Rect::from_center_size(
                    area.center_bottom() - Vec2::new(0.0, 22.0),
                    text.size() + Vec2::new(24.0, 14.0),
                );
                ui.painter().rect_filled(place, CornerRadius::same(8), p().accent_bg);
                ui.painter().galley(place.min + Vec2::new(12.0, 7.0), text, p().text);
            }
            return;
        }
        let area = ui.available_rect_before_wrap();
        // What's below the videos keeps its height; the videos take the rest.
        let below = if empty { 0.0 } else { self.height_below() };
        let looking = self.review.looking;
        let message = if self.message.is_some() || self.current.problem.is_some() || looking { 24.0 } else { 0.0 };
        let caption = if empty { 0.0 } else { 72.0 };
        let width = (area.width() - GAP) / 2.0;
        let height = (area.height() - below - message - caption).max(90.0);
        let height = if empty { height } else { height.min(width * 0.75) };

        let ctx = ui.ctx().clone();
        let boxes = [0, 1].map(|i| {
            Rect::from_min_size(area.min + Vec2::new(i as f32 * (width + GAP), 0.0), Vec2::new(width, height))
        });
        // The whole column counts as the side a file is dropped on.
        let half = area.left() + width + GAP / 2.0;
        let (hovering, on) = self.take_dropped(&ctx, half);
        for (i, area) in boxes.into_iter().enumerate() {
            let target = hovering > 1 || (hovering == 1 && on == Some(i));
            if self.current.sides[i].is_some() {
                self.video(ui, frame, i, area, target);
                let below = Rect::from_min_size(area.left_bottom(), Vec2::new(width, caption));
                self.caption(ui, i, below);
            } else {
                self.drop_box(ui, i, area, target, empty);
            }
        }
        ui.advance_cursor_after_rect(Rect::from_min_size(area.min, Vec2::new(area.width(), height + caption)));

        if looking {
            ui.label(RichText::new(self.looking()).size(12.5).color(p().text_2));
        } else if let Some(message) = self.message.as_ref().or(self.current.problem.as_ref()) {
            // Without files, the box of the folder has the button.
            let folder = self.lone_folder().filter(|_| !empty);
            let clicked = ui.horizontal(|ui| {
                ui.label(RichText::new(message).size(12.5).color(p().warning));
                folder.is_some() && small_button(ui, ALONE, true).on_hover_text(ALONE_HINT).clicked()
            });
            if let Some(side) = folder.filter(|_| clicked.inner) {
                self.check_alone(side);
            }
        }
        if !empty {
            self.timeline(ui);
            self.findings(ui);
            self.snapshots(ui);
            self.episode_panel(ui);
        }
    }

    fn looking(&self) -> &'static str {
        if self.review.single {
            "Looking for the episodes in the folder…"
        } else {
            "Looking for the same episodes in both folders…"
        }
    }

    /// Takes in what was dropped on the window. `half` is where the side of B begins. Returns how
    /// many files are being held over the window, and over which side.
    pub(super) fn take_dropped(&mut self, ctx: &egui::Context, half: f32) -> (usize, Option<usize>) {
        let hovering = ctx.input(|i| i.raw.hovered_files.len());
        let mouse = system::mouse(ctx).filter(|m| ctx.content_rect().contains(*m));
        let on = mouse.map(|m| usize::from(m.x > half));
        if hovering > 0 {
            ctx.request_repaint(); // the mouse has to be asked where it is
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.take_files(ctx, dropped, on);
            ctx.request_repaint();
        }
        (hovering, on)
    }

    /// Goes through the episodes of the folders.
    fn pairs_row(&mut self, ui: &mut Ui) {
        let all = self.review.all;
        let mut go = self.review.at;
        let mut show = all;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spacing_mut().interact_size.y = 24.0;
            if toggle(ui, "One by one", !all, "One episode at a time, large").clicked() {
                show = false;
            }
            if toggle(ui, "All episodes", all, "Every episode on one screen, each in a row of its own").clicked() {
                show = true;
            }
            ui.add_space(4.0);
            if all {
                self.all_summary(ui);
            } else {
                go = self.pair_buttons(ui);
            }
            let alone = &self.review.matches.alone;
            let count = alone[0].len() + alone[1].len();
            if count > 0 {
                let text = RichText::new(format!("{count} skipped")).size(12.0).color(p().text_2);
                ui.label(text).on_hover_text(skipped(alone, self.review.single));
            }
        });
        let ctx = ui.ctx().clone();
        if show != all {
            self.show_all(&ctx, show);
        } else if go != self.review.at {
            self.open_pair(&ctx, go);
        }
    }

    /// Previous, next and a list. Returns which pair was chosen.
    fn pair_buttons(&self, ui: &mut Ui) -> usize {
        let (pairs, at) = (&self.review.matches.pairs, self.review.at);
        let mut go = at;
        ui.add_enabled_ui(at > 0, |ui| {
            if small_button(ui, "◀ Previous", true).on_hover_text("The episode before (P)").clicked() {
                go = at - 1;
            }
        });
        let text = format!("{}  ·  {} of {}", pairs[at].label, at + 1, pairs.len());
        egui::ComboBox::from_id_salt("pairs")
            .width(160.0)
            .truncate()
            .selected_text(RichText::new(text).font(theme::semibold(13.0)))
            .show_ui(ui, |ui| {
                for (i, pair) in pairs.iter().enumerate() {
                    let files = NAMES.iter().zip(&pair.files);
                    let files = files.filter_map(|(n, f)| Some(format!("{n}: {}", folders::name(f.as_ref()?))));
                    ui.selectable_value(&mut go, i, &pair.label).on_hover_text(files.collect::<Vec<_>>().join("\n"));
                }
            });
        ui.add_enabled_ui(at + 1 < pairs.len(), |ui| {
            if small_button(ui, "Next ▶", true).on_hover_text("The next episode (N)").clicked() {
                go = at + 1;
            }
        });
        go
    }

    fn height_below(&self) -> f32 {
        let snapshots =
            if self.settings.snapshots { 28.0 + self.shot_size(self.settings.size[0]).y * 2.0 + 10.0 } else { 28.0 };
        let answers = if self.current.answers_row() { 34.0 } else { 0.0 };
        // The answers take their room from the episode, not from the videos.
        let episode = if self.settings.episode { 172.0 - answers } else { 28.0 };
        // The slider and the buttons under it, and what the checks found.
        108.0 + answers + snapshots + episode
    }

    fn shot_size(&self, width: f32) -> Vec2 {
        let w = ((width - 20.0 - 18.0 - 5.0 * SHOTS as f32) / SHOTS as f32).clamp(40.0, 150.0);
        Vec2::new(w, w * 9.0 / 16.0)
    }

    // ----- the videos -----

    fn drop_box(&mut self, ui: &mut Ui, i: usize, rect: Rect, target: bool, empty: bool) {
        let response = ui
            .interact(rect, ui.scope_id().with(("drop", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let lit = target || response.hovered();
        let painter = ui.painter();
        let fill = if target { p().accent_bg } else { p().sidebar_bg };
        let line = if lit { p().accent } else { p().border };
        painter.rect(rect, CornerRadius::same(12), fill, Stroke::new(1.5, line), StrokeKind::Inside);
        // Without files there's also room for a folder.
        let folder = self.review.folders[i].as_ref().filter(|_| empty).map(|f| folders::name(f));
        let folders = empty && !self.review.folders.iter().all(Option::is_none);
        let alone = empty && !self.review.looking && self.lone_folder() == Some(i);
        let middle = rect.center() - Vec2::new(0.0, if alone || (empty && !folders) { 14.0 } else { 0.0 });
        painter.text(
            middle - Vec2::new(0.0, 22.0),
            Align2::CENTER_CENTER,
            NAMES[i],
            theme::semibold(34.0),
            if lit { p().accent } else { p().text_3 },
        );
        let (text, hint) = match &folder {
            Some(name) => (name.as_str(), "click to choose another folder"),
            None if folders => ("Drop a folder to compare", "or click to choose"),
            None if empty => ("Drop a video or a folder here", "or both at once, or click"),
            None => ("Drop a video here", "or click to choose"),
        };
        let text = widgets::truncated(ui, text, FontId::proportional(14.0), p().text, rect.width() - 20.0);
        painter.galley(middle + Vec2::new(0.0, 14.0) - text.size() / 2.0, text, p().text);
        painter.text(
            middle + Vec2::new(0.0, 34.0),
            Align2::CENTER_CENTER,
            hint,
            FontId::proportional(12.0),
            p().text_2,
        );
        let mut choose = folders;
        let mut clicked = response.clicked();
        if alone || (empty && !folders) {
            let place = Rect::from_center_size(middle + Vec2::new(0.0, 62.0), Vec2::new(rect.width() - 20.0, 24.0));
            let layout = Layout::centered_and_justified(egui::Direction::TopDown);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout));
            if alone {
                if small_button(&mut ui, ALONE, true).on_hover_text(ALONE_HINT).clicked() {
                    self.check_alone(i);
                    return;
                }
            } else if small_button(&mut ui, "Choose a folder", false)
                .on_hover_text("Goes through a season: one that you have twice, or a single folder")
                .clicked()
            {
                (choose, clicked) = (true, true);
            }
        }
        if clicked {
            self.choose(ui.ctx(), i, choose);
        }
    }

    /// Asks for a video, or for a folder. The file dialog has a thread of its own, so the window stays alive.
    fn choose(&self, ctx: &egui::Context, side: usize, folder: bool) {
        let (chosen, ctx) = (self.chosen.clone(), ctx.clone());
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let path = if folder {
                dialog.set_title(format!("Folder {}", NAMES[side])).pick_folder()
            } else {
                dialog.set_title(format!("Video {}", NAMES[side])).add_filter("Videos", VIDEOS).pick_file()
            };
            if let Some(path) = path {
                chosen.lock().unwrap().push((side, path));
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn video(&mut self, ui: &mut Ui, frame: &mut eframe::Frame, i: usize, rect: Rect, target: bool) {
        let scale = ui.ctx().pixels_per_point();
        // Drawn twice as large and then shrunk, which is smoother. Not when it's large already.
        let finer = if rect.width() * scale < 1000.0 { 2.0 } else { 1.0 };
        let pixels = [rect.width(), rect.height()].map(|s| (s * scale * finer).round() as u32);
        if self.targets[i].is_none() {
            match Target::new(&self.tools.screen.gl, pixels) {
                Ok(target) => {
                    let id = frame.register_native_glow_texture(target.texture);
                    self.targets[i] = Some((target, id));
                }
                Err(e) => self.message = Some(e),
            }
        }
        let place = self.current.place(i);
        let player = self.current.sides[i].as_mut().and_then(|s| s.player.as_mut());
        let (Some(player), Some((surface, id))) = (player, &mut self.targets[i]) else { return };
        let resized = surface.size != pixels;
        surface.resize(pixels);
        player.draw(surface, resized);

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        let state = &player.state;
        let middle = |text: &str| {
            let color = Color32::from_gray(210);
            let text = painter.layout(text.to_owned(), FontId::proportional(13.0), color, rect.width() - 24.0);
            painter.galley(rect.center() - text.size() / 2.0, text, color);
        };
        if let Some(error) = &state.error {
            middle(&format!("This file can't be played: {error}"));
        } else if !state.ready {
            middle("Opening…");
        } else if !state.has_video() {
            middle("There is no video in this file.");
        } else {
            painter.image(*id, rect, WHOLE, WHITE);
            let outside = if place < -0.05 {
                Some("Hasn't started yet")
            } else if place > state.duration + 0.05 {
                Some("Already over")
            } else {
                None
            };
            if let Some(text) = outside {
                painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(190));
                middle(text);
            }
        }
        // Which one it is, in the corner.
        if !(self.review.single && self.review.all) {
            badge(&painter, rect, NAMES[i]);
        }
        if player.busy() && state.ready && state.error.is_none() {
            // A slow seek, over the network say.
            painter.circle_filled(rect.right_top() + Vec2::new(-12.0, 12.0), 4.0, p().accent);
        }
        if target {
            painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(150));
            painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(3.0, p().accent), StrokeKind::Inside);
            middle(&format!("Replace {}", NAMES[i]));
        }

        let response = ui.interact(rect, ui.scope_id().with(("video", i)), Sense::click());
        if response.clicked() {
            self.current.set_playing(!self.current.playing);
        }
        // Among all episodes, the wheel goes through the rows.
        if response.hovered() && !self.showing_all() {
            // With Shift, Windows turns the wheel into sideways scrolling.
            let (wheel, shift) = ui.input(|i| (wheel(i), i.modifiers.shift));
            if wheel != 0.0 && shift {
                self.current.shift(i, -wheel * 0.5);
            } else if wheel != 0.0 {
                self.current.go(self.current.now - wheel * 5.0, false);
            }
        }
    }

    /// The name and the facts under a video.
    fn caption(&mut self, ui: &mut Ui, i: usize, rect: Rect) {
        let place = self.current.place(i);
        let Some(side) = &self.current.sides[i] else { return };
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(0.0, 4.0))));
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 1.0);
        let name = widgets::truncated(&ui, &side.name, theme::semibold(13.0), p().text, rect.width() - 4.0);
        ui.label(name).on_hover_text(side.path.display().to_string());

        let mut picked = false;
        ui.horizontal(|ui| facts_line(ui, &self.current, i));
        let Some(side) = &mut self.current.sides[i] else { return };
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().button_padding = Vec2::new(6.0, 1.0);
            ui.label(RichText::new(clock(place.clamp(0.0, side.state().duration))).size(12.0).color(p().text))
                .on_hover_text(format!("Where {} is", NAMES[i]));
            if small_button(ui, "Folder", false).on_hover_text("Show the file in its folder").clicked() {
                system::show_in_folder(&side.path);
            }
            let tracks: Vec<(i64, String)> = subtitles(side.state()).map(|t| (t.id, subtitle_name(t))).collect();
            let shown = side.subtitle.and_then(|id| tracks.iter().find(|t| t.0 == id));
            let label = if tracks.is_empty() { "No subtitles" } else { shown.map_or("Subtitles: none", |t| &t.1) };
            if tracks.is_empty() {
                ui.label(RichText::new(label).size(12.0).color(p().text_3));
            } else {
                let mut choice = side.subtitle;
                egui::ComboBox::from_id_salt(("subtitles", i))
                    .width((ui.available_width() - 8.0).min(180.0))
                    .truncate()
                    .selected_text(RichText::new(label).size(12.0))
                    .show_ui(ui, |ui| {
                        for (id, name) in &tracks {
                            ui.selectable_value(&mut choice, Some(*id), name);
                        }
                    });
                if choice != side.subtitle {
                    side.subtitle = choice;
                    if let Some(player) = &side.player {
                        player.choose("sid", choice);
                    }
                    picked = true;
                }
            }
        });
        // Choosing a track also turns the subtitles on, for both files.
        if picked && !self.settings.subtitles {
            self.toggle_subtitles();
        }
    }

    // ----- time -----

    pub(super) fn timeline(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        let (from, to) = self.current.range();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click_and_drag());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 14.0, 5.0));
        let x = |time: f64| track.left() + track.width() * ((time - from) / (to - from)) as f32;
        let painter = ui.painter();
        painter.rect_filled(track, CornerRadius::same(3), p().border);
        // What both files have.
        if let [Some(a), Some(b)] = &self.current.sides {
            let start = self.current.link.to_a(0.0).max(0.0);
            let end = self.current.link.to_a(b.state().duration).min(a.state().duration);
            if end > start {
                let both = Rect::from_x_y_ranges(x(start)..=x(end), track.y_range());
                painter.rect_filled(both, CornerRadius::same(3), widgets::blend(p().border, p().accent, 0.35));
            }
        }
        painter.rect_filled(track.with_max_x(x(self.current.now)), CornerRadius::same(3), p().accent);
        painter.circle_filled(Pos2::new(x(self.current.now), track.center().y), 7.0, p().accent);
        let time_at = |pos: Pos2| from + ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64 * (to - from);
        if let Some(pos) = response.interact_pointer_pos()
            && (response.dragged() || response.clicked())
        {
            self.current.go(time_at(pos), false);
        } else if let Some(pos) = response.hover_pos() {
            response.show_tooltip_text(clock(time_at(pos)));
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let label = if self.current.playing { "⏸" } else { "▶" };
            if small_button(ui, label, true).on_hover_text("Play or pause both (Space)").clicked() {
                self.current.set_playing(!self.current.playing);
            }
            for (label, seconds) in [("−1 min", -60.0), ("−5 s", -5.0), ("+5 s", 5.0), ("+1 min", 60.0)] {
                if small_button(ui, label, false).clicked() {
                    self.current.go(self.current.now + seconds, false);
                }
            }
            if self.showing_all()
                && small_button(ui, "Close videos", false).on_hover_text("Back to the snapshots (Esc)").clicked()
            {
                self.leave_pair();
                return;
            }
            if self.current.sides.iter().all(Option::is_some) {
                ui.add_space(10.0);
                let offset = self.current.link.offset;
                let label = if offset.abs() < 0.05 { "Move B".to_owned() } else { format!("B {offset:+.1} s") };
                ui.label(RichText::new(label).size(12.0).color(p().text_2)).on_hover_text(
                    "If the copies don't start at the same moment, move B until the pictures agree.\nThe slider then keeps them together. Shift + wheel over a video does the same.",
                );
                for (label, seconds) in [("−1", -1.0), ("−0.1", -0.1), ("+0.1", 0.1), ("+1", 1.0)] {
                    if small_button(ui, label, false).clicked() {
                        self.current.shift(1, seconds);
                    }
                }
                if let Some(link) = self.current.suggested_link()
                    && small_button(ui, "Align", true).on_hover_text("Line them up again").clicked()
                {
                    self.current.set_link(link);
                }
            }
        });
        if ui.rect_contains_pointer(rect) && !self.showing_all() {
            let wheel = ui.input(wheel);
            if wheel != 0.0 {
                self.current.go(self.current.now - wheel * 5.0, false);
            }
        }
    }

    // ----- what the checks found -----

    /// One line about the two files together, and under it one about each that was checked.
    fn findings(&self, ui: &mut Ui) {
        let width = ui.available_width();
        let answers = self.current.answers();
        if !self.current.answers_row() {
            // With one file, its own answer is all there is to say.
            let line = answers.into_iter().flatten().next().unwrap_or_else(|| self.current.finding().into());
            line.show(ui, width);
            return;
        }
        Line::from(self.current.finding()).show(ui, width);
        if self.current.conclusions().contains(&Some(Conclusion::Conflict)) {
            // This is about both.
            if let Some(line) = answers.into_iter().flatten().next() {
                line.show(ui, width);
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for line in answers {
                let half = (width - GAP) / 2.0;
                match line {
                    Some(line) => line.show(ui, half),
                    None => ui.add_space(half + GAP),
                }
            }
        });
    }

    fn snapshots(&mut self, ui: &mut Ui) {
        if section(ui, "Snapshots", self.settings.snapshots) {
            self.settings.snapshots = !self.settings.snapshots;
        }
        if !self.settings.snapshots {
            return;
        }
        let times = self.current.shot_times();
        let size = self.shot_size(ui.ctx().content_rect().width());
        let mut go = None;
        ui.spacing_mut().item_spacing.y = 5.0;
        for (name, side) in NAMES.iter().zip(&self.current.sides) {
            let Some(side) = side else { continue };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (letter, _) = ui.allocate_exact_size(Vec2::new(12.0, size.y), Sense::hover());
                ui.painter().text(letter.center(), Align2::CENTER_CENTER, name, theme::semibold(12.0), p().text_2);
                for (time, shot) in times.iter().zip(&side.shots) {
                    if thumbnail(ui, shot.as_ref(), size, None).on_hover_text(clock(*time)).clicked() {
                        go = Some(*time);
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        if let Some(time) = go {
            self.current.go(time, true);
        }
    }

    // ----- the official episode -----

    fn episode_panel(&mut self, ui: &mut Ui) {
        if section(ui, "Official episode or movie", self.settings.episode) {
            self.settings.episode = !self.settings.episode;
        }
        if !self.settings.episode {
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.settings.tmdb_key.trim().is_empty() {
                ui.label(
                    RichText::new("Add a free TMDB key to see the official title, story and pictures here.")
                        .color(p().text_2),
                );
                if small_button(ui, "Add the key…", true).clicked() {
                    self.show_settings = true;
                }
                return;
            }
            self.episode_heading(ui);
            let (side, _) = self.current.shown();
            match &self.current.episodes[side] {
                Episode::Nothing => {
                    ui.label(
                        RichText::new("The file's name doesn't say what this is. Click Change to type it.")
                            .color(p().text_2),
                    );
                }
                Episode::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Asking TMDB…").color(p().text_2));
                    });
                }
                Episode::Failed(problem) => {
                    ui.label(RichText::new(problem).color(p().warning));
                }
                Episode::Found(..) => self.official(ui),
            }
        });
    }

    /// The name of the show, buttons for the episodes around it, and the fields to change it.
    fn episode_heading(&mut self, ui: &mut Ui) {
        let mut next: Option<(Claim, Option<Choice>)> = None;
        let (side, sides) = self.current.shown();
        let differ = self.current.sides.iter().all(Option::is_some) && sides != [true, true];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = 22.0;
            ui.spacing_mut().button_padding = Vec2::new(6.0, 2.0);
            if differ {
                // Each file has a name of its own, so there are two official episodes.
                for (i, name) in NAMES.iter().enumerate() {
                    if toggle(ui, name, side == i, &format!("What {name} should be, by its name")).clicked() {
                        self.current.focus = i;
                        self.current.editing = false;
                    }
                }
            }
            if let Episode::Found(official, ..) = &self.current.episodes[side] {
                let current = official.choices.iter().find(|c| c.id == official.chosen);
                let mut chosen = official.chosen;
                // Everything has to fit in the narrowest window, also with a long name.
                let width = match (differ, official.claim.until) {
                    (true, Some(_)) => 104.0,
                    (true, None) => 140.0,
                    (false, _) => 200.0,
                };
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    egui::ComboBox::from_id_salt("show")
                        .width(width)
                        .truncate()
                        .selected_text(current.map_or("", |c| &c.name))
                        .show_ui(ui, |ui| {
                            for choice in &official.choices {
                                ui.selectable_value(&mut chosen, choice.id, &choice.name);
                            }
                        });
                });
                if chosen != official.chosen {
                    let pick = official.choices.iter().find(|c| c.id == chosen).cloned();
                    // By date it's another episode of another show.
                    next = Some((official.asked.clone(), pick));
                }
                if let Some((season, episode)) = official.claim.episode {
                    let mut step = |episode| {
                        let claim = Claim {
                            episode: Some((season, episode)),
                            until: None,
                            date: None,
                            ..official.claim.clone()
                        };
                        next = Some((claim, current.cloned()));
                    };
                    if small_button(ui, "◀", false).on_hover_text("The episode before").clicked() && episode > 1 {
                        step(episode - 1);
                    }
                    ui.label(RichText::new(official.claim.code().unwrap_or_default()).font(theme::semibold(13.0)));
                    if small_button(ui, "▶", false).on_hover_text("The next episode").clicked() {
                        step(official.claim.until.unwrap_or(episode) + 1);
                    }
                }
            }
            if small_button(ui, "Change", self.current.editing).on_hover_text("Look up something else").clicked() {
                self.current.editing = !self.current.editing;
                let claim = self.current.shown_claim(side);
                let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                let (season, episode) = claim.episode.unzip();
                let until = claim.until.map(|u| format!("-{u}")).unwrap_or_default();
                let episode = episode.map(|e| format!("{e}{until}")).or(claim.date).unwrap_or_default();
                self.current.edit = (claim.title, number(claim.year), number(season), episode);
            }
            if self.current.searching() {
                ui.spinner();
                if small_button(ui, "Stop", false).clicked() {
                    self.current.stop_searches();
                }
            } else if self.current.can_identify()
                && small_button(ui, "Is it the right one?", true)
                    .on_hover_text(
                        "Goes through the files for the official pictures of the season, to see which episode they are.\nThis can take minutes for a big file on the network.",
                    )
                    .clicked()
            {
                let ctx = ui.ctx().clone();
                self.current.identify(&ctx, &self.settings.tmdb_key);
            }
        });
        if self.current.editing {
            let mut enter = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (title, year, season, episode) = &mut self.current.edit;
                for (value, hint, width) in [
                    (title, "Show or movie", 150.0),
                    (year, "Year", 56.0),
                    (season, "Season", 74.0),
                    (episode, "Episode or date", 122.0),
                ] {
                    let field = widgets::text_field(ui, value, hint, width);
                    enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                enter |= small_button(ui, "Look up", true).clicked();
            });
            if enter {
                let (title, year, season, episode) = &self.current.edit;
                let number = |text: &str| text.trim().parse::<u32>().ok();
                let (first, until, date) = titles::typed(episode);
                let before = self.current.shown_claim(side);
                let mut claim = Claim {
                    title: title.trim().to_owned(),
                    year: number(year),
                    // Without a season and an episode, or a date, it's a movie.
                    episode: number(season).zip(first),
                    until,
                    date,
                    tmdb: None,
                };
                // Only another episode of the same show.
                if (&claim.title, claim.year, claim.is_series()) == (&before.title, before.year, before.is_series()) {
                    claim.tmdb = before.tmdb;
                }
                next = Some((claim, None));
                self.current.editing = false;
            }
        }
        if let Some((claim, pick)) = next {
            self.current.look_up(sides, claim, pick, &self.settings.tmdb_key);
        }
    }

    fn official(&mut self, ui: &mut Ui) {
        let (side, shown) = self.current.shown();
        let Episode::Found(official, textures) = &self.current.episodes[side] else { return };
        let mut go = None;
        let size = Vec2::new(144.0, 81.0);
        let searches: Vec<(usize, &Search)> = (0..2)
            .filter(|i| shown[*i])
            .filter_map(|i| Some((i, self.current.sides[i].as_ref()?.search.as_ref()?)))
            .collect();
        if searches.is_empty() {
            ui.horizontal_top(|ui| {
                if let Some(picture) = textures.first() {
                    thumbnail(ui, Some(picture), size, Some(("Official", p().accent)));
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    episode_name(ui, official);
                    ui.add(egui::Label::new(RichText::new(&official.overview).size(12.5).color(p().text)).wrap());
                });
            });
            if textures.len() > 1 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    for picture in &textures[1..] {
                        thumbnail(ui, Some(picture), size * 0.75, None);
                    }
                });
            }
            return;
        }

        // Each file's best frame, next to the official picture it looks like.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (n, (i, search)) in searches.iter().enumerate() {
                let picture = |s: &Search| Some((s.gallery.as_ref()?.clone(), s.best.as_ref()?.picture));
                let own = picture(search);
                // The same one isn't shown twice.
                let before = n > 0 && {
                    let first = picture(searches[0].1);
                    first.zip(own.clone()).is_some_and(|(a, b)| Rc::ptr_eq(&a.0, &b.0) && a.1 == b.1)
                };
                if !before {
                    let label = match &own {
                        Some((gallery, picture)) => match gallery.season {
                            Some((_, season)) => {
                                let number = gallery.parts[gallery.owners[*picture]].number;
                                format!("Official S{season:02}E{number:02}")
                            }
                            None => "Official".into(),
                        },
                        None => "Official".into(),
                    };
                    let texture = own.as_ref().map(|(g, picture)| &g.textures[*picture]).or(textures.first());
                    thumbnail(ui, texture, size, Some((&label, p().accent)));
                }
                let (label, color) = progress(search);
                let label = format!("{}: {label}", NAMES[*i]);
                let texture = search.best.as_ref().map(|b| &b.texture);
                if thumbnail(ui, texture, size, Some((&label, color)))
                    .on_hover_text("Click to go there in both files")
                    .clicked()
                    && let Some(best) = &search.best
                {
                    go = Some(if *i == 0 { best.place.time } else { self.current.link.to_a(best.place.time) });
                }
            }
        });
        // What another episode is about, to compare with what's in the file.
        let mut told = None;
        for (i, search) in &searches {
            if let Some(Answer::Other(part)) = &search.answer
                && told != Some(*part)
                && let (Some(gallery), Some(found)) = (&search.gallery, search.part(*part))
            {
                told = Some(*part);
                let season = gallery.season.map_or(0, |s| s.1);
                let title = format!("{} looks like S{season:02}E{:02}: {}", NAMES[*i], found.number, found.name);
                ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(13.0))).wrap());
                ui.add(egui::Label::new(RichText::new(&found.overview).size(12.5).color(p().text)).wrap());
            }
        }
        if told.is_some() {
            ui.label(RichText::new("By its name it should be:").size(12.0).color(p().text_2));
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        episode_name(ui, official);
        ui.add(egui::Label::new(RichText::new(&official.overview).size(12.5).color(p().text)).wrap());
        if let Some(time) = go {
            self.current.go(time, true);
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let frame = Frame::new()
            .fill(p().app_bg)
            .stroke(Stroke::new(1.0, p().border))
            .corner_radius(12.0)
            .inner_margin(Margin::same(14));
        let modal = egui::Modal::new(egui::Id::unique("settings")).frame(frame).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("TMDB key").font(theme::semibold(14.0)));
                ui.hyperlink_to("Get one, it's free", tmdb::KEY_PAGE);
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.tmdb_key)
                    .password(true)
                    .hint_text("API Read Access Token, or API Key")
                    .desired_width(380.0)
                    .margin(Margin::symmetric(10, 6)),
            );
            ui.label(
                RichText::new("Kept in the app's settings on this computer, sent only to TMDB.")
                    .size(12.0)
                    .color(p().text_2),
            );
            self.update_settings(ui);
            ui.horizontal(|ui| {
                if widgets::ghost_button(ui, self.settings.theme.label()).clicked() {
                    self.settings.theme = self.settings.theme.next();
                }
                if widgets::primary_button(ui, "Done").clicked() {
                    self.show_settings = false;
                }
            });
            let about = format!("{APP_NAME} {}. Plays videos with mpv. {}", env!("CARGO_PKG_VERSION"), tmdb::NOTICE);
            ui.label(RichText::new(about).size(11.0).color(p().text_3));
        });
        if modal.should_close() {
            self.show_settings = false;
        }
        // A new key: everything that hasn't been found yet is looked up again.
        let key = &self.settings.tmdb_key;
        if !self.show_settings && !key.trim().is_empty() {
            let mut again = false;
            let all = self.review.rows.iter_mut().flatten().chain([&mut self.current]);
            for comparison in all {
                let found = |e: &Episode| matches!(e, Episode::Found(..) | Episode::Loading);
                if !comparison.episodes.iter().any(found) {
                    comparison.named = [None, None];
                    comparison.look_up_names(key);
                    again = true;
                }
            }
            self.review.identify |= again && self.review.single;
        }
    }

    fn update_settings(&mut self, ui: &mut Ui) {
        let Some(updater) = &self.updater else { return };
        let state = updater.state();
        // On one line, because the window is small without files.
        ui.horizontal(|ui| {
            widgets::checkbox(ui, &mut self.settings.auto_update, "Update automatically");
            let busy = matches!(state, State::Checking | State::Downloading(_) | State::Ready(_));
            if !busy && small_button(ui, "Check now", false).clicked() {
                updater.start(ui.ctx());
            }
            let (text, color) = match state {
                State::Idle => return,
                State::Checking => ("Checking…".into(), p().text_2),
                State::Newest => ("Up to date".into(), p().text_2),
                State::Downloading(version) => (format!("Downloading version {version}…"), p().text_2),
                State::Ready(version) => (format!("{version} starts next time"), p().text_2),
                State::Failed(problem) => (problem, p().warning),
            };
            let label = egui::Label::new(RichText::new(&text).size(12.0).color(color)).truncate();
            ui.add(label).on_hover_text(text);
        });
    }
}

/// What the checks found, in words.
impl Comparison {
    /// Whether the answers about each file have a row of their own.
    pub(super) fn answers_row(&self) -> bool {
        self.sides.iter().all(Option::is_some) && self.conclusions().iter().any(Option::is_some)
    }

    /// What the search says about each file.
    pub(super) fn answers(&self) -> [Option<Line>; 2] {
        let conclusions = self.conclusions();
        std::array::from_fn(|i| {
            let (Some(conclusion), Episode::Found(official, _)) = (&conclusions[i], &self.episodes[i]) else {
                return None;
            };
            let c = p();
            let (bg, fg) = match conclusion {
                Conclusion::Right | Conclusion::LikeOther(true) => (c.success_bg, c.success),
                Conclusion::Other(_) | Conclusion::LikeOther(false) => (c.danger_bg, c.danger),
                _ => (c.warning_bg, c.warning),
            };
            let name = |number| {
                let gallery = self.sides[i].as_ref()?.search.as_ref()?.gallery.as_ref()?;
                gallery.parts.iter().find(|p| p.number == number).map(|p| p.name.clone())
            };
            // Without another file, there's no need to say which one.
            let file = if self.sides[1 - i].is_some() { NAMES[i] } else { "it" };
            let (text, why) = describe(conclusion, file, NAMES[1 - i], &official.claim, &official.name, name);
            let text = text[..1].to_uppercase() + &text[1..];
            Some(Line { text, why: why.into(), bg, fg })
        })
    }

    pub(super) fn finding(&self) -> (String, Color32, Color32) {
        let c = p();
        let plain = (c.field_bg, c.text_2);
        let with = |text: String, (bg, fg): (Color32, Color32)| (text, bg, fg);
        let [Some(a), Some(b)] = &self.sides else {
            let text = if self.searching() {
                "Looking for the official pictures in this file…"
            } else if self.can_identify() {
                "Click \"Is it the right one?\" to check this file, or drop a second one to compare."
            } else {
                "Drop a second file to compare."
            };
            return with(text.into(), plain);
        };
        if a.state().error.is_some() || b.state().error.is_some() {
            return with("One of the files can't be played.".into(), (c.warning_bg, c.warning));
        }
        // A date and a number can be the same episode.
        let alike = a.claim.episode.is_some() == b.claim.episode.is_some();
        let names = match (a.claim.code(), b.claim.code()) {
            (Some(x), Some(y)) if x != y && alike => format!(" By name, A is {x} and B is {y}."),
            _ => String::new(),
        };
        let starts = |link: &Link| {
            let start = match link.offset {
                o if o.abs() < 0.5 => String::new(),
                o if o > 0.0 => format!(", B starts {o:.0} s later"),
                o => format!(", A starts {:.0} s later", -o),
            };
            let speed = if link.rate == 1.0 { "" } else { ", at another speed" };
            format!("{start}{speed}")
        };
        let dubbed = matches!(self.check, Check::Done(Ok(Verdict::Unsure(sound::OTHER_LANGUAGE))));
        // The pictures are only compared when the sound isn't the same.
        match (&self.pictures, &self.check) {
            (Check::Running, Check::Done(Ok(Verdict::Different))) => {
                let text = "The sound doesn't match. Comparing the pictures…";
                return with(text.into(), plain);
            }
            (Check::Running, _) => {
                let why = if dubbed { "Different languages, so comparing" } else { "Comparing" };
                return with(format!("{why} the pictures…"), plain);
            }
            (Check::Done(Ok(compare::Verdict::Same(link))), _) => {
                let what = if dubbed { "Same video in different languages" } else { "Same video" };
                let text = format!("{what}: the pictures match{}.{names}", starts(link));
                return with(text, (c.success_bg, c.success));
            }
            (Check::Done(Ok(compare::Verdict::Different)), Check::Done(Ok(sound))) => {
                let why = match sound {
                    Verdict::Unsure(_) => "the pictures don't match",
                    _ => "neither the sound nor the pictures match",
                };
                return with(format!("Different videos: {why}.{names}"), (c.danger_bg, c.danger));
            }
            (Check::Done(Ok(compare::Verdict::Different)), _) => {
                let text = format!("Different videos: the pictures don't match.{names}");
                return with(text, (c.danger_bg, c.danger));
            }
            (Check::Done(Ok(compare::Verdict::Unsure(why))), Check::Done(Ok(Verdict::Unsure(sound)))) => {
                return with(format!("Can't tell: {sound}, and {why}.{names}"), (c.warning_bg, c.warning));
            }
            _ => {}
        }
        match &self.check {
            Check::Waiting => with("Opening the files…".into(), plain),
            Check::Running => with("Comparing the sound…".into(), plain),
            Check::Done(Err(e)) => with(format!("The sound couldn't be compared: {e}"), plain),
            Check::Done(Ok(Verdict::Same(link))) => {
                let text = format!("Same video: the sound matches{}.{names}", starts(link));
                with(text, (c.success_bg, c.success))
            }
            Check::Done(Ok(Verdict::Different)) => {
                with(format!("Different videos: the sound doesn't match.{names}"), (c.danger_bg, c.danger))
            }
            Check::Done(Ok(Verdict::ProbablyDifferent)) => {
                let text = "Probably different videos: the sound doesn't match, unless one is in another language.";
                with(format!("{text}{names}"), (c.warning_bg, c.warning))
            }
            Check::Done(Ok(Verdict::Unsure(why))) => {
                with(format!("Can't tell from the sound: {why}.{names}"), (c.warning_bg, c.warning))
            }
        }
    }
}

// ----- pieces -----

/// How far a search is, or the frame it ended with.
pub(super) fn progress(search: &Search) -> (String, Color32) {
    let Some(_) = &search.gallery else { return ("getting the pictures…".into(), p().text_2) };
    if search.answer.is_none() {
        if search.hint.as_ref().is_some_and(|h| h.left > 0) {
            return ("same moment…".into(), p().text_2);
        }
        let done = search.done as f32 / search.asked.max(1) as f32 * 100.0;
        let pass = match search.pass {
            Pass::Quick => "quick look",
            Pass::Thorough => "thorough look",
            Pass::Close | Pass::Check => "nearly done",
        };
        return (format!("{pass}, {done:.0}%"), p().text_2);
    }
    match &search.best {
        // The other file was recognized at this moment.
        Some(b) if search.hint.is_some() && b.place.score >= identify::ALIKE => {
            (format!("same moment, {}", clock(b.place.time)), p().success)
        }
        Some(b) if b.place.score >= identify::FOUND => (format!("found at {}", clock(b.place.time)), p().success),
        Some(b) => (format!("closest, {:.0}% alike", b.place.score.max(0.0) * 100.0), p().warning),
        None => ("nothing".into(), p().warning),
    }
}

/// What a file turned out to be, and why. `name` gives the names of the season's episodes.
fn describe(
    conclusion: &Conclusion,
    file: &str,
    other: &str,
    claim: &Claim,
    title: &str,
    name: impl Fn(u32) -> Option<String>,
) -> (String, &'static str) {
    let season = claim.episode.map(|e| e.0);
    let code = |number: u32| format!("S{:02}E{number:02}", season.unwrap_or(0));
    let expected = claim.code().unwrap_or_else(|| format!("\"{title}\""));
    let none = "None of the season's official pictures were found in it. That happens, because some official pictures aren't in the episode at all.";
    match conclusion {
        Conclusion::Right => {
            (format!("{file} looks right: it has a picture of {expected}."), "An official picture was found in it.")
        }
        Conclusion::Other(number) => {
            let name = name(*number).filter(|n| !n.is_empty()).map(|n| format!(": \"{n}\"")).unwrap_or_default();
            let text = format!("{file} looks like {}, not {expected}{name}", code(*number));
            (text, "An official picture of that episode was found in it.")
        }
        Conclusion::Maybe(numbers) if season.is_none() || numbers.is_empty() => {
            (format!("{file} may be {expected}."), "The match isn't certain.")
        }
        Conclusion::Maybe(numbers) => {
            let mut numbers = numbers.clone();
            numbers.sort();
            let list = numbers.iter().map(|n| code(*n)).collect::<Vec<_>>().join(" or ");
            let why = "Pictures were found, but they don't prove it: they look only partly alike, are in more than one episode, or are at the start or the end, where recaps and previews are.";
            (format!("{file} may be {list}."), why)
        }
        Conclusion::LikeOther(true) => {
            (format!("{file} looks right: same video as {other}."), "The other file was recognized by its pictures.")
        }
        Conclusion::LikeOther(false) => (
            format!("{file} isn't {expected}: same video as {other}."),
            "The other file was recognized by its pictures.",
        ),
        Conclusion::Unknown if season.is_some() => (format!("Can't tell which episode {file} is."), none),
        Conclusion::Unknown => (
            format!("Can't tell if {file} is {expected}."),
            "No official picture was found in it. That happens, because some official pictures aren't in the movie at all.",
        ),
        Conclusion::NoPictures => (
            format!("Can't tell if {file} is {expected}."),
            "TMDB has no usable pictures of this episode, and those of the other episodes weren't found.",
        ),
        Conclusion::Conflict => (
            "The checks disagree. Compare A and B by eye.".into(),
            "One check says that these are the same episode and the other says that they aren't.",
        ),
    }
}

/// A coloured line that says what a check found.
pub(super) struct Line {
    pub(super) text: String,
    /// More about it, for when the mouse is over it.
    why: String,
    pub(super) bg: Color32,
    pub(super) fg: Color32,
}

impl From<(String, Color32, Color32)> for Line {
    fn from((text, bg, fg): (String, Color32, Color32)) -> Self {
        Self { text, why: String::new(), bg, fg }
    }
}

impl Line {
    fn show(self, ui: &mut Ui, width: f32) {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(7), self.bg);
        let galley = widgets::truncated(ui, &self.text, theme::semibold(13.0), self.fg, width - 20.0);
        ui.painter().galley(Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, self.fg);
        response.on_hover_text(self.more());
    }

    pub(super) fn more(&self) -> String {
        if self.why.is_empty() { self.text.clone() } else { format!("{}\n{}", self.text, self.why) }
    }
}

/// The files that are left out, for when the mouse is over their number.
fn skipped(alone: &[Vec<PathBuf>; 2], single: bool) -> String {
    const MOST: usize = 12;
    let why = if single {
        "The names of these don't say which episode they are:"
    } else {
        "These have no partner in the other folder, going by the episode in their names:"
    };
    let mut lines = vec![why.to_owned()];
    for (side, files) in NAMES.iter().zip(alone) {
        let side = if single { String::new() } else { format!("{side}: ") };
        lines.extend(files.iter().take(MOST).map(|f| format!("{side}{}", folders::name(f))));
        if files.len() > MOST {
            lines.push(format!("{side}and {} more", files.len() - MOST));
        }
    }
    lines.join("\n")
}

fn episode_name(ui: &mut Ui, official: &Official) {
    ui.add(egui::Label::new(RichText::new(&official.name).font(theme::semibold(14.0))).wrap());
    let mut line = Vec::new();
    line.extend(official.minutes.map(|m| format!("{m} min")));
    if !official.date.is_empty() {
        line.push(official.date.clone());
    }
    ui.add(egui::Label::new(RichText::new(line.join("  ·  ")).size(12.0).color(p().text_2)).wrap());
}

fn engine_missing(ui: &mut Ui, problem: &str) {
    ui.label(RichText::new("The video engine is missing").font(theme::semibold(16.0)));
    ui.label(RichText::new(problem).color(p().warning));
    ui.label("In the mobe-match folder, right-click get-mpv.ps1 and choose \"Run with PowerShell\". Then start the app again.");
}

/// Notches of the mouse wheel, up being positive.
fn wheel(input: &egui::InputState) -> f64 {
    let sum: f32 = input
        .raw
        .events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, .. } => {
                let delta = delta.x + delta.y;
                Some(match unit {
                    egui::MouseWheelUnit::Point => delta / 50.0,
                    _ => delta,
                })
            }
            _ => None,
        })
        .sum();
    sum as f64
}

/// A small text button. `strong` ones are in the accent colour.
pub(super) fn small_button(ui: &mut Ui, text: &str, strong: bool) -> egui::Response {
    let (bg, fg) = if strong { (p().accent_bg, p().accent_text) } else { (p().field_bg, p().text) };
    let galley = widgets::text_galley(ui, text, FontId::proportional(12.5), fg);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(galley.size().x + 14.0, 24.0), Sense::click());
    let bg = if response.hovered() { widgets::blend(bg, p().accent, 0.18) } else { bg };
    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn toggle(ui: &mut Ui, text: &str, on: bool, hint: &str) -> egui::Response {
    small_button(ui, text, on).on_hover_text(hint)
}

/// A heading that opens and closes what's under it. True when clicked.
fn section(ui: &mut Ui, title: &str, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
    let color = if response.hovered() { p().text } else { p().text_2 };
    let middle = Pos2::new(rect.left() + 6.0, rect.center().y);
    let arrow = if open {
        [Vec2::new(-4.0, -2.0), Vec2::new(4.0, -2.0), Vec2::new(0.0, 3.0)]
    } else {
        [Vec2::new(-2.0, -4.0), Vec2::new(-2.0, 4.0), Vec2::new(3.0, 0.0)]
    };
    ui.painter().add(egui::Shape::convex_polygon(arrow.map(|v| middle + v).to_vec(), color, Stroke::NONE));
    ui.painter().text(
        rect.left_center() + Vec2::new(16.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        theme::semibold(12.5),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub(super) fn thumbnail(
    ui: &mut Ui,
    texture: Option<&TextureHandle>,
    size: Vec2,
    label: Option<(&str, Color32)>,
) -> egui::Response {
    let extra = if label.is_some() { 17.0 } else { 0.0 };
    let (whole, response) = ui.allocate_exact_size(size + Vec2::new(0.0, extra), Sense::click());
    let rect = Rect::from_min_size(whole.min, size);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), if texture.is_some() { Color32::BLACK } else { p().field_bg });
    if let Some(texture) = texture {
        fit(painter, texture, rect);
    }
    if response.hovered() {
        painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, p().accent), StrokeKind::Inside);
    }
    if let Some((label, color)) = label {
        let galley = widgets::truncated(ui, label, FontId::proportional(11.5), color, size.x);
        ui.painter().galley(rect.left_bottom() + Vec2::new(0.0, 2.0), galley, color);
    }
    response
}

/// Which of the two it is, in the corner of its picture.
pub(super) fn badge(painter: &egui::Painter, picture: Rect, name: &str) {
    let badge = Rect::from_min_size(picture.min + Vec2::splat(6.0), Vec2::splat(20.0));
    painter.rect_filled(badge, CornerRadius::same(5), Color32::from_black_alpha(170));
    painter.text(badge.center(), Align2::CENTER_CENTER, name, theme::semibold(13.0), WHITE);
}

/// Draws all of a picture, as large as fits.
pub(super) fn fit(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    let [w, h] = texture.resolution().map(|s| s as f32);
    let scale = (rect.width() / w).min(rect.height() / h);
    painter.image(texture.id(), Rect::from_center_size(rect.center(), Vec2::new(w, h) * scale), WHOLE, WHITE);
}

/// The name of a file and the facts about it, without anything to click.
pub(super) fn short_caption(ui: &mut Ui, comparison: &Comparison, i: usize, rect: Rect) {
    let Some(side) = &comparison.sides[i] else { return };
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.spacing_mut().item_spacing = Vec2::new(6.0, 1.0);
    let name = widgets::truncated(&ui, &side.name, theme::semibold(12.5), p().text, rect.width());
    ui.spacing_mut().interact_size.y = 14.0;
    ui.label(name).on_hover_text(side.path.display().to_string());
    ui.horizontal(|ui| facts_line(ui, comparison, i));
}

/// The length and the facts of a file.
fn facts_line(ui: &mut Ui, comparison: &Comparison, i: usize) {
    let Some(side) = comparison.sides[i].as_ref().filter(|s| s.started) else { return };
    let official = match &comparison.episodes[i] {
        Episode::Found(official, _) => official.minutes,
        _ => None,
    };
    let length = side.state().duration;
    let other = comparison.sides[1 - i].as_ref().filter(|s| s.started).map(|s| s.state().duration);
    let small = |text: String, color| egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate();
    // Very different lengths are the quickest sign of a wrong file.
    let far = other.is_some_and(|o| (o - length).abs() > (o.max(length) * 0.08).max(90.0));
    let odd = odd_length(length, official);
    let mut response = ui.add(small(clock(length), if far || odd { p().warning } else { p().text_2 }));
    if far {
        response = response.on_hover_text("The two files have very different lengths.");
    }
    if odd {
        response.on_hover_text(format!("The official length is {} min.", official.unwrap_or(0)));
    }
    ui.add(small(format!("·  {}", facts(side)), p().text_2)).on_hover_text(all_facts(side));
}

/// `1080p · HEVC · 2.1 GB`
fn facts(side: &Side) -> String {
    let mut parts = Vec::new();
    if let Some(video) = side.state().tracks.iter().find(|t| t.kind == "video" && !t.cover) {
        parts.push(resolution(video.size));
        parts.push(codec(&video.codec));
        if side.state().hdr {
            parts.push("HDR".into());
        }
    }
    parts.push(size(side.bytes));
    parts.join("  ·  ")
}

/// Everything, for when the mouse is over the line.
fn all_facts(side: &Side) -> String {
    let mut lines = vec![facts(side)];
    let mut list = |kind: &str, title: &str| {
        let names: Vec<String> = side
            .state()
            .tracks
            .iter()
            .filter(|t| t.kind == kind)
            .map(|t| {
                let language = sound::language_name(&t.lang);
                let language = if language.is_empty() { "unknown language".to_owned() } else { language };
                let channels = match t.channels {
                    0 => String::new(),
                    6 => " 5.1".into(),
                    8 => " 7.1".into(),
                    1 => " mono".into(),
                    2 => " stereo".into(),
                    n => format!(" {n} channels"),
                };
                format!("{language} ({}{channels})", codec(&t.codec))
            })
            .collect();
        if !names.is_empty() {
            lines.push(format!("{title}: {}", names.join(", ")));
        }
    };
    list("audio", "Sound");
    list("sub", "Subtitles");
    lines.push(side.path.display().to_string());
    lines.join("\n")
}

/// `1080p` and the like. Wide movies have fewer lines than their format says, so the width counts.
fn resolution([w, h]: [i64; 2]) -> String {
    match (w, h) {
        (0, _) | (_, 0) => "?".into(),
        _ if w > 3000 || h > 1700 => "4K".into(),
        _ if w > 2100 || h > 1200 => "1440p".into(),
        _ if w > 1500 || h > 800 => "1080p".into(),
        _ if w > 1100 || h > 620 => "720p".into(),
        _ => format!("{h}p"),
    }
}

fn codec(name: &str) -> String {
    match name {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg4" | "msmpeg4v3" => "MPEG-4".into(),
        "subrip" => "SRT".into(),
        "hdmv_pgs_subtitle" => "PGS".into(),
        "dvd_subtitle" => "VobSub".into(),
        other => other.to_uppercase(),
    }
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

fn subtitle_name(track: &crate::mpv::Track) -> String {
    let mut name = sound::language_name(&track.lang);
    // mpv uses the file's name as the title of a subtitle file.
    let useful = !track.external || name.is_empty();
    if useful && !track.title.is_empty() && !track.title.eq_ignore_ascii_case(&name) {
        name = if name.is_empty() { track.title.clone() } else { format!("{name}, {}", track.title) };
    }
    if name.is_empty() {
        name = format!("Track {}", track.id);
    }
    if track.forced {
        name.push_str(" (forced)");
    }
    if track.external { format!("{name} (file)") } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        assert_eq!(resolution([1920, 800]), "1080p");
        assert_eq!(resolution([3840, 1600]), "4K");
        assert_eq!(resolution([1280, 536]), "720p");
        assert_eq!(resolution([720, 480]), "480p");
        assert_eq!(size(2 * 1024 * 1024 * 1024), "2.0 GB");
        let track = crate::mpv::Track { lang: "eng".into(), external: true, ..Default::default() };
        assert_eq!(subtitle_name(&track), "English (file)");
    }

    #[test]
    fn conclusions_in_words() {
        let claim = crate::titles::read(std::path::Path::new("Show S02E05.mkv"));
        let say = |c: Conclusion| describe(&c, "A", "B", &claim, "Switch", |n| (n == 7).then(|| "Fuse".into())).0;
        assert_eq!(say(Conclusion::Right), "A looks right: it has a picture of S02E05.");
        assert_eq!(say(Conclusion::Other(7)), "A looks like S02E07, not S02E05: \"Fuse\"");
        assert_eq!(say(Conclusion::Other(8)), "A looks like S02E08, not S02E05");
        assert_eq!(say(Conclusion::Maybe(vec![7, 5])), "A may be S02E05 or S02E07.");
        assert_eq!(say(Conclusion::LikeOther(true)), "A looks right: same video as B.");
        let movie = crate::titles::read(std::path::Path::new("Bulb (2010).mkv"));
        let text = describe(&Conclusion::Right, "B", "A", &movie, "Bulb", |_| None);
        assert_eq!(text.0, "B looks right: it has a picture of \"Bulb\".");
    }
}
