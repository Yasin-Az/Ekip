use egui::{Color32, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2};

use crate::ui::theme::active_theme;

pub const APP_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub const DEVELOPER_URL: &str = "https://github.com/Yasin-Az";
pub const CROWN_GOLD: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);

/// Decodes the embedded rounded 256x256 PNG app icon into RGBA8 pixels.
pub fn decode_embedded_icon_rgba() -> (Vec<u8>, u32, u32) {
    let img = image::load_from_memory(EMBEDDED_ICON_PNG)
        .expect("decode embedded assets/icon.png")
        .to_rgba8();
    let w = img.width();
    let h = img.height();
    (img.into_raw(), w, h)
}

/// Generates the window titlebar & Windows taskbar icon from the embedded `assets/icon.png`.
pub fn generate_window_icon() -> egui::IconData {
    let (rgba, width, height) = decode_embedded_icon_rgba();
    egui::IconData {
        rgba,
        width,
        height,
    }
}

/// Returns a cached egui TextureHandle for the embedded app logo (`assets/icon.png`).
pub fn get_brand_logo_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let tex_id = egui::Id::new("ekip_embedded_brand_logo");
    if let Some(existing) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(tex_id)) {
        return existing;
    }
    let (rgba, w, h) = decode_embedded_icon_rgba();
    let color_img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    let tex = ctx.load_texture("ekip_brand_logo", color_img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(tex_id, tex.clone()));
    tex
}

/// Renders the embedded Ekip logo at `size` with clean rounded edges.
pub fn render_brand_logo(ui: &mut Ui, size: Vec2) {
    let tex = get_brand_logo_texture(ui.ctx());
    ui.add(
        egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
            .rounding(Rounding::same((size.x * 0.20).round())),
    );
}

pub const EMBEDDED_ICON_PNG: &[u8] = include_bytes!("../../../../assets/icon.png");

