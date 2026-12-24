//! Colours, fonts and egui style settings, shared with MoBe Bookmarks.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Vec2,
};

use std::sync::atomic::{AtomicBool, Ordering};

/// All the colours of one theme.
pub struct Palette {
    pub app_bg: Color32,
    pub sidebar_bg: Color32,
    pub text: Color32,
    pub text_2: Color32,
    pub text_3: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub row_hover: Color32,
    pub field_bg: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_bg: Color32,
    pub accent_text: Color32,
    pub danger: Color32,
    pub danger_bg: Color32,
    pub warning: Color32,
    pub warning_bg: Color32,
    pub success: Color32,
    pub success_bg: Color32,
    /// Messages at the bottom of the window and the drag label (dark on light, light on dark).
    pub inverse_bg: Color32,
    pub inverse_text: Color32,
    pub inverse_link: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const LIGHT: Palette = Palette {
    app_bg: rgb(0xFF, 0xFF, 0xFF),
    sidebar_bg: rgb(0xF6, 0xF6, 0xF4),
    text: rgb(0x1F, 0x1F, 0x1E),
    text_2: rgb(0x6B, 0x6B, 0x68),
    text_3: rgb(0x9A, 0x9A, 0x96),
    border: rgb(0xE7, 0xE7, 0xE4),
    hover: rgb(0xEF, 0xEF, 0xEC),
    row_hover: rgb(0xF6, 0xF6, 0xF4),
    field_bg: rgb(0xF2, 0xF2, 0xEF),
    accent: rgb(0x2F, 0x6F, 0xDE),
    accent_hover: rgb(0x24, 0x5C, 0xC0),
    accent_bg: rgb(0xE5, 0xEE, 0xFC),
    accent_text: rgb(0x1D, 0x4F, 0xAE),
    danger: rgb(0xC6, 0x3A, 0x3A),
    danger_bg: rgb(0xFB, 0xE9, 0xE9),
    warning: rgb(0x9A, 0x62, 0x00),
    warning_bg: rgb(0xFC, 0xF1, 0xDA),
    success: rgb(0x2E, 0x7D, 0x32),
    success_bg: rgb(0xE6, 0xF4, 0xE6),
    inverse_bg: rgb(0x1F, 0x1F, 0x1E),
    inverse_text: rgb(0xFF, 0xFF, 0xFF),
    inverse_link: rgb(0x9C, 0xC2, 0xFF),
};

pub const DARK: Palette = Palette {
    app_bg: rgb(0x1E, 0x1F, 0x22),
    sidebar_bg: rgb(0x18, 0x19, 0x1C),
    text: rgb(0xE8, 0xE8, 0xE5),
    text_2: rgb(0xA8, 0xA8, 0xA4),
    text_3: rgb(0x7E, 0x7E, 0x7A),
    border: rgb(0x33, 0x34, 0x39),
    hover: rgb(0x2D, 0x2E, 0x33),
    row_hover: rgb(0x26, 0x27, 0x2B),
    field_bg: rgb(0x2A, 0x2B, 0x30),
    accent: rgb(0x3D, 0x7F, 0xEE),
    accent_hover: rgb(0x5A, 0x95, 0xF5),
    accent_bg: rgb(0x22, 0x31, 0x4C),
    accent_text: rgb(0xA8, 0xC8, 0xFF),
    danger: rgb(0xEE, 0x74, 0x72),
    danger_bg: rgb(0x40, 0x24, 0x25),
    warning: rgb(0xE6, 0xB4, 0x5A),
    warning_bg: rgb(0x3B, 0x31, 0x1E),
    success: rgb(0x8B, 0xD6, 0x8F),
    success_bg: rgb(0x1F, 0x36, 0x24),
    inverse_bg: rgb(0xE8, 0xE8, 0xE5),
    inverse_text: rgb(0x1E, 0x1F, 0x22),
    inverse_link: rgb(0x2F, 0x6F, 0xDE),
};

/// Name of the semibold font family (falls back to the regular font when unavailable).
pub const SEMIBOLD: &str = "semibold";

static DARK_MODE: AtomicBool = AtomicBool::new(false);

/// The colours of the current theme.
pub fn p() -> &'static Palette {
    if DARK_MODE.load(Ordering::Relaxed) { &DARK } else { &LIGHT }
}

