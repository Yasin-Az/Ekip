use std::time::{Duration, Instant};

use egui::{Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Rounding, Stroke, Vec2};

use crate::config_store::{HostAccessMode, SavedRoom};
use ekip_core::net::events::SessionState;
use ekip_core::protocol::auth::{generate_room_key, parse_room_key};
use crate::ui::rtl::format_display_text;
use crate::ui::icons::{
    draw_check_icon, draw_gear_icon, draw_refresh_icon, draw_win_close_icon,
    draw_win_minimize_icon, render_brand_logo, APP_VERSION, DEVELOPER_URL,
};
use crate::ui::semibold_font;
use crate::ui::settings::SettingsUpdateStatus;
use crate::ui::theme::active_theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectTab {
    Join,
    Host,
}

pub struct ConnectFormState {
    pub tab: ConnectTab,
    pub host_access_mode: HostAccessMode,
    pub room_code: String,
    pub room_key: String,
    pub show_room_key: bool,
    pub remember_room_key: bool,
    pub require_approval: bool,
    pub room_key_require_approval: bool,
    pub key_copied_until: Option<Instant>,
    pub status_error: Option<String>,
}

pub enum ConnectAction {
    None,
    StartHost {
        username: String,
        room_key: Option<String>,
        host_access_mode: HostAccessMode,
        require_approval: bool,
    },
    JoinRoom {
        username: String,
        room_code: String,
        room_key: Option<String>,
    },
    JoinSavedRoom {
        username: String,
        room_code: String,
    },
    RemoveSavedRoom(String),
    CancelConnect,
    CheckForUpdates,
    OpenUpdateModal,
    OpenSettings,
    MinimizeWindow,
    CloseWindow,
}

