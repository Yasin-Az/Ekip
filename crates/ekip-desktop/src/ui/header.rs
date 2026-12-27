use std::time::Instant;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::config_store::BitratePreset;
use ekip_core::net::events::{NetworkMetrics, PathKind, SessionState};
use crate::ui::icons::{
    draw_approval_icon, draw_check_icon, draw_copy_icon, draw_disconnect_icon, draw_key_icon,
    draw_lock_icon, draw_qr_icon, draw_win_close_icon, draw_win_maximize_icon,
    draw_win_minimize_icon, render_brand_logo,
};
use crate::ui::semibold_font;
use crate::ui::theme::active_theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QrModalMode {
    #[default]
    EkipIdOnly,
    IncludeRoomKey,
    RoomKeyOnly,
}

pub enum HeaderAction {
    None,
    CopyRoomCode(String),
    CopyRoomKey,
    ShowQrCode,
    ToggleRequireApproval(bool),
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
    has_active_room_key: bool,
    room_locked: bool,
    require_approval: bool,
    is_local_host: bool,
    is_maximized: bool,
    bitrate: BitratePreset,
    copied_until: &mut Option<Instant>,
    key_copied_until: &mut Option<Instant>,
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
                .font(semibold_font(ui.ctx(), 17.5))
                .color(t.text_primary),
        );

        match session {
            SessionState::Hosting { .. } | SessionState::Connected => {}
            other => {
                ui.add_space(6.0);
                let (pill_text, pill_fg, pill_bg, pill_border) = match other {
                    SessionState::WaitingForApproval => (
                        "WAITING FOR APPROVAL...",
                        t.warn_text,
                        t.warn_bg,
                        t.warn_border,
                    ),
                    SessionState::Migrating { .. } => (
                        "MIGRATING HOST...",
                        t.warn_text,
                        t.warn_bg,
                        t.warn_border,
                    ),
                    SessionState::WaitingForHost { .. } => (
                        "RECONNECTING...",
                        t.warn_text,
                        t.warn_bg,
                        t.warn_border,
                    ),
                    SessionState::ReconnectPaused { .. } => (
                        "DISCONNECTED",
                        t.danger_pill_text,
                        t.danger_pill_bg,
                        t.danger_text,
                    ),
                    SessionState::Connecting
                    | SessionState::Authenticating
                    | SessionState::Disconnected
                    | SessionState::Hosting { .. }
                    | SessionState::Connected => (
                        "CONNECTING...",
                        t.accent_text,
                        t.accent_bg,
                        t.border_subtle,
                    ),
                };
                render_compact_pill(ui, pill_text, pill_fg, pill_bg, pill_border, None);
            }
        }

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
            let app_lbl = if require_approval {
                "Approval: On"
            } else {
                "Approval: Off"
            };
            let app_resp = render_icon_pill(
                ui,
                app_lbl,
                if require_approval {
                    t.accent_text
                } else {
                    t.text_muted
                },
                if require_approval {
                    t.accent_bg
                } else {
                    t.bg_surface
                },
                if require_approval {
                    t.live_pill_border
                } else {
                    t.border_subtle
                },
                true,
                |painter, rect, col| draw_approval_icon(painter, rect, require_approval, col),
            );
            let app_clicked = app_resp.clicked();
            app_resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if require_approval {
                    "Require approval is ON — new peers must be accepted by the host before seeing keys, chat, or voice.\nClick to disable."
                } else {
                    "Require approval is OFF — peers with access join directly.\nClick to require host approval."
                });
            if app_clicked {
                action = HeaderAction::ToggleRequireApproval(!require_approval);
            }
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

            ui.add_space(8.0);

            // Privacy-preserving "Copy Key" pill (only in Room Key sessions; never renders key text)
            if has_active_room_key {
                let key_copied = key_copied_until.is_some_and(|until| Instant::now() < until);
                if key_copied {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                }
                let icon_only = rect.width() < 860.0 || ui.available_width() < 395.0;
                let btn_w = if icon_only { 32.0 } else { 94.0 };
                let (key_rect, key_resp) =
                    ui.allocate_exact_size(Vec2::new(btn_w, 32.0), Sense::click());
                let key_hov = key_resp.hovered();
                let key_fill = if key_copied {
                    t.live_pill_bg
                } else if key_hov {
                    t.bg_surface_hover
                } else {
                    t.bg_surface
                };
                let key_border = if key_copied {
                    t.live_pill_border
                } else {
                    t.border_subtle
                };
                let key_fg = if key_copied {
                    t.accent_voice
                } else if key_hov {
                    t.accent_text
                } else {
                    t.text_secondary
                };
                if ui.is_rect_visible(key_rect) {
                    ui.painter().rect(
                        key_rect,
                        Rounding::same(8.0),
                        key_fill,
                        Stroke::new(1.0_f32, key_border),
                    );
                    if icon_only {
                        let ic_rect = Rect::from_center_size(key_rect.center(), Vec2::splat(13.5));
                        if key_copied {
                            draw_check_icon(ui.painter(), ic_rect, key_fg);
                        } else {
                            draw_key_icon(ui.painter(), ic_rect, key_fg);
                        }
                    } else {
                        let label_txt = if key_copied { "Copied" } else { "Copy Key" };
                        let txt_galley = ui.painter().layout_no_wrap(
                            label_txt.to_string(),
                            semibold_font(ui.ctx(), 12.0),
                            key_fg,
                        );
                        let icon_w = 13.0_f32;
                        let gap = 5.5_f32;
                        let total_w = icon_w + gap + txt_galley.size().x;
                        let start_x = key_rect.center().x - total_w * 0.5;
                        let ic_rect = Rect::from_center_size(
                            Pos2::new(start_x + icon_w * 0.5, key_rect.center().y),
                            Vec2::splat(icon_w),
                        );
                        if key_copied {
                            draw_check_icon(ui.painter(), ic_rect, key_fg);
                        } else {
                            draw_key_icon(ui.painter(), ic_rect, key_fg);
                        }
                        ui.painter().galley(
                            Pos2::new(
                                start_x + icon_w + gap,
                                key_rect.center().y - txt_galley.size().y * 0.5,
                            ),
                            txt_galley,
                            key_fg,
                        );
                    }
                }
                let tooltip = if key_copied {
                    "256-bit Room Key copied to clipboard"
                } else {
                    "Copy 256-bit Room Key (hidden for privacy)"
                };
                if key_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    *key_copied_until = Some(Instant::now() + std::time::Duration::from_secs(2));
                    action = HeaderAction::CopyRoomKey;
                }
                ui.add_space(4.0);
                let (key_qr_rect, key_qr_resp) =
                    ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                let key_qr_hov = key_qr_resp.hovered();
                if ui.is_rect_visible(key_qr_rect) {
                    ui.painter().rect(
                        key_qr_rect,
                        Rounding::same(8.0),
                        if key_qr_hov { t.bg_surface_hover } else { t.bg_surface },
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                    let ic_r = Rect::from_center_size(key_qr_rect.center(), Vec2::splat(13.5));
                    draw_qr_icon(
                        ui.painter(),
                        ic_r,
                        if key_qr_hov { t.accent_text } else { t.text_secondary },
                    );
                }
                if key_qr_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Show QR Invite (with Room Key option)")
                    .clicked()
                {
                    action = HeaderAction::ShowQrCode;
                }
                ui.add_space(8.0);
            }

            // Unified clickable EkipID pill: EkipID: ekip1:88cad... [Copy] | [QR] -> Copied [check]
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
            let short_code = truncate_middle(display_code, 17);
            let copied = copied_until.is_some_and(|until| Instant::now() < until);
            if copied {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
            let can_copy = !display_code.is_empty() && display_code != "Initializing...";

            let pill_w = if copied { 184.0 } else if can_copy { 264.0 } else { 234.0 };
            let (id_rect, _) = ui.allocate_exact_size(Vec2::new(pill_w, 32.0), Sense::hover());

            let qr_btn_w = 30.0_f32;
            let (copy_zone_rect, qr_zone_rect) = if can_copy && !copied {
                (
                    Rect::from_min_max(id_rect.min, Pos2::new(id_rect.right() - qr_btn_w, id_rect.bottom())),
                    Some(Rect::from_min_max(
                        Pos2::new(id_rect.right() - qr_btn_w, id_rect.top()),
                        id_rect.max,
                    )),
                )
            } else {
                (id_rect, None)
            };

            let copy_resp = ui.interact(
                copy_zone_rect,
                ui.id().with("ekipid_copy_zone"),
                if can_copy { Sense::click() } else { Sense::hover() },
            );
            let qr_resp = qr_zone_rect.map(|r| {
                ui.interact(r, ui.id().with("ekipid_qr_zone"), Sense::click())
            });

            let copy_hov = can_copy && copy_resp.hovered();
            let qr_hov = qr_resp.as_ref().is_some_and(|r| r.hovered());

            let id_fill = if copied {
                t.live_pill_bg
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
            if !copied && copy_hov {
                ui.painter().rect_filled(
                    copy_zone_rect.shrink(1.0),
                    Rounding {
                        nw: 7.0,
                        sw: 7.0,
                        ne: 0.0,
                        se: 0.0,
                    },
                    t.bg_surface_hover,
                );
            }
            if let (Some(qr_r), true) = (qr_zone_rect, qr_hov) {
                ui.painter().rect_filled(
                    qr_r.shrink(1.0),
                    Rounding {
                        nw: 0.0,
                        sw: 0.0,
                        ne: 7.0,
                        se: 7.0,
                    },
                    t.bg_surface_hover,
                );
            }

            if copied {
                let txt_galley = ui.painter().layout_no_wrap(
                    "Copied".to_string(),
                    semibold_font(ui.ctx(), 12.5),
                    t.accent_voice,
                );
                let icon_w = 12.5_f32;
                let gap = 5.5_f32;
                let total_w = txt_galley.size().x + gap + icon_w;
                let start_x = id_rect.center().x - total_w * 0.5;
                let text_w = txt_galley.size().x;
                ui.painter().galley(
                    Pos2::new(start_x, id_rect.center().y - txt_galley.size().y * 0.5),
                    txt_galley,
                    t.accent_voice,
                );
                let chk_rect = Rect::from_center_size(
                    Pos2::new(start_x + text_w + gap + icon_w * 0.5, id_rect.center().y),
                    Vec2::splat(icon_w),
                );
                draw_check_icon(ui.painter(), chk_rect, t.accent_voice);
            } else {
                let mut x = id_rect.left() + 11.0;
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
                x += lbl_w + 5.0;

                let code_galley = ui.painter().layout_no_wrap(
                    short_code,
                    egui::FontId::monospace(11.8),
                    t.text_primary,
                );
                ui.painter().galley(
                    Pos2::new(x, id_rect.center().y - code_galley.size().y * 0.5),
                    code_galley,
                    t.text_primary,
                );

                let copy_rect = Rect::from_center_size(
                    Pos2::new(copy_zone_rect.right() - 14.0, id_rect.center().y),
                    Vec2::splat(13.5),
                );
                let copy_col = if copy_hov {
                    t.accent_text
                } else {
                    t.text_secondary
                };
                draw_copy_icon(ui.painter(), copy_rect, copy_col);

                if let Some(qr_r) = qr_zone_rect {
                    ui.painter().line_segment(
                        [
                            Pos2::new(qr_r.left(), id_rect.top() + 7.0),
                            Pos2::new(qr_r.left(), id_rect.bottom() - 7.0),
                        ],
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                    let qr_icon_rect = Rect::from_center_size(qr_r.center(), Vec2::splat(13.5));
                    let qr_col = if qr_hov {
                        t.accent_text
                    } else {
                        t.text_secondary
                    };
                    draw_qr_icon(ui.painter(), qr_icon_rect, qr_col);
                }
            }

            if can_copy {
                if copy_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Click to copy EkipID\n{display_code}"))
                    .clicked()
                {
                    *copied_until = Some(Instant::now() + std::time::Duration::from_secs(2));
                    action = HeaderAction::CopyRoomCode(display_code.to_string());
                }
                if let Some(qr_r) = qr_resp {
                    if qr_r
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Show EkipID QR code")
                        .clicked()
                    {
                        action = HeaderAction::ShowQrCode;
                    }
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

/// Renders an on-demand centered EkipID QR code modal with high-contrast black modules
/// on a pure-white quiet zone across all light and dark themes. Returns `false` when closed.
pub fn render_ekip_qr_modal(
    ctx: &egui::Context,
    room_code: &str,
    active_room_key: Option<&str>,
    mode: &mut QrModalMode,
    allow_outside_close: bool,
) -> bool {
    let t = active_theme();
    let mut keep_open = true;
    let screen = ctx.screen_rect();

    egui::Area::new(egui::Id::new("ekip_qr_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (_, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, Rounding::ZERO, t.backdrop_dim);
            if allow_outside_close && bg_resp.clicked() {
                keep_open = false;
            }
        });

    if allow_outside_close && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        keep_open = false;
    }

    if active_room_key.is_none() {
        *mode = QrModalMode::EkipIdOnly;
    }
    let qr_payload = match (*mode, active_room_key) {
        (QrModalMode::IncludeRoomKey, Some(key)) => {
            ekip_core::protocol::room_code::format_invite_qr(room_code, Some(key))
        }
        (QrModalMode::RoomKeyOnly, Some(key)) => key.to_string(),
        _ => ekip_core::protocol::room_code::format_invite_qr(room_code, None),
    };
    let qr_res = ekip_core::qr::QrMatrix::encode_m(qr_payload.as_bytes());
    let inner_w = 290.0_f32;

    egui::Window::new("EkipID QR Code")
        .id(egui::Id::new("ekip_qr_modal"))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .fixed_size(Vec2::new(inner_w, 0.0))
        .max_width(inner_w)
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(t.bg_modal)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::symmetric(18.0, 16.0)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new("Scan EkipID")
                            .size(15.5)
                            .strong()
                            .color(t.text_primary),
                    );
                    ui.label(
                        RichText::new("Scan with another device to share this room code")
                            .size(11.0)
                            .color(t.text_muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close_btn = egui::Button::new(
                        RichText::new("×").size(16.0).color(t.text_secondary),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .rounding(Rounding::same(6.0))
                    .min_size(Vec2::splat(26.0));
                    if ui
                        .add(close_btn)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Close (Esc)")
                        .clicked()
                    {
                        keep_open = false;
                    }
                });
            });

            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                match qr_res {
                    Ok(code) => {
                        let modules = code.width();
                        let quiet = 4usize;
                        let total_mods = modules + quiet * 2;
                        let box_size = 228.0_f32;
                        let mod_px = (box_size / total_mods as f32).floor().max(2.0);
                        let exact_box = mod_px * total_mods as f32;

                        // Pure white square + generous quiet zone so cameras scan cleanly even in Pure Black theme
                        let (qr_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(exact_box), Sense::hover());
                        ui.painter()
                            .rect_filled(qr_rect, Rounding::same(8.0), Color32::WHITE);

                        for y in 0..modules {
                            for x in 0..modules {
                                if code.is_dark(x, y) {
                                    let mx = qr_rect.left() + (x + quiet) as f32 * mod_px;
                                    let my = qr_rect.top() + (y + quiet) as f32 * mod_px;
                                    ui.painter().rect_filled(
                                        Rect::from_min_size(Pos2::new(mx, my), Vec2::splat(mod_px)),
                                        Rounding::ZERO,
                                        Color32::BLACK,
                                    );
                                }
                            }
                        }
                        #[cfg(test)]
                        ui.memory_mut(|m| {
                            m.data.insert_temp(egui::Id::new("test_qr_modal_rect"), qr_rect);
                        });
                    }
                    Err(err) => {
                        ui.label(
                            RichText::new(format!("Unable to generate QR code: {err}"))
                                .size(12.0)
                                .color(t.danger_text),
                        );
                    }
                }
            });

            ui.add_space(10.0);
            let short_disp = if *mode == QrModalMode::RoomKeyOnly {
                "256-bit Room Key (hidden)".to_string()
            } else {
                truncate_middle(room_code, 34)
            };
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(short_disp)
                        .size(11.0)
                        .monospace()
                        .color(t.text_secondary),
                );
            });
            if active_room_key.is_some() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(mode, QrModalMode::EkipIdOnly, "EkipID Only");
                    ui.selectable_value(mode, QrModalMode::IncludeRoomKey, "ID + Key");
                    ui.selectable_value(mode, QrModalMode::RoomKeyOnly, "Key Only");
                });
                if *mode != QrModalMode::EkipIdOnly {
                    ui.label(
                        RichText::new("Private / in-person scan only — do not stream.")
                            .size(10.5)
                            .color(t.warn_text),
                    );
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let copy_id = egui::Id::new("ekip_qr_copied_until");
                let is_copied = ui
                    .ctx()
                    .memory(|m| m.data.get_temp::<Instant>(copy_id))
                    .is_some_and(|u| Instant::now() < u);
                let (btn_rect, btn_resp) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 32.0), Sense::click());
                if ui.is_rect_visible(btn_rect) {
                    let fill = if is_copied {
                        t.accent_voice
                    } else if btn_resp.hovered() {
                        t.accent_hover
                    } else {
                        t.accent
                    };
                    ui.painter()
                        .rect_filled(btn_rect, Rounding::same(7.0), fill);
                    let lbl = if is_copied {
                        "Copied"
                    } else if *mode == QrModalMode::RoomKeyOnly {
                        "Copy Key"
                    } else {
                        "Copy EkipID"
                    };
                    let g = ui.painter().layout_no_wrap(
                        lbl.to_string(),
                        semibold_font(ui.ctx(), 12.5),
                        t.on_accent_text,
                    );
                    if is_copied {
                        let icon_w = 12.5_f32;
                        let gap = 5.5_f32;
                        let total_w = g.size().x + gap + icon_w;
                        let start_x = btn_rect.center().x - total_w * 0.5;
                        let tw = g.size().x;
                        ui.painter().galley(
                            Pos2::new(start_x, btn_rect.center().y - g.size().y * 0.5),
                            g,
                            t.on_accent_text,
                        );
                        let chk_rect = Rect::from_center_size(
                            Pos2::new(start_x + tw + gap + icon_w * 0.5, btn_rect.center().y),
                            Vec2::splat(icon_w),
                        );
                        draw_check_icon(ui.painter(), chk_rect, t.on_accent_text);
                    } else {
                        ui.painter().galley(
                            Pos2::new(
                                btn_rect.center().x - g.size().x * 0.5,
                                btn_rect.center().y - g.size().y * 0.5,
                            ),
                            g,
                            t.on_accent_text,
                        );
                    }
                }
                if btn_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    let to_copy = match (*mode, active_room_key) {
                        (QrModalMode::RoomKeyOnly, Some(key)) => key,
                        _ => room_code,
                    };
                    ui.ctx().copy_text(to_copy.to_string());
                    ui.ctx().memory_mut(|m| {
                        m.data.insert_temp(
                            copy_id,
                            Instant::now() + std::time::Duration::from_secs(2),
                        );
                    });
                }
            });
        });

    keep_open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::ThemeId;
    use crate::ui::theme::{apply_theme, set_active_theme, theme_for_id};

    #[test]
    fn qr_modal_renders_across_all_themes_for_ekipid() {
        for theme in ThemeId::ALL {
            set_active_theme(theme);
            let ctx = egui::Context::default();
            apply_theme(&ctx, theme_for_id(theme));
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                let open = render_ekip_qr_modal(
                    ctx,
                    "ekip1:abcdef1234567890abcdef1234567890abcdef1234567890abcdef",
                    None,
                    &mut QrModalMode::EkipIdOnly,
                    true,
                );
                assert!(open);
            });
            let r = ctx
                .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_qr_modal_rect")))
                .expect("QR code box rendered");
            assert!(r.width() >= 180.0 && (r.width() - r.height()).abs() < 1.0);
        }
    }

    #[test]
    fn qr_modal_stays_open_across_frames_and_closes_on_backdrop_or_escape() {
        let ctx = egui::Context::default();
        set_active_theme(ThemeId::NordicFrost);
        apply_theme(&ctx, theme_for_id(ThemeId::NordicFrost));

        // 1. Same-frame click guard: even if backdrop click happens while opening, stays open
        let raw_open = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw_open.clone(), |ctx| {
            let open = render_ekip_qr_modal(ctx, "ekip1:1234567890", None, &mut QrModalMode::EkipIdOnly, false);
            assert!(open, "QR modal must remain open on opening frame");
        });

        // 2. Subsequent idle frames keep modal open
        for _ in 0..3 {
            let _ = ctx.run(raw_open.clone(), |ctx| {
                let open = render_ekip_qr_modal(ctx, "ekip1:1234567890", None, &mut QrModalMode::EkipIdOnly, true);
                assert!(open, "QR modal must stay open while user views or scans it");
            });
        }

        // 3. Subsequent frame with backdrop click closes modal
        let click_pos = Pos2::new(20.0, 20.0);
        let raw_press = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
            events: vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(raw_press, |ctx| {
            assert!(render_ekip_qr_modal(ctx, "ekip1:1234567890", None, &mut QrModalMode::EkipIdOnly, true));
        });
        let raw_release = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
            events: vec![egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut closed_by_backdrop = false;
        let _ = ctx.run(raw_release, |ctx| {
            if !render_ekip_qr_modal(ctx, "ekip1:1234567890", None, &mut QrModalMode::EkipIdOnly, true) {
                closed_by_backdrop = true;
            }
        });
        assert!(closed_by_backdrop, "Backdrop click should close QR modal");

        // 4. Subsequent Escape key closes modal
        let raw_esc = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut closed_by_esc = false;
        let _ = ctx.run(raw_esc, |ctx| {
            if !render_ekip_qr_modal(ctx, "ekip1:1234567890", None, &mut QrModalMode::EkipIdOnly, true) {
                closed_by_esc = true;
            }
        });
        assert!(closed_by_esc, "Escape key should close QR modal");
    }

    #[test]
    fn header_renders_copy_key_button_on_wide_and_narrow_without_exposing_key() {
        let ctx = egui::Context::default();
        crate::ui::configure_fonts(&ctx);
        let session = SessionState::Hosting {
            room_code: "ekip1:abcdef1234567890".into(),
        };
        let metrics = NetworkMetrics::default();
        for width in [1150.0_f32, 760.0_f32] {
            for has_key in [false, true] {
                let mut copied_until = None;
                let mut key_copied_until = None;
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 740.0))),
                    ..Default::default()
                };
                let _ = ctx.run(raw, |ctx| {
                    egui::TopBottomPanel::top("test_header")
                        .exact_height(60.0)
                        .show(ctx, |ui| {
                            let act = render_top_header(
                                ui,
                                &session,
                                &metrics,
                                "ekip1:abcdef1234567890",
                                has_key,
                                false,
                                true,
                                true,
                                false,
                                BitratePreset::High,
                                &mut copied_until,
                                &mut key_copied_until,
                            );
                            assert!(matches!(act, HeaderAction::None));
                        });
                });
            }
        }
    }
}
