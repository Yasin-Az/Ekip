use std::time::Instant;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::config::BitratePreset;
use crate::net::events::{NetworkMetrics, PathKind, SessionState};
use crate::ui::icons::{
    draw_copy_icon, draw_disconnect_icon, draw_lock_icon, draw_shield_icon, draw_win_close_icon,
    draw_win_maximize_icon, draw_win_minimize_icon, render_brand_logo,
};
use crate::ui::theme::active_theme;

pub enum HeaderAction {
    None,
    CopyRoomCode(String),
    CopySafetyCode(String),
    LeaveRoom,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_header(
    ui: &mut egui::Ui,
    session: &SessionState,
    metrics: &NetworkMetrics,
    active_room_code: &str,
    safety_code: Option<&str>,
    room_locked: bool,
    is_local_host: bool,
    is_maximized: bool,
    bitrate: BitratePreset,
    copied_until: &mut Option<Instant>,
) -> HeaderAction {
    let t = active_theme();
    let mut action = HeaderAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, t.bg_sidebar);
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    ui.horizontal_centered(|ui| {
        ui.add_space(14.0);

        // Left: App logo + Title + Status Pill + Live Ping Pill + HOST badge
        render_brand_logo(ui, Vec2::splat(34.0));
        ui.add_space(10.0);

        ui.label(
            RichText::new("Ekip")
                .size(16.5)
                .strong()
                .color(t.text_primary),
        );
        ui.add_space(4.0);

        let (pill_text, pill_fg, pill_bg, pill_border) = match session {
            SessionState::Hosting { .. } | SessionState::Connected { .. } => (
                "VOICE LIVE",
                t.accent_voice,
                t.live_pill_bg,
                t.live_pill_border,
            ),
            SessionState::WaitingForApproval => (
                "WAITING FOR APPROVAL...",
                t.warn_text,
                t.warn_bg,
                t.warn_border,
            ),
            SessionState::WaitingForHost { .. } => (
                "WAITING FOR HOST...",
                t.warn_text,
                t.warn_bg,
                t.warn_border,
            ),
            SessionState::Connecting
            | SessionState::Authenticating
            | SessionState::Disconnected => (
                "CONNECTING...",
                t.accent_text,
                t.accent_bg,
                t.border_subtle,
            ),
        };

        render_compact_pill(ui, pill_text, pill_fg, pill_bg, pill_border, None);

        // Compact Live Telemetry Pill: colored dot + ping + mode
        let rtt_part = metrics
            .rtt_ms
            .map(|ms| format!("{ms}ms"))
            .unwrap_or_else(|| "--ms".to_string());
        let (dot_col, mode_lbl, tel_bg, tel_fg) = match metrics.path_kind {
            Some(PathKind::Direct) => (
                t.accent_voice,
                format!("{rtt_part} · Direct"),
                t.live_pill_bg,
                t.accent_voice,
            ),
            Some(PathKind::Relay) => (
                t.warn_text,
                format!("{rtt_part} · Relay"),
                t.warn_bg,
                t.warn_text,
            ),
            Some(PathKind::Connecting) => (
                t.accent,
                format!("{rtt_part} · Linking"),
                t.bg_surface,
                t.text_secondary,
            ),
            None => (
                t.text_secondary,
                format!("{rtt_part} · P2P"),
                t.bg_surface,
                t.text_secondary,
            ),
        };

        ui.add_space(6.0);
        let tel_resp = render_compact_pill(
            ui,
            &mode_lbl,
            tel_fg,
            tel_bg,
            t.border_subtle,
            Some(dot_col),
        );

        let kbps_label = match bitrate {
            BitratePreset::Balanced => "48 kbps",
            BitratePreset::High => "64 kbps",
            BitratePreset::Studio => "96 kbps",
        };
        let path_lbl = metrics.path_kind.map(|k| k.label()).unwrap_or("Local / Idle");
        tel_resp.on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(
                RichText::new(format!(
                    "Up: {:.1} KB/s   |   Down: {:.1} KB/s",
                    metrics.tx_kbps, metrics.rx_kbps
                ))
                .size(12.0)
                .color(t.text_primary),
            );
            ui.label(
                RichText::new(format!("Transport: iroh QUIC ({path_lbl})"))
                    .size(11.5)
                    .color(t.text_secondary),
            );
            ui.label(
                RichText::new(format!("Audio: 48kHz Opus ({kbps_label})"))
                    .size(11.5)
                    .color(t.text_secondary),
            );
            ui.label(
                RichText::new(format!(
                    "Voice: {} pkt/s   |   Loss: {:.1}%   |   CPU: {:.1}%",
                    metrics.voice_pkt_per_sec, metrics.est_loss_pct, metrics.process_cpu_pct
                ))
                .size(11.0)
                .color(t.text_secondary),
            );
        });

