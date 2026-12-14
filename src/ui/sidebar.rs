use std::collections::HashMap;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::config::{BitratePreset, PeerAudioPref};
use crate::net::events::PeerDisplay;
use crate::ui::bidi::format_display_text;
use crate::ui::icons::{
    draw_audio_waves_icon, draw_crown_icon, draw_headphone_icon, draw_mic_icon,
    draw_sliders_icon, headphone_toggle_button, mic_toggle_button, ACCENT_CYAN, ACCENT_EMERALD,
    ACCENT_TEAL_BG, ACCENT_TEAL_TEXT, AMBER_WARN, BG_CARD_HOVER, BG_ELEVATED, BG_MAIN, BG_SIDEBAR,
    BORDER_SUBTLE, CROWN_GOLD, DANGER_PILL_BG, DANGER_RED, TEXT_PRIMARY, TEXT_SECONDARY,
};

#[derive(Default)]
pub struct SidebarState {
    pub selected_peer_endpoint_id: Option<String>,
}

pub enum SidebarAction {
    None,
    ToggleMute,
    ToggleDeafen,
    OpenSettings,
    KickPeer(u16),
    UpdatePeerPref {
        endpoint_id: String,
        pref: PeerAudioPref,
    },
}

#[allow(clippy::too_many_arguments)]
pub fn render_sidebar(
    ui: &mut egui::Ui,
    sidebar: &mut SidebarState,
    local_peer_id: u16,
    local_username: &str,
    local_muted: bool,
    local_deafened: bool,
    local_speaking: bool,
    is_local_host: bool,
    bitrate: BitratePreset,
    peers: &[PeerDisplay],
    peer_prefs: &HashMap<String, PeerAudioPref>,
) -> SidebarAction {
    let mut action = SidebarAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, BG_SIDEBAR);

    let dock_h = 64.0;
    let list_h = (ui.available_height() - dock_h).max(80.0);

    // Top Member List Area
    ui.allocate_ui_with_layout(
        Vec2::new(rect.width(), list_h),
        Layout::top_down(Align::Min),
        |ui| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(
                    RichText::new(format!("MEMBERS — {}", peers.len()))
                        .size(11.0)
                        .strong()
                        .color(TEXT_SECONDARY),
                );
            });
            ui.add_space(8.0);

            egui::ScrollArea::vertical()
                .id_salt("member_list_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for peer in peers {
                        let is_local = peer.peer_id == local_peer_id;
                        let pref = peer_prefs
                            .get(&peer.endpoint_id)
                            .cloned()
                            .unwrap_or_default();
                        let (row_resp, kick_clicked) = render_member_card(
                            ui,
                            peer,
                            is_local,
                            is_local_host && !is_local && !peer.is_host,
                            pref.local_muted,
                            pref.volume_pct,
                        );
                        if kick_clicked {
                            action = SidebarAction::KickPeer(peer.peer_id);
                        } else if !is_local && (row_resp.clicked() || row_resp.secondary_clicked())
                        {
                            if sidebar.selected_peer_endpoint_id.as_deref()
                                == Some(peer.endpoint_id.as_str())
                            {
                                sidebar.selected_peer_endpoint_id = None;
                            } else {
                                sidebar.selected_peer_endpoint_id = Some(peer.endpoint_id.clone());
                            }
                        }

                        if !is_local
                            && sidebar.selected_peer_endpoint_id.as_deref()
                                == Some(peer.endpoint_id.as_str())
                        {
                            if let Some(new_pref) = render_peer_volume_card(ui, peer, &pref) {
                                action = SidebarAction::UpdatePeerPref {
                                    endpoint_id: peer.endpoint_id.clone(),
                                    pref: new_pref,
                                };
                            }
                        }
                    }
                    ui.add_space(6.0);
                });
        },
    );

    // Bottom-Left User Bar
    let dock_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - dock_h),
        Pos2::new(rect.right(), rect.bottom()),
    );
    ui.painter().line_segment(
        [dock_rect.left_top(), dock_rect.right_top()],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );

    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(dock_rect.shrink2(Vec2::new(12.0, 12.0))),
        |ui| {
            ui.horizontal_centered(|ui| {
                // Local avatar
                let (av_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let av_center = av_rect.center();
                ui.painter().circle(
                    av_center,
                    16.0,
                    ACCENT_TEAL_BG,
                    Stroke::new(
                        1.5_f32,
                        if local_speaking && !local_muted && !local_deafened {
                            ACCENT_EMERALD
                        } else {
                            ACCENT_CYAN
                        },
                    ),
                );
                let initial = local_username
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                ui.painter().text(
                    av_center,
                    egui::Align2::CENTER_CENTER,
                    initial,
                    egui::FontId::proportional(13.5),
                    ACCENT_TEAL_TEXT,
                );

                ui.add_space(6.0);

                // Username + live voice status
                let kbps = match bitrate {
                    BitratePreset::Balanced => "48kbps",
                    BitratePreset::High => "64kbps",
                    BitratePreset::Studio => "96kbps",
                };
                let (status_txt, status_col) = if local_deafened {
                    ("Deafened".to_string(), DANGER_RED)
                } else if local_muted {
                    ("Muted".to_string(), DANGER_RED)
                } else if local_speaking {
                    (format!("Speaking ({kbps})"), ACCENT_EMERALD)
                } else {
                    (format!("Ready ({kbps})"), TEXT_SECONDARY)
                };

                ui.vertical(|ui| {
                    ui.set_max_width(92.0);
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format_display_text(local_username))
                                .size(13.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                    ui.label(RichText::new(status_txt).size(11.0).color(status_col));
                });

                // Right-aligned Mute, Deafen, Settings icon buttons
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let (set_rect, set_resp) =
                        ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                    ui.painter().rect(
                        set_rect,
                        Rounding::same(8.0),
                        if set_resp.hovered() {
                            BG_CARD_HOVER
                        } else {
                            BG_ELEVATED
                        },
                        Stroke::new(1.0_f32, BORDER_SUBTLE),
                    );
                    draw_sliders_icon(
                        ui.painter(),
                        set_rect.shrink(8.0),
                        if set_resp.hovered() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        },
                    );
                    if set_resp.on_hover_text("Settings").clicked() {
                        action = SidebarAction::OpenSettings;
                    }

                    if headphone_toggle_button(ui, local_deafened, Vec2::splat(34.0))
                        .on_hover_text(if local_deafened { "Undeafen" } else { "Deafen" })
                        .clicked()
                    {
                        action = SidebarAction::ToggleDeafen;
                    }

                    if mic_toggle_button(ui, local_muted, Vec2::splat(34.0))
                        .on_hover_text(if local_muted { "Unmute" } else { "Mute" })
                        .clicked()
                    {
                        action = SidebarAction::ToggleMute;
                    }
                });
            });
        },
    );

    action
}

