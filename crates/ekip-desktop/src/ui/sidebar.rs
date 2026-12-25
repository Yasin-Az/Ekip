use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const MOUSE_WHISPER_HOLD_MS: u128 = 220;

use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};

use ekip_core::audio::spatial::{compute_spatial_pans, spatial_position_badge};
use crate::config_store::{BitratePreset, PeerAudioPref, SpatialAudioMode};
use ekip_core::net::events::PeerDisplay;
use crate::ui::rtl::format_display_text;
use crate::ui::icons::{
    draw_audio_waves_icon, draw_check_icon, draw_chevron_icon, draw_crown_icon,
    draw_headphone_icon, draw_lock_icon, draw_mic_icon, draw_sliders_icon, draw_sparkle_icon,
    draw_users_icon, draw_volume_icon, draw_whisper_icon, headphone_toggle_button,
    mic_toggle_button, CROWN_GOLD,
};
use crate::ui::semibold_font;
use crate::ui::theme::active_theme;

#[derive(Default)]
pub struct SidebarState {
    pub selected_peer_endpoint_id: Option<String>,
    pub mouse_whisper_pressed: Option<(u16, Instant)>,
    pub mouse_whisper_active_peer: Option<u16>,
}

pub enum SidebarAction {
    None,
    ToggleMute,
    ToggleDeafen,
    OpenSettings,
    ToggleRoomLock(bool),
    KickPeer(u16),
    ToggleWhisperTarget(u16),
    UpdatePeerPref {
        endpoint_id: String,
        pref: PeerAudioPref,
    },
}