        if is_local_host {
            ui.add_space(6.0);
            render_compact_pill(
                ui,
                "HOST",
                t.host_badge_text,
                t.host_badge_bg,
                t.host_badge_border,
                None,
            );
        }

        if room_locked {
            ui.add_space(6.0);
            let lock_resp = render_icon_pill(
                ui,
                "LOCKED",
                t.danger_pill_text,
                t.danger_pill_bg,
                t.danger_text,
                false,
                |painter, rect, col| draw_lock_icon(painter, rect, true, col),
            );
            lock_resp.on_hover_text(
                "Room is locked by the host. New peers cannot join until unlocked.",
            );
        }

        if let Some(code) = safety_code {
            ui.add_space(6.0);
            let copied_id = egui::Id::new("ekip_safety_copied_until");
            let sc_copied_until: Option<Instant> = ui.ctx().memory(|m| m.data.get_temp(copied_id));
            let is_copied = sc_copied_until.is_some_and(|u| Instant::now() < u);
            let pill_label = if is_copied {
                "Verified ✓".to_string()
            } else {
                code.to_string()
            };
            let sc_resp = render_icon_pill(
                ui,
                &pill_label,
                if is_copied {
                    t.accent_voice
                } else {
                    t.text_secondary
                },
                if is_copied { t.live_pill_bg } else { t.bg_surface },
                if is_copied {
                    t.live_pill_border
                } else {
                    t.border_subtle
                },
                true,
                |painter, rect, col| draw_shield_icon(painter, rect, col),
            );
            let clicked = sc_resp.clicked();
            sc_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "Session Safety Code: {code}\n\nMatching this code with peers in the room confirms your voice, chat, and files are end-to-end encrypted without interception.\n\nClick to copy"
                ));
            if clicked {
                ui.ctx().memory_mut(|m| {
                    m.data.insert_temp(
                        copied_id,
                        Instant::now() + std::time::Duration::from_secs(2),
                    );
                });
                action = HeaderAction::CopySafetyCode(code.to_string());
            }
        }

        // Right side: EkipID pill, Leave Room, divider, Minimize / Maximize / Close window controls
        let is_maximized_eff =
            is_maximized || ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let mut drag_right_edge = rect.right();

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(10.0);

            // Window Close (×)
            let (close_rect, close_resp) =
                ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            if close_resp.hovered() {
                ui.painter().rect_filled(
                    close_rect,
                    Rounding::same(6.0),
                    t.danger_pill_hover,
                );
            }
            draw_win_close_icon(
                ui.painter(),
                close_rect.shrink(7.0),
                if close_resp.hovered() {
                    t.danger_pill_text
                } else {
                    t.text_secondary
                },
            );
            if close_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Close")
                .clicked()
            {
                action = HeaderAction::CloseWindow;
            }

            // Window Maximize / Restore (□)
            let (max_rect, max_resp) =
                ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            if max_resp.hovered() {
                ui.painter()
                    .rect_filled(max_rect, Rounding::same(6.0), t.bg_surface_hover);
            }
            draw_win_maximize_icon(
                ui.painter(),
                max_rect.shrink(7.0),
                is_maximized_eff,
                if max_resp.hovered() {
                    t.text_primary
                } else {
                    t.text_secondary
                },
            );
            if max_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if is_maximized_eff {
                    "Restore"
                } else {
                    "Maximize"
                })
                .clicked()
            {
                action = HeaderAction::ToggleMaximizeWindow;
            }

            // Window Minimize (—)
            let (min_rect, min_resp) =
                ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            if min_resp.hovered() {
                ui.painter()
                    .rect_filled(min_rect, Rounding::same(6.0), t.bg_surface_hover);
            }
            draw_win_minimize_icon(
                ui.painter(),
                min_rect.shrink(7.0),
                if min_resp.hovered() {
                    t.text_primary
                } else {
                    t.text_secondary
                },
            );
            if min_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Minimize")
                .clicked()
            {
                action = HeaderAction::MinimizeWindow;
            }

            // Subtle vertical divider separating room actions from window controls
            ui.add_space(4.0);
            let (div_rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 20.0), Sense::hover());
            ui.painter()
                .rect_filled(div_rect, Rounding::ZERO, t.border_subtle);
            ui.add_space(6.0);

            // Subtle translucent red Leave Room button (theme-audited for light & dark)
            let (leave_rect, leave_resp) =
                ui.allocate_exact_size(Vec2::new(112.0, 32.0), Sense::click());
            let leave_fill = if leave_resp.hovered() {
                t.danger_pill_hover
            } else {
                t.danger_pill_bg
            };
            let leave_fg = t.danger_pill_text;
            ui.painter()
                .rect_filled(leave_rect, Rounding::same(8.0), leave_fill);
            let icon_r = Rect::from_min_size(
                Pos2::new(leave_rect.left() + 11.0, leave_rect.center().y - 7.0),
                Vec2::splat(14.0),
            );
            draw_disconnect_icon(ui.painter(), icon_r, leave_fg);
            ui.painter().text(
                Pos2::new(leave_rect.left() + 31.0, leave_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Leave Room",
                egui::FontId::proportional(12.5),
                leave_fg,
            );
            if leave_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                action = HeaderAction::LeaveRoom;
            }

            ui.add_space(10.0);

            // Unified clickable EkipID pill: EkipID: ekip1:88cad... [Copy] -> Copied ✓
            let display_code = match session {
                SessionState::Hosting { room_code, .. } => room_code.as_str(),
                _ => {
                    if active_room_code.is_empty() {
                        "Initializing..."
                    } else {
                        active_room_code
                    }
                }
            };
            let short_code = truncate_middle(display_code, 18);
            let copied = copied_until.is_some_and(|until| Instant::now() < until);
            if copied {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
            let can_copy = !display_code.is_empty() && display_code != "Initializing...";

            let pill_w = if copied { 184.0 } else { 238.0 };
            let (id_rect, id_resp) = ui.allocate_exact_size(
                Vec2::new(pill_w, 32.0),
                if can_copy {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let id_fill = if copied {
                t.live_pill_bg
            } else if can_copy && id_resp.hovered() {
                t.bg_surface_hover
            } else {
                t.bg_surface
            };
            let id_border = if copied {
                t.live_pill_border
            } else {
                t.border_subtle
            };
            ui.painter().rect(
                id_rect,
                Rounding::same(8.0),
                id_fill,
                Stroke::new(1.0_f32, id_border),
            );

            if copied {
                ui.painter().text(
                    id_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Copied ✓",
                    egui::FontId::proportional(12.5),
                    t.accent_voice,
                );
            } else {
                let mut x = id_rect.left() + 12.0;
                let lbl_galley = ui.painter().layout_no_wrap(
                    "EkipID:".to_string(),
                    egui::FontId::proportional(11.5),
                    t.text_secondary,
                );
                let lbl_w = lbl_galley.size().x;
                ui.painter().galley(
                    Pos2::new(x, id_rect.center().y - lbl_galley.size().y * 0.5),
                    lbl_galley,
                    t.text_secondary,
                );
                x += lbl_w + 6.0;

                let code_galley = ui.painter().layout_no_wrap(
                    short_code,
                    egui::FontId::monospace(12.0),
                    t.text_primary,
                );
                ui.painter().galley(
                    Pos2::new(x, id_rect.center().y - code_galley.size().y * 0.5),
                    code_galley,
                    t.text_primary,
                );

                let copy_rect = Rect::from_center_size(
                    Pos2::new(id_rect.right() - 16.0, id_rect.center().y),
                    Vec2::splat(14.0),
                );
                let copy_col = if can_copy && id_resp.hovered() {
                    t.accent_text
                } else {
                    t.text_secondary
                };
                draw_copy_icon(ui.painter(), copy_rect, copy_col);
            }

            if can_copy {
                let resp = id_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Click to copy EkipID\n{display_code}"));
                if resp.clicked() {
                    *copied_until = Some(Instant::now() + std::time::Duration::from_secs(2));
                    action = HeaderAction::CopyRoomCode(display_code.to_string());
                }
            }
            drag_right_edge = id_rect.left() - 8.0;

            // Fill remaining gap in header with invisible drag & double-click surface
            let gap_w = (ui.available_width() - 8.0).max(0.0);
            if gap_w > 12.0 {
                let (drag_rect, drag_resp) = ui.allocate_exact_size(
                    Vec2::new(gap_w, rect.height() - 4.0),
                    Sense::click_and_drag(),
                );
                let _ = drag_right_edge;
                let _ = drag_rect;
                if drag_resp.double_clicked() {
                    action = HeaderAction::ToggleMaximizeWindow;
                } else if !is_maximized_eff
                    && drag_resp.drag_started_by(egui::PointerButton::Primary)
                {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
            }
        });
    });

    action
}

