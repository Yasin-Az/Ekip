use std::collections::HashMap;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use crate::config::{BitratePreset, PeerAudioPref};
use crate::net::events::PeerDisplay;
use crate::ui::bidi::format_display_text;
use crate::ui::icons::{
    draw_audio_waves_icon, draw_crown_icon, draw_headphone_icon, draw_mic_icon,
    draw_sliders_icon, headphone_toggle_button, mic_toggle_button, CROWN_GOLD,
};
use crate::ui::theme::active_theme;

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
    _bitrate: BitratePreset,
    peers: &[PeerDisplay],
    peer_prefs: &HashMap<String, PeerAudioPref>,
) -> SidebarAction {
    let t = active_theme();
    let mut action = SidebarAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, t.bg_sidebar);
    ui.painter().line_segment(
        [
            Pos2::new(rect.right(), rect.top()),
            Pos2::new(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    let dock_h = 62.0;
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
                        .color(t.text_secondary),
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
                        let expanded = !is_local
                            && sidebar.selected_peer_endpoint_id.as_deref()
                                == Some(peer.endpoint_id.as_str());

                        let (toggle_expand, kick_clicked, updated_pref) = render_member_card(
                            ui,
                            peer,
                            is_local,
                            is_local_host && !is_local && !peer.is_host,
                            &pref,
                            expanded,
                        );
                        if kick_clicked {
                            action = SidebarAction::KickPeer(peer.peer_id);
                        } else if let Some(new_pref) = updated_pref {
                            action = SidebarAction::UpdatePeerPref {
                                endpoint_id: peer.endpoint_id.clone(),
                                pref: new_pref,
                            };
                        } else if toggle_expand && !is_local {
                            if expanded {
                                sidebar.selected_peer_endpoint_id = None;
                            } else {
                                sidebar.selected_peer_endpoint_id = Some(peer.endpoint_id.clone());
                            }
                        }
                    }
                    ui.add_space(6.0);
                });
        },
    );

    // Bottom-Left User Dock
    let dock_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - dock_h),
        Pos2::new(rect.right(), rect.bottom()),
    );
    ui.painter().line_segment(
        [dock_rect.left_top(), dock_rect.right_top()],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(dock_rect.shrink2(Vec2::new(12.0, 12.0))),
        |ui| {
            ui.horizontal_centered(|ui| {
                // Local avatar
                let (av_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let av_center = av_rect.center();
                let ring_col = if local_speaking && !local_muted && !local_deafened {
                    t.accent_voice
                } else {
                    t.border_subtle
                };
                ui.painter().circle(
                    av_center,
                    16.0,
                    t.accent_bg,
                    Stroke::new(1.6_f32, ring_col),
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
                    t.accent_text,
                );

                ui.add_space(6.0);

                // Username + clean status (no bitrate suffix)
                let (status_txt, status_col) = if local_deafened {
                    ("Deafened", t.warn_text)
                } else if local_muted {
                    ("Muted", t.danger_text)
                } else if local_speaking {
                    ("Speaking", t.accent_voice)
                } else {
                    ("Online", t.text_secondary)
                };

                let text_w = (ui.available_width() - 116.0).clamp(44.0, 130.0);
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.set_max_width(text_w);
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format_display_text(local_username))
                                .size(13.0)
                                .strong()
                                .color(t.text_primary),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(RichText::new(status_txt).size(11.0).color(status_col))
                            .truncate(),
                    );
                });

                // Right-aligned crisp rounded-square Mute, Deafen, Settings icon buttons
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let (set_rect, set_resp) =
                        ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                    ui.painter().rect(
                        set_rect,
                        Rounding::same(8.0),
                        if set_resp.hovered() {
                            t.bg_surface_hover
                        } else {
                            t.bg_surface
                        },
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                    draw_sliders_icon(
                        ui.painter(),
                        set_rect.shrink(7.5),
                        if set_resp.hovered() {
                            t.text_primary
                        } else {
                            t.text_secondary
                        },
                    );
                    if set_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Settings")
                        .clicked()
                    {
                        action = SidebarAction::OpenSettings;
                    }

                    if headphone_toggle_button(ui, local_deafened, Vec2::splat(32.0))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if local_deafened { "Undeafen" } else { "Deafen" })
                        .clicked()
                    {
                        action = SidebarAction::ToggleDeafen;
                    }

                    if mic_toggle_button(ui, local_muted, Vec2::splat(32.0))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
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
    pref: &PeerAudioPref,
    expanded: bool,
) -> (bool, bool, Option<PeerAudioPref>) {
    let t = active_theme();
    let local_muted_by_me = pref.local_muted;
    let volume_pct = pref.volume_pct;
    let is_actively_speaking = peer.speaking && !peer.muted && !peer.deafened;

    let outer_w = ui.available_width().max(160.0);
    let card_w = (outer_w - 24.0).max(136.0);
    let inner_pad_x = 10.0;
    let inner_w = (card_w - inner_pad_x * 2.0).max(116.0);

    let hov_id = ui.id().with(("member_card_hov", peer.peer_id));
    let was_hovered = ui.memory(|m| m.data.get_temp::<bool>(hov_id).unwrap_or(false));

    let card_fill = if is_actively_speaking {
        t.live_pill_bg
    } else if was_hovered && !is_local {
        t.bg_surface_hover
    } else {
        t.bg_surface
    };
    let card_stroke = if is_actively_speaking {
        Stroke::new(1.0_f32, t.live_pill_border)
    } else {
        Stroke::new(1.0_f32, t.border_subtle)
    };

    let mut toggle_expand = false;
    let mut kick_clicked = false;
    let mut updated_pref = pref.clone();
    let mut pref_changed = false;

    ui.horizontal(|ui| {
        ui.set_max_width(outer_w);
        ui.add_space(12.0);
        egui::Frame::none()
            .fill(card_fill)
            .stroke(card_stroke)
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::symmetric(inner_pad_x, 8.0))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.set_max_width(inner_w);

                let (row_rect, row_resp) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 42.0), Sense::click());
                ui.memory_mut(|m| m.data.insert_temp(hov_id, row_resp.hovered()));

                // Interactive Kick button rect (left of status icon when Host views remote peer)
                let kick_rect = Rect::from_center_size(
                    Pos2::new(row_rect.right() - 44.0, row_rect.center().y),
                    Vec2::new(34.0, 20.0),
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

                if ui.is_rect_visible(row_rect) {
                    // Avatar circle with crisp speaking ring
                    let av_center = Pos2::new(row_rect.left() + 18.0, row_rect.center().y);
                    let av_r = 15.5;
                    let av_fill = if is_actively_speaking {
                        t.accent_bg
                    } else {
                        t.bg_surface_hover
                    };
                    ui.painter().circle_filled(av_center, av_r, av_fill);
                    if is_actively_speaking {
                        ui.painter().circle_stroke(
                            av_center,
                            av_r + 2.0,
                            Stroke::new(2.0_f32, t.accent_voice),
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
                        egui::FontId::proportional(13.0),
                        if is_actively_speaking {
                            t.accent_text
                        } else {
                            t.text_primary
                        },
                    );

                    // Right-side status icon (audio waves or muted/deafened)
                    let right_icon_rect = Rect::from_center_size(
                        Pos2::new(row_rect.right() - 10.0, row_rect.center().y),
                        Vec2::splat(17.0),
                    );
                    if peer.deafened {
                        draw_headphone_icon(ui.painter(), right_icon_rect, true, t.warn_text);
                    } else if peer.muted || local_muted_by_me {
                        draw_mic_icon(
                            ui.painter(),
                            right_icon_rect,
                            true,
                            if local_muted_by_me && !peer.muted {
                                t.warn_text
                            } else {
                                t.danger_text
                            },
                        );
                    } else if is_actively_speaking {
                        draw_audio_waves_icon(ui.painter(), right_icon_rect, t.accent_voice);
                    }

                    // Draw Kick pill if Host
                    if let Some(ref k_resp) = kick_resp {
                        let k_fill = if k_resp.hovered() {
                            t.danger_pill_hover
                        } else {
                            t.danger_pill_bg
                        };
                        ui.painter().rect_filled(kick_rect, Rounding::same(5.0), k_fill);
                        ui.painter().text(
                            kick_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Kick",
                            egui::FontId::proportional(10.5),
                            t.danger_pill_text,
                        );
                        if k_resp.clicked() {
                            kick_clicked = true;
                        }
                    }

                    // Center text: Name + subtext
                    let text_left = row_rect.left() + 42.0;
                    let text_right = if show_kick {
                        row_rect.right() - 66.0
                    } else {
                        row_rect.right() - 26.0
                    };
                    let clip = Rect::from_min_max(
                        Pos2::new(text_left, row_rect.top()),
                        Pos2::new(text_right, row_rect.bottom()),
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
                        t.text_primary,
                    );
                    let has_sub = is_actively_speaking
                        || peer.deafened
                        || peer.muted
                        || local_muted_by_me
                        || peer.is_host;
                    let name_y = if has_sub {
                        row_rect.top() + 4.0
                    } else {
                        row_rect.center().y - name_galley.size().y * 0.5
                    };
                    ui.painter().with_clip_rect(clip).galley(
                        Pos2::new(text_left, name_y),
                        name_galley,
                        t.text_primary,
                    );

                    // Subtext row
                    let mut sub_x = text_left;
                    let sub_y = row_rect.top() + 23.0;
                    if peer.is_host {
                        let crown_rect = Rect::from_min_size(
                            Pos2::new(sub_x, sub_y + 2.0),
                            Vec2::new(11.0, 9.0),
                        );
                        draw_crown_icon(ui.painter(), crown_rect, CROWN_GOLD);
                        sub_x += 15.0;
                    }

                    let (sub_text, sub_col) = if is_actively_speaking {
                        if peer.is_host {
                            ("Speaking · Host", t.accent_voice)
                        } else {
                            ("Speaking", t.accent_voice)
                        }
                    } else if peer.deafened {
                        if peer.is_host {
                            ("Deafened · Host", t.text_secondary)
                        } else {
                            ("Deafened", t.text_secondary)
                        }
                    } else if peer.muted || local_muted_by_me {
                        if local_muted_by_me && !peer.muted {
                            ("Muted locally", t.warn_text)
                        } else if peer.is_host {
                            ("Muted · Host", t.text_secondary)
                        } else {
                            ("Muted", t.text_secondary)
                        }
                    } else if peer.is_host {
                        ("Host", t.text_secondary)
                    } else {
                        ("", t.text_secondary)
                    };

                    if !sub_text.is_empty() {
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
                }

                if let Some(k_resp) = kick_resp {
                    let _ = k_resp.on_hover_text("Kick & ban peer from room");
                }
                if !is_local {
                    let resp = row_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Click to adjust volume or local mute");
                    if (resp.clicked() || resp.secondary_clicked()) && !kick_clicked {
                        toggle_expand = true;
                    }
                }

                // Inline per-peer volume controls rendered cleanly INSIDE this member card
                if expanded {
                    ui.add_space(6.0);
                    let div_y = ui.cursor().top();
                    ui.painter().line_segment(
                        [
                            Pos2::new(row_rect.left(), div_y),
                            Pos2::new(row_rect.right(), div_y),
                        ],
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                    ui.add_space(7.0);

                    ui.spacing_mut().slider_width = (inner_w - 8.0).clamp(60.0, 176.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Volume")
                                .size(11.5)
                                .strong()
                                .color(t.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{}%", updated_pref.volume_pct))
                                    .size(11.5)
                                    .strong()
                                    .color(t.accent),
                            );
                        });
                    });

                    let mut vol_f = updated_pref.volume_pct as f32;
                    if ui
                        .add(
                            egui::Slider::new(&mut vol_f, 0.0..=200.0)
                                .show_value(false)
                                .step_by(1.0),
                        )
                        .changed()
                    {
                        updated_pref.volume_pct = vol_f.round().clamp(0.0, 200.0) as u16;
                        pref_changed = true;
                    }

                    if ui
                        .checkbox(&mut updated_pref.local_muted, "Mute for me")
                        .changed()
                    {
                        pref_changed = true;
                    }
                }
            });
    });

    (toggle_expand, kick_clicked, pref_changed.then_some(updated_pref))
}