pub fn render_connect_screen(
    ui: &mut egui::Ui,
    username: &mut String,
    form: &mut ConnectFormState,
    session: &SessionState,
    saved_rooms: &[SavedRoom],
    warning_banner: Option<&str>,
    update_status: &SettingsUpdateStatus,
) -> ConnectAction {
    let t = active_theme();
    let mut action = ConnectAction::None;

    let available = ui.available_rect_before_wrap();
    ui.painter().rect_filled(available, Rounding::ZERO, t.bg_main);
    ui.painter().rect_stroke(
        available.shrink(0.5),
        Rounding::ZERO,
        Stroke::new(1.0_f32, t.window_border),
    );

    let is_busy = matches!(
        session,
        SessionState::WaitingForHost { .. }
            | SessionState::Connecting
            | SessionState::Authenticating
            | SessionState::WaitingForApproval
            | SessionState::Migrating { .. }
            | SessionState::ReconnectPaused { .. }
    );

    let pad_x = 24.0_f32;
    let pad_top = 18.0_f32;
    let footer_h = 34.0_f32;

    // Top-right button cluster occupies ~96px width inside header row; drag zone covers
    // the top margin + left/middle of the header row without overlapping interactive buttons.
    let top_drag_rect = Rect::from_min_max(
        available.min,
        Pos2::new(
            (available.right() - pad_x - 102.0).max(available.left() + 80.0),
            available.top() + pad_top + 40.0,
        ),
    );
    let drag_resp = ui.interact(
        top_drag_rect,
        ui.id().with("login_window_drag_region"),
        egui::Sense::click_and_drag(),
    );
    if drag_resp.drag_started_by(egui::PointerButton::Primary)
        || (drag_resp.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_pressed()))
    {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }

    let content_rect = Rect::from_min_max(
        Pos2::new(available.left() + pad_x, available.top() + pad_top),
        Pos2::new(
            (available.right() - pad_x).max(available.left() + pad_x + 120.0),
            (available.bottom() - footer_h).max(available.top() + pad_top + 120.0),
        ),
    );

    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(content_rect)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_width(content_rect.width());

            // Top row: Small Ekip logo + title + subtle subtitle on left; Settings, Minimize, Close on right
            ui.horizontal(|ui| {
                render_brand_logo(ui, Vec2::splat(34.0));
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new("Ekip")
                            .font(semibold_font(ui.ctx(), 19.5))
                            .color(t.text_primary),
                    );
                    ui.label(
                        RichText::new("Private voice & text chat")
                            .size(11.5)
                            .color(t.text_secondary),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // Close (×)
                    let (close_rect, close_resp) =
                        ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    let close_hov = close_resp.hovered();
                    if close_hov {
                        ui.painter().rect_filled(
                            close_rect,
                            Rounding::same(6.0),
                            t.danger_pill_hover,
                        );
                    }
                    draw_win_close_icon(
                        ui.painter(),
                        close_rect.shrink(6.5),
                        if close_hov {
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
                        action = ConnectAction::CloseWindow;
                    }

                    // Minimize (—)
                    let (min_rect, min_resp) =
                        ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    let min_hov = min_resp.hovered();
                    if min_hov {
                        ui.painter()
                            .rect_filled(min_rect, Rounding::same(6.0), t.bg_surface_hover);
                    }
                    draw_win_minimize_icon(
                        ui.painter(),
                        min_rect.shrink(6.5),
                        if min_hov {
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
                        action = ConnectAction::MinimizeWindow;
                    }

                    ui.add_space(2.0);

                    // Settings gear
                    let (gear_rect, gear_resp) =
                        ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    let gear_hov = gear_resp.hovered();
                    if gear_hov {
                        ui.painter()
                            .rect_filled(gear_rect, Rounding::same(6.0), t.bg_surface_hover);
                    }
                    draw_gear_icon(
                        ui.painter(),
                        gear_rect.shrink(5.5),
                        if gear_hov {
                            t.text_primary
                        } else {
                            t.text_secondary
                        },
                    );
                    if gear_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Settings")
                        .clicked()
                    {
                        action = ConnectAction::OpenSettings;
                    }
                });
            });

            if let Some(warn_msg) = warning_banner {
                ui.add_space(10.0);
                egui::Frame::none()
                    .fill(t.warn_bg)
                    .stroke(Stroke::new(1.0_f32, t.warn_border))
                    .rounding(Rounding::same(6.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(warn_msg).size(11.5).color(t.warn_text));
                    });
            }

            ui.add_space(12.0);

            // Center login form vertically inside remaining area when it fits comfortably
            let est_form_h = 330.0
                + if form.tab == ConnectTab::Join && !saved_rooms.is_empty() {
                    62.0
                } else {
                    0.0
                }
                + if form.status_error.is_some() { 26.0 } else { 0.0 };
            let avail_form_h = ui.available_height();
            let center_pad = ((avail_form_h - est_form_h) * 0.36).clamp(4.0, 48.0);

            egui::ScrollArea::vertical()
                .id_salt("connect_form_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(content_rect.width());
                    ui.add_space(center_pad);

                    ui.add_enabled_ui(!is_busy, |ui| {
                        // Sleek segmented control with centered text inside both tabs
                        render_segmented_tabs(ui, form);

                        ui.add_space(16.0);

                        // Username
                        field_label(ui, "Username");
                        if render_singleline_input(
                            ui,
                            "login_username_focused",
                            username,
                            "Enter username",
                            24,
                        ) {
                            action = trigger_submit(username, form);
                        }

                        // Minimal Recent pills row on Join tab when saved_rooms is non-empty
                        if form.tab == ConnectTab::Join && !saved_rooms.is_empty() {
                            ui.add_space(10.0);
                            field_label(ui, "Recent");
                            if let Some(act) = render_recent_pills(ui, username, form, saved_rooms)
                            {
                                action = act;
                            }
                        }

                        ui.add_space(10.0);

                        match form.tab {
                            ConnectTab::Join => {
                                field_label(ui, "EkipID");
                                if render_singleline_input(
                                    ui,
                                    "login_ekipid_focused",
                                    &mut form.room_code,
                                    "ekip1:<id>[@<relay>]",
                                    256,
                                ) {
                                    action = trigger_submit(username, form);
                                }

                                ui.add_space(10.0);
                                field_label(ui, "Room Key");
                                if render_join_room_key_field(ui, form) {
                                    action = trigger_submit(username, form);
                                }

                                ui.add_space(10.0);
                                ui.checkbox(&mut form.remember_room_key, "Remember Room Key");
                            }
                            ConnectTab::Host => {
                                field_label(ui, "Access Mode");
                                render_host_access_mode_tabs(ui, form);

                                ui.add_space(10.0);
                                match form.host_access_mode {
                                    HostAccessMode::Approval => {
                                        ui.label(
                                            RichText::new(
                                                "New peers must wait for your approval before receiving any room keys.",
                                            )
                                            .size(11.5)
                                            .color(t.text_secondary),
                                        );
                                        ui.add_space(6.0);
                                        ui.checkbox(
                                            &mut form.require_approval,
                                            "Require approval to join",
                                        )
                                        .on_hover_text(
                                            "When enabled, new peers stay in a waiting state until you Accept them.",
                                        );
                                    }
                                    HostAccessMode::RoomKey => {
                                        if form.room_key.trim().is_empty() {
                                            if let Ok(fresh) = generate_room_key() {
                                                form.room_key = (*fresh).clone();
                                            }
                                        }
                                        field_label(ui, "Room Key (256-bit)");
                                        if render_host_room_key_field(ui, form) {
                                            action = trigger_submit(username, form);
                                        }
                                        ui.add_space(8.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.checkbox(
                                                &mut form.remember_room_key,
                                                "Remember Room Key",
                                            );
                                            ui.add_space(8.0);
                                            ui.checkbox(
                                                &mut form.room_key_require_approval,
                                                "Also require host approval",
                                            );
                                        });
                                    }
                                }
                            }
                        }
                    });

                    if let Some(err) = &form.status_error {
                        ui.add_space(10.0);
                        ui.label(RichText::new(err).size(12.0).color(t.danger_text));
                    }

                    ui.add_space(16.0);

                    if is_busy {
                        let dots = match ((ui.input(|i| i.time) * 2.5) as usize) % 4 {
                            0 => "",
                            1 => ".",
                            2 => "..",
                            _ => "...",
                        };
                        let status_text = match session {
                            SessionState::WaitingForHost { attempt } => {
                                format!("Waiting for host{dots} (attempt {attempt})")
                            }
                            SessionState::Connecting => format!("Connecting{dots}"),
                            SessionState::Authenticating => format!("Authenticating{dots}"),
                            SessionState::WaitingForApproval => {
                                format!("Waiting for Host approval{dots}")
                            }
                            SessionState::Migrating { target_name } => {
                                format!("Migrating host to {target_name}{dots}")
                            }
                            SessionState::ReconnectPaused { reason, .. } => {
                                format!("Connection lost: {reason}")
                            }
                            _ => String::new(),
                        };
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(350));

                        egui::Frame::none()
                            .fill(t.bg_sidebar)
                            .stroke(Stroke::new(1.0_f32, t.accent))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(status_text)
                                            .size(12.5)
                                            .color(t.accent),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Cancel")
                                                        .size(12.0)
                                                        .color(t.text_primary),
                                                )
                                                .rounding(Rounding::same(6.0)),
                                            )
                                            .clicked()
                                        {
                                            action = ConnectAction::CancelConnect;
                                        }
                                    });
                                });
                            });
                    } else {
                        let cta_label = match form.tab {
                            ConnectTab::Join => "Connect",
                            ConnectTab::Host => "Start Hosting",
                        };
                        let (cta_rect, cta_resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 38.0),
                            egui::Sense::click(),
                        );
                        let cta_fill = if cta_resp.is_pointer_button_down_on() {
                            t.accent_active
                        } else if cta_resp.hovered() {
                            t.accent_hover
                        } else {
                            t.accent
                        };
                        ui.painter()
                            .rect_filled(cta_rect, Rounding::same(8.0), cta_fill);
                        let cta_galley = egui::WidgetText::from(
                            RichText::new(cta_label)
                                .size(14.0)
                                .strong()
                                .color(t.on_accent_text),
                        )
                        .into_galley(
                            ui,
                            Some(egui::TextWrapMode::Extend),
                            f32::INFINITY,
                            egui::TextStyle::Body,
                        );
                        ui.painter().galley(
                            Pos2::new(
                                cta_rect.center().x - cta_galley.size().x * 0.5,
                                cta_rect.center().y - cta_galley.size().y * 0.5,
                            ),
                            cta_galley,
                            t.on_accent_text,
                        );

                        if cta_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            action = trigger_submit(username, form);
                        }
                    }
                });
        },
    );

    // Minimal understated bottom footer cleanly aligned & centered at the bottom:
    // v1.6.x  •  [↻] Check for updates  •  Built by Yasin
    let footer_rect = Rect::from_min_max(
        Pos2::new(available.left(), (available.bottom() - 30.0).max(available.top())),
        available.right_bottom(),
    );
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(footer_rect), |ui| {
        ui.set_clip_rect(footer_rect);
        render_login_footer(ui, update_status, &mut action);
    });

    action
}