fn render_compact_pill(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Color32,
    dot_color: Option<Color32>,
) -> egui::Response {
    let galley = egui::WidgetText::from(RichText::new(text).size(11.0).strong().color(fg))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
    let pad_x = 9.0;
    let dot_space = if dot_color.is_some() { 12.0 } else { 0.0 };
    let pill_w = (pad_x * 2.0 + dot_space + galley.size().x).ceil();
    let pill_h = 22.0;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(pill_w, pill_h), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect(rect, Rounding::same(11.0), bg, Stroke::new(1.0_f32, border));
        let mut x = rect.left() + pad_x;
        if let Some(dc) = dot_color {
            ui.painter()
                .circle_filled(Pos2::new(x + 3.0, rect.center().y), 3.0, dc);
            x += dot_space;
        }
        ui.painter().galley(
            Pos2::new(x, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
    }
    resp
}

fn render_icon_pill(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Color32,
    clickable: bool,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let galley = egui::WidgetText::from(RichText::new(text).size(10.5).strong().color(fg))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
    let pad_x = 8.0;
    let icon_w = 11.0;
    let icon_gap = 5.0;
    let pill_w = (pad_x * 2.0 + icon_w + icon_gap + galley.size().x).ceil();
    let pill_h = 22.0;

    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(pill_w, pill_h), sense);
    if ui.is_rect_visible(rect) {
        let t = active_theme();
        let draw_bg = if clickable && resp.hovered() {
            t.bg_surface_hover
        } else {
            bg
        };
        let draw_fg = if clickable && resp.hovered() {
            t.text_primary
        } else {
            fg
        };
        ui.painter()
            .rect(rect, Rounding::same(11.0), draw_bg, Stroke::new(1.0_f32, border));
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + pad_x + icon_w * 0.5, rect.center().y),
            Vec2::splat(icon_w),
        );
        draw_icon(ui.painter(), icon_rect, draw_fg);
        ui.painter().galley(
            Pos2::new(
                rect.left() + pad_x + icon_w + icon_gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            draw_fg,
        );
    }
    resp
}

fn truncate_middle(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let prefix: String = s.chars().take(max_chars).collect();
    format!("{prefix}...")
}
