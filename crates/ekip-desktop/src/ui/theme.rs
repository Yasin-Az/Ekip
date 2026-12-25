use std::sync::atomic::{AtomicU8, Ordering};

use egui::{Color32, Rounding, Stroke, Visuals};

use crate::config_store::ThemeId;

#[derive(Debug, Clone, Copy)]
pub struct EkipTheme {
    pub is_light: bool,
    pub name: &'static str,
    // Surface & border tokens
    pub bg_main: Color32,
    pub bg_sidebar: Color32,
    pub bg_surface: Color32,
    pub bg_surface_hover: Color32,
    pub bg_modal: Color32,
    pub bg_input: Color32,
    pub border_subtle: Color32,
    pub border_hover: Color32,
    pub window_border: Color32,
    pub backdrop_dim: Color32,
    // Text tokens
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    // Accent tokens
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_active: Color32,
    pub accent_text: Color32,
    pub accent_bg: Color32,
    pub accent_voice: Color32,
    pub live_pill_bg: Color32,
    pub live_pill_border: Color32,
    pub selection_bg: Color32,
    pub on_accent_text: Color32,
    // Semantic badges / status tokens (audited for both light and dark modes)
    pub host_badge_bg: Color32,
    pub host_badge_border: Color32,
    pub host_badge_text: Color32,
    pub danger_text: Color32,
    pub danger_pill_bg: Color32,
    pub danger_pill_hover: Color32,
    pub danger_pill_text: Color32,
    pub warn_text: Color32,
    pub warn_bg: Color32,
    pub warn_border: Color32,
    // Chat bubble tokens
    pub bubble_own_bg: Color32,
    pub bubble_own_border: Color32,
    pub bubble_own_text: Color32,
    pub bubble_own_ts: Color32,
    pub bubble_peer_bg: Color32,
    pub bubble_peer_border: Color32,
    pub bubble_peer_text: Color32,
}

pub const NORDIC_FROST: EkipTheme = EkipTheme {
    is_light: false,
    name: "Nordic Frost",
    bg_main: Color32::from_rgb(0x0F, 0x14, 0x1B),
    bg_sidebar: Color32::from_rgb(0x16, 0x1D, 0x27),
    bg_surface: Color32::from_rgb(0x1D, 0x26, 0x34),
    bg_surface_hover: Color32::from_rgb(0x24, 0x30, 0x42),
    bg_modal: Color32::from_rgb(0x17, 0x1F, 0x2A),
    bg_input: Color32::from_rgb(0x1B, 0x23, 0x30),
    border_subtle: Color32::from_rgba_premultiplied(16, 18, 22, 18),
    border_hover: Color32::from_rgb(0x36, 0x48, 0x60),
    window_border: Color32::from_rgba_premultiplied(18, 18, 18, 18),
    backdrop_dim: Color32::from_rgba_premultiplied(5, 6, 9, 155),
    text_primary: Color32::from_rgb(0xEC, 0xF1, 0xF7),
    text_secondary: Color32::from_rgb(0x90, 0xA0, 0xB4),
    text_muted: Color32::from_rgb(0x6D, 0x7D, 0x91),
    accent: Color32::from_rgb(0x38, 0xBD, 0xF8),
    accent_hover: Color32::from_rgb(0x5C, 0xCA, 0xFA),
    accent_active: Color32::from_rgb(0x0E, 0xA5, 0xE9),
    accent_text: Color32::from_rgb(0x7D, 0xD3, 0xFC),
    accent_bg: Color32::from_rgb(0x13, 0x2D, 0x42),
    accent_voice: Color32::from_rgb(0x10, 0xB9, 0x81),
    live_pill_bg: Color32::from_rgb(0x10, 0x2B, 0x29),
    live_pill_border: Color32::from_rgba_premultiplied(4, 46, 32, 70),
    selection_bg: Color32::from_rgba_premultiplied(18, 62, 86, 100),
    on_accent_text: Color32::from_rgb(0x0B, 0x11, 0x17),
    host_badge_bg: Color32::from_rgb(0x1E, 0x28, 0x1B),
    host_badge_border: Color32::from_rgb(0x65, 0xA3, 0x0D),
    host_badge_text: Color32::from_rgb(0xBE, 0xF2, 0x64),
    danger_text: Color32::from_rgb(0xEF, 0x44, 0x44),
    danger_pill_bg: Color32::from_rgb(0x2B, 0x15, 0x1A),
    danger_pill_hover: Color32::from_rgb(0x3E, 0x1B, 0x22),
    danger_pill_text: Color32::from_rgb(0xFC, 0xA5, 0xA5),
    warn_text: Color32::from_rgb(0xF5, 0x9E, 0x0B),
    warn_bg: Color32::from_rgb(0x2B, 0x21, 0x10),
    warn_border: Color32::from_rgb(0x92, 0x5B, 0x09),
    bubble_own_bg: Color32::from_rgb(0x14, 0x2C, 0x42),
    bubble_own_border: Color32::from_rgba_premultiplied(16, 54, 72, 72),
    bubble_own_text: Color32::from_rgb(0xEC, 0xF1, 0xF7),
    bubble_own_ts: Color32::from_rgb(0x88, 0xAE, 0xCB),
    bubble_peer_bg: Color32::from_rgb(0x1D, 0x26, 0x34),
    bubble_peer_border: Color32::from_rgba_premultiplied(16, 18, 22, 18),
    bubble_peer_text: Color32::from_rgb(0xEC, 0xF1, 0xF7),
};