fn blend_color(a: Color32, b: Color32, t_factor: f32) -> Color32 {
    let k = t_factor.clamp(0.0, 1.0);
    let inv = 1.0 - k;
    Color32::from_rgb(
        (a.r() as f32 * inv + b.r() as f32 * k).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * k).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * k).round() as u8,
    )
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
    room_locked: bool,
    spatial_mode: SpatialAudioMode,
    whisper_target_peer_id: Option<u16>,
    active_whisper_tx_target: Option<u16>,
    whispering_to_me_peers: &HashSet<u16>,
    _bitrate: BitratePreset,
    peers: &[PeerDisplay],
    peer_prefs: &HashMap<String, PeerAudioPref>,
) -> SidebarAction {
    let mut action = SidebarAction::None;
    let t = active_theme();

    let mut spatial_badges: HashMap<u16, &'static str> = HashMap::new();
    if spatial_mode != SpatialAudioMode::Off {
        let mut remote_ids: Vec<u16> = peers
            .iter()
            .filter_map(|p| (p.peer_id != 0 && p.peer_id != local_peer_id).then_some(p.peer_id))
            .collect();
        remote_ids.sort_unstable();
        remote_ids.dedup();
        if remote_ids.len() >= 2 {
            for (pid, pan) in compute_spatial_pans(&remote_ids, spatial_mode) {
                spatial_badges.insert(pid, spatial_position_badge(pan));
            }
        }
    }

    let rect = ui.available_rect_before_wrap();
    let panel_w = rect.width().max(180.0);
    let content_w = (panel_w - 1.0).max(179.0);
    ui.set_width(panel_w);
    ui.set_max_width(panel_w);
    ui.painter().rect_filled(rect, Rounding::ZERO, t.bg_sidebar);

    let dock_h = 62.0;
    let list_h = (rect.height() - dock_h).max(100.0);
    let top_rect = Rect::from_min_size(rect.min, Vec2::new(content_w, list_h));

    // Top section: Redesigned Members header + Scrollable Member Cards
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(top_rect)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(top_rect);
            ui.set_width(content_w);
            ui.set_max_width(content_w);

            // Polished Members Section Header: [Users Icon] Members   [N online pill]
            let header_h = 42.0;
            let (hdr_rect, _) =
                ui.allocate_exact_size(Vec2::new(content_w, header_h), Sense::hover());
            if ui.is_rect_visible(hdr_rect) {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(hdr_rect.left() + 20.0, hdr_rect.center().y),
                    Vec2::splat(14.5),
                );
                draw_users_icon(ui.painter(), icon_rect, t.text_muted);

                let title_galley = ui.painter().layout_no_wrap(
                    "Members".to_string(),
                    egui::FontId::proportional(13.0),
                    t.text_primary,
                );
                ui.painter().galley(
                    Pos2::new(
                        hdr_rect.left() + 33.0,
                        hdr_rect.center().y - title_galley.size().y * 0.5,
                    ),
                    title_galley,
                    t.text_primary,
                );

                let badge_label = if peers.is_empty() {
                    "0".to_string()
                } else {
                    format!("{} online", peers.len())
                };
                let badge_galley = ui.painter().layout_no_wrap(
                    badge_label,
                    egui::FontId::proportional(10.5),
                    t.accent_text,
                );
                let pill_w = badge_galley.size().x + 14.0;
                let pill_h = 20.0;
                let pill_rect = Rect::from_min_size(
                    Pos2::new(hdr_rect.right() - 12.0 - pill_w, hdr_rect.center().y - pill_h * 0.5),
                    Vec2::new(pill_w, pill_h),
                );
                ui.painter().rect(
                    pill_rect,
                    Rounding::same(10.0),
                    t.accent_bg,
                    Stroke::new(1.0_f32, t.live_pill_border),
                );
                ui.painter().galley(
                    Pos2::new(
                        pill_rect.center().x - badge_galley.size().x * 0.5,
                        pill_rect.center().y - badge_galley.size().y * 0.5,
                    ),
                    badge_galley,
                    t.accent_text,
                );

                // Host-only Lock / Unlock Room toggle button neatly left of the count pill
                if is_local_host {
                    let lock_w = 24.0;
                    let lock_rect = Rect::from_min_size(
                        Pos2::new(
                            pill_rect.left() - 6.0 - lock_w,
                            hdr_rect.center().y - pill_h * 0.5,
                        ),
                        Vec2::new(lock_w, pill_h),
                    );
                    let lock_resp = ui.interact(
                        lock_rect,
                        ui.id().with("sidebar_lock_room_btn"),
                        Sense::click(),
                    );
                    let lock_bg = if room_locked {
                        if lock_resp.hovered() {
                            t.danger_pill_hover
                        } else {
                            t.danger_pill_bg
                        }
                    } else if lock_resp.hovered() {
                        t.bg_surface_hover
                    } else {
                        t.bg_surface
                    };
                    let lock_border = if room_locked {
                        t.danger_text
                    } else {
                        t.border_subtle
                    };
                    let lock_fg = if room_locked {
                        t.danger_pill_text
                    } else if lock_resp.hovered() {
                        t.text_primary
                    } else {
                        t.text_muted
                    };
                    ui.painter().rect(
                        lock_rect,
                        Rounding::same(10.0),
                        lock_bg,
                        Stroke::new(1.0_f32, lock_border),
                    );
                    draw_lock_icon(
                        ui.painter(),
                        lock_rect.shrink(4.5),
                        room_locked,
                        lock_fg,
                    );
                    let lock_clicked = lock_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if room_locked {
                            "Room is locked — click to unlock joins"
                        } else {
                            "Lock room — block new join requests"
                        })
                        .clicked();
                    if lock_clicked {
                        action = SidebarAction::ToggleRoomLock(!room_locked);
                    }
                }

                ui.painter().line_segment(
                    [
                        Pos2::new(hdr_rect.left(), hdr_rect.bottom() - 0.5),
                        Pos2::new(hdr_rect.right(), hdr_rect.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, t.border_subtle),
                );
            }

            let scroll_h = (top_rect.bottom() - hdr_rect.bottom()).max(40.0);
            let scroll_rect = Rect::from_min_size(
                Pos2::new(top_rect.left(), hdr_rect.bottom()),
                Vec2::new(content_w, scroll_h),
            );
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(scroll_rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_clip_rect(scroll_rect);
                    ui.set_max_width(content_w);
                    egui::ScrollArea::vertical()
                        .id_salt("member_list_scroll")
                        .max_width(content_w)
                        .max_height(scroll_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(content_w));
                            ui.add_space(10.0);
                            ui.spacing_mut().item_spacing.y = 8.0;

                            let scroll_w = ui.available_width().min(content_w);
                            let mut held_mouse_whisper: Option<u16> = None;
                            let mut any_mouse_whisper_down = false;
                            for peer in peers {
                                let is_local = peer.peer_id == local_peer_id;
                                let pref = peer_prefs
                                    .get(&peer.endpoint_id)
                                    .cloned()
                                    .unwrap_or_default();
                                let expanded = !is_local
                                    && !peer.endpoint_id.is_empty()
                                    && sidebar.selected_peer_endpoint_id.as_deref()
                                        == Some(peer.endpoint_id.as_str());
                                let is_whisper_target =
                                    !is_local && whisper_target_peer_id == Some(peer.peer_id);
                                let is_active_whisper_tx =
                                    !is_local && active_whisper_tx_target == Some(peer.peer_id);
                                let is_whispering_to_me =
                                    !is_local && whispering_to_me_peers.contains(&peer.peer_id);
                                let spatial_badge = if is_local {
                                    None
                                } else {
                                    spatial_badges.get(&peer.peer_id).copied()
                                };

                                let (
                                    toggle_expand,
                                    kick_clicked,
                                    toggle_whisper_target,
                                    updated_pref,
                                ) = render_member_card(
                                    ui,
                                    scroll_w,
                                    peer,
                                    is_local,
                                    is_local_host && !is_local && !peer.is_host,
                                    &pref,
                                    expanded,
                                    is_whisper_target,
                                    is_active_whisper_tx,
                                    is_whispering_to_me,
                                    spatial_badge,
                                    &mut sidebar.mouse_whisper_pressed,
                                    &mut held_mouse_whisper,
                                    &mut any_mouse_whisper_down,
                                );

                                if kick_clicked {
                                    action = SidebarAction::KickPeer(peer.peer_id);
                                } else if toggle_whisper_target && !is_local {
                                    action = SidebarAction::ToggleWhisperTarget(peer.peer_id);
                                } else if let Some(new_pref) = updated_pref {
                                    action = SidebarAction::UpdatePeerPref {
                                        endpoint_id: peer.endpoint_id.clone(),
                                        pref: new_pref,
                                    };
                                } else if toggle_expand && !is_local {
                                    if expanded {
                                        sidebar.selected_peer_endpoint_id = None;
                                    } else {
                                        sidebar.selected_peer_endpoint_id =
                                            Some(peer.endpoint_id.clone());
                                    }
                                }
                            }
                            sidebar.mouse_whisper_active_peer = held_mouse_whisper;
                            if !any_mouse_whisper_down {
                                sidebar.mouse_whisper_pressed = None;
                            }
                            ui.add_space(8.0);
                        });
                },
            );
        },
    );

    // Bottom-Left User Dock (flush with sidebar width)
    let dock_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - dock_h),
        Pos2::new(rect.left() + content_w, rect.bottom()),
    );
    ui.painter().line_segment(
        [dock_rect.left_top(), dock_rect.right_top()],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(dock_rect.shrink2(Vec2::new(12.0, 12.0))),
        |ui| {
            ui.set_clip_rect(dock_rect);
            ui.horizontal_centered(|ui| {
                // My circular avatar + speaking ring
                let (av_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let av_center = av_rect.center();
                let av_color = avatar_color(local_username);
                if local_speaking && !local_muted && !local_deafened {
                    ui.painter().circle_stroke(
                        av_center,
                        16.5,
                        Stroke::new(2.0_f32, t.accent_voice),
                    );
                } else {
                    ui.painter().circle_stroke(
                        av_center,
                        16.0,
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                }
                ui.painter().circle_filled(av_center, 14.0, av_color);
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
                    egui::FontId::proportional(13.0),
                    Color32::WHITE,
                );

                ui.add_space(6.0);

                // Username + live voice state (truncated cleanly inside remaining width)
                let (status_text, status_color) = if local_deafened {
                    ("Deafened".to_string(), t.warn_text)
                } else if local_muted {
                    ("Muted".to_string(), t.danger_text)
                } else if local_speaking {
                    ("Speaking".to_string(), t.accent_voice)
                } else {
                    ("Connected".to_string(), t.text_muted)
                };

                let text_w = (ui.available_width() - 114.0).clamp(44.0, 128.0);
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
                        egui::Label::new(
                            RichText::new(status_text)
                                .size(11.0)
                                .color(status_color),
                        )
                        .truncate(),
                    );
                });

                // Rounded-square Mute, Deafen, and Settings buttons aligned cleanly on right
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

    // 1px crisp right-edge sidebar border separating Sidebar flush from Chat Pane
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + content_w + 0.5, rect.top()),
            Pos2::new(rect.left() + content_w + 0.5, rect.bottom()),
        ],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    action
}