fn concise_login_update_error(message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    if lower.contains("offline") || lower.contains("timed out") || lower.contains("timeout") || lower.contains("dns") {
        "Offline / timed out".to_string()
    } else if lower.contains("rate limit") {
        "Rate limited".to_string()
    } else if lower.contains("not found") || lower.contains("404") {
        "Releases unavailable".to_string()
    } else {
        "Update check failed".to_string()
    }
}

fn render_login_footer(
    ui: &mut egui::Ui,
    update_status: &SettingsUpdateStatus,
    action: &mut ConnectAction,
) {
    let t = active_theme();
    let font = FontId::proportional(11.0);
    let cy = ui.max_rect().center().y;

    enum FooterUpdateVisual {
        Idle,
        Checking,
        UpToDate,
        Available(String),
        Downloading,
        Error(String, String),
    }

    let upd_vis = match update_status {
        SettingsUpdateStatus::Idle => FooterUpdateVisual::Idle,
        SettingsUpdateStatus::Checking => FooterUpdateVisual::Checking,
        SettingsUpdateStatus::UpToDate { .. } => FooterUpdateVisual::UpToDate,
        SettingsUpdateStatus::UpdateAvailable(rel) => {
            FooterUpdateVisual::Available(format!("Update {}", rel.tag_name))
        }
        SettingsUpdateStatus::Downloading { .. }
        | SettingsUpdateStatus::Verifying { .. }
        | SettingsUpdateStatus::Applying { .. } => FooterUpdateVisual::Downloading,
        SettingsUpdateStatus::Error { message, .. } => {
            FooterUpdateVisual::Error(concise_login_update_error(message), message.clone())
        }
    };

    let (upd_text, has_icon_or_spinner) = match &upd_vis {
        FooterUpdateVisual::Idle => ("Check for updates".to_string(), true),
        FooterUpdateVisual::Checking => ("Checking...".to_string(), true),
        FooterUpdateVisual::UpToDate => ("Up to date".to_string(), true),
        FooterUpdateVisual::Available(lbl) => (lbl.clone(), true),
        FooterUpdateVisual::Downloading => ("Updating...".to_string(), true),
        FooterUpdateVisual::Error(short, _) => (short.clone(), true),
    };

    let ver_str = format!("{APP_VERSION}  •  ");
    let mid_sep = "  •  ";
    let built_str = "Built by ";
    let dev_str = "Yasin";

    let ver_w = ui
        .painter()
        .layout_no_wrap(ver_str.clone(), font.clone(), t.text_muted)
        .size()
        .x;
    let upd_txt_w = ui
        .painter()
        .layout_no_wrap(upd_text.clone(), font.clone(), t.text_muted)
        .size()
        .x;
    let icon_gap_w = if has_icon_or_spinner { 15.0 } else { 0.0 };
    let upd_w = icon_gap_w + upd_txt_w;
    let mid_sep_w = ui
        .painter()
        .layout_no_wrap(mid_sep.to_string(), font.clone(), t.text_muted)
        .size()
        .x;
    let built_w = ui
        .painter()
        .layout_no_wrap(built_str.to_string(), font.clone(), t.text_muted)
        .size()
        .x;
    let dev_w = ui
        .painter()
        .layout_no_wrap(dev_str.to_string(), font.clone(), t.text_muted)
        .size()
        .x;

    let total_w = ver_w + upd_w + mid_sep_w + built_w + dev_w;
    #[cfg(test)]
    ui.memory_mut(|m| {
        m.data.insert_temp(egui::Id::new("test_login_footer_total_w"), total_w);
    });
    let start_x = ui.max_rect().left() + ((ui.max_rect().width() - total_w) * 0.5).max(8.0);
    let mut x = start_x;

    // 1. Version label + bullet
    ui.painter().text(
        Pos2::new(x, cy),
        Align2::LEFT_CENTER,
        ver_str,
        font.clone(),
        t.text_muted,
    );
    x += ver_w;

    // 2. Understated Update button / status
    let upd_rect = Rect::from_center_size(
        Pos2::new(x + upd_w * 0.5, cy),
        Vec2::new(upd_w + 4.0, 20.0),
    );
    #[cfg(test)]
    ui.memory_mut(|m| {
        m.data.insert_temp(egui::Id::new("test_login_footer_upd_rect"), upd_rect);
    });
    let clickable = !matches!(upd_vis, FooterUpdateVisual::Checking);
    let upd_resp = if clickable {
        ui.interact(upd_rect, ui.id().with("login_footer_update_btn"), egui::Sense::click())
    } else {
        ui.interact(upd_rect, ui.id().with("login_footer_update_btn"), egui::Sense::hover())
    };
    let upd_hov = clickable && upd_resp.hovered();
    let upd_col = match &upd_vis {
        FooterUpdateVisual::Idle => {
            if upd_hov {
                t.accent
            } else {
                t.text_muted
            }
        }
        FooterUpdateVisual::Checking => t.text_muted,
        FooterUpdateVisual::UpToDate => {
            if upd_hov {
                t.accent
            } else {
                t.accent_voice
            }
        }
        FooterUpdateVisual::Available(_) | FooterUpdateVisual::Downloading => {
            if upd_hov {
                t.accent_hover
            } else {
                t.accent_text
            }
        }
        FooterUpdateVisual::Error(_, _) => {
            if upd_hov {
                t.danger_pill_text
            } else {
                t.danger_text
            }
        }
    };

    if matches!(
        upd_vis,
        FooterUpdateVisual::Checking | FooterUpdateVisual::Downloading
    ) {
        let spin_rect = Rect::from_center_size(Pos2::new(x + 5.5, cy), Vec2::splat(10.5));
        let _ = ui.allocate_new_ui(egui::UiBuilder::new().max_rect(spin_rect), |ui| {
            ui.add(egui::Spinner::new().size(10.5).color(upd_col));
        });
    } else if matches!(upd_vis, FooterUpdateVisual::UpToDate) {
        let icon_rect = Rect::from_center_size(Pos2::new(x + 5.5, cy + 0.5), Vec2::splat(11.0));
        draw_check_icon(ui.painter(), icon_rect, upd_col);
    } else if has_icon_or_spinner {
        let icon_rect = Rect::from_center_size(Pos2::new(x + 5.5, cy + 0.5), Vec2::splat(11.0));
        draw_refresh_icon(ui.painter(), icon_rect, upd_col);
    }

    let upd_galley = ui
        .painter()
        .layout_no_wrap(upd_text, font.clone(), upd_col);
    let upd_text_pos = Pos2::new(x + icon_gap_w, cy - upd_galley.size().y * 0.5);
    let upd_galley_w = upd_galley.size().x;
    ui.painter().galley(upd_text_pos, upd_galley, upd_col);
    if upd_hov {
        let ul_y = upd_text_pos.y + 13.0;
        ui.painter().line_segment(
            [
                Pos2::new(upd_text_pos.x, ul_y),
                Pos2::new(upd_text_pos.x + upd_galley_w, ul_y),
            ],
            Stroke::new(1.0_f32, upd_col),
        );
    }

    let upd_resp = if clickable {
        upd_resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        upd_resp
    };
    let upd_resp = match &upd_vis {
        FooterUpdateVisual::Error(_, full_msg) => {
            upd_resp.on_hover_text(format!("{full_msg}\n\nClick to retry"))
        }
        FooterUpdateVisual::Idle => upd_resp.on_hover_text("Check GitHub Releases for updates"),
        FooterUpdateVisual::UpToDate => upd_resp.on_hover_text("Click to check again"),
        FooterUpdateVisual::Available(_) | FooterUpdateVisual::Downloading => {
            upd_resp.on_hover_text("Open update details")
        }
        FooterUpdateVisual::Checking => upd_resp,
    };
    if upd_resp.clicked() {
        match upd_vis {
            FooterUpdateVisual::Available(_) | FooterUpdateVisual::Downloading => {
                *action = ConnectAction::OpenUpdateModal;
            }
            FooterUpdateVisual::Idle
            | FooterUpdateVisual::UpToDate
            | FooterUpdateVisual::Error(_, _) => {
                *action = ConnectAction::CheckForUpdates;
            }
            FooterUpdateVisual::Checking => {}
        }
    }
    x += upd_w;

    // 3. Bullet + "Built by "
    ui.painter().text(
        Pos2::new(x, cy),
        Align2::LEFT_CENTER,
        mid_sep,
        font.clone(),
        t.text_muted,
    );
    x += mid_sep_w;
    ui.painter().text(
        Pos2::new(x, cy),
        Align2::LEFT_CENTER,
        built_str,
        font.clone(),
        t.text_muted,
    );
    x += built_w;

    // 4. Developer credit link "Yasin"
    let link_rect = Rect::from_center_size(Pos2::new(x + dev_w * 0.5, cy), Vec2::new(dev_w + 4.0, 20.0));
    let link_resp = ui
        .interact(link_rect, ui.id().with("lobby_dev_credit"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let link_col = if link_resp.hovered() {
        t.accent
    } else {
        t.text_muted
    };
    let dev_galley = ui
        .painter()
        .layout_no_wrap(dev_str.to_string(), font, link_col);
    let dev_pos = Pos2::new(x, cy - dev_galley.size().y * 0.5);
    let dev_galley_w = dev_galley.size().x;
    ui.painter().galley(dev_pos, dev_galley, link_col);
    if link_resp.hovered() {
        let ul_y = dev_pos.y + 13.0;
        ui.painter().line_segment(
            [Pos2::new(dev_pos.x, ul_y), Pos2::new(dev_pos.x + dev_galley_w, ul_y)],
            Stroke::new(1.0_f32, link_col),
        );
    }
    if link_resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(DEVELOPER_URL));
    }
}