pub const MIDNIGHT_VIOLET: EkipTheme = EkipTheme {
    is_light: false,
    name: "Midnight Violet",
    bg_main: Color32::from_rgb(0x0D, 0x0C, 0x14),
    bg_sidebar: Color32::from_rgb(0x14, 0x12, 0x21),
    bg_surface: Color32::from_rgb(0x1B, 0x18, 0x2B),
    bg_surface_hover: Color32::from_rgb(0x23, 0x1F, 0x37),
    bg_modal: Color32::from_rgb(0x15, 0x13, 0x23),
    bg_input: Color32::from_rgb(0x19, 0x16, 0x29),
    border_subtle: Color32::from_rgba_premultiplied(18, 16, 22, 18),
    border_hover: Color32::from_rgb(0x3D, 0x35, 0x5C),
    window_border: Color32::from_rgba_premultiplied(18, 18, 18, 18),
    backdrop_dim: Color32::from_rgba_premultiplied(5, 6, 9, 155),
    text_primary: Color32::from_rgb(0xEE, 0xEC, 0xF5),
    text_secondary: Color32::from_rgb(0x9A, 0x95, 0xB2),
    text_muted: Color32::from_rgb(0x74, 0x6F, 0x8C),
    accent: Color32::from_rgb(0x8B, 0x5C, 0xF6),
    accent_hover: Color32::from_rgb(0x9D, 0x74, 0xF8),
    accent_active: Color32::from_rgb(0x7C, 0x3A, 0xED),
    accent_text: Color32::from_rgb(0xC4, 0xB5, 0xFD),
    accent_bg: Color32::from_rgb(0x23, 0x1A, 0x42),
    accent_voice: Color32::from_rgb(0x10, 0xB9, 0x81),
    live_pill_bg: Color32::from_rgb(0x13, 0x2A, 0x28),
    live_pill_border: Color32::from_rgba_premultiplied(4, 46, 32, 70),
    selection_bg: Color32::from_rgba_premultiplied(48, 32, 86, 100),
    on_accent_text: Color32::from_rgb(0xFA, 0xF9, 0xFF),
    host_badge_bg: Color32::from_rgb(0x1E, 0x28, 0x1B),
    host_badge_border: Color32::from_rgb(0x65, 0xA3, 0x0D),
    host_badge_text: Color32::from_rgb(0xBE, 0xF2, 0x64),
    danger_text: Color32::from_rgb(0xEF, 0x44, 0x44),
    danger_pill_bg: Color32::from_rgb(0x2B, 0x15, 0x1A),
    danger_pill_hover: Color32::from_rgb(0x3E, 0x1B, 0x22),
    danger_pill_text: Color32::from_rgb(0xFC, 0xA5, 0xA5),
    warn_text: Color32::from_rgb(0xF5, 0x9E, 0x0B),
    warn_bg: Color32::from_rgb(0x2B, 0x21, 0x10),
    warn_border: Color32::from_rgb(0x92, 0x5B, 0x09),
    bubble_own_bg: Color32::from_rgb(0x26, 0x1B, 0x47),
    bubble_own_border: Color32::from_rgba_premultiplied(42, 28, 76, 76),
    bubble_own_text: Color32::from_rgb(0xEE, 0xEC, 0xF5),
    bubble_own_ts: Color32::from_rgb(0xA8, 0x9A, 0xCD),
    bubble_peer_bg: Color32::from_rgb(0x1B, 0x18, 0x2B),
    bubble_peer_border: Color32::from_rgba_premultiplied(18, 16, 22, 18),
    bubble_peer_text: Color32::from_rgb(0xEE, 0xEC, 0xF5),
};