#[allow(clippy::too_many_arguments)]
fn render_member_card(
    ui: &mut egui::Ui,
    scroll_avail_w: f32,
    peer: &PeerDisplay,
    is_local: bool,
    show_kick: bool,
    pref: &PeerAudioPref,
    expanded: bool,
    is_whisper_target: bool,
    is_active_whisper_tx: bool,
    is_whispering_to_me: bool,
    spatial_badge: Option<&'static str>,
    mouse_whisper_pressed: &mut Option<(u16, Instant)>,
    held_mouse_whisper: &mut Option<u16>,
    any_mouse_whisper_down: &mut bool,
) -> (bool, bool, bool, Option<PeerAudioPref>) {
    let t = active_theme();
    let side_pad = 10.0_f32;
    let card_w = (scroll_avail_w - side_pad * 2.0).max(150.0);
    let inner_pad_x = 10.0_f32;
    let inner_w = (card_w - inner_pad_x * 2.0).max(120.0);

    let hov_id = egui::Id::new(("member_card_hov", peer.peer_id, &peer.endpoint_id));
    let was_hovered = ui.memory(|m| m.data.get_temp::<bool>(hov_id).unwrap_or(false));

    let speaking_active = peer.speaking && !peer.muted && !peer.deafened;
    let speaking_tint = blend_color(t.bg_surface, t.accent_voice, if t.is_light { 0.10 } else { 0.09 });
    let whisper_tint = blend_color(t.bg_surface, t.accent, if t.is_light { 0.12 } else { 0.13 });
    let card_fill = if expanded {
        t.bg_surface_hover
    } else if is_whispering_to_me {
        whisper_tint
    } else if speaking_active {
        speaking_tint
    } else if was_hovered && !is_local {
        t.bg_surface_hover
    } else {
        t.bg_surface
    };

    let card_stroke = if expanded {
        Stroke::new(1.0_f32, t.border_hover)
    } else if is_whispering_to_me {
        Stroke::new(1.2_f32, t.accent)
    } else if speaking_active {
        Stroke::new(1.0_f32, t.accent_voice)
    } else if was_hovered && !is_local {
        Stroke::new(1.0_f32, t.border_hover)
    } else {
        Stroke::new(1.0_f32, t.border_subtle)
    };

    let mut updated_pref = pref.clone();
    let mut pref_changed = false;
    let mut toggle_expand = false;
    let mut kick_clicked = false;
    let mut toggle_whisper_target = false;

    egui::Frame::none()
        .fill(card_fill)
        .stroke(card_stroke)
        .rounding(Rounding::same(10.0))
        .outer_margin(egui::Margin::symmetric(side_pad, 0.0))
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            ui.set_width(card_w);
            ui.set_max_width(card_w);
            ui.spacing_mut().item_spacing.y = 0.0;

            // Top interactive band spans the entire upper card (including margins) so clicking
            // anywhere on a peer's card/name/avatar toggles the inline volume drawer.
            let (band_rect, band_resp) =
                ui.allocate_exact_size(Vec2::new(card_w, 54.0), Sense::click());
            let row_rect = band_rect.shrink2(Vec2::new(inner_pad_x, 6.0));

            let has_secondary_cue = !is_local && (peer.deafened || peer.muted || pref.local_muted || speaking_active);
            let kick_center_x = if has_secondary_cue {
                row_rect.right() - 48.0
            } else {
                row_rect.right() - 32.0
            };
            let kick_rect =
                Rect::from_center_size(Pos2::new(kick_center_x, row_rect.center().y), Vec2::new(22.0, 22.0));
            let kick_resp = if show_kick {
                Some(ui.interact(
                    kick_rect,
                    egui::Id::new(("kick_peer_btn", peer.peer_id)),
                    Sense::click(),
                ))
            } else {
                None
            };

            let whisper_center_x = if show_kick {
                kick_center_x - 24.0
            } else {
                kick_center_x
            };
            let whisper_rect = Rect::from_center_size(
                Pos2::new(whisper_center_x, row_rect.center().y),
                Vec2::new(22.0, 22.0),
            );
            let whisper_resp = if !is_local {
                Some(ui.interact(
                    whisper_rect,
                    egui::Id::new(("whisper_peer_btn", peer.peer_id)),
                    Sense::click(),
                ))
            } else {
                None
            };

            let kick_hovered = kick_resp.as_ref().is_some_and(|r| r.hovered() || r.clicked());
            let whisper_hovered = whisper_resp
                .as_ref()
                .is_some_and(|r| r.hovered() || r.is_pointer_button_down_on() || r.clicked());
            let card_hovered = band_resp.hovered() && !kick_hovered && !whisper_hovered;
            ui.memory_mut(|m| m.data.insert_temp(hov_id, card_hovered));

            if ui.is_rect_visible(row_rect) {
                // Avatar with crisp speaking / incoming-whisper halo ring
                let av_center = Pos2::new(row_rect.left() + 17.0, row_rect.center().y);
                let av_color = avatar_color(&peer.username);
                if is_whispering_to_me {
                    let halo = Color32::from_rgba_unmultiplied(
                        t.accent.r(),
                        t.accent.g(),
                        t.accent.b(),
                        68,
                    );
                    ui.painter()
                        .circle_stroke(av_center, 17.2, Stroke::new(3.6_f32, halo));
                    ui.painter()
                        .circle_stroke(av_center, 16.0, Stroke::new(2.0_f32, t.accent));
                } else if speaking_active {
                    let halo = Color32::from_rgba_unmultiplied(
                        t.accent_voice.r(),
                        t.accent_voice.g(),
                        t.accent_voice.b(),
                        52,
                    );
                    ui.painter()
                        .circle_stroke(av_center, 17.0, Stroke::new(3.5_f32, halo));
                    ui.painter()
                        .circle_stroke(av_center, 16.0, Stroke::new(1.8_f32, t.accent_voice));
                } else {
                    ui.painter()
                        .circle_stroke(av_center, 15.5, Stroke::new(1.0_f32, t.border_subtle));
                }
                ui.painter().circle_filled(av_center, 13.8, av_color);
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
                    Color32::WHITE,
                );

                // Far-right audio state & clickable expand affordance
                let right_icon_rect = Rect::from_center_size(
                    Pos2::new(row_rect.right() - 8.0, row_rect.center().y),
                    Vec2::splat(13.5),
                );
                if !is_local {
                    let arrow_rect = if has_secondary_cue {
                        Rect::from_center_size(
                            Pos2::new(row_rect.right() - 25.0, row_rect.center().y),
                            Vec2::splat(11.0),
                        )
                    } else {
                        right_icon_rect
                    };
                    let cue_color = if expanded {
                        t.accent_text
                    } else if card_hovered {
                        t.text_primary
                    } else {
                        t.text_muted
                    };

                    if expanded || has_secondary_cue || !card_hovered {
                        draw_chevron_icon(ui.painter(), arrow_rect, expanded, cue_color);
                    } else {
                        draw_volume_icon(
                            ui.painter(),
                            arrow_rect,
                            pref.local_muted,
                            t.accent_text,
                        );
                    }
                }

                if peer.deafened {
                    draw_headphone_icon(ui.painter(), right_icon_rect, true, t.warn_text);
                } else if peer.muted {
                    draw_mic_icon(ui.painter(), right_icon_rect, true, t.danger_text);
                } else if !is_local && pref.local_muted {
                    draw_volume_icon(ui.painter(), right_icon_rect, true, t.danger_text);
                } else if peer.speaking {
                    let wave_col = if is_whispering_to_me { t.accent } else { t.accent_voice };
                    draw_audio_waves_icon(ui.painter(), right_icon_rect, wave_col);
                }

                // Remote peer Whisper quick-hold / target button
                if let Some(w_resp) = whisper_resp {
                    let down_now = w_resp.is_pointer_button_down_on();
                    let mut hold_active_now = false;
                    if down_now {
                        *any_mouse_whisper_down = true;
                        let started_at = if let Some((pid, t0)) = *mouse_whisper_pressed {
                            if pid == peer.peer_id {
                                t0
                            } else {
                                let now = Instant::now();
                                *mouse_whisper_pressed = Some((peer.peer_id, now));
                                now
                            }
                        } else {
                            let now = Instant::now();
                            *mouse_whisper_pressed = Some((peer.peer_id, now));
                            now
                        };
                        let elapsed_ms = started_at.elapsed().as_millis();
                        if elapsed_ms >= MOUSE_WHISPER_HOLD_MS {
                            *held_mouse_whisper = Some(peer.peer_id);
                            hold_active_now = true;
                        } else {
                            let wait_ms = (MOUSE_WHISPER_HOLD_MS - elapsed_ms).min(40) as u64;
                            ui.ctx()
                                .request_repaint_after(Duration::from_millis(wait_ms.max(10)));
                        }
                    }
                    let tx_highlight = is_active_whisper_tx || hold_active_now;
                    let w_fill = if tx_highlight {
                        t.accent
                    } else if is_whisper_target {
                        t.accent_bg
                    } else if w_resp.hovered() || down_now {
                        t.bg_surface
                    } else {
                        Color32::TRANSPARENT
                    };
                    let w_fg = if tx_highlight {
                        t.on_accent_text
                    } else if is_whisper_target {
                        t.accent_text
                    } else if w_resp.hovered() || down_now || card_hovered {
                        t.text_primary
                    } else {
                        t.text_muted
                    };
                    if w_fill != Color32::TRANSPARENT {
                        ui.painter().rect(
                            whisper_rect,
                            Rounding::same(5.0),
                            w_fill,
                            Stroke::new(
                                if is_whisper_target || tx_highlight {
                                    1.0_f32
                                } else {
                                    0.0_f32
                                },
                                t.accent,
                            ),
                        );
                    }
                    draw_whisper_icon(ui.painter(), whisper_rect.shrink(4.0), w_fg);
                    if w_resp.clicked() {
                        let was_quick_click = mouse_whisper_pressed
                            .as_ref()
                            .filter(|(pid, _)| *pid == peer.peer_id)
                            .is_none_or(|(_, t0)| {
                                t0.elapsed().as_millis() < MOUSE_WHISPER_HOLD_MS
                            });
                        if was_quick_click {
                            toggle_whisper_target = true;
                        }
                    }
                    let _ = w_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Hold to whisper, or click to set as hotkey target");
                }

                // Host-only Kick action on remote peers
                if let Some(k_resp) = kick_resp {
                    let k_fill = if k_resp.hovered() {
                        t.danger_pill_hover
                    } else if card_hovered {
                        t.danger_pill_bg
                    } else {
                        Color32::TRANSPARENT
                    };
                    let k_fg = if k_resp.hovered() || card_hovered {
                        t.danger_pill_text
                    } else {
                        t.text_muted
                    };
                    if k_fill != Color32::TRANSPARENT {
                        ui.painter().rect_filled(kick_rect, Rounding::same(5.0), k_fill);
                    }
                    ui.painter().text(
                        kick_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "×",
                        egui::FontId::proportional(13.5),
                        k_fg,
                    );
                    if k_resp.clicked() {
                        kick_clicked = true;
                    }
                    let _ = k_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Kick & ban peer from room");
                }

                // Text column bounded cleanly so long names never reach right icons or clip card
                let text_left = row_rect.left() + 40.0;
                let text_right = if !is_local {
                    whisper_rect.left() - 4.0
                } else if peer.deafened || peer.muted || peer.speaking {
                    row_rect.right() - 22.0
                } else {
                    row_rect.right() - 6.0
                }
                .max(text_left + 32.0);
                let text_clip = Rect::from_min_max(
                    Pos2::new(text_left, row_rect.top()),
                    Pos2::new(text_right, row_rect.bottom()),
                );

                // Row 2 metadata check (Host badge, whispering, voice/volume state, spatial badge)
                let status_info: Option<(String, Color32)> = if is_whispering_to_me {
                    Some(("Whispering".to_string(), t.accent_text))
                } else if peer.deafened {
                    Some(("Deafened".to_string(), t.warn_text))
                } else if peer.muted {
                    Some(("Muted".to_string(), t.danger_text))
                } else if !is_local && pref.local_muted {
                    Some(("Muted for me".to_string(), t.danger_text))
                } else if peer.speaking {
                    Some(("Speaking".to_string(), t.accent_voice))
                } else if is_whisper_target {
                    Some(("Whisper Target".to_string(), t.accent_text))
                } else if !is_local && pref.volume_pct != 100 {
                    Some((format!("Vol {}%", pref.volume_pct), t.accent_text))
                } else {
                    None
                };
                let has_subrow = peer.is_host || status_info.is_some() || spatial_badge.is_some();

                // Row 1: Username (+ sleek You pill on self)
                let mut name_avail_w = (text_right - text_left).max(20.0);
                let you_tag_w = if is_local { 36.0 } else { 0.0 };
                if is_local && name_avail_w > you_tag_w + 24.0 {
                    name_avail_w -= you_tag_w + 8.0;
                }

                let mut clean_name = format_display_text(&peer.username);
                let name_font = semibold_font(ui.ctx(), 13.0);
                let mut name_galley =
                    ui.painter()
                        .layout_no_wrap(clean_name.clone(), name_font.clone(), t.text_primary);
                if name_galley.size().x > name_avail_w {
                    while clean_name.chars().count() > 1 {
                        clean_name.pop();
                        let candidate = format!("{clean_name}…");
                        let g = ui.painter().layout_no_wrap(
                            candidate,
                            name_font.clone(),
                            t.text_primary,
                        );
                        if g.size().x <= name_avail_w {
                            name_galley = g;
                            break;
                        }
                    }
                }
                let name_h = name_galley.size().y;
                let name_y = if has_subrow {
                    row_rect.top() + 2.5
                } else {
                    row_rect.center().y - name_h * 0.5
                };
                let name_end_x = text_left + name_galley.size().x;
                let name_center_y = name_y + name_h * 0.5;
                ui.painter().with_clip_rect(text_clip).galley(
                    Pos2::new(text_left, name_y),
                    name_galley,
                    t.text_primary,
                );

                if is_local {
                    let you_galley = ui.painter().layout_no_wrap(
                        "You".to_string(),
                        semibold_font(ui.ctx(), 9.5),
                        t.accent_text,
                    );
                    let badge_w = you_galley.size().x + 12.0;
                    let badge_h = 16.0;
                    let badge_left = name_end_x + 8.0;
                    if badge_left + badge_w <= text_right + 2.0 {
                        let badge_rect = Rect::from_center_size(
                            Pos2::new(badge_left + badge_w * 0.5, name_center_y + 0.5),
                            Vec2::new(badge_w, badge_h),
                        );
                        let you_border = Color32::from_rgba_unmultiplied(
                            t.accent.r(),
                            t.accent.g(),
                            t.accent.b(),
                            if t.is_light { 90 } else { 58 },
                        );
                        ui.painter().with_clip_rect(text_clip).rect(
                            badge_rect,
                            Rounding::same(8.0),
                            t.accent_bg,
                            Stroke::new(1.0_f32, you_border),
                        );
                        ui.painter().with_clip_rect(text_clip).galley(
                            Pos2::new(
                                badge_rect.center().x - you_galley.size().x * 0.5,
                                badge_rect.center().y - you_galley.size().y * 0.5 - 0.5,
                            ),
                            you_galley,
                            t.accent_text,
                        );
                    }
                }

                // Row 2: Crown + HOST badge + optional L/C/R spatial badge + live state
                if has_subrow {
                    let sub_y = row_rect.top() + 24.0;
                    let badge_h = 15.5_f32;
                    let row2_cy = sub_y + badge_h * 0.5;
                    let mut cur_x = text_left;
                    if peer.is_host {
                        let crown_size = 11.0_f32;
                        let crown_rect = Rect::from_center_size(
                            Pos2::new(cur_x + crown_size * 0.5, row2_cy),
                            Vec2::splat(crown_size),
                        );
                        draw_crown_icon(
                            &ui.painter().with_clip_rect(text_clip),
                            crown_rect,
                            CROWN_GOLD,
                        );
                        cur_x += crown_size + 6.5;

                        let host_galley = ui.painter().layout_no_wrap(
                            "HOST".to_string(),
                            semibold_font(ui.ctx(), 9.0),
                            t.host_badge_text,
                        );
                        let h_w = host_galley.size().x + 10.0;
                        let h_rect = Rect::from_center_size(
                            Pos2::new(cur_x + h_w * 0.5, row2_cy),
                            Vec2::new(h_w, badge_h),
                        );
                        ui.painter().with_clip_rect(text_clip).rect(
                            h_rect,
                            Rounding::same(4.5),
                            t.host_badge_bg,
                            Stroke::new(1.0_f32, t.host_badge_border),
                        );
                        ui.painter().with_clip_rect(text_clip).galley(
                            Pos2::new(
                                h_rect.center().x - host_galley.size().x * 0.5,
                                h_rect.center().y - host_galley.size().y * 0.5,
                            ),
                            host_galley,
                            t.host_badge_text,
                        );
                        cur_x += h_w + 6.0;
                    }
                    if let Some(pos_lbl) = spatial_badge {
                        let pos_galley = ui.painter().layout_no_wrap(
                            pos_lbl.to_string(),
                            semibold_font(ui.ctx(), 9.0),
                            t.text_muted,
                        );
                        let pw = pos_galley.size().x + 9.0;
                        let p_rect = Rect::from_center_size(
                            Pos2::new(cur_x + pw * 0.5, row2_cy),
                            Vec2::new(pw, badge_h),
                        );
                        ui.painter().with_clip_rect(text_clip).rect(
                            p_rect,
                            Rounding::same(4.5),
                            t.bg_input,
                            Stroke::new(1.0_f32, t.border_subtle),
                        );
                        ui.painter().with_clip_rect(text_clip).galley(
                            Pos2::new(
                                p_rect.center().x - pos_galley.size().x * 0.5,
                                p_rect.center().y - pos_galley.size().y * 0.5,
                            ),
                            pos_galley,
                            t.text_muted,
                        );
                        cur_x += pw + 5.0;
                    }
                    if let Some((status_txt, status_col)) = status_info {
                        let st_galley = ui.painter().layout_no_wrap(
                            status_txt,
                            egui::FontId::proportional(10.5),
                            status_col,
                        );
                        ui.painter().with_clip_rect(text_clip).galley(
                            Pos2::new(cur_x, row2_cy - st_galley.size().y * 0.5),
                            st_galley,
                            status_col,
                        );
                    }
                }
            }

            if !is_local {
                let resp = band_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Click to adjust peer volume, Enhance, or mute");
                if (resp.clicked() || resp.secondary_clicked())
                    && !kick_clicked
                    && !kick_hovered
                    && !whisper_hovered
                    && !toggle_whisper_target
                {
                    toggle_expand = true;
                }
            }

            // Inline per-peer audio drawer bounded strictly to `card_w` so sidebar never overflows
            if expanded && !is_local {
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: inner_pad_x,
                        right: inner_pad_x,
                        top: 2.0,
                        bottom: 10.0,
                    })
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);

                        let div_y = ui.cursor().top();
                        ui.painter().line_segment(
                            [
                                Pos2::new(row_rect.left(), div_y),
                                Pos2::new(row_rect.right(), div_y),
                            ],
                            Stroke::new(1.0_f32, t.border_subtle),
                        );
                        ui.add_space(7.0);

                        // Volume header painted on an exact-size rect (no unbounded right_to_left!)
                        let (vol_hdr_rect, _) =
                            ui.allocate_exact_size(Vec2::new(inner_w, 16.0), Sense::hover());
                        if ui.is_rect_visible(vol_hdr_rect) {
                            ui.painter().text(
                                Pos2::new(vol_hdr_rect.left(), vol_hdr_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                "Volume",
                                egui::FontId::proportional(11.5),
                                t.text_secondary,
                            );
                            let pct_col = if updated_pref.local_muted {
                                t.danger_text
                            } else {
                                t.accent_text
                            };
                            let pct_label = if updated_pref.local_muted {
                                format!("{}% (Muted)", updated_pref.volume_pct)
                            } else {
                                format!("{}%", updated_pref.volume_pct)
                            };
                            ui.painter().text(
                                Pos2::new(vol_hdr_rect.right(), vol_hdr_rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                pct_label,
                                egui::FontId::proportional(11.5),
                                pct_col,
                            );
                        }

                        ui.add_space(6.0);
                        ui.spacing_mut().slider_width = (inner_w - 14.0).clamp(60.0, 180.0);
                        let mut vol_f = updated_pref.volume_pct as f32;
                        let slider_resp = ui.add(
                            egui::Slider::new(&mut vol_f, 0.0..=200.0)
                                .show_value(false)
                                .step_by(1.0),
                        );
                        if slider_resp.changed() {
                            updated_pref.volume_pct = vol_f.round().clamp(0.0, 200.0) as u16;
                            pref_changed = true;
                        }
                        #[cfg(test)]
                        ui.memory_mut(|m| {
                            m.data.insert_temp(
                                egui::Id::new("test_last_slider_rect"),
                                slider_resp.rect,
                            );
                        });

                        ui.add_space(7.0);

                        // Row: Quick Mute toggle + Enhance toggle side-by-side cleanly inside `inner_w`
                        let half_w = ((inner_w - 6.0) * 0.5).max(56.0);
                        let (btn_row_rect, _) =
                            ui.allocate_exact_size(Vec2::new(inner_w, 26.0), Sense::hover());
                        let mute_rect = Rect::from_min_size(btn_row_rect.min, Vec2::new(half_w, 26.0));
                        let enh_rect = Rect::from_min_size(
                            Pos2::new(btn_row_rect.left() + half_w + 6.0, btn_row_rect.top()),
                            Vec2::new((inner_w - half_w - 6.0).max(56.0), 26.0),
                        );

                        let mute_resp = ui.interact(
                            mute_rect,
                            egui::Id::new(("drawer_mute_btn", peer.peer_id)),
                            Sense::click(),
                        );
                        #[cfg(test)]
                        ui.memory_mut(|m| {
                            m.data
                                .insert_temp(egui::Id::new("test_last_mute_rect"), mute_rect);
                        });
                        if ui.is_rect_visible(mute_rect) {
                            let m_fill = if updated_pref.local_muted {
                                if mute_resp.hovered() {
                                    t.danger_pill_hover
                                } else {
                                    t.danger_pill_bg
                                }
                            } else if mute_resp.hovered() {
                                t.bg_surface
                            } else {
                                t.bg_input
                            };
                            let m_stroke = Stroke::new(
                                1.0_f32,
                                if updated_pref.local_muted {
                                    t.danger_text
                                } else {
                                    t.border_subtle
                                },
                            );
                            let m_fg = if updated_pref.local_muted {
                                t.danger_pill_text
                            } else if mute_resp.hovered() {
                                t.text_primary
                            } else {
                                t.text_secondary
                            };
                            ui.painter().rect(
                                mute_rect,
                                Rounding::same(6.0),
                                m_fill,
                                m_stroke,
                            );
                            let v_icon = Rect::from_center_size(
                                Pos2::new(mute_rect.left() + 13.0, mute_rect.center().y),
                                Vec2::splat(12.5),
                            );
                            draw_volume_icon(ui.painter(), v_icon, updated_pref.local_muted, m_fg);
                            ui.painter().text(
                                Pos2::new(mute_rect.left() + 24.0, mute_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                if updated_pref.local_muted {
                                    "Muted"
                                } else {
                                    "Mute"
                                },
                                egui::FontId::proportional(11.5),
                                m_fg,
                            );
                        }
                        if mute_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Mute this peer locally on your end")
                            .clicked()
                        {
                            updated_pref.local_muted = !updated_pref.local_muted;
                            pref_changed = true;
                        }

                        // Enhance toggle button (RNNoise + Clarity EQ + Auto-Level)
                        let enh_resp = ui.interact(
                            enh_rect,
                            egui::Id::new(("drawer_enhance_btn", peer.peer_id)),
                            Sense::click(),
                        );
                        if ui.is_rect_visible(enh_rect) {
                            let e_fill = if updated_pref.enhanced {
                                t.accent
                            } else if enh_resp.hovered() {
                                t.bg_surface
                            } else {
                                t.bg_input
                            };
                            let e_stroke = Stroke::new(
                                1.0_f32,
                                if updated_pref.enhanced {
                                    t.accent
                                } else {
                                    t.border_subtle
                                },
                            );
                            let e_fg = if updated_pref.enhanced {
                                t.on_accent_text
                            } else if enh_resp.hovered() {
                                t.text_primary
                            } else {
                                t.text_secondary
                            };
                            ui.painter()
                                .rect(enh_rect, Rounding::same(6.0), e_fill, e_stroke);
                            let sp_icon = Rect::from_center_size(
                                Pos2::new(enh_rect.left() + 13.0, enh_rect.center().y),
                                Vec2::splat(11.5),
                            );
                            draw_sparkle_icon(ui.painter(), sp_icon, e_fg);
                            ui.painter().text(
                                Pos2::new(enh_rect.left() + 23.0, enh_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                "Enhance",
                                egui::FontId::proportional(11.5),
                                e_fg,
                            );
                        }
                        if enh_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Enhance voice (RNNoise + Clarity EQ + Auto-Level)")
                            .clicked()
                        {
                            updated_pref.enhanced = !updated_pref.enhanced;
                            pref_changed = true;
                        }

                        ui.add_space(6.0);

                        // Whisper Target / Hold-to-Whisper button cleanly inside `inner_w`
                        let (dw_rect, dw_resp) =
                            ui.allocate_exact_size(Vec2::new(inner_w, 26.0), Sense::click());
                        let dw_down = dw_resp.is_pointer_button_down_on();
                        let mut dw_hold_active = false;
                        if dw_down {
                            *any_mouse_whisper_down = true;
                            let started_at = if let Some((pid, t0)) = *mouse_whisper_pressed {
                                if pid == peer.peer_id {
                                    t0
                                } else {
                                    let now = Instant::now();
                                    *mouse_whisper_pressed = Some((peer.peer_id, now));
                                    now
                                }
                            } else {
                                let now = Instant::now();
                                *mouse_whisper_pressed = Some((peer.peer_id, now));
                                now
                            };
                            let elapsed_ms = started_at.elapsed().as_millis();
                            if elapsed_ms >= MOUSE_WHISPER_HOLD_MS {
                                *held_mouse_whisper = Some(peer.peer_id);
                                dw_hold_active = true;
                            } else {
                                let wait_ms = (MOUSE_WHISPER_HOLD_MS - elapsed_ms).min(40) as u64;
                                ui.ctx()
                                    .request_repaint_after(Duration::from_millis(wait_ms.max(10)));
                            }
                        }
                        if ui.is_rect_visible(dw_rect) {
                            let dw_tx_highlight = is_active_whisper_tx || dw_hold_active;
                            let dw_fill = if dw_tx_highlight {
                                t.accent
                            } else if is_whisper_target {
                                t.accent_bg
                            } else if dw_resp.hovered() || dw_down {
                                t.bg_surface
                            } else {
                                t.bg_input
                            };
                            let dw_stroke = Stroke::new(
                                1.0_f32,
                                if dw_tx_highlight || is_whisper_target {
                                    t.accent
                                } else {
                                    t.border_subtle
                                },
                            );
                            let dw_fg = if dw_tx_highlight {
                                t.on_accent_text
                            } else if is_whisper_target {
                                t.accent_text
                            } else if dw_resp.hovered() || dw_down {
                                t.text_primary
                            } else {
                                t.text_secondary
                            };
                            ui.painter()
                                .rect(dw_rect, Rounding::same(6.0), dw_fill, dw_stroke);
                            let dw_icon = Rect::from_center_size(
                                Pos2::new(dw_rect.left() + 14.0, dw_rect.center().y),
                                Vec2::splat(13.0),
                            );
                            draw_whisper_icon(ui.painter(), dw_icon, dw_fg);
                            let dw_lbl = if dw_tx_highlight {
                                "Whispering (Hold)"
                            } else if is_whisper_target {
                                "Whisper Target"
                            } else {
                                "Whisper (Hold / Target)"
                            };
                            ui.painter().text(
                                Pos2::new(dw_rect.left() + 26.0, dw_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                dw_lbl,
                                egui::FontId::proportional(11.5),
                                dw_fg,
                            );
                            if is_whisper_target && !dw_tx_highlight {
                                let chk_rect = Rect::from_center_size(
                                    Pos2::new(dw_rect.right() - 13.0, dw_rect.center().y),
                                    Vec2::splat(11.5),
                                );
                                draw_check_icon(ui.painter(), chk_rect, dw_fg);
                            }
                        }
                        if dw_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Hold to whisper, or click to set as hotkey target")
                            .clicked()
                        {
                            let was_quick_click = mouse_whisper_pressed
                                .as_ref()
                                .filter(|(pid, _)| *pid == peer.peer_id)
                                .is_none_or(|(_, t0)| {
                                    t0.elapsed().as_millis() < MOUSE_WHISPER_HOLD_MS
                                });
                            if was_quick_click {
                                toggle_whisper_target = true;
                            }
                        }

                        if show_kick {
                            ui.add_space(6.0);
                            let (dk_rect, dk_resp) =
                                ui.allocate_exact_size(Vec2::new(inner_w, 26.0), Sense::click());
                            if ui.is_rect_visible(dk_rect) {
                                let dk_fill = if dk_resp.hovered() {
                                    t.danger_pill_hover
                                } else {
                                    t.danger_pill_bg
                                };
                                ui.painter().rect(
                                    dk_rect,
                                    Rounding::same(6.0),
                                    dk_fill,
                                    Stroke::new(1.0_f32, t.danger_text),
                                );
                                ui.painter().text(
                                    dk_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "Kick from Room",
                                    egui::FontId::proportional(11.5),
                                    t.danger_pill_text,
                                );
                            }
                            if dk_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Disconnect this member and block rejoin for this session")
                                .clicked()
                            {
                                kick_clicked = true;
                            }
                        }
                    });
            }
        });

    (
        toggle_expand,
        kick_clicked,
        toggle_whisper_target,
        pref_changed.then_some(updated_pref),
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::ThemeId;
    use crate::ui::theme::{apply_theme, set_active_theme};

    fn make_peers(n: usize) -> Vec<PeerDisplay> {
        let mut peers = vec![
            PeerDisplay {
                peer_id: 1,
                endpoint_id: "ep_yasin".into(),
                username: "Yasin".into(),
                muted: false,
                deafened: false,
                is_host: true,
                speaking: true,
            },
            PeerDisplay {
                peer_id: 2,
                endpoint_id: "ep_hinata".into(),
                username: "Hinata".into(),
                muted: false,
                deafened: false,
                is_host: false,
                speaking: false,
            },
        ];
        for idx in 3..=n {
            peers.push(PeerDisplay {
                peer_id: idx as u16,
                endpoint_id: format!("ep_{idx}"),
                username: format!("VeryLongPeerUsername_{idx}_ExceedingWidth"),
                muted: idx % 3 == 0,
                deafened: idx % 5 == 0,
                is_host: false,
                speaking: false,
            });
        }
        peers
    }

    #[test]
    fn sidebar_never_overflows_240px_and_peer_click_opens_volume_drawer() {
        for (theme_id, is_host, num_peers) in [
            (ThemeId::PureBlack, true, 2),
            (ThemeId::Daylight, false, 2),
            (ThemeId::MidnightViolet, true, 12),
            (ThemeId::NordicFrost, true, 2),
        ] {
            let ctx = egui::Context::default();
            set_active_theme(theme_id);
            apply_theme(&ctx, active_theme());

            let mut sidebar = SidebarState::default();
            let peers = make_peers(num_peers);
            let mut prefs = HashMap::new();
            let local_id = if is_host { 1 } else { 2 };
            let target_ep = if is_host { "ep_hinata" } else { "ep_yasin" };
            // First card (Yasin) starts around y=112..166; second card (Hinata) starts around y=174..228
            let click_pos = if is_host {
                Pos2::new(110.0, 200.0)
            } else {
                Pos2::new(110.0, 140.0)
            };

            let mut saw_pref_update = false;
            for step in 0..9 {
                let mut events = Vec::new();
                if step == 1 {
                    events.push(egui::Event::PointerMoved(click_pos));
                    events.push(egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    });
                } else if step == 2 {
                    events.push(egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                } else if step == 4 {
                    // Click near right end of slider (~175% volume)
                    let sl_rect = ctx
                        .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_last_slider_rect")))
                        .expect("slider rect recorded when drawer open");
                    let sl_pos = Pos2::new(sl_rect.right() - 18.0, sl_rect.center().y);
                    events.push(egui::Event::PointerMoved(sl_pos));
                    events.push(egui::Event::PointerButton {
                        pos: sl_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    });
                } else if step == 5 {
                    let sl_rect = ctx
                        .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_last_slider_rect")))
                        .unwrap();
                    let sl_pos = Pos2::new(sl_rect.right() - 18.0, sl_rect.center().y);
                    events.push(egui::Event::PointerButton {
                        pos: sl_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                } else if step == 6 {
                    // Click the "Mute for me" pill inside expanded drawer
                    let m_rect = ctx
                        .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_last_mute_rect")))
                        .expect("mute pill rect recorded when drawer open");
                    let mute_pos = m_rect.center();
                    events.push(egui::Event::PointerMoved(mute_pos));
                    events.push(egui::Event::PointerButton {
                        pos: mute_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    });
                } else if step == 7 {
                    let m_rect = ctx
                        .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_last_mute_rect")))
                        .unwrap();
                    let mute_pos = m_rect.center();
                    events.push(egui::Event::PointerButton {
                        pos: mute_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }

                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
                    events,
                    ..Default::default()
                };
                let empty_whisper = HashSet::new();
                let _ = ctx.run(raw, |ctx| {
                    egui::TopBottomPanel::top("hdr")
                        .exact_height(60.0)
                        .show(ctx, |_| {});
                    let sp = egui::SidePanel::left("ekip_sidebar")
                        .exact_width(240.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(egui::Frame::none().fill(active_theme().bg_sidebar))
                        .show(ctx, |ui| {
                            let act = render_sidebar(
                                ui,
                                &mut sidebar,
                                local_id,
                                if is_host { "Yasin" } else { "Hinata" },
                                false,
                                false,
                                false,
                                is_host,
                                false,
                                SpatialAudioMode::Wide,
                                None,
                                None,
                                &empty_whisper,
                                BitratePreset::High,
                                &peers,
                                &prefs,
                            );
                            if let SidebarAction::UpdatePeerPref { endpoint_id, pref } = act {
                                prefs.insert(endpoint_id, pref);
                                saw_pref_update = true;
                            }
                            assert!(
                                ui.min_rect().right() <= 240.5,
                                "{theme_id:?} step={step}: sidebar inner content overflowed 240px: {:?}",
                                ui.min_rect()
                            );
                        });
                    let cp = egui::CentralPanel::default()
                        .frame(egui::Frame::none().fill(active_theme().bg_main))
                        .show(ctx, |_| {});
                    assert!(
                        (sp.response.rect.width() - 240.0).abs() <= 0.5,
                        "{theme_id:?} step={step}: SidePanel width drifted: {:?}",
                        sp.response.rect
                    );
                    assert!(
                        (cp.response.rect.left() - 240.0).abs() <= 0.5,
                        "{theme_id:?} step={step}: CentralPanel shifted right (black strip): {:?}",
                        cp.response.rect
                    );
                });

                if step == 2 {
                    assert_eq!(
                        sidebar.selected_peer_endpoint_id.as_deref(),
                        Some(target_ep),
                        "{theme_id:?} clicking peer card must expand its volume drawer"
                    );
                }
            }
            assert!(
                saw_pref_update,
                "{theme_id:?} Slider and Mute-for-me inside expanded drawer must emit UpdatePeerPref"
            );
            assert!(
                prefs.get(target_ep).is_some_and(|p| p.volume_pct > 120),
                "{theme_id:?} Slider adjustment must increase peer volume_pct (>120%), got {:?}",
                prefs.get(target_ep)
            );
            assert!(
                prefs.get(target_ep).is_some_and(|p| p.local_muted),
                "{theme_id:?} Mute-for-me must mark peer local_muted=true"
            );
        }
    }

    #[test]
    fn host_kick_button_opens_kick_without_toggling_volume_drawer() {
        let ctx = egui::Context::default();
        set_active_theme(ThemeId::NordicFrost);
        apply_theme(&ctx, active_theme());
        let mut sidebar = SidebarState::default();
        let peers = make_peers(2);
        let prefs = HashMap::new();
        // Hinata row_rect.right() is around 220, kick_center_x is right - 32 = 188, row center y ~ 200
        let kick_pos = Pos2::new(188.0, 200.0);
        let mut saw_kick = None;

        for step in 0..3 {
            let mut events = Vec::new();
            if step == 1 {
                events.push(egui::Event::PointerMoved(kick_pos));
                events.push(egui::Event::PointerButton {
                    pos: kick_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            } else if step == 2 {
                events.push(egui::Event::PointerButton {
                    pos: kick_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::TopBottomPanel::top("hdr")
                    .exact_height(60.0)
                    .show(ctx, |_| {});
                let empty_whisper = HashSet::new();
                egui::SidePanel::left("ekip_sidebar")
                    .exact_width(240.0)
                    .resizable(false)
                    .show_separator_line(false)
                    .show(ctx, |ui| {
                        if let SidebarAction::KickPeer(pid) = render_sidebar(
                            ui,
                            &mut sidebar,
                            1,
                            "Yasin",
                            false,
                            false,
                            false,
                            true,
                            false,
                            SpatialAudioMode::Off,
                            None,
                            None,
                            &empty_whisper,
                            BitratePreset::High,
                            &peers,
                            &prefs,
                        ) {
                            saw_kick = Some(pid);
                        }
                    });
                egui::CentralPanel::default().show(ctx, |_| {});
            });
        }
        assert_eq!(saw_kick, Some(2));
        assert_eq!(sidebar.selected_peer_endpoint_id, None);
    }

    #[test]
    fn host_lock_toggle_and_expanded_drawer_kick_button_fit_sidebar() {
        let ctx = egui::Context::default();
        set_active_theme(ThemeId::Daylight);
        apply_theme(&ctx, active_theme());
        let peers = make_peers(2);
        let prefs = HashMap::new();
        let mut sidebar = SidebarState {
            selected_peer_endpoint_id: Some(peers[1].endpoint_id.clone()),
            ..Default::default()
        };
        let mut saw_lock = false;

        // 1. Click Host's Lock Room icon button in the Members header (right of title, left of "2 online" pill)
        // Members header right edge = 239, pill width ~60 -> pill left ~167, lock_rect ~ [137..161, 11..31] centered y=21+60=81
        let lock_pos = Pos2::new(150.0, 81.0);
        for step in 0..3 {
            let mut events = Vec::new();
            if step == 1 {
                events.push(egui::Event::PointerMoved(lock_pos));
                events.push(egui::Event::PointerButton {
                    pos: lock_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            } else if step == 2 {
                events.push(egui::Event::PointerButton {
                    pos: lock_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::TopBottomPanel::top("hdr")
                    .exact_height(60.0)
                    .show(ctx, |_| {});
                let empty_whisper = HashSet::new();
                let sp = egui::SidePanel::left("ekip_sidebar")
                    .exact_width(240.0)
                    .resizable(false)
                    .show_separator_line(false)
                    .show(ctx, |ui| {
                        if let SidebarAction::ToggleRoomLock(true) = render_sidebar(
                            ui,
                            &mut sidebar,
                            1,
                            "Yasin",
                            false,
                            false,
                            false,
                            true,
                            false,
                            SpatialAudioMode::Off,
                            None,
                            None,
                            &empty_whisper,
                            BitratePreset::High,
                            &peers,
                            &prefs,
                        ) {
                            saw_lock = true;
                        }
                        assert!(ui.min_rect().right() <= 240.5);
                    });
                assert!((sp.response.rect.width() - 240.0).abs() <= 0.5);
                egui::CentralPanel::default().show(ctx, |_| {});
            });
        }
        assert!(saw_lock, "Host Lock button in Members header must emit ToggleRoomLock(true)");
    }
}
