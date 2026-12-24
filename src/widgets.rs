//! Small custom-painted widgets, shared with MoBe Bookmarks.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Galley, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    text::LayoutJob,
};

use crate::theme;

/// Lays out one line of text, cutting it with "…" if it is wider than `max_width`.
pub fn truncated(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(10.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

pub fn text_galley(ui: &Ui, text: &str, font: FontId, color: Color32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, color))
}

/// Width a pill with this text will take.
pub fn pill_width(ui: &Ui, text: &str) -> f32 {
    text_galley(ui, text, FontId::proportional(12.0), Color32::BLACK).size().x + 18.0
}

/// Paints a rounded "pill" (tag or status badge) at `rect`.
pub fn paint_pill(ui: &Ui, rect: Rect, text: &str, bg: Color32, fg: Color32, outline: bool) {
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(255), bg);
    if outline {
        p.rect_stroke(rect, CornerRadius::same(255), Stroke::new(1.5, fg), StrokeKind::Inside);
    }
    let g = text_galley(ui, text, FontId::proportional(12.0), fg);
    p.galley(rect.center() - g.size() / 2.0, g, fg);
}

/// Filled accent button for the main action of a view.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    filled_button(ui, text, theme::p().accent, theme::p().accent_hover)
}

/// Red button for confirming a delete.
pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    filled_button(ui, text, theme::p().danger, blend(theme::p().danger, Color32::BLACK, 0.15))
}

fn filled_button(ui: &mut Ui, text: &str, fill: Color32, hover: Color32) -> Response {
    let font = theme::semibold(14.0);
    let g = text_galley(ui, text, font, Color32::WHITE);
    let size = Vec2::new(g.size().x + 28.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.hovered() { hover } else { fill };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Quiet button: text only, light background on hover.
pub fn ghost_button(ui: &mut Ui, text: &str) -> Response {
    let g = text_galley(ui, text, FontId::proportional(14.0), theme::p().text);
    let size = Vec2::new(g.size().x + 24.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.hovered() { theme::p().hover } else { theme::p().field_bg };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, theme::p().text);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Mixes `t` (0..1) of colour `b` into colour `a`.
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Text field with a light rounded background and placeholder.
pub fn text_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(egui::RichText::new(hint).color(theme::p().text_3))
            .desired_width(width)
            .margin(egui::Margin::symmetric(10, 7))
            .background_color(theme::p().field_bg),
    )
}

/// Checkbox with a visible rounded box, matching the rest of the theme.
pub fn checkbox(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    let g = text_galley(ui, label, FontId::proportional(14.0), theme::p().text);
    let size = Vec2::new(18.0 + 8.0 + g.size().x, 22.0_f32.max(g.size().y));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    let p = ui.painter();
    let bx = Rect::from_min_size(Pos2::new(rect.left(), rect.center().y - 9.0), Vec2::splat(18.0));
    if *value {
        p.rect_filled(bx, CornerRadius::same(5), theme::p().accent);
        let c = bx.center();
        p.add(egui::Shape::line(
            vec![Pos2::new(c.x - 4.5, c.y + 0.2), Pos2::new(c.x - 1.3, c.y + 3.3), Pos2::new(c.x + 4.5, c.y - 3.5)],
            Stroke::new(2.0, Color32::WHITE),
        ));
    } else {
        let border = if resp.hovered() { theme::p().text_3 } else { widgets_border() };
        p.rect_filled(bx, CornerRadius::same(5), theme::p().app_bg);
        p.rect_stroke(bx, CornerRadius::same(5), Stroke::new(1.3, border), StrokeKind::Inside);
    }
    p.galley(Pos2::new(bx.right() + 8.0, rect.center().y - g.size().y / 2.0), g, theme::p().text);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn widgets_border() -> Color32 {
    blend(theme::p().border, theme::p().text_3, 0.5)
}