fn field_label(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(11.5).color(active_theme().text_muted));
    ui.add_space(4.0);
}

fn render_singleline_input(
    ui: &mut egui::Ui,
    focus_salt: &str,
    value: &mut String,
    hint: &str,
    char_limit: usize,
) -> bool {
    let t = active_theme();
    let mut submitted = false;
    let total_w = ui.available_width();
    let focus_id = ui.id().with(focus_salt);
    let was_focused = ui.memory(|m| m.data.get_temp::<bool>(focus_id).unwrap_or(false));
    let border_col = if was_focused {
        t.accent
    } else {
        t.border_subtle
    };

    let mut now_focused = false;
    egui::Frame::none()
        .fill(t.bg_input)
        .stroke(Stroke::new(1.0_f32, border_col))
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(8.0, 0.0))
        .show(ui, |ui| {
            ui.set_width((total_w - 16.0).max(80.0));
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                let edit_w = ui.available_width().max(60.0);
                let edit = egui::TextEdit::singleline(value)
                    .hint_text(RichText::new(hint).color(t.text_muted))
                    .frame(false)
                    .char_limit(char_limit)
                    .desired_width(edit_w);
                let resp = ui.add_sized([edit_w, 26.0], edit);
                now_focused = resp.has_focus();
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }
            });
        });
    ui.memory_mut(|m| m.data.insert_temp(focus_id, now_focused));
    submitted
}

