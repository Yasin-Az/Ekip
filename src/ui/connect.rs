use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Stroke, Vec2};

use crate::config::SavedRoom;
use crate::net::events::SessionState;
use crate::ui::bidi::format_display_text;
use crate::ui::icons::{
    draw_gear_icon, render_brand_logo, ACCENT_CYAN, ACCENT_TEAL_BG, ACCENT_TEAL_TEXT, AMBER_WARN,
    APP_VERSION, BG_ELEVATED, BG_MAIN, BG_SIDEBAR, BORDER_SUBTLE, DANGER_RED, DEVELOPER_URL,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectTab {
    Join,
    Host,
}

pub struct ConnectFormState {
    pub tab: ConnectTab,
    pub room_code: String,
    pub room_name: String,
    pub password: String,
    pub show_password: bool,
    pub remember_password: bool,
    pub status_error: Option<String>,
}

pub enum ConnectAction {
    None,
    StartHost {
        username: String,
        room_name: String,
        password: String,
    },
    JoinRoom {
        username: String,
        room_code: String,
        password: String,
    },
    JoinSavedRoom {
        username: String,
        room_code: String,
    },
    RemoveSavedRoom(String),
    CancelConnect,
    OpenSettings,
}

pub fn render_connect_screen(
    ui: &mut egui::Ui,
    username: &mut String,
    form: &mut ConnectFormState,
    session: &SessionState,
    saved_rooms: &[SavedRoom],
    warning_banner: Option<&str>,
) -> ConnectAction {
    let mut action = ConnectAction::None;

    let available = ui.available_rect_before_wrap();
    ui.painter().rect_filled(available, Rounding::ZERO, BG_MAIN);

    let is_busy = matches!(
        session,
        SessionState::WaitingForHost { .. }
            | SessionState::Connecting
            | SessionState::Authenticating
    );

    ui.vertical_centered(|ui| {
        let est_h = if form.tab == ConnectTab::Join && !saved_rooms.is_empty() {
            580.0
        } else {
            480.0
        };
        let top_pad = ((available.height() - est_h) * 0.35).max(16.0);
        ui.add_space(top_pad);

        egui::Frame::none()
            .fill(BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(12.0))
            .inner_margin(egui::Margin::same(22.0))
            .show(ui, |ui| {
                ui.set_width(390.0);

                // Top row: Logo + Title + Settings gear
                ui.horizontal(|ui| {
                    render_brand_logo(ui, Vec2::splat(40.0));
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Ekip")
                                .size(22.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new("Private voice & text chat")
                                .size(12.0)
                                .color(TEXT_SECONDARY),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (gear_rect, gear_resp) =
                            ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::click());
                        let col = if gear_resp.hovered() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        };
                        ui.painter().rect(
                            gear_rect,
                            Rounding::same(6.0),
                            if gear_resp.hovered() {
                                Color32::from_rgb(0x25, 0x2B, 0x36)
                            } else {
                                Color32::TRANSPARENT
                            },
                            Stroke::new(1.0_f32, BORDER_SUBTLE),
                        );
                        draw_gear_icon(ui.painter(), gear_rect.shrink(6.0), col);
                        if gear_resp.on_hover_text("Settings").clicked() {
                            action = ConnectAction::OpenSettings;
                        }
                    });
                });

                if let Some(warn_msg) = warning_banner {
                    ui.add_space(10.0);
                    egui::Frame::none()
                        .fill(Color32::from_rgba_premultiplied(38, 25, 4, 48))
                        .stroke(Stroke::new(1.0_f32, AMBER_WARN))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(warn_msg).size(12.0).color(AMBER_WARN));
                        });
                }

                ui.add_space(16.0);

                // Segmented toggle: [ Join Room ] | [ Host Room ]
                ui.add_enabled_ui(!is_busy, |ui| {
                    ui.columns(2, |cols| {
                        let join_active = form.tab == ConnectTab::Join;
                        let host_active = form.tab == ConnectTab::Host;

                        let join_btn = egui::Button::new(
                            RichText::new("Join Room")
                                .color(if join_active { BG_MAIN } else { TEXT_SECONDARY })
                                .strong(),
                        )
                        .fill(if join_active { ACCENT_CYAN } else { BG_SIDEBAR })
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(7.0))
                        .min_size(Vec2::new(cols[0].available_width(), 34.0));

                        if cols[0].add(join_btn).clicked() {
                            form.tab = ConnectTab::Join;
                            form.status_error = None;
                        }

                        let host_btn = egui::Button::new(
                            RichText::new("Host Room")
                                .color(if host_active { BG_MAIN } else { TEXT_SECONDARY })
                                .strong(),
                        )
                        .fill(if host_active { ACCENT_CYAN } else { BG_SIDEBAR })
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(7.0))
                        .min_size(Vec2::new(cols[1].available_width(), 34.0));

                        if cols[1].add(host_btn).clicked() {
                            form.tab = ConnectTab::Host;
                            form.status_error = None;
                        }
                    });

                    ui.add_space(12.0);

                    // Username
                    ui.label(RichText::new("Username").size(12.0).color(TEXT_SECONDARY));
                    ui.add_space(4.0);
                    let name_edit = egui::TextEdit::singleline(username)
                        .hint_text("Your display name")
                        .char_limit(24)
                        .desired_width(f32::INFINITY);
                    ui.add_sized([ui.available_width(), 32.0], name_edit);

                    ui.add_space(10.0);

                    // Saved Rooms 1-Click Rejoin list on Join tab
                    if form.tab == ConnectTab::Join && !saved_rooms.is_empty() {
                        ui.label(
                            RichText::new("Saved Rooms (1-Click Rejoin)")
                                .size(11.5)
                                .strong()
                                .color(ACCENT_TEAL_TEXT),
                        );
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("saved_rooms_scroll")
                            .max_height(112.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for room in saved_rooms {
                                    egui::Frame::none()
                                        .fill(BG_SIDEBAR)
                                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                        .rounding(Rounding::same(7.0))
                                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_max_width(220.0);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format_display_text(
                                                                &room.room_name,
                                                            ))
                                                            .size(12.5)
                                                            .strong()
                                                            .color(TEXT_PRIMARY),
                                                        )
                                                        .truncate(),
                                                    );
                                                    let short: String =
                                                        room.room_code.chars().take(24).collect();
                                                    ui.label(
                                                        RichText::new(format!("{short}..."))
                                                            .size(10.5)
                                                            .monospace()
                                                            .color(TEXT_SECONDARY),
                                                    );
                                                });
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("×")
                                                                        .size(12.0)
                                                                        .color(TEXT_SECONDARY),
                                                                )
                                                                .min_size(Vec2::new(24.0, 24.0))
                                                                .rounding(Rounding::same(5.0)),
                                                            )
                                                            .on_hover_text("Remove saved room")
                                                            .clicked()
                                                        {
                                                            action = ConnectAction::RemoveSavedRoom(
                                                                room.room_code.clone(),
                                                            );
                                                        }

                                                        let join_btn = egui::Button::new(
                                                            RichText::new("Join")
                                                                .size(12.0)
                                                                .strong()
                                                                .color(ACCENT_TEAL_TEXT),
                                                        )
                                                        .fill(ACCENT_TEAL_BG)
                                                        .stroke(Stroke::new(1.0_f32, ACCENT_CYAN))
                                                        .rounding(Rounding::same(6.0))
                                                        .min_size(Vec2::new(56.0, 26.0));
                                                        if ui.add(join_btn).clicked() {
                                                            let clean_user = username.trim();
                                                            if clean_user.is_empty() {
                                                                form.status_error = Some(
                                                                    "Please enter a username."
                                                                        .into(),
                                                                );
                                                            } else {
                                                                form.status_error = None;
                                                                action =
                                                                    ConnectAction::JoinSavedRoom {
                                                                        username: clean_user
                                                                            .to_string(),
                                                                        room_code: room
                                                                            .room_code
                                                                            .clone(),
                                                                    };
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(4.0);
                                }
                            });
                        ui.add_space(6.0);
                    }

                    match form.tab {
                        ConnectTab::Join => {
                            ui.label(RichText::new("Room Code").size(12.0).color(TEXT_SECONDARY));
                            ui.add_space(4.0);
                            let code_edit = egui::TextEdit::singleline(&mut form.room_code)
                                .hint_text("ekip1:<endpoint_id>[@<relay>]")
                                .desired_width(f32::INFINITY);
                            ui.add_sized([ui.available_width(), 32.0], code_edit);
                        }
                        ConnectTab::Host => {
                            ui.label(RichText::new("Room Name").size(12.0).color(TEXT_SECONDARY));
                            ui.add_space(4.0);
                            let room_edit = egui::TextEdit::singleline(&mut form.room_name)
                                .hint_text("Ekip Squad")
                                .char_limit(32)
                                .desired_width(f32::INFINITY);
                            ui.add_sized([ui.available_width(), 32.0], room_edit);
                        }
                    }

                    ui.add_space(10.0);

                    // Password with show/hide
                    ui.label(
                        RichText::new("Room Password").size(12.0).color(TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let pw_w = ui.available_width() - 56.0;
                        let pw_edit = egui::TextEdit::singleline(&mut form.password)
                            .password(!form.show_password)
                            .hint_text("Required room password")
                            .desired_width(pw_w);
                        let resp = ui.add_sized([pw_w, 32.0], pw_edit);
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            action = trigger_submit(username, form);
                        }
                        let toggle_txt = if form.show_password { "Hide" } else { "Show" };
                        if ui
                            .add_sized(
                                [50.0, 32.0],
                                egui::Button::new(RichText::new(toggle_txt).size(12.0))
                                    .rounding(Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            form.show_password = !form.show_password;
                        }
                    });

                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut form.remember_password,
                        "Remember password (Windows Credential Manager)",
                    );
                });

                if let Some(err) = &form.status_error {
                    ui.add_space(10.0);
                    ui.label(RichText::new(err).size(12.5).color(DANGER_RED));
                }

                ui.add_space(14.0);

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
                        _ => String::new(),
                    };
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(350));

                    egui::Frame::none()
                        .fill(BG_SIDEBAR)
                        .stroke(Stroke::new(1.0_f32, ACCENT_CYAN))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(status_text)
                                        .size(13.0)
                                        .color(ACCENT_CYAN),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Cancel").color(TEXT_PRIMARY),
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
                    let cta = egui::Button::new(
                        RichText::new(cta_label)
                            .size(14.5)
                            .strong()
                            .color(BG_MAIN),
                    )
                    .fill(ACCENT_CYAN)
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(ui.available_width(), 38.0));

                    if ui.add(cta).clicked() {
                        action = trigger_submit(username, form);
                    }
                }
            });
    });

    // Minimal understated bottom footer on Lobby / Start screen only
    let footer_rect = Rect::from_min_max(
        Pos2::new(available.left(), (available.bottom() - 30.0).max(available.top())),
        available.right_bottom(),
    );
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(footer_rect), |ui| {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                let row_w = 185.0;
                let left_pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                ui.add_space(left_pad);
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(
                    RichText::new(format!("{APP_VERSION}  ·  Built by"))
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
                let link_id = ui.id().with("lobby_dev_credit");
                let hov = ui.memory(|m| m.data.get_temp::<bool>(link_id).unwrap_or(false));
                let col = if hov { ACCENT_CYAN } else { TEXT_MUTED };
                let mut rt = RichText::new("Yasin").size(11.5).color(col);
                if hov {
                    rt = rt.underline();
                }
                let resp = ui
                    .add(egui::Label::new(rt).sense(egui::Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                ui.memory_mut(|m| m.data.insert_temp(link_id, resp.hovered()));
                if resp.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(DEVELOPER_URL));
                }
            });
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
    if form.password.is_empty() {
        form.status_error = Some("Room password cannot be empty.".into());
        return ConnectAction::None;
    }

    form.status_error = None;
    match form.tab {
        ConnectTab::Join => {
            if form.room_code.trim().is_empty() {
                form.status_error = Some("Please enter a Room Code.".into());
                return ConnectAction::None;
            }
            ConnectAction::JoinRoom {
                username: clean_user.to_string(),
                room_code: form.room_code.trim().to_string(),
                password: form.password.clone(),
            }
        }
        ConnectTab::Host => ConnectAction::StartHost {
            username: clean_user.to_string(),
            room_name: if form.room_name.trim().is_empty() {
                "Ekip Squad".to_string()
            } else {
                form.room_name.trim().to_string()
            },
            password: form.password.clone(),
        },
    }
}