pub const PURE_BLACK: EkipTheme = EkipTheme {
    is_light: false,
    name: "Pure Black",
    bg_main: Color32::from_rgb(0x00, 0x00, 0x00),
    bg_sidebar: Color32::from_rgb(0x0A, 0x0A, 0x0A),
    bg_surface: Color32::from_rgb(0x12, 0x12, 0x12),
    bg_surface_hover: Color32::from_rgb(0x1B, 0x1B, 0x1D),
    bg_modal: Color32::from_rgb(0x0C, 0x0C, 0x0D),
    bg_input: Color32::from_rgb(0x11, 0x11, 0x13),
    border_subtle: Color32::from_rgb(0x22, 0x22, 0x22),
    border_hover: Color32::from_rgb(0x3A, 0x3A, 0x3E),
    window_border: Color32::from_rgb(0x26, 0x26, 0x28),
    backdrop_dim: Color32::from_rgba_premultiplied(0, 0, 0, 175),
    text_primary: Color32::from_rgb(0xF5, 0xF5, 0xF5),
    text_secondary: Color32::from_rgb(0xA3, 0xA3, 0xA3),
    text_muted: Color32::from_rgb(0x8A, 0x8A, 0x8A),
    accent: Color32::from_rgb(0xE5, 0xE5, 0xE5),
    accent_hover: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    accent_active: Color32::from_rgb(0xCC, 0xCC, 0xCC),
    accent_text: Color32::from_rgb(0xF5, 0xF5, 0xF5),
    accent_bg: Color32::from_rgb(0x1F, 0x1F, 0x22),
    accent_voice: Color32::from_rgb(0x22, 0xC5, 0x5E),
    live_pill_bg: Color32::from_rgb(0x0E, 0x1B, 0x12),
    live_pill_border: Color32::from_rgb(0x1F, 0x3E, 0x28),
    selection_bg: Color32::from_rgba_premultiplied(90, 90, 95, 95),
    on_accent_text: Color32::from_rgb(0x09, 0x09, 0x0B),
    host_badge_bg: Color32::from_rgb(0x1B, 0x1B, 0x1E),
    host_badge_border: Color32::from_rgb(0x45, 0x45, 0x4A),
    host_badge_text: Color32::from_rgb(0xE5, 0xE5, 0xE5),
    danger_text: Color32::from_rgb(0xF8, 0x71, 0x71),
    danger_pill_bg: Color32::from_rgb(0x26, 0x10, 0x12),
    danger_pill_hover: Color32::from_rgb(0x38, 0x14, 0x18),
    danger_pill_text: Color32::from_rgb(0xFC, 0xA5, 0xA5),
    warn_text: Color32::from_rgb(0xF5, 0x9E, 0x0B),
    warn_bg: Color32::from_rgb(0x21, 0x18, 0x09),
    warn_border: Color32::from_rgb(0x78, 0x4B, 0x0A),
    bubble_own_bg: Color32::from_rgb(0x1C, 0x1C, 0x1E),
    bubble_own_border: Color32::from_rgb(0x2E, 0x2E, 0x32),
    bubble_own_text: Color32::from_rgb(0xF5, 0xF5, 0xF5),
    bubble_own_ts: Color32::from_rgb(0x8E, 0x8E, 0x93),
    bubble_peer_bg: Color32::from_rgb(0x12, 0x12, 0x12),
    bubble_peer_border: Color32::from_rgb(0x22, 0x22, 0x22),
    bubble_peer_text: Color32::from_rgb(0xF5, 0xF5, 0xF5),
};