pub fn avatar_color(name: &str) -> Color32 {
    const DARK_PALETTE: [Color32; 8] = [
        Color32::from_rgb(0x14, 0xB8, 0xA6),
        Color32::from_rgb(0x10, 0xB9, 0x81),
        Color32::from_rgb(0x38, 0xBD, 0xF8),
        Color32::from_rgb(0xA7, 0x8B, 0xFA),
        Color32::from_rgb(0xF4, 0x72, 0xB6),
        Color32::from_rgb(0xFB, 0xBF, 0x24),
        Color32::from_rgb(0x60, 0xA5, 0xFA),
        Color32::from_rgb(0xFB, 0x92, 0x3C),
    ];
    const LIGHT_PALETTE: [Color32; 8] = [
        Color32::from_rgb(0x0F, 0x76, 0x6E),
        Color32::from_rgb(0x04, 0x78, 0x57),
        Color32::from_rgb(0x03, 0x69, 0xA1),
        Color32::from_rgb(0x6D, 0x28, 0xD9),
        Color32::from_rgb(0xBE, 0x18, 0x5D),
        Color32::from_rgb(0xB4, 0x53, 0x09),
        Color32::from_rgb(0x1D, 0x4E, 0xD8),
        Color32::from_rgb(0xC2, 0x41, 0x0C),
    ];
    let mut h: u32 = 2166136261;
    for b in name.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    let palette = if active_theme().is_light {
        &LIGHT_PALETTE
    } else {
        &DARK_PALETTE
    };
    palette[(h as usize) % palette.len()]
}