fn render_member_card(
    ui: &mut egui::Ui,
    peer: &PeerDisplay,
    is_local: bool,
    show_kick: bool,
    local_muted_by_me: bool,
    volume_pct: u16,
) -> (egui::Response, bool) {
    let card_w = ui.available_width() - 24.0;
    let is_actively_speaking = peer.speaking && !peer.muted && !peer.deafened;

    let mut resp_opt: Option<egui::Response> = None;
    let mut kick_clicked = false;

    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let (card_rect, card_resp) =
            ui.allocate_exact_size(Vec2::new(card_w, 56.0), Sense::click());

        // Interactive Kick button rect (placed left of status icon when Host views remote peer)
        let kick_rect = Rect::from_center_size(
            Pos2::new(card_rect.right() - 56.0, card_rect.center().y),
            Vec2::new(36.0, 22.0),
        );
        let kick_resp = if show_kick {
            Some(ui.interact(
                kick_rect,
                ui.id().with(("kick_peer", peer.peer_id)),
                Sense::click(),
            ))
        } else {
            None
        };

        if ui.is_rect_visible(card_rect) {
            let fill = if card_resp.hovered() && !is_local {
                BG_CARD_HOVER
            } else {
                BG_ELEVATED
            };
            let border_col = if is_actively_speaking {
                Color32::from_rgb(0x18, 0x5A, 0x45)
            } else {
                BORDER_SUBTLE
            };
            ui.painter().rect(
                card_rect,
                Rounding::same(10.0),
                fill,
                Stroke::new(1.0_f32, border_col),
            );

            // Avatar circle with glowing emerald ring when speaking
            let av_center = Pos2::new(card_rect.left() + 28.0, card_rect.center().y);
            let av_r = 16.0;
            let av_fill = if is_actively_speaking {
                Color32::from_rgb(0x13, 0x3A, 0x35)
            } else {
                Color32::from_rgb(0x28, 0x30, 0x40)
            };
            ui.painter().circle_filled(av_center, av_r, av_fill);
            if is_actively_speaking {
                ui.painter().circle_stroke(
                    av_center,
                    av_r + 3.5,
                    Stroke::new(1.5_f32, Color32::from_rgba_premultiplied(16, 185, 129, 70)),
                );
                ui.painter().circle_stroke(
                    av_center,
                    av_r + 1.5,
                    Stroke::new(2.0_f32, ACCENT_EMERALD),
                );
            }
            let initial = peer
                .username
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            ui.painter().text(
                av_center,
                egui::Align2::CENTER_CENTER,
                initial,
                egui::FontId::proportional(13.5),
                if is_actively_speaking {
                    ACCENT_TEAL_TEXT
                } else {
                    TEXT_PRIMARY
                },
            );

            // Right-side status icon (audio waves or red muted/deafened)
            let right_icon_rect = Rect::from_center_size(
                Pos2::new(card_rect.right() - 20.0, card_rect.center().y),
                Vec2::splat(18.0),
            );
            if peer.deafened {
                draw_headphone_icon(ui.painter(), right_icon_rect, true, DANGER_RED);
            } else if peer.muted || local_muted_by_me {
                draw_mic_icon(
                    ui.painter(),
                    right_icon_rect,
                    true,
                    if local_muted_by_me && !peer.muted {
                        AMBER_WARN
                    } else {
                        DANGER_RED
                    },
                );
            } else if is_actively_speaking {
                draw_audio_waves_icon(ui.painter(), right_icon_rect, ACCENT_EMERALD);
            }

            // Draw Kick button if Host
            if let Some(ref k_resp) = kick_resp {
                let k_fill = if k_resp.hovered() {
                    Color32::from_rgb(0x4B, 0x1B, 0x22)
                } else {
                    DANGER_PILL_BG
                };
                ui.painter().rect(
                    kick_rect,
                    Rounding::same(5.0),
                    k_fill,
                    Stroke::new(1.0_f32, Color32::from_rgb(0x7F, 0x1D, 0x1D)),
                );
                ui.painter().text(
                    kick_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Kick",
                    egui::FontId::proportional(10.5),
                    Color32::from_rgb(0xFC, 0xA5, 0xA5),
                );
                if k_resp.clicked() {
                    kick_clicked = true;
                }
            }

            // Center text: Name + subtext
            let text_left = card_rect.left() + 54.0;
            let text_right = if show_kick {
                card_rect.right() - 78.0
            } else {
                card_rect.right() - 38.0
            };
            let clip = Rect::from_min_max(
                Pos2::new(text_left, card_rect.top() + 6.0),
                Pos2::new(text_right, card_rect.bottom() - 6.0),
            );

            let clean_peer_name = format_display_text(&peer.username);
            let display_name = if is_local {
                format!("{clean_peer_name} (YOU)")
            } else if volume_pct != 100 && !local_muted_by_me {
                format!("{clean_peer_name} ({volume_pct}%)")
            } else {
                clean_peer_name
            };
            let name_galley = ui.painter().layout_no_wrap(
                display_name,
                egui::FontId::proportional(13.0),
                TEXT_PRIMARY,
            );
            ui.painter().with_clip_rect(clip).galley(
                Pos2::new(text_left, card_rect.top() + 11.0),
                name_galley,
                TEXT_PRIMARY,
            );

            // Subtext row
            let mut sub_x = text_left;
            let sub_y = card_rect.top() + 31.0;
            if peer.is_host {
                let crown_rect =
                    Rect::from_min_size(Pos2::new(sub_x, sub_y + 1.5), Vec2::new(11.0, 9.0));
                draw_crown_icon(ui.painter(), crown_rect, CROWN_GOLD);
                sub_x += 15.0;
            }

            let (sub_text, sub_col) = if is_actively_speaking {
                if peer.is_host {
                    ("Speaking · Host", ACCENT_EMERALD)
                } else {
                    ("Speaking", ACCENT_EMERALD)
                }
            } else if peer.deafened {
                if peer.is_host {
                    ("Deafened · Host", TEXT_SECONDARY)
                } else {
                    ("Deafened", TEXT_SECONDARY)
                }
            } else if peer.muted || local_muted_by_me {
                if local_muted_by_me && !peer.muted {
                    ("Muted locally", AMBER_WARN)
                } else if peer.is_host {
                    ("Muted · Host", TEXT_SECONDARY)
                } else {
                    ("Muted", TEXT_SECONDARY)
                }
            } else if peer.is_host {
                ("Ready · Host", TEXT_SECONDARY)
            } else {
                ("Ready", TEXT_SECONDARY)
            };

            let sub_galley = ui.painter().layout_no_wrap(
                sub_text.to_string(),
                egui::FontId::proportional(11.5),
                sub_col,
            );
            ui.painter().with_clip_rect(clip).galley(
                Pos2::new(sub_x, sub_y),
                sub_galley,
                sub_col,
            );
        }

        if let Some(k_resp) = kick_resp {
            let _ = k_resp.on_hover_text("Kick & ban peer from room");
        }
        resp_opt = Some(if is_local {
            card_resp
        } else {
            card_resp.on_hover_text("Click to adjust volume or local mute")
        });
    });

    (resp_opt.unwrap(), kick_clicked)
}

