use std::time::Instant;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::config::BitratePreset;
use crate::net::events::{NetworkMetrics, PathKind, SessionState};
use crate::ui::icons::{
    draw_copy_icon, draw_disconnect_icon, draw_win_close_icon, draw_win_maximize_icon,
    draw_win_minimize_icon, render_brand_logo, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_TEAL_BG,
    ACCENT_TEAL_TEXT, AMBER_WARN, BG_CARD_HOVER, BG_ELEVATED, BG_SIDEBAR, BORDER_SUBTLE,
    HOST_BADGE_BG, HOST_BADGE_BORDER, HOST_BADGE_TEXT, LIVE_PILL_BG, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

pub enum HeaderAction {
    None,
    CopyRoomCode(String),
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
    is_local_host: bool,
    bitrate: BitratePreset,
    copied_until: &mut Option<Instant>,
) -> HeaderAction {
    let mut action = HeaderAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, BG_SIDEBAR);
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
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
                .color(TEXT_PRIMARY),
        );
        ui.add_space(4.0);

        let (pill_text, pill_fg, pill_bg, pill_border) = match session {
            SessionState::Hosting { .. } | SessionState::Connected { .. } => (
                "VOICE LIVE",
                ACCENT_EMERALD,
                LIVE_PILL_BG,
                Color32::from_rgba_unmultiplied(16, 185, 129, 70),
            ),
            SessionState::WaitingForApproval => (
                "WAITING FOR APPROVAL...",
                AMBER_WARN,
                Color32::from_rgba_unmultiplied(245, 158, 11, 28),
                Color32::from_rgba_unmultiplied(245, 158, 11, 75),
            ),
            SessionState::WaitingForHost { .. } => (
                "WAITING FOR HOST...",
                AMBER_WARN,
                Color32::from_rgba_unmultiplied(245, 158, 11, 28),
                Color32::from_rgba_unmultiplied(245, 158, 11, 75),
            ),
            SessionState::Connecting
            | SessionState::Authenticating
            | SessionState::Disconnected => (
                "CONNECTING...",
                ACCENT_TEAL_TEXT,
                ACCENT_TEAL_BG,
                Color32::from_rgba_unmultiplied(20, 184, 166, 75),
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
                ACCENT_EMERALD,
                format!("{rtt_part} · Direct"),
                Color32::from_rgba_unmultiplied(16, 185, 129, 22),
                ACCENT_EMERALD,
            ),
            Some(PathKind::Relay) => (
                AMBER_WARN,
                format!("{rtt_part} · Relay"),
                Color32::from_rgba_unmultiplied(245, 158, 11, 24),
                AMBER_WARN,
            ),
            Some(PathKind::Connecting) => (
                ACCENT_CYAN,
                format!("{rtt_part} · Linking"),
                BG_ELEVATED,
                TEXT_SECONDARY,
            ),
            None => (
                TEXT_SECONDARY,
                format!("{rtt_part} · P2P"),
                BG_ELEVATED,
                TEXT_SECONDARY,
            ),
        };

        ui.add_space(6.0);
        let tel_resp = render_compact_pill(
            ui,
            &mode_lbl,
            tel_fg,
            tel_bg,
            BORDER_SUBTLE,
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
                .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(format!("Transport: iroh QUIC ({path_lbl})"))
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.label(
                RichText::new(format!("Audio: 48kHz Opus ({kbps_label})"))
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.label(
                RichText::new(format!(
                    "Voice: {} pkt/s   |   Loss: {:.1}%   |   CPU: {:.1}%",
                    metrics.voice_pkt_per_sec, metrics.est_loss_pct, metrics.process_cpu_pct
                ))
                .size(11.0)
                .color(TEXT_SECONDARY),
            );
        });

        if is_local_host {
            ui.add_space(6.0);
            render_compact_pill(
                ui,
                "HOST",
                HOST_BADGE_TEXT,
                HOST_BADGE_BG,
                HOST_BADGE_BORDER,
                None,
            );
        }

        // Right side: EkipID pill, Leave Room, divider, Minimize / Maximize / Close window controls
        let is_maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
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
                    Color32::from_rgba_unmultiplied(239, 68, 68, 56),
                );
            }
            draw_win_close_icon(
                ui.painter(),
                close_rect.shrink(7.0),
                if close_resp.hovered() {
                    Color32::from_rgb(0xFE, 0xCA, 0xCA)
                } else {
                    TEXT_SECONDARY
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
                    .rect_filled(max_rect, Rounding::same(6.0), BG_CARD_HOVER);
            }
            draw_win_maximize_icon(
                ui.painter(),
                max_rect.shrink(7.0),
                is_maximized,
                if max_resp.hovered() {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                },
            );
            if max_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if is_maximized { "Restore" } else { "Maximize" })
                .clicked()
            {
                action = HeaderAction::ToggleMaximizeWindow;
            }

            // Window Minimize (—)
            let (min_rect, min_resp) =
                ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            if min_resp.hovered() {
                ui.painter()
                    .rect_filled(min_rect, Rounding::same(6.0), BG_CARD_HOVER);
            }
            draw_win_minimize_icon(
                ui.painter(),
                min_rect.shrink(7.0),
                if min_resp.hovered() {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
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
                .rect_filled(div_rect, Rounding::ZERO, BORDER_SUBTLE);
            ui.add_space(6.0);

            // Subtle translucent red Leave Room button (no harsh red outline)
            let (leave_rect, leave_resp) =
                ui.allocate_exact_size(Vec2::new(112.0, 32.0), Sense::click());
            let leave_fill = if leave_resp.hovered() {
                Color32::from_rgba_unmultiplied(239, 68, 68, 62)
            } else {
                Color32::from_rgba_unmultiplied(239, 68, 68, 30)
            };
            let leave_fg = if leave_resp.hovered() {
                Color32::from_rgb(0xFE, 0xCA, 0xCA)
            } else {
                Color32::from_rgb(0xFC, 0xA5, 0xA5)
            };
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
                LIVE_PILL_BG
            } else if can_copy && id_resp.hovered() {
                BG_CARD_HOVER
            } else {
                BG_ELEVATED
            };
            let id_border = if copied {
                Color32::from_rgba_unmultiplied(16, 185, 129, 95)
            } else {
                BORDER_SUBTLE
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
                    ACCENT_EMERALD,
                );
            } else {
                let mut x = id_rect.left() + 12.0;
                let lbl_galley = ui.painter().layout_no_wrap(
                    "EkipID:".to_string(),
                    egui::FontId::proportional(11.5),
                    TEXT_SECONDARY,
                );
                let lbl_w = lbl_galley.size().x;
                ui.painter().galley(
                    Pos2::new(x, id_rect.center().y - lbl_galley.size().y * 0.5),
                    lbl_galley,
                    TEXT_SECONDARY,
                );
                x += lbl_w + 6.0;

                let code_galley = ui.painter().layout_no_wrap(
                    short_code,
                    egui::FontId::monospace(12.0),
                    TEXT_PRIMARY,
                );
                ui.painter().galley(
                    Pos2::new(x, id_rect.center().y - code_galley.size().y * 0.5),
                    code_galley,
                    TEXT_PRIMARY,
                );

                let copy_rect = Rect::from_center_size(
                    Pos2::new(id_rect.right() - 16.0, id_rect.center().y),
                    Vec2::splat(14.0),
                );
                let copy_col = if can_copy && id_resp.hovered() {
                    ACCENT_TEAL_TEXT
                } else {
                    TEXT_SECONDARY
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
                } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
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

fn truncate_middle(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let prefix: String = s.chars().take(max_chars).collect();
    format!("{prefix}...")
}
