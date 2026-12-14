use egui::{Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Rounding, Stroke, Vec2};

use crate::config::SavedRoom;
use crate::net::events::SessionState;
use crate::ui::bidi::format_display_text;
use crate::ui::icons::{
    draw_gear_icon, draw_win_close_icon, draw_win_minimize_icon, render_brand_logo, ACCENT_CYAN,
    ACCENT_EMERALD, AMBER_WARN, APP_VERSION, BG_ELEVATED, BG_MAIN, BG_SIDEBAR, BORDER_SUBTLE,
    DANGER_RED, DEVELOPER_URL, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub const LOGIN_BG: Color32 = Color32::from_rgb(0x0F, 0x14, 0x1C);
const INPUT_BG: Color32 = Color32::from_rgb(0x16, 0x1C, 0x27);
const SEGMENT_TRACK_BG: Color32 = Color32::from_rgb(0x16, 0x1C, 0x26);
const PILL_BG: Color32 = Color32::from_rgb(0x17, 0x1E, 0x2A);
const PILL_BG_HOVER: Color32 = Color32::from_rgb(0x1F, 0x28, 0x37);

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
) -> ConnectAction {
    let mut action = ConnectAction::None;

    let available = ui.available_rect_before_wrap();
    ui.painter().rect_filled(available, Rounding::ZERO, LOGIN_BG);
    ui.painter().rect_stroke(
        available.shrink(0.5),
        Rounding::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
    );

    let is_busy = matches!(
        session,
        SessionState::WaitingForHost { .. }
            | SessionState::Connecting
            | SessionState::Authenticating
            | SessionState::WaitingForApproval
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
                            .size(19.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("Private voice & text chat")
                            .size(11.5)
                            .color(TEXT_SECONDARY),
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
                            Color32::from_rgba_unmultiplied(239, 68, 68, 52),
                        );
                    }
                    draw_win_close_icon(
                        ui.painter(),
                        close_rect.shrink(6.5),
                        if close_hov {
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
                        action = ConnectAction::CloseWindow;
                    }

                    // Minimize (—)
                    let (min_rect, min_resp) =
                        ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    let min_hov = min_resp.hovered();
                    if min_hov {
                        ui.painter().rect_filled(min_rect, Rounding::same(6.0), PILL_BG_HOVER);
                    }
                    draw_win_minimize_icon(
                        ui.painter(),
                        min_rect.shrink(6.5),
                        if min_hov {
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
                        action = ConnectAction::MinimizeWindow;
                    }

                    ui.add_space(2.0);

                    // Settings gear
                    let (gear_rect, gear_resp) =
                        ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    let gear_hov = gear_resp.hovered();
                    if gear_hov {
                        ui.painter().rect_filled(gear_rect, Rounding::same(6.0), PILL_BG_HOVER);
                    }
                    draw_gear_icon(
                        ui.painter(),
                        gear_rect.shrink(5.5),
                        if gear_hov {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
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
                    .fill(Color32::from_rgba_premultiplied(38, 25, 4, 48))
                    .stroke(Stroke::new(1.0_f32, AMBER_WARN))
                    .rounding(Rounding::same(6.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(warn_msg).size(11.5).color(AMBER_WARN));
                    });
            }

            ui.add_space(16.0);

            egui::ScrollArea::vertical()
                .id_salt("connect_form_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(content_rect.width());

                    ui.add_enabled_ui(!is_busy, |ui| {
                        // Sleek segmented control with centered text inside both tabs
                        render_segmented_tabs(ui, form);

                        ui.add_space(16.0);

                        // Username
                        field_label(ui, "Username");
                        let name_edit = egui::TextEdit::singleline(username)
                            .hint_text("Enter username")
                            .char_limit(24)
                            .margin(egui::Margin::symmetric(10.0, 7.0))
                            .desired_width(f32::INFINITY);
                        let name_resp = ui.add_sized([ui.available_width(), 32.0], name_edit);
                        if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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
                                let code_edit = egui::TextEdit::singleline(&mut form.room_code)
                                    .hint_text("ekip1:<id>[@<relay>]")
                                    .margin(egui::Margin::symmetric(10.0, 7.0))
                                    .desired_width(f32::INFINITY);
                                let code_resp =
                                    ui.add_sized([ui.available_width(), 32.0], code_edit);
                                if code_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    action = trigger_submit(username, form);
                                }
                            }
                            ConnectTab::Host => {
                                field_label(ui, "Room Name");
                                let room_edit = egui::TextEdit::singleline(&mut form.room_name)
                                    .hint_text("Room name (optional)")
                                    .char_limit(32)
                                    .margin(egui::Margin::symmetric(10.0, 7.0))
                                    .desired_width(f32::INFINITY);
                                let room_resp =
                                    ui.add_sized([ui.available_width(), 32.0], room_edit);
                                if room_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    action = trigger_submit(username, form);
                                }
                            }
                        }

                        ui.add_space(10.0);

                        // Password with integrated Show/Hide toggle
                        field_label(ui, "Password");
                        if render_password_field(ui, form) {
                            action = trigger_submit(username, form);
                        }

                        ui.add_space(10.0);
                        ui.checkbox(&mut form.remember_password, "Remember password");
                    });

                    if let Some(err) = &form.status_error {
                        ui.add_space(10.0);
                        ui.label(RichText::new(err).size(12.0).color(DANGER_RED));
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
                            _ => String::new(),
                        };
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(350));

                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .stroke(Stroke::new(1.0_f32, ACCENT_CYAN))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(status_text)
                                            .size(12.5)
                                            .color(ACCENT_CYAN),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Cancel")
                                                        .size(12.0)
                                                        .color(TEXT_PRIMARY),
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
                            Color32::from_rgb(0x0E, 0x9F, 0x90)
                        } else if cta_resp.hovered() {
                            Color32::from_rgb(0x1D, 0xCE, 0xBA)
                        } else {
                            ACCENT_CYAN
                        };
                        ui.painter()
                            .rect_filled(cta_rect, Rounding::same(8.0), cta_fill);
                        let cta_galley = egui::WidgetText::from(
                            RichText::new(cta_label)
                                .size(14.0)
                                .strong()
                                .color(BG_MAIN),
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
                            BG_MAIN,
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

    // Minimal understated bottom footer cleanly aligned at the bottom
    let footer_rect = Rect::from_min_max(
        Pos2::new(available.left(), (available.bottom() - 28.0).max(available.top())),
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
                let is_hovered = resp.hovered();
                ui.memory_mut(|m| m.data.insert_temp(link_id, is_hovered));
                if resp.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(DEVELOPER_URL));
                }
            });
        });
    });

    action
}