fn render_segmented_tabs(ui: &mut egui::Ui, form: &mut ConnectFormState) {
    let t = active_theme();
    let total_w = ui.available_width();
    let track_h = 34.0_f32;
    let (track_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, track_h), egui::Sense::hover());

    ui.painter().rect(
        track_rect,
        Rounding::same(8.0),
        t.bg_sidebar,
        Stroke::new(1.0_f32, t.border_subtle),
    );

    let pad = 3.0_f32;
    let half_w = ((track_rect.width() - pad * 3.0) * 0.5).max(40.0);
    let seg_h = track_rect.height() - pad * 2.0;

    let join_rect = Rect::from_min_size(
        Pos2::new(track_rect.left() + pad, track_rect.top() + pad),
        Vec2::new(half_w, seg_h),
    );
    let host_rect = Rect::from_min_size(
        Pos2::new(join_rect.right() + pad, track_rect.top() + pad),
        Vec2::new(half_w, seg_h),
    );

    let segments = [
        (ConnectTab::Join, "Join Room", join_rect, "seg_tab_join"),
        (ConnectTab::Host, "Host Room", host_rect, "seg_tab_host"),
    ];

    for (tab, label, rect, id_salt) in segments {
        let active = form.tab == tab;
        let resp = ui
            .interact(rect, ui.id().with(id_salt), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = if active {
            t.accent
        } else if resp.hovered() {
            t.bg_surface
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, Rounding::same(6.0), fill);
        }
        let text_col = if active {
            t.on_accent_text
        } else if resp.hovered() {
            t.text_primary
        } else {
            t.text_secondary
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            text_col,
        );
        if resp.clicked() {
            form.tab = tab;
            form.status_error = None;
        }
    }
}

fn render_host_access_mode_tabs(ui: &mut egui::Ui, form: &mut ConnectFormState) {
    let t = active_theme();
    let total_w = ui.available_width();
    let track_h = 30.0_f32;
    let (track_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, track_h), egui::Sense::hover());

    ui.painter().rect(
        track_rect,
        Rounding::same(7.0),
        t.bg_sidebar,
        Stroke::new(1.0_f32, t.border_subtle),
    );

    let pad = 3.0_f32;
    let half_w = ((track_rect.width() - pad * 3.0) * 0.5).max(40.0);
    let seg_h = track_rect.height() - pad * 2.0;

    let app_rect = Rect::from_min_size(
        Pos2::new(track_rect.left() + pad, track_rect.top() + pad),
        Vec2::new(half_w, seg_h),
    );
    let key_rect = Rect::from_min_size(
        Pos2::new(app_rect.right() + pad, track_rect.top() + pad),
        Vec2::new(half_w, seg_h),
    );

    let segments = [
        (HostAccessMode::Approval, "Host Approval", app_rect, "seg_access_approval"),
        (HostAccessMode::RoomKey, "Room Key (256-bit)", key_rect, "seg_access_key"),
    ];

    for (mode, label, rect, id_salt) in segments {
        let active = form.host_access_mode == mode;
        let resp = ui
            .interact(rect, ui.id().with(id_salt), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = if active {
            t.accent_bg
        } else if resp.hovered() {
            t.bg_surface
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, Rounding::same(5.0), fill);
        }
        if active {
            ui.painter()
                .rect_stroke(rect, Rounding::same(5.0), Stroke::new(1.0_f32, t.accent));
        }
        let text_col = if active {
            t.accent_text
        } else if resp.hovered() {
            t.text_primary
        } else {
            t.text_secondary
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.8),
            text_col,
        );
        if resp.clicked() {
            form.host_access_mode = mode;
            form.status_error = None;
            if mode == HostAccessMode::RoomKey && form.room_key.trim().is_empty() {
                if let Ok(fresh) = generate_room_key() {
                    form.room_key = (*fresh).clone();
                }
            }
        }
    }
}