/// Live green audio wave icon (3 concentric right-facing arcs) for speaking members.
pub fn draw_audio_waves_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = Pos2::new(rect.left() + rect.width() * 0.25, rect.center().y);
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.11).max(1.4), color);
    for r_mult in [0.22_f32, 0.40, 0.58] {
        let r = w * r_mult;
        let steps = 8;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = (i as f32) / (steps as f32);
            let angle = -0.68 + t * 1.36; // -39 deg .. +39 deg
            pts.push(Pos2::new(c.x + r * angle.cos(), c.y + r * angle.sin()));
        }
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// Tiny gold crown silhouette for Host status line.
pub fn draw_crown_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let l = rect.left();
    let r = rect.right();
    let t = rect.top() + rect.height() * 0.15;
    let b = rect.bottom() - rect.height() * 0.12;
    let mid_x = rect.center().x;
    let mid_y = rect.top() + rect.height() * 0.52;
    let pts = vec![
        Pos2::new(l, b),
        Pos2::new(l, t + rect.height() * 0.15),
        Pos2::new(l + rect.width() * 0.27, mid_y),
        Pos2::new(mid_x, t),
        Pos2::new(r - rect.width() * 0.27, mid_y),
        Pos2::new(r, t + rect.height() * 0.15),
        Pos2::new(r, b),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Vector microphone icon. When `muted == true`, draws a bold diagonal slash (`\`).
pub fn draw_mic_icon(painter: &egui::Painter, rect: Rect, muted: bool, color: Color32) {
    let c = rect.center();
    let w = rect.width().min(rect.height());
    let stroke_w = (w * 0.105).max(1.5);
    let stroke = Stroke::new(stroke_w, color);

    let cap_w = w * 0.28;
    let cap_h = w * 0.44;
    let cap_rect = Rect::from_center_size(
        Pos2::new(c.x, c.y - w * 0.09),
        Vec2::new(cap_w, cap_h),
    );
    painter.rect(
        cap_rect,
        Rounding::same(cap_w * 0.5),
        color,
        Stroke::NONE,
    );

    let cradle_r = w * 0.26;
    let cradle_cy = c.y - w * 0.02;
    let steps = 10;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let angle = std::f32::consts::PI * t;
        pts.push(Pos2::new(
            c.x + cradle_r * angle.cos(),
            cradle_cy + cradle_r * angle.sin(),
        ));
    }
    painter.add(egui::Shape::line(pts, stroke));

    let stem_top = cradle_cy + cradle_r;
    let stem_bot = c.y + w * 0.36;
    painter.line_segment(
        [Pos2::new(c.x, stem_top), Pos2::new(c.x, stem_bot)],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(c.x - w * 0.18, stem_bot),
            Pos2::new(c.x + w * 0.18, stem_bot),
        ],
        stroke,
    );

    if muted {
        let pad = w * 0.16;
        let p1 = Pos2::new(rect.left() + pad, rect.top() + pad);
        let p2 = Pos2::new(rect.right() - pad, rect.bottom() - pad);
        painter.line_segment(
            [p1, p2],
            Stroke::new(stroke_w * 2.1, active_theme().bg_surface),
        );
        painter.line_segment([p1, p2], Stroke::new((stroke_w * 1.3).max(2.0), color));
    }
}

/// Vector headphone icon. When `deafened == true`, draws a bold diagonal slash (`\`).
pub fn draw_headphone_icon(painter: &egui::Painter, rect: Rect, deafened: bool, color: Color32) {
    let c = rect.center();
    let w = rect.width().min(rect.height());
    let stroke_w = (w * 0.11).max(1.5);
    let stroke = Stroke::new(stroke_w, color);

    let arc_r = w * 0.31;
    let arc_cy = c.y + w * 0.02;
    let steps = 14;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let angle = std::f32::consts::PI * (1.0 + t);
        pts.push(Pos2::new(
            c.x + arc_r * angle.cos(),
            arc_cy + arc_r * angle.sin(),
        ));
    }
    painter.add(egui::Shape::line(pts, stroke));

    let cup_w = w * 0.16;
    let cup_h = w * 0.30;
    let cup_y = c.y + w * 0.14;
    let left_cup = Rect::from_center_size(Pos2::new(c.x - arc_r, cup_y), Vec2::new(cup_w, cup_h));
    let right_cup = Rect::from_center_size(Pos2::new(c.x + arc_r, cup_y), Vec2::new(cup_w, cup_h));
    let rounding = Rounding::same(cup_w * 0.4);
    painter.rect_filled(left_cup, rounding, color);
    painter.rect_filled(right_cup, rounding, color);

    if deafened {
        let pad = w * 0.16;
        let p1 = Pos2::new(rect.left() + pad, rect.top() + pad);
        let p2 = Pos2::new(rect.right() - pad, rect.bottom() - pad);
        painter.line_segment(
            [p1, p2],
            Stroke::new(stroke_w * 2.1, active_theme().bg_surface),
        );
        painter.line_segment([p1, p2], Stroke::new((stroke_w * 1.3).max(2.0), color));
    }
}

pub fn draw_gear_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.11).max(1.4), color);
    let r = w * 0.24;
    painter.circle_stroke(c, r, stroke);
    for i in 0..8 {
        let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(angle.cos(), angle.sin());
        painter.line_segment([c + dir * (r * 1.15), c + dir * (r * 1.6)], stroke);
    }
}

/// Horizontal sliders icon matching the bottom-left Settings button in the mockup.
pub fn draw_sliders_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.10).max(1.4), color);
    let rows = [
        (0.24_f32, 0.36_f32),
        (0.50_f32, 0.68_f32),
        (0.76_f32, 0.44_f32),
    ];
    for (y_frac, knob_frac) in rows {
        let y = rect.top() + rect.height() * y_frac;
        let left = rect.left() + w * 0.14;
        let right = rect.right() - w * 0.14;
        let kx = left + (right - left) * knob_frac;
        painter.line_segment([Pos2::new(left, y), Pos2::new(right, y)], stroke);
        painter.circle_filled(Pos2::new(kx, y), (w * 0.11).max(2.0), color);
    }
}

pub fn draw_disconnect_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.11).max(1.5), color);
    let left = c.x - w * 0.28;
    let mid_x = c.x - w * 0.04;
    let top = c.y - w * 0.28;
    let bot = c.y + w * 0.28;
    painter.line_segment([Pos2::new(mid_x, top), Pos2::new(left, top)], stroke);
    painter.line_segment([Pos2::new(left, top), Pos2::new(left, bot)], stroke);
    painter.line_segment([Pos2::new(left, bot), Pos2::new(mid_x, bot)], stroke);

    let arrow_start = Pos2::new(c.x - w * 0.05, c.y);
    let arrow_tip = Pos2::new(c.x + w * 0.31, c.y);
    painter.line_segment([arrow_start, arrow_tip], stroke);
    painter.line_segment(
        [
            arrow_tip,
            Pos2::new(arrow_tip.x - w * 0.14, arrow_tip.y - w * 0.14),
        ],
        stroke,
    );
    painter.line_segment(
        [
            arrow_tip,
            Pos2::new(arrow_tip.x - w * 0.14, arrow_tip.y + w * 0.14),
        ],
        stroke,
    );
}

/// Interactive Mic toggle button with crisp rounded-square styling and red active background.
pub fn mic_toggle_button(ui: &mut Ui, muted: bool, size: Vec2) -> Response {
    let t = active_theme();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, border, icon_col) = if muted {
            (
                if resp.hovered() {
                    t.danger_pill_hover
                } else {
                    t.danger_pill_bg
                },
                Stroke::new(1.0_f32, t.danger_text),
                t.danger_text,
            )
        } else {
            (
                if resp.hovered() {
                    t.bg_surface_hover
                } else {
                    t.bg_surface
                },
                Stroke::new(1.0_f32, t.border_subtle),
                t.text_primary,
            )
        };
        ui.painter().rect(rect, Rounding::same(8.0), fill, border);
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(size.y * 0.56));
        draw_mic_icon(ui.painter(), icon_rect, muted, icon_col);
    }
    resp
}

/// Interactive Headphone toggle button with crisp rounded-square styling and amber active background.
pub fn headphone_toggle_button(ui: &mut Ui, deafened: bool, size: Vec2) -> Response {
    let t = active_theme();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, border, icon_col) = if deafened {
            (
                t.warn_bg,
                Stroke::new(1.0_f32, t.warn_border),
                t.warn_text,
            )
        } else {
            (
                if resp.hovered() {
                    t.bg_surface_hover
                } else {
                    t.bg_surface
                },
                Stroke::new(1.0_f32, t.border_subtle),
                t.text_primary,
            )
        };
        ui.painter().rect(rect, Rounding::same(8.0), fill, border);
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(size.y * 0.56));
        draw_headphone_icon(ui.painter(), icon_rect, deafened, icon_col);
    }
    resp
}

/// Crisp dual-sheet Copy icon for the header EkipID pill.
pub fn draw_copy_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let t = active_theme();
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.10).max(1.25), color);
    let back = Rect::from_min_max(
        Pos2::new(rect.left() + w * 0.12, rect.top() + w * 0.10),
        Pos2::new(rect.right() - w * 0.28, rect.bottom() - w * 0.30),
    );
    let front = Rect::from_min_max(
        Pos2::new(rect.left() + w * 0.30, rect.top() + w * 0.30),
        Pos2::new(rect.right() - w * 0.10, rect.bottom() - w * 0.10),
    );
    painter.rect_stroke(back, Rounding::same(2.0), stroke);
    painter.rect_filled(front, Rounding::same(2.0), t.bg_surface);
    painter.rect_stroke(front, Rounding::same(2.0), stroke);
}

pub fn draw_paperclip_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.11).max(1.5), color);
    // Angled paperclip capsule loop
    let pts = [
        Pos2::new(c.x - w * 0.08, c.y + w * 0.24),
        Pos2::new(c.x - w * 0.26, c.y + w * 0.06),
        Pos2::new(c.x + w * 0.08, c.y - w * 0.28),
        Pos2::new(c.x + w * 0.26, c.y - w * 0.10),
        Pos2::new(c.x - w * 0.05, c.y + w * 0.21),
        Pos2::new(c.x - w * 0.17, c.y + w * 0.09),
        Pos2::new(c.x + w * 0.09, c.y - w * 0.17),
    ];
    painter.add(egui::Shape::line(pts.to_vec(), stroke));
}

pub fn draw_file_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.09).max(1.4), color);
    let left = rect.center().x - w * 0.28;
    let right = rect.center().x + w * 0.28;
    let top = rect.center().y - w * 0.34;
    let bot = rect.center().y + w * 0.34;
    let fold = w * 0.18;
    let outline = vec![
        Pos2::new(left, top),
        Pos2::new(right - fold, top),
        Pos2::new(right, top + fold),
        Pos2::new(right, bot),
        Pos2::new(left, bot),
        Pos2::new(left, top),
    ];
    painter.add(egui::Shape::line(outline, stroke));
    painter.line_segment(
        [Pos2::new(right - fold, top), Pos2::new(right - fold, top + fold)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(right - fold, top + fold), Pos2::new(right, top + fold)],
        stroke,
    );
}

/// Minimal 12-14px monochrome GitHub silhouette icon for subtle footer attribution.
pub fn draw_github_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = (rect.width().min(rect.height()) * 0.44).max(3.0);
    // Outer ring
    painter.circle_stroke(c, r, Stroke::new(1.15_f32, color));
    // Cat-head inner silhouette + ears
    let head_r = r * 0.50;
    let hc = Pos2::new(c.x, c.y + r * 0.08);
    painter.circle_filled(hc, head_r, color);
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(hc.x - head_r * 0.85, hc.y - head_r * 0.2),
            Pos2::new(hc.x - head_r * 0.90, hc.y - head_r * 1.15),
            Pos2::new(hc.x - head_r * 0.15, hc.y - head_r * 0.65),
        ],
        color,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(hc.x + head_r * 0.85, hc.y - head_r * 0.2),
            Pos2::new(hc.x + head_r * 0.90, hc.y - head_r * 1.15),
            Pos2::new(hc.x + head_r * 0.15, hc.y - head_r * 0.65),
        ],
        color,
        Stroke::NONE,
    ));
    // Lower torso stem to ring edge
    let stem = Rect::from_min_max(
        Pos2::new(hc.x - head_r * 0.42, hc.y + head_r * 0.4),
        Pos2::new(hc.x + head_r * 0.42, c.y + r * 0.94),
    );
    painter.rect_filled(stem, Rounding::ZERO, color);
}

/// Minimal trash-can icon for deleting chat messages.
pub fn draw_trash_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new((w * 0.10).max(1.2), color);
    let c = rect.center();
    let lid_y = c.y - w * 0.24;
    // Top handle
    painter.line_segment(
        [
            Pos2::new(c.x - w * 0.12, lid_y - w * 0.10),
            Pos2::new(c.x + w * 0.12, lid_y - w * 0.10),
        ],
        stroke,
    );
    // Lid bar
    painter.line_segment(
        [
            Pos2::new(c.x - w * 0.34, lid_y),
            Pos2::new(c.x + w * 0.34, lid_y),
        ],
        stroke,
    );
    // Body trapezoid/box
    let body_top = lid_y + w * 0.08;
    let body_bot = c.y + w * 0.34;
    painter.add(egui::Shape::line(
        vec![
            Pos2::new(c.x - w * 0.24, body_top),
            Pos2::new(c.x - w * 0.20, body_bot),
            Pos2::new(c.x + w * 0.20, body_bot),
            Pos2::new(c.x + w * 0.24, body_top),
        ],
        stroke,
    ));
    // Inner vertical ribs
    painter.line_segment(
        [
            Pos2::new(c.x - w * 0.07, body_top + w * 0.06),
            Pos2::new(c.x - w * 0.06, body_bot - w * 0.06),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(c.x + w * 0.07, body_top + w * 0.06),
            Pos2::new(c.x + w * 0.06, body_bot - w * 0.06),
        ],
        stroke,
    );
}

/// Sleek custom window minimize (`—`) vector icon.
pub fn draw_win_minimize_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let half = (w * 0.42).max(4.0);
    painter.line_segment(
        [
            Pos2::new(c.x - half, c.y + 0.5),
            Pos2::new(c.x + half, c.y + 0.5),
        ],
        Stroke::new(1.25_f32, color),
    );
}

/// Sleek custom window maximize / restore (`□`) vector icon.
pub fn draw_win_maximize_icon(
    painter: &egui::Painter,
    rect: Rect,
    maximized: bool,
    color: Color32,
) {
    let w = rect.width().min(rect.height());
    let stroke = Stroke::new(1.2_f32, color);
    if maximized {
        let sz = (w * 0.62).max(6.0);
        let front = Rect::from_min_size(
            Pos2::new(rect.center().x - sz * 0.58, rect.center().y - sz * 0.42),
            Vec2::splat(sz),
        );
        let back_offset = Vec2::new(sz * 0.28, -sz * 0.28);
        painter.line_segment(
            [
                Pos2::new(front.left() + back_offset.x, front.top()),
                Pos2::new(front.left() + back_offset.x, front.top() + back_offset.y),
            ],
            stroke,
        );
        painter.line_segment(
            [
                Pos2::new(front.left() + back_offset.x, front.top() + back_offset.y),
                Pos2::new(front.right() + back_offset.x, front.top() + back_offset.y),
            ],
            stroke,
        );
        painter.line_segment(
            [
                Pos2::new(front.right() + back_offset.x, front.top() + back_offset.y),
                Pos2::new(front.right() + back_offset.x, front.bottom() + back_offset.y),
            ],
            stroke,
        );
        painter.line_segment(
            [
                Pos2::new(front.right(), front.bottom() + back_offset.y),
                Pos2::new(front.right() + back_offset.x, front.bottom() + back_offset.y),
            ],
            stroke,
        );
        painter.rect_stroke(front, Rounding::same(1.5), stroke);
    } else {
        let half = (w * 0.38).max(4.0);
        let sq = Rect::from_center_size(rect.center(), Vec2::splat(half * 2.0));
        painter.rect_stroke(sq, Rounding::same(1.5), stroke);
    }
}

/// Sleek custom window close (`×`) vector icon.
pub fn draw_win_close_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let d = (w * 0.36).max(3.5);
    let stroke = Stroke::new(1.3_f32, color);
    painter.line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
        stroke,
    );
}

/// Minimal two-person group silhouette for the sidebar Members header.
pub fn draw_users_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.2), color);

    // Primary user (left-center)
    let p_head = Pos2::new(c.x - w * 0.14, c.y - w * 0.17);
    painter.circle_stroke(p_head, w * 0.14, stroke);
    let mut arc1 = Vec::with_capacity(9);
    for i in 0..=8 {
        let a = std::f32::consts::PI + (i as f32 / 8.0) * std::f32::consts::PI;
        arc1.push(Pos2::new(
            p_head.x + a.cos() * (w * 0.27),
            c.y + w * 0.30 + a.sin() * (w * 0.22),
        ));
    }
    painter.add(egui::Shape::line(arc1, stroke));

    // Secondary user (right-behind)
    let s_head = Pos2::new(c.x + w * 0.20, c.y - w * 0.20);
    painter.circle_stroke(s_head, w * 0.11, stroke);
    let mut arc2 = Vec::with_capacity(6);
    for i in 2..=8 {
        let a = std::f32::consts::PI + (i as f32 / 8.0) * std::f32::consts::PI;
        arc2.push(Pos2::new(
            s_head.x + a.cos() * (w * 0.21),
            c.y + w * 0.27 + a.sin() * (w * 0.17),
        ));
    }
    painter.add(egui::Shape::line(arc2, stroke));
}

/// Compact chevron caret (right-pointing when collapsed, down-pointing when expanded).
pub fn draw_chevron_icon(painter: &egui::Painter, rect: Rect, expanded: bool, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let r = (w * 0.24).max(2.6);
    let stroke = Stroke::new((w * 0.12).max(1.3), color);
    let pts = if expanded {
        vec![
            Pos2::new(c.x - r, c.y - r * 0.45),
            Pos2::new(c.x, c.y + r * 0.55),
            Pos2::new(c.x + r, c.y - r * 0.45),
        ]
    } else {
        vec![
            Pos2::new(c.x - r * 0.45, c.y - r),
            Pos2::new(c.x + r * 0.55, c.y),
            Pos2::new(c.x - r * 0.45, c.y + r),
        ]
    };
    painter.add(egui::Shape::line(pts, stroke));
}

/// Compact speaker volume icon with optional mute slash.
pub fn draw_volume_icon(painter: &egui::Painter, rect: Rect, muted: bool, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.2), color);

    // Speaker cone polygon
    let cone = vec![
        Pos2::new(c.x - w * 0.34, c.y - w * 0.13),
        Pos2::new(c.x - w * 0.16, c.y - w * 0.13),
        Pos2::new(c.x + w * 0.04, c.y - w * 0.30),
        Pos2::new(c.x + w * 0.04, c.y + w * 0.30),
        Pos2::new(c.x - w * 0.16, c.y + w * 0.13),
        Pos2::new(c.x - w * 0.34, c.y + w * 0.13),
    ];
    painter.add(egui::Shape::closed_line(cone, stroke));

    if muted {
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.16, c.y - w * 0.16),
                Pos2::new(c.x + w * 0.36, c.y + w * 0.16),
            ],
            stroke,
        );
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.36, c.y - w * 0.16),
                Pos2::new(c.x + w * 0.16, c.y + w * 0.16),
            ],
            stroke,
        );
    } else {
        let mut wave = Vec::with_capacity(7);
        for i in 0..=6 {
            let a = -0.65 + (i as f32 / 6.0) * 1.3;
            wave.push(Pos2::new(
                c.x + w * 0.12 + a.cos() * (w * 0.19),
                c.y + a.sin() * (w * 0.24),
            ));
        }
        painter.add(egui::Shape::line(wave, stroke));
    }
}

/// Minimal vector key icon for the privacy-preserving "Copy Key" button.
pub fn draw_key_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.2), color);

    // Circular bow on the left
    let bow_r = w * 0.21;
    let bow_c = Pos2::new(c.x - w * 0.22, c.y);
    painter.circle_stroke(bow_c, bow_r, stroke);

    // Horizontal shaft extending right from the bow edge
    let shaft_start = Pos2::new(bow_c.x + bow_r, c.y);
    let shaft_end = Pos2::new(c.x + w * 0.42, c.y);
    painter.line_segment([shaft_start, shaft_end], stroke);

    // Two crisp downward key teeth
    let t1_x = c.x + w * 0.20;
    let t2_x = c.x + w * 0.36;
    painter.line_segment(
        [Pos2::new(t1_x, c.y), Pos2::new(t1_x, c.y + w * 0.19)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(t2_x, c.y), Pos2::new(t2_x, c.y + w * 0.24)],
        stroke,
    );
}

/// Minimal padlock icon for room lock toggle and security status pills.
pub fn draw_lock_icon(painter: &egui::Painter, rect: Rect, locked: bool, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.2), color);

    // Shackle
    let shackle_w = w * 0.40;
    let body_top = c.y - w * 0.04;
    let shackle_top = if locked {
        c.y - w * 0.36
    } else {
        c.y - w * 0.42
    };
    let left_x = c.x - shackle_w * 0.5;
    let right_x = c.x + shackle_w * 0.5;

    let mut shackle = vec![
        Pos2::new(left_x, body_top),
        Pos2::new(left_x, shackle_top + w * 0.10),
        Pos2::new(c.x - w * 0.10, shackle_top),
        Pos2::new(c.x + w * 0.10, shackle_top),
        Pos2::new(right_x, shackle_top + w * 0.10),
    ];
    if locked {
        shackle.push(Pos2::new(right_x, body_top));
    }
    painter.add(egui::Shape::line(shackle, stroke));

    // Lock body
    let body = Rect::from_min_max(
        Pos2::new(c.x - w * 0.32, body_top),
        Pos2::new(c.x + w * 0.32, c.y + w * 0.36),
    );
    painter.rect_stroke(body, Rounding::same((w * 0.10).max(1.5)), stroke);
    painter.circle_filled(Pos2::new(c.x, body.center().y), (w * 0.08).max(1.2), color);
}

/// Compact verification shield icon for the E2EE Safety Code pill.
pub fn draw_shield_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.2), color);

    let pts = vec![
        Pos2::new(c.x, c.y - w * 0.38),
        Pos2::new(c.x + w * 0.32, c.y - w * 0.25),
        Pos2::new(c.x + w * 0.29, c.y + w * 0.08),
        Pos2::new(c.x, c.y + w * 0.38),
        Pos2::new(c.x - w * 0.29, c.y + w * 0.08),
        Pos2::new(c.x - w * 0.32, c.y - w * 0.25),
    ];
    painter.add(egui::Shape::closed_line(pts, stroke));

    // Inner verification checkmark
    let check = vec![
        Pos2::new(c.x - w * 0.14, c.y + w * 0.01),
        Pos2::new(c.x - w * 0.03, c.y + w * 0.12),
        Pos2::new(c.x + w * 0.15, c.y - w * 0.10),
    ];
    painter.add(egui::Shape::line(check, stroke));
}

/// Minimal circular refresh/update arrow icon for the understated Login footer action.
pub fn draw_refresh_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let r = (w * 0.36).max(2.8);
    let stroke = Stroke::new((w * 0.11).max(1.15), color);

    let start_ang = -0.55_f32;
    let end_ang = 4.25_f32;
    let steps = 14usize;
    let mut arc = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start_ang + (i as f32 / steps as f32) * (end_ang - start_ang);
        arc.push(Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r));
    }
    painter.add(egui::Shape::line(arc, stroke));

    // Arrowhead at the top-right arc tip (`start_ang`)
    let tip = Pos2::new(c.x + start_ang.cos() * r, c.y + start_ang.sin() * r);
    let head = (w * 0.22).max(2.0);
    painter.line_segment([tip, Pos2::new(tip.x - head * 1.05, tip.y + head * 0.10)], stroke);
    painter.line_segment([tip, Pos2::new(tip.x + head * 0.10, tip.y - head * 1.05)], stroke);
}

/// Minimal crisp QR code icon for the top-right EkipID pill.
pub fn draw_qr_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let s = rect.width().min(rect.height());
    let orig = Pos2::new(rect.center().x - s * 0.5, rect.center().y - s * 0.5);
    let stroke = Stroke::new((s * 0.09).max(1.1), color);
    let box_sz = s * 0.36;

    // 3 corner finder squares (TL, TR, BL)
    for (ox, oy) in [(0.04, 0.04), (0.60, 0.04), (0.04, 0.60)] {
        let r = Rect::from_min_size(
            Pos2::new(orig.x + s * ox, orig.y + s * oy),
            Vec2::splat(box_sz),
        );
        painter.rect_stroke(r, Rounding::same(1.0), stroke);
        painter.rect_filled(r.shrink(box_sz * 0.30), Rounding::ZERO, color);
    }

    // Bottom-right data modules
    let mod_sz = (s * 0.14).max(1.6);
    for (ox, oy) in [(0.58, 0.58), (0.80, 0.58), (0.58, 0.80), (0.80, 0.80)] {
        let r = Rect::from_min_size(
            Pos2::new(orig.x + s * ox, orig.y + s * oy),
            Vec2::splat(mod_sz),
        );
        painter.rect_filled(r, Rounding::ZERO, color);
    }
}

/// Minimal user + check/clock approval icon for Host Require Approval pill.
pub fn draw_approval_icon(painter: &egui::Painter, rect: Rect, enabled: bool, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((w * 0.11).max(1.15), color);

    // Mini shield/circle outline
    let head = Pos2::new(c.x - w * 0.12, c.y - w * 0.14);
    painter.circle_stroke(head, w * 0.16, stroke);
    let shoulder = vec![
        Pos2::new(c.x - w * 0.34, c.y + w * 0.32),
        Pos2::new(c.x - w * 0.24, c.y + w * 0.10),
        Pos2::new(c.x + w * 0.02, c.y + w * 0.10),
    ];
    painter.add(egui::Shape::line(shoulder, stroke));

    if enabled {
        let chk = vec![
            Pos2::new(c.x + w * 0.06, c.y + w * 0.16),
            Pos2::new(c.x + w * 0.18, c.y + w * 0.28),
            Pos2::new(c.x + w * 0.38, c.y + w * 0.02),
        ];
        painter.add(egui::Shape::line(chk, stroke));
    } else {
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.10, c.y + w * 0.06),
                Pos2::new(c.x + w * 0.36, c.y + w * 0.32),
            ],
            stroke,
        );
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.36, c.y + w * 0.06),
                Pos2::new(c.x + w * 0.10, c.y + w * 0.32),
            ],
            stroke,
        );
    }
}

/// Crisp 4-point sparkle icon for the per-peer RX Enhance toggle.
pub fn draw_sparkle_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let outer = w * 0.44;
    let inner = w * 0.14;
    let pts = vec![
        Pos2::new(c.x, c.y - outer),
        Pos2::new(c.x + inner, c.y - inner),
        Pos2::new(c.x + outer, c.y),
        Pos2::new(c.x + inner, c.y + inner),
        Pos2::new(c.x, c.y + outer),
        Pos2::new(c.x - inner, c.y + inner),
        Pos2::new(c.x - outer, c.y),
        Pos2::new(c.x - inner, c.y - inner),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Minimal private whisper icon (speaker dot + tight directional arcs).
pub fn draw_whisper_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let c = rect.center();
    let origin = Pos2::new(c.x - w * 0.22, c.y);
    painter.circle_filled(origin, (w * 0.13).max(1.6), color);
    let stroke = Stroke::new((w * 0.11).max(1.2), color);
    for r_mult in [0.28_f32, 0.48] {
        let r = w * r_mult;
        let steps = 7;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = (i as f32) / (steps as f32);
            let angle = -0.62 + t * 1.24;
            pts.push(Pos2::new(
                origin.x + r * angle.cos(),
                origin.y + r * angle.sin(),
            ));
        }
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// Crisp vector checkmark icon (replaces Unicode `✓` which renders as `□` in missing font glyphs).
pub fn draw_check_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let w = rect.width();
    let h = rect.height();
    let stroke = Stroke::new((w.min(h) * 0.17).max(1.5), color);
    let pts = vec![
        Pos2::new(rect.left() + w * 0.16, rect.top() + h * 0.54),
        Pos2::new(rect.left() + w * 0.41, rect.top() + h * 0.78),
        Pos2::new(rect.left() + w * 0.86, rect.top() + h * 0.24),
    ];
    painter.add(egui::Shape::line(pts, stroke));
}