fn field_label(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(11.5).color(TEXT_MUTED));
    ui.add_space(4.0);
}

fn render_segmented_tabs(ui: &mut egui::Ui, form: &mut ConnectFormState) {
    let total_w = ui.available_width();
    let track_h = 34.0_f32;
    let (track_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, track_h), egui::Sense::hover());

    ui.painter().rect(
        track_rect,
        Rounding::same(8.0),
        SEGMENT_TRACK_BG,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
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
            ACCENT_CYAN
        } else if resp.hovered() {
            BG_ELEVATED
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, Rounding::same(6.0), fill);
        }
        let text_col = if active {
            BG_MAIN
        } else if resp.hovered() {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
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

fn render_password_field(ui: &mut egui::Ui, form: &mut ConnectFormState) -> bool {
    let mut submitted = false;
    let total_w = ui.available_width();
    let focus_id = ui.id().with("login_pw_focused");
    let was_focused = ui.memory(|m| m.data.get_temp::<bool>(focus_id).unwrap_or(false));
    let border_col = if was_focused {
        ACCENT_CYAN
    } else {
        BORDER_SUBTLE
    };

    egui::Frame::none()
        .fill(INPUT_BG)
        .stroke(Stroke::new(1.0_f32, border_col))
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(8.0, 0.0))
        .show(ui, |ui| {
            ui.set_width((total_w - 16.0).max(80.0));
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                let toggle_w = 42.0_f32;
                let edit_w = (ui.available_width() - toggle_w - 4.0).max(60.0);
                let pw_edit = egui::TextEdit::singleline(&mut form.password)
                    .password(!form.show_password)
                    .hint_text("Password (optional)")
                    .frame(false)
                    .desired_width(edit_w);
                let resp = ui.add_sized([edit_w, 26.0], pw_edit);
                let now_focused = resp.has_focus();
                ui.memory_mut(|m| m.data.insert_temp(focus_id, now_focused));
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }

                let toggle_txt = if form.show_password { "Hide" } else { "Show" };
                let toggle_resp = ui
                    .add_sized(
                        [toggle_w, 24.0],
                        egui::Button::new(RichText::new(toggle_txt).size(11.5).color(TEXT_SECONDARY))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(4.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if toggle_resp.clicked() {
                    form.show_password = !form.show_password;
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
                    let fill = if is_hov { PILL_BG_HOVER } else { PILL_BG };

                    let mut pill_hovered = false;
                    let mut remove_hovered = false;

                    egui::Frame::none()
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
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
                                    TEXT_PRIMARY,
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
                                ui.painter().circle_filled(dot_center, 2.5, ACCENT_EMERALD);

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
                                    TEXT_PRIMARY,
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
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_MUTED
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
            ConnectAction::JoinRoom {
                username: clean_user.to_string(),
                room_code: form.room_code.trim().to_string(),
                password: form.password.clone(),
            }
        }
        ConnectTab::Host => ConnectAction::StartHost {
            username: clean_user.to_string(),
            room_name: if form.room_name.trim().is_empty() {
                format!("{clean_user}'s Room")
            } else {
                form.room_name.trim().to_string()
            },
            password: form.password.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_username_cannot_host_or_join() {
        let mut form = ConnectFormState {
            tab: ConnectTab::Host,
            room_code: "ekip1:test123".into(),
            room_name: String::new(),
            password: String::new(),
            show_password: false,
            remember_password: false,
            status_error: None,
        };
        assert!(matches!(trigger_submit("   ", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());

        form.tab = ConnectTab::Join;
        form.status_error = None;
        assert!(matches!(trigger_submit("", &mut form), ConnectAction::None));
        assert!(form.status_error.is_some());
    }

    #[test]
    fn connect_screen_renders_compact_join_and_host_tabs_cleanly() {
        let ctx = egui::Context::default();
        let mut username = "TestUser".to_string();
        let mut form = ConnectFormState {
            tab: ConnectTab::Join,
            room_code: String::new(),
            room_name: String::new(),
            password: String::new(),
            show_password: false,
            remember_password: false,
            status_error: None,
        };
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

        for tab in [ConnectTab::Join, ConnectTab::Host] {
            form.tab = tab;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 540.0))),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(LOGIN_BG))
                    .show(ctx, |ui| {
                        let _ = render_connect_screen(
                            ui,
                            &mut username,
                            &mut form,
                            &SessionState::Disconnected,
                            &saved,
                            None,
                        );
                    });
            });
        }
    }
}