fn render_join_room_key_field(ui: &mut egui::Ui, form: &mut ConnectFormState) -> bool {
    let t = active_theme();
    let mut submitted = false;
    let total_w = ui.available_width();
    let focus_id = ui.id().with("login_rk_join_focused");
    let was_focused = ui.memory(|m| m.data.get_temp::<bool>(focus_id).unwrap_or(false));
    let border_col = if was_focused {
        t.accent
    } else {
        t.border_subtle
    };

    egui::Frame::none()
        .fill(t.bg_input)
        .stroke(Stroke::new(1.0_f32, border_col))
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(8.0, 0.0))
        .show(ui, |ui| {
            ui.set_width((total_w - 16.0).max(80.0));
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                let toggle_w = 42.0_f32;
                let edit_w = (ui.available_width() - toggle_w - 4.0).max(60.0);
                let key_edit = egui::TextEdit::singleline(&mut form.room_key)
                    .password(!form.show_room_key)
                    .hint_text(
                        RichText::new("Room Key (optional — leave empty for Host Approval)")
                            .color(t.text_muted),
                    )
                    .frame(false)
                    .char_limit(64)
                    .desired_width(edit_w);
                let resp = ui.add_sized([edit_w, 26.0], key_edit);
                let now_focused = resp.has_focus();
                ui.memory_mut(|m| m.data.insert_temp(focus_id, now_focused));
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }

                let toggle_txt = if form.show_room_key { "Hide" } else { "Show" };
                let toggle_resp = ui
                    .add_sized(
                        [toggle_w, 24.0],
                        egui::Button::new(RichText::new(toggle_txt).size(11.5).color(t.text_secondary))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(4.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if toggle_resp.clicked() {
                    form.show_room_key = !form.show_room_key;
                }
            });
        });

    submitted
}

