use std::time::Instant;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::net::events::{NetworkMetrics, PathKind, SessionState};
use crate::ui::icons::{
    draw_disconnect_icon, render_brand_logo, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_TEAL_BG,
    ACCENT_TEAL_TEXT, AMBER_WARN, BG_ELEVATED, BG_SIDEBAR, BORDER_SUBTLE, DANGER_PILL_BG,
    HOST_BADGE_BG, HOST_BADGE_BORDER, HOST_BADGE_TEXT, LIVE_PILL_BG, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub enum HeaderAction {
    None,
    CopyRoomCode(String),
    LeaveRoom,
}

pub fn render_top_header(
    ui: &mut egui::Ui,
    session: &SessionState,
    metrics: &NetworkMetrics,
    active_room_code: &str,
    is_local_host: bool,
    copied_until: &mut Option<Instant>,
) -> HeaderAction {
    let mut action = HeaderAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, BG_SIDEBAR);

    ui.horizontal_centered(|ui| {
        ui.add_space(14.0);

        // Left: App logo + Title + Status Pill + HOST badge + Telemetry sub-row
        render_brand_logo(ui, Vec2::splat(38.0));
        ui.add_space(10.0);

        ui.vertical(|ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("Ekip")
                        .size(16.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );

                // Status badge: VOICE LIVE vs CONNECTING... vs WAITING FOR HOST...
                let (pill_text, pill_fg, pill_bg, pill_border) = match session {
                    SessionState::Hosting { .. } | SessionState::Connected { .. } => (
                        "VOICE LIVE",
                        ACCENT_EMERALD,
                        LIVE_PILL_BG,
                        ACCENT_EMERALD,
                    ),
                    SessionState::WaitingForHost { attempt } => {
                        let _ = attempt;
                        (
                            "WAITING FOR HOST...",
                            AMBER_WARN,
                            Color32::from_rgb(0x2B, 0x20, 0x0C),
                            AMBER_WARN,
                        )
                    }
                    SessionState::Connecting | SessionState::Authenticating | SessionState::Disconnected => (
                        "CONNECTING...",
                        ACCENT_TEAL_TEXT,
                        ACCENT_TEAL_BG,
                        ACCENT_CYAN,
                    ),
                };

                egui::Frame::none()
                    .fill(pill_bg)
                    .stroke(Stroke::new(1.0_f32, pill_border))
                    .rounding(Rounding::same(5.0))
                    .inner_margin(egui::Margin::symmetric(7.0, 2.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(pill_text).size(10.5).strong().color(pill_fg));
                    });

                if is_local_host {
                    egui::Frame::none()
                        .fill(HOST_BADGE_BG)
                        .stroke(Stroke::new(1.0_f32, HOST_BADGE_BORDER))
                        .rounding(Rounding::same(5.0))
                        .inner_margin(egui::Margin::symmetric(7.0, 2.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("HOST")
                                    .size(10.5)
                                    .strong()
                                    .color(HOST_BADGE_TEXT),
                            );
                        });
                }
            });

            ui.add_space(2.0);
            let rtt_str = metrics
                .rtt_ms
                .map(|ms| format!("{ms} ms"))
                .unwrap_or_else(|| "-- ms".to_string());
            let transport_str = match metrics.path_kind {
                Some(PathKind::Direct) => "iroh QUIC (Direct)",
                Some(PathKind::Relay) => "iroh QUIC (Relay)",
                _ => "iroh QUIC",
            };
            let telemetry = format!(
                "RTT: {rtt_str}   |   Up {:.1} KB/s   |   Down {:.1} KB/s   |   {transport_str}   |   48kHz Opus",
                metrics.tx_kbps, metrics.rx_kbps
            );
            ui.label(RichText::new(telemetry).size(11.5).color(TEXT_SECONDARY))
                .on_hover_ui(|ui| {
                    let path_lbl = metrics.path_kind.map(|k| k.label()).unwrap_or("Local");
                    ui.label(format!(
                        "Path: {path_lbl} | Voice: {} pkt/s | Loss: {:.1}% | CPU: {:.1}%",
                        metrics.voice_pkt_per_sec, metrics.est_loss_pct, metrics.process_cpu_pct
                    ));
                });
        });

        // Right side: Red Leave Room button + Dark Room Code pill with Copy Room Code
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(14.0);

            // Red Leave Room button
            let (leave_rect, leave_resp) =
                ui.allocate_exact_size(Vec2::new(112.0, 34.0), Sense::click());
            let leave_fill = if leave_resp.hovered() {
                Color32::from_rgb(0x3B, 0x1B, 0x22)
            } else {
                DANGER_PILL_BG
            };
            ui.painter().rect(
                leave_rect,
                Rounding::same(8.0),
                leave_fill,
                Stroke::new(1.0_f32, Color32::from_rgb(0x7F, 0x1D, 0x1D)),
            );
            let icon_r = Rect::from_min_size(
                Pos2::new(leave_rect.left() + 10.0, leave_rect.center().y - 7.0),
                Vec2::splat(14.0),
            );
            draw_disconnect_icon(ui.painter(), icon_r, Color32::from_rgb(0xFC, 0xA5, 0xA5));
            ui.painter().text(
                Pos2::new(leave_rect.left() + 30.0, leave_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Leave Room",
                egui::FontId::proportional(12.5),
                Color32::from_rgb(0xFC, 0xA5, 0xA5),
            );
            if leave_resp.clicked() {
                action = HeaderAction::LeaveRoom;
            }

            ui.add_space(10.0);

            // Dark pill container: Room: ekip1:... + Copy Room Code button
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
            let can_copy = !display_code.is_empty() && display_code != "Initializing...";

            egui::Frame::none()
                .fill(BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .rounding(Rounding::same(9.0))
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let copy_label = if copied { "Copied!" } else { "Copy Room Code" };
                        let copy_btn = egui::Button::new(
                            RichText::new(copy_label)
                                .size(12.0)
                                .strong()
                                .color(if copied { ACCENT_EMERALD } else { TEXT_PRIMARY }),
                        )
                        .fill(if copied {
                            LIVE_PILL_BG
                        } else {
                            ACCENT_TEAL_BG
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if copied { ACCENT_EMERALD } else { ACCENT_CYAN },
                        ))
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::new(118.0, 26.0));

                        let resp = ui.add_enabled(can_copy, copy_btn);
                        if resp.on_hover_text(display_code).clicked() {
                            *copied_until =
                                Some(Instant::now() + std::time::Duration::from_secs(2));
                            action = HeaderAction::CopyRoomCode(display_code.to_string());
                        }

                        ui.label(
                            RichText::new(short_code)
                                .size(12.5)
                                .monospace()
                                .strong()
                                .color(TEXT_PRIMARY),
                        )
                        .on_hover_text(display_code);

                        ui.label(RichText::new("Room:").size(12.0).color(TEXT_SECONDARY));
                    });
                });
        });
    });

    action
}

fn truncate_middle(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let prefix: String = s.chars().take(max_chars).collect();
    format!("{prefix}...")
}