pub const DAYLIGHT: EkipTheme = EkipTheme {
    is_light: true,
    name: "Daylight",
    bg_main: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    bg_sidebar: Color32::from_rgb(0xF3, 0xF5, 0xF8),
    bg_surface: Color32::from_rgb(0xF8, 0xFA, 0xFC),
    bg_surface_hover: Color32::from_rgb(0xE8, 0xEE, 0xF5),
    bg_modal: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    bg_input: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    border_subtle: Color32::from_rgb(0xE2, 0xE8, 0xF0),
    border_hover: Color32::from_rgb(0xCB, 0xD5, 0xE1),
    window_border: Color32::from_rgb(0xCB, 0xD5, 0xE1),
    backdrop_dim: Color32::from_rgba_premultiplied(6, 9, 16, 95),
    text_primary: Color32::from_rgb(0x0F, 0x17, 0x2A),
    text_secondary: Color32::from_rgb(0x47, 0x55, 0x69),
    text_muted: Color32::from_rgb(0x64, 0x74, 0x8B),
    accent: Color32::from_rgb(0x25, 0x63, 0xEB),
    accent_hover: Color32::from_rgb(0x1D, 0x4E, 0xD8),
    accent_active: Color32::from_rgb(0x1E, 0x40, 0xAF),
    accent_text: Color32::from_rgb(0x1D, 0x4E, 0xD8),
    accent_bg: Color32::from_rgb(0xDB, 0xEA, 0xFE),
    accent_voice: Color32::from_rgb(0x05, 0x96, 0x69),
    live_pill_bg: Color32::from_rgb(0xEC, 0xFD, 0xF5),
    live_pill_border: Color32::from_rgb(0xA7, 0xF3, 0xD0),
    selection_bg: Color32::from_rgba_premultiplied(37, 99, 235, 55),
    on_accent_text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    host_badge_bg: Color32::from_rgb(0xEC, 0xFD, 0xF5),
    host_badge_border: Color32::from_rgb(0x6E, 0xE7, 0xB7),
    host_badge_text: Color32::from_rgb(0x04, 0x78, 0x57),
    danger_text: Color32::from_rgb(0xDC, 0x26, 0x26),
    danger_pill_bg: Color32::from_rgb(0xFE, 0xE2, 0xE2),
    danger_pill_hover: Color32::from_rgb(0xFE, 0xCA, 0xCA),
    danger_pill_text: Color32::from_rgb(0xB9, 0x1C, 0x1C),
    warn_text: Color32::from_rgb(0xB4, 0x53, 0x09),
    warn_bg: Color32::from_rgb(0xFE, 0xF3, 0xC7),
    warn_border: Color32::from_rgb(0xF5, 0x9E, 0x0B),
    bubble_own_bg: Color32::from_rgb(0x25, 0x63, 0xEB),
    bubble_own_border: Color32::from_rgb(0x1D, 0x4E, 0xD8),
    bubble_own_text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    bubble_own_ts: Color32::from_rgb(0xDB, 0xEA, 0xFE),
    bubble_peer_bg: Color32::from_rgb(0xF1, 0xF5, 0xF9),
    bubble_peer_border: Color32::from_rgb(0xE2, 0xE8, 0xF0),
    bubble_peer_text: Color32::from_rgb(0x0F, 0x17, 0x2A),
};

static ACTIVE_THEME_ID: AtomicU8 = AtomicU8::new(0);

pub fn theme_for_id(id: ThemeId) -> &'static EkipTheme {
    match id {
        ThemeId::NordicFrost => &NORDIC_FROST,
        ThemeId::MidnightViolet => &MIDNIGHT_VIOLET,
        ThemeId::PureBlack => &PURE_BLACK,
        ThemeId::Daylight => &DAYLIGHT,
    }
}

pub fn set_active_theme(id: ThemeId) {
    ACTIVE_THEME_ID.store(id.as_u8(), Ordering::Relaxed);
}

pub fn active_theme() -> &'static EkipTheme {
    theme_for_id(ThemeId::from_u8(ACTIVE_THEME_ID.load(Ordering::Relaxed)))
}

pub fn apply_theme(ctx: &egui::Context, t: &EkipTheme) {
    let mut visuals = if t.is_light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.dark_mode = !t.is_light;
    visuals.panel_fill = t.bg_main;
    visuals.window_fill = t.bg_modal;
    visuals.extreme_bg_color = t.bg_input;
    visuals.faint_bg_color = t.bg_sidebar;
    visuals.override_text_color = Some(t.text_primary);
    visuals.selection.bg_fill = t.selection_bg;
    visuals.selection.stroke = Stroke::new(1.0_f32, t.accent);

    visuals.widgets.noninteractive.bg_fill = t.bg_sidebar;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, t.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, t.text_secondary);
    visuals.widgets.noninteractive.rounding = Rounding::same(6.0);

    visuals.widgets.inactive.bg_fill = if t.is_light {
        t.border_subtle
    } else {
        t.bg_surface
    };
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, t.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, t.text_primary);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);

    visuals.widgets.hovered.bg_fill = t.bg_surface_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, t.border_hover);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, t.text_primary);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);

    visuals.widgets.active.bg_fill = t.bg_surface_hover;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, t.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, t.text_primary);
    visuals.widgets.active.rounding = Rounding::same(6.0);

    ctx.set_visuals(visuals);
}