fn render_host_room_key_field(ui: &mut egui::Ui, form: &mut ConnectFormState) -> bool {
    let t = active_theme();
    let mut submitted = false;
    let total_w = ui.available_width();
    let focus_id = ui.id().with("login_rk_host_focused");
    let was_focused = ui.memory(|m| m.data.get_temp::<bool>(focus_id).unwrap_or(false));
    let border_col = if was_focused {
        t.accent
    } else {
        t.border_subtle
    };

    let copied = form.key_copied_until.is_some_and(|u| Instant::now() < u);
    if copied {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }

    egui::Frame::none()
        .fill(t.bg_input)
        .stroke(Stroke::new(1.0_f32, border_col))
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(8.0, 0.0))
        .show(ui, |ui| {
            ui.set_width((total_w - 16.0).max(80.0));
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let btns_w = 38.0 + 46.0 + 34.0 + 9.0;
                let edit_w = (ui.available_width() - btns_w).max(60.0);
                let key_edit = egui::TextEdit::singleline(&mut form.room_key)
                    .password(!form.show_room_key)
                    .hint_text(RichText::new("ekipk1:...").color(t.text_muted))
                    .frame(false)
                    .char_limit(64)
                    .desired_width(edit_w);
                let resp = ui.add_sized([edit_w, 26.0], key_edit);
                let now_focused = resp.has_focus();
                ui.memory_mut(|m| m.data.insert_temp(focus_id, now_focused));
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }

                let toggle_txt = if form.show_room_key { "Hide" } else { "Show" };
                if ui
                    .add_sized(
                        [38.0, 24.0],
                        egui::Button::new(RichText::new(toggle_txt).size(11.0).color(t.text_secondary))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(4.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    form.show_room_key = !form.show_room_key;
                }

                let copy_lbl = if copied { "Copied" } else { "Copy" };
                let copy_col = if copied { t.accent_voice } else { t.accent_text };
                if ui
                    .add_sized(
                        [46.0, 24.0],
                        egui::Button::new(RichText::new(copy_lbl).size(11.0).color(copy_col))
                            .fill(t.bg_surface)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .rounding(Rounding::same(4.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Copy Room Key to share out-of-band (never embedded in EkipID QR)")
                    .clicked()
                    && !form.room_key.trim().is_empty()
                {
                    ui.ctx().copy_text(form.room_key.trim().to_string());
                    form.key_copied_until = Some(Instant::now() + Duration::from_secs(2));
                }

                if ui
                    .add_sized(
                        [34.0, 24.0],
                        egui::Button::new(RichText::new("New").size(11.0).color(t.text_secondary))
                            .fill(t.bg_surface)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .rounding(Rounding::same(4.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Generate a fresh 256-bit Room Key")
                    .clicked()
                {
                    match generate_room_key() {
                        Ok(fresh) => {
                            form.room_key = (*fresh).clone();
                            form.key_copied_until = None;
                            form.status_error = None;
                        }
                        Err(e) => {
                            form.status_error = Some(format!("Failed generating key: {e}"));
                        }
                    }
                }
            });
        });

    submitted
}

fn render_recent_pills(
    ui: &mut egui::Ui,
    username: &str,
    form: &mut ConnectFormState,
    saved_rooms: &[SavedRoom],
) -> Option<ConnectAction> {
    let t = active_theme();
    let mut action = None;

    egui::ScrollArea::vertical()
        .id_salt("recent_rooms_pills_scroll")
        .max_height(66.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

                for room in saved_rooms {
                    let pill_hov_id = ui.id().with(("recent_pill_hov", &room.room_code));
                    let is_hov = ui.memory(|m| m.data.get_temp::<bool>(pill_hov_id).unwrap_or(false));
                    let fill = if is_hov { t.bg_surface_hover } else { t.bg_surface };

                    let mut pill_hovered = false;
                    let mut remove_hovered = false;

                    egui::Frame::none()
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, t.border_subtle))
                        .rounding(Rounding::same(12.0))
                        .inner_margin(egui::Margin::symmetric(9.0, 4.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;

                                let label_text = format_display_text(&room.display_label());
                                let font = FontId::proportional(12.0);
                                let galley = ui.painter().layout_no_wrap(
                                    label_text,
                                    font,
                                    t.text_primary,
                                );
                                let max_label_w = 150.0_f32;
                                let text_w = galley.size().x.min(max_label_w);
                                let pill_main_w = 8.0 + 5.0 + text_w;
                                let row_h = 16.0_f32;

                                let (main_rect, main_resp) = ui.allocate_exact_size(
                                    Vec2::new(pill_main_w, row_h),
                                    egui::Sense::click(),
                                );
                                pill_hovered = main_resp.hovered();

                                // Subtle dot
                                let dot_center = Pos2::new(main_rect.left() + 3.5, main_rect.center().y);
                                ui.painter().circle_filled(dot_center, 2.5, t.accent_voice);

                                // Clipped host name / fallback
                                let text_clip = Rect::from_min_max(
                                    Pos2::new(main_rect.left() + 11.0, main_rect.top()),
                                    main_rect.right_bottom(),
                                );
                                ui.painter().with_clip_rect(text_clip).galley(
                                    Pos2::new(
                                        text_clip.left(),
                                        main_rect.center().y - galley.size().y * 0.5,
                                    ),
                                    galley,
                                    t.text_primary,
                                );

                                let main_resp = main_resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(&room.room_code);
                                if main_resp.clicked() {
                                    let clean_user = username.trim();
                                    if clean_user.is_empty() {
                                        form.status_error =
                                            Some("Please enter a username.".into());
                                    } else {
                                        form.status_error = None;
                                        action = Some(ConnectAction::JoinSavedRoom {
                                            username: clean_user.to_string(),
                                            room_code: room.room_code.clone(),
                                        });
                                    }
                                }

                                // Subtle remove button (×)
                                let (x_rect, x_resp) = ui.allocate_exact_size(
                                    Vec2::new(14.0, row_h),
                                    egui::Sense::click(),
                                );
                                remove_hovered = x_resp.hovered();
                                let x_col = if remove_hovered {
                                    t.text_primary
                                } else {
                                    t.text_muted
                                };
                                ui.painter().text(
                                    x_rect.center(),
                                    Align2::CENTER_CENTER,
                                    "×",
                                    FontId::proportional(12.5),
                                    x_col,
                                );
                                if x_resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Remove")
                                    .clicked()
                                {
                                    action = Some(ConnectAction::RemoveSavedRoom(
                                        room.room_code.clone(),
                                    ));
                                }
                            });
                        });

                    ui.memory_mut(|m| {
                        m.data.insert_temp(pill_hov_id, pill_hovered || remove_hovered)
                    });
                }
            });
        });

    action
}