/// The user's choice in the sidebar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "Theme: same as Windows",
            ThemeChoice::Light => "Theme: light",
            ThemeChoice::Dark => "Theme: dark",
        }
    }
    pub fn next(self) -> Self {
        match self {
            ThemeChoice::System => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
            ThemeChoice::Dark => ThemeChoice::System,
        }
    }
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Uses Segoe UI on Windows (the system font) for a native, modern look.
/// On Linux it tries Inter or Noto Sans. If none is found, egui's built-in font is used.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Windows first, then common Linux fonts.
    let candidates_regular = [
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    ];
    let candidates_semibold = [
        "C:\\Windows\\Fonts\\seguisb.ttf",
        "C:\\Windows\\Fonts\\segoeuib.ttf",
        "/usr/share/fonts/opentype/inter/Inter-SemiBold.otf",
        "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
    ];

    let load = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());

    let proportional = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut semibold_family = proportional.clone();

    if let Some(bytes) = load(&candidates_regular) {
        fonts.font_data.insert("system-regular".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system-regular".into());
        semibold_family.insert(0, "system-regular".into());
    }
    if let Some(bytes) = load(&candidates_semibold) {
        fonts.font_data.insert("system-semibold".into(), Arc::new(FontData::from_owned(bytes)));
        semibold_family.insert(0, "system-semibold".into());
    }
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), semibold_family);
    ctx.set_fonts(fonts);
}

pub fn apply_style(ctx: &egui::Context, dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
    let c = p();
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, semibold(20.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, 6.0);
        s.button_padding = Vec2::new(12.0, 6.0);
        s.interact_size = Vec2::new(32.0, 30.0);
        s.window_margin = Margin::same(20);
        s.menu_margin = Margin::same(6);

        let v = &mut style.visuals;
        v.dark_mode = dark;
        v.override_text_color = None;
        v.panel_fill = c.app_bg;
        v.window_fill = c.app_bg;
        v.window_stroke = Stroke::new(1.0, c.border);
        v.window_corner_radius = CornerRadius::same(12);
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 120 } else { 38 }),
        };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(30) };
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = c.field_bg;
        v.text_edit_bg_color = Some(c.field_bg);
        v.faint_bg_color = c.row_hover;
        v.hyperlink_color = c.accent;
        v.selection.bg_fill = c.accent_bg;
        v.selection.stroke = Stroke::new(1.0, c.accent);
        v.error_fg_color = c.danger;
        v.warn_fg_color = c.warning;

        let radius = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c.app_bg;
        w.noninteractive.weak_bg_fill = c.app_bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = c.field_bg;
        w.inactive.weak_bg_fill = c.field_bg;
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0, c.text);
        w.inactive.corner_radius = radius;
        w.inactive.expansion = 0.0;

        w.hovered.bg_fill = c.hover;
        w.hovered.weak_bg_fill = c.hover;
        w.hovered.bg_stroke = Stroke::new(1.0, c.border);
        w.hovered.fg_stroke = Stroke::new(1.0, c.text);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = c.border;
        w.active.weak_bg_fill = c.border;
        w.active.bg_stroke = Stroke::new(1.0, c.accent);
        w.active.fg_stroke = Stroke::new(1.0, c.text);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open.bg_fill = c.hover;
        w.open.weak_bg_fill = c.hover;
        w.open.bg_stroke = Stroke::new(1.0, c.border);
        w.open.fg_stroke = Stroke::new(1.0, c.text);
        w.open.corner_radius = radius;
    });
}