fn render_peer_volume_card(
    ui: &mut egui::Ui,
    peer: &PeerDisplay,
    pref: &PeerAudioPref,
) -> Option<PeerAudioPref> {
    let mut updated = pref.clone();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.add_space(12.0);
        egui::Frame::none()
            .fill(BG_MAIN)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(8.0))
            .inner_margin(egui::Margin::symmetric(10.0, 8.0))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 32.0).max(160.0));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} Volume", format_display_text(&peer.username)))
                            .size(11.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{}%", updated.volume_pct))
                                .size(11.5)
                                .color(ACCENT_CYAN),
                        );
                    });
                });
                let mut vol_f = updated.volume_pct as f32;
                if ui
                    .add(
                        egui::Slider::new(&mut vol_f, 0.0..=200.0)
                            .show_value(false)
                            .step_by(1.0),
                    )
                    .changed()
                {
                    updated.volume_pct = vol_f.round().clamp(0.0, 200.0) as u16;
                    changed = true;
                }
                if ui
                    .checkbox(&mut updated.local_muted, "Local Mute (only for me)")
                    .changed()
                {
                    changed = true;
                }
            });
    });

    changed.then_some(updated)
}

pub fn avatar_color(name: &str) -> Color32 {
    const PALETTE: [Color32; 8] = [
        Color32::from_rgb(0x14, 0xB8, 0xA6),
        Color32::from_rgb(0x10, 0xB9, 0x81),
        Color32::from_rgb(0x38, 0xBD, 0xF8),
        Color32::from_rgb(0xA7, 0x8B, 0xFA),
        Color32::from_rgb(0xF4, 0x72, 0xB6),
        Color32::from_rgb(0xFB, 0xBF, 0x24),
        Color32::from_rgb(0x60, 0xA5, 0xFA),
        Color32::from_rgb(0xFB, 0x92, 0x3C),
    ];
    let mut h: u32 = 2166136261;
    for b in name.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}