fn trigger_submit(username: &str, form: &mut ConnectFormState) -> ConnectAction {
    let clean_user = username.trim();
    if clean_user.is_empty() {
        form.status_error = Some("Please enter a username.".into());
        return ConnectAction::None;
    }

    form.status_error = None;
    match form.tab {
        ConnectTab::Join => {
            if form.room_code.trim().is_empty() {
                form.status_error = Some("Please enter an EkipID.".into());
                return ConnectAction::None;
            }
            let key_trimmed = form.room_key.trim();
            let room_key = if key_trimmed.is_empty() {
                None
            } else if let Err(err) = parse_room_key(key_trimmed) {
                form.status_error = Some(err.to_string());
                return ConnectAction::None;
            } else {
                Some(key_trimmed.to_string())
            };
            ConnectAction::JoinRoom {
                username: clean_user.to_string(),
                room_code: form.room_code.trim().to_string(),
                room_key,
            }
        }
        ConnectTab::Host => match form.host_access_mode {
            HostAccessMode::Approval => ConnectAction::StartHost {
                username: clean_user.to_string(),
                room_key: None,
                host_access_mode: HostAccessMode::Approval,
                require_approval: form.require_approval,
            },
            HostAccessMode::RoomKey => {
                let key_trimmed = form.room_key.trim();
                if let Err(err) = parse_room_key(key_trimmed) {
                    form.status_error = Some(err.to_string());
                    return ConnectAction::None;
                }
                ConnectAction::StartHost {
                    username: clean_user.to_string(),
                    room_key: Some(key_trimmed.to_string()),
                    host_access_mode: HostAccessMode::RoomKey,
                    require_approval: form.room_key_require_approval,
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_form(tab: ConnectTab) -> ConnectFormState {
        ConnectFormState {
            tab,
            host_access_mode: HostAccessMode::Approval,
            room_code: String::new(),
            room_key: String::new(),
            show_room_key: false,
            remember_room_key: false,
            require_approval: true,
            room_key_require_approval: false,
            key_copied_until: None,
            status_error: None,
        }
    }

    #[test]
    fn empty_username_cannot_host_or_join() {
        let mut form = sample_form(ConnectTab::Host);
        form.room_code = "ekip1:test123".into();
        assert!(matches!(trigger_submit("   ", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());

        form.tab = ConnectTab::Join;
        form.status_error = None;
        assert!(matches!(trigger_submit("", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());
    }

    #[test]
    fn room_key_validation_and_host_access_modes_work_cleanly() {
        let mut form = sample_form(ConnectTab::Host);
        form.host_access_mode = HostAccessMode::Approval;
        match trigger_submit("HostUser", &mut form) {
            ConnectAction::StartHost {
                room_key,
                require_approval,
                host_access_mode,
                ..
            } => {
                assert!(room_key.is_none());
                assert!(require_approval);
                assert_eq!(host_access_mode, HostAccessMode::Approval);
            }
            _ => panic!("expected StartHost Approval"),
        }

        // RoomKey mode rejects invalid/weak key
        form.host_access_mode = HostAccessMode::RoomKey;
        form.room_key = "weak-password".into();
        assert!(matches!(trigger_submit("HostUser", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());

        // RoomKey mode accepts valid 256-bit key and respects secondary approval flag
        let valid_key = generate_room_key().unwrap().to_string();
        form.room_key = valid_key.clone();
        form.room_key_require_approval = false;
        match trigger_submit("HostUser", &mut form) {
            ConnectAction::StartHost {
                room_key,
                require_approval,
                host_access_mode,
                ..
            } => {
                assert_eq!(room_key.as_deref(), Some(valid_key.as_str()));
                assert!(!require_approval);
                assert_eq!(host_access_mode, HostAccessMode::RoomKey);
            }
            _ => panic!("expected StartHost RoomKey"),
        }

        // Join rejects malformed key
        form.tab = ConnectTab::Join;
        form.room_code = "ekip1:hostid".into();
        form.room_key = "not-a-key".into();
        assert!(matches!(trigger_submit("Peer", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());
    }

    #[test]
    fn connect_screen_renders_compact_join_and_host_tabs_cleanly() {
        let ctx = egui::Context::default();
        let mut username = "TestUser".to_string();
        let mut form = sample_form(ConnectTab::Join);
        let saved = vec![
            SavedRoom {
                room_name: "TestHost".into(),
                room_code: "ekip1:88cad123456789".into(),
                last_joined: 100,
            },
            SavedRoom {
                room_name: "Ekip Squad".into(),
                room_code: "ekip1:abcdef12345678".into(),
                last_joined: 90,
            },
        ];

        for theme in crate::config_store::ThemeId::ALL {
            crate::ui::theme::set_active_theme(theme);
            crate::ui::theme::apply_theme(&ctx, active_theme());
            for status in [
                SettingsUpdateStatus::Idle,
                SettingsUpdateStatus::Checking,
                SettingsUpdateStatus::UpToDate {
                    current_version: APP_VERSION.to_string(),
                    latest_tag: Some(APP_VERSION.to_string()),
                    releases_url: crate::updater::releases_page_url(),
                },
                SettingsUpdateStatus::Error {
                    message: "Offline or network timeout while checking releases".into(),
                    release_url: crate::updater::releases_page_url(),
                },
            ] {
                for tab in [ConnectTab::Join, ConnectTab::Host] {
                    form.tab = tab;
                    let raw = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 540.0))),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::none().fill(active_theme().bg_main))
                            .show(ctx, |ui| {
                                let _ = render_connect_screen(
                                    ui,
                                    &mut username,
                                    &mut form,
                                    &SessionState::Disconnected,
                                    &saved,
                                    None,
                                    &status,
                                );
                            });
                    });
                    let fw = ctx
                        .memory(|m| m.data.get_temp::<f32>(egui::Id::new("test_login_footer_total_w")))
                        .unwrap_or(0.0);
                    assert!(
                        fw > 100.0 && fw <= 390.0,
                        "{theme:?} {tab:?} footer width should fit cleanly centered inside 420px window, got {fw}"
                    );
                }
            }
        }
    }

    #[test]
    fn clicking_login_footer_check_for_updates_triggers_action() {
        let ctx = egui::Context::default();
        let mut username = "TestUser".to_string();
        let mut form = sample_form(ConnectTab::Join);
        let mut clicked_check = false;

        for step in 0..3 {
            let mut events = Vec::new();
            if step == 1 {
                let r = ctx
                    .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_login_footer_upd_rect")))
                    .expect("footer update rect recorded");
                let pos = r.center();
                events.push(egui::Event::PointerMoved(pos));
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            } else if step == 2 {
                let r = ctx
                    .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_login_footer_upd_rect")))
                    .unwrap();
                let pos = r.center();
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 540.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(active_theme().bg_main))
                    .show(ctx, |ui| {
                        let act = render_connect_screen(
                            ui,
                            &mut username,
                            &mut form,
                            &SessionState::Disconnected,
                            &[],
                            None,
                            &SettingsUpdateStatus::Idle,
                        );
                        if matches!(act, ConnectAction::CheckForUpdates) {
                            clicked_check = true;
                        }
                    });
            });
        }
        assert!(clicked_check);
    }
}
