use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use egui::{Align, Color32, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};
use image::ImageEncoder;

use crate::net::events::{AttachmentInfo, AttachmentKind, ChatEntry, PeerDisplay, SessionState};
use crate::protocol::file_transfer::{format_bytes, AttachmentCache};
use crate::ui::bidi::{contains_arabic_or_persian, format_display_text};
use crate::ui::icons::{
    draw_file_icon, draw_paperclip_icon, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_TEAL_TEXT,
    BG_CARD_HOVER, BG_ELEVATED, BG_MAIN, BG_SIDEBAR, BORDER_SUBTLE, HOST_BADGE_BG,
    HOST_BADGE_BORDER, HOST_BADGE_TEXT, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::ui::sidebar::avatar_color;

pub struct StagedImage {
    pub file_name: String,
    pub mime_type: String,
    pub png_bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub preview_tex: egui::TextureHandle,
}

pub struct ChatUiState {
    pub draft: String,
    pub stick_to_bottom: bool,
    pub last_seen_count: usize,
    pub scroll_to_bottom_requested: bool,
    pub staged_image: Option<StagedImage>,
    pub textures: HashMap<u64, egui::TextureHandle>,
    pub failed_image_decode: HashSet<u64>,
    pub transfer_progress: HashMap<u64, (u64, u64)>,
    pub modal_preview_transfer_id: Option<u64>,
}

impl Default for ChatUiState {
    fn default() -> Self {
        Self {
            draft: String::new(),
            stick_to_bottom: true,
            last_seen_count: 0,
            scroll_to_bottom_requested: false,
            staged_image: None,
            textures: HashMap::new(),
            failed_image_decode: HashSet::new(),
            transfer_progress: HashMap::new(),
            modal_preview_transfer_id: None,
        }
    }
}

pub enum ChatAction {
    None,
    SendMessage(String),
    PickFileToSend,
    SendPaths(Vec<PathBuf>),
    SendStagedImage {
        file_name: String,
        mime_type: String,
        bytes: Vec<u8>,
    },
    SaveAttachmentAs(u64),
}

pub fn render_chat_area(
    ui: &mut egui::Ui,
    state: &mut ChatUiState,
    session: &SessionState,
    peers: &[PeerDisplay],
    messages: &[ChatEntry],
    attachment_cache: &AttachmentCache,
) -> ChatAction {
    let mut action = ChatAction::None;

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, BG_MAIN);

    // Handle Ctrl+V screenshot image paste anywhere inside chat panel
    let ctrl_v_pressed = ui.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::V));
    if ctrl_v_pressed {
        if let Some(staged) = try_read_clipboard_image(ui.ctx()) {
            state.staged_image = Some(staged);
        }
    }

    // Handle drag-and-drop file drop onto the window
    let hovered_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    let dropped_paths: Vec<PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect()
    });
    if !dropped_paths.is_empty() {
        action = ChatAction::SendPaths(dropped_paths);
    }

    let show_rtl_preview = contains_arabic_or_persian(&state.draft);
    let show_staged = state.staged_image.is_some();
    let header_h = 34.0;
    let preview_h = if show_rtl_preview { 34.0 } else { 0.0 };
    let staged_h = if show_staged { 66.0 } else { 0.0 };
    let input_bar_h = 64.0 + preview_h + staged_h;
    let feed_h = (ui.available_height() - header_h - input_bar_h).max(80.0);

    // Top section header: GROUP TEXT CHAT
    let hdr_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), header_h));
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(hdr_rect), |ui| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.label(
                RichText::new("GROUP TEXT CHAT")
                    .size(11.0)
                    .strong()
                    .color(TEXT_SECONDARY),
            );
        });
    });

    let new_messages_arrived = messages.len() > state.last_seen_count;
    if new_messages_arrived {
        state.last_seen_count = messages.len();
        if state.stick_to_bottom {
            state.scroll_to_bottom_requested = true;
        }
    }

    // Message feed area
    let feed_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + header_h),
        Vec2::new(rect.width(), feed_h),
    );
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(feed_rect), |ui| {
        let scroll_output = egui::ScrollArea::vertical()
            .id_salt("ekip_chat_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(state.stick_to_bottom)
            .show(ui, |ui| {
                ui.add_space(8.0);

                let top_banner = match session {
                    SessionState::Hosting { .. } => {
                        "Room is live! Share Room Code & Password with your ekip."
                    }
                    SessionState::Connected { .. } => {
                        "Connected to Ekip voice & text room. Chat clears automatically when session ends."
                    }
                    SessionState::WaitingForHost { attempt } => {
                        let _ = attempt;
                        "Waiting for host to come online..."
                    }
                    _ => "Connecting to Ekip room...",
                };
                render_system_notice_banner(ui, top_banner, feed_rect.width());
                if matches!(session, SessionState::Hosting { .. }) {
                    render_system_notice_banner(
                        ui,
                        "Connected to Ekip voice & text room. Chat clears automatically when session ends.",
                        feed_rect.width(),
                    );
                }

                ui.add_space(6.0);

                for entry in messages {
                    match entry {
                        ChatEntry::System {
                            text,
                            sent_at_unix_ms,
                        } => {
                            let ts = format_local_hhmm(*sent_at_unix_ms);
                            render_system_notice_banner(
                                ui,
                                &format!("[{ts}]  {text}"),
                                feed_rect.width(),
                            );
                        }
                        ChatEntry::User {
                            sender_id,
                            sender_name,
                            text,
                            sent_at_unix_ms,
                        } => {
                            let is_host = peers
                                .iter()
                                .find(|p| p.peer_id == *sender_id)
                                .is_some_and(|p| p.is_host);
                            render_chat_message_card(
                                ui,
                                sender_name,
                                is_host,
                                text,
                                *sent_at_unix_ms,
                                feed_rect.width(),
                            );
                        }
                        ChatEntry::Attachment {
                            sender_id,
                            sender_name,
                            caption: _,
                            attachment,
                            sent_at_unix_ms,
                        } => {
                            let is_host = peers
                                .iter()
                                .find(|p| p.peer_id == *sender_id)
                                .is_some_and(|p| p.is_host);
                            if let Some(att_act) = render_attachment_card(
                                ui,
                                state,
                                sender_name,
                                is_host,
                                attachment,
                                *sent_at_unix_ms,
                                feed_rect.width(),
                                attachment_cache,
                            ) {
                                action = att_act;
                            }
                        }
                    }
                }

                if state.scroll_to_bottom_requested {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                    state.scroll_to_bottom_requested = false;
                }
                ui.add_space(10.0);
            });

        let max_offset =
            (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
        let at_bottom = scroll_output.state.offset.y >= max_offset - 18.0;
        state.stick_to_bottom = at_bottom;

        // Floating "Jump to latest" pill when scrolled up
        if !at_bottom && !messages.is_empty() {
            let pill_rect = Rect::from_center_size(
                Pos2::new(feed_rect.center().x, feed_rect.bottom() - 22.0),
                Vec2::new(130.0, 26.0),
            );
            let pill_resp = ui.interact(
                pill_rect,
                ui.id().with("jump_latest_pill"),
                Sense::click(),
            );
            ui.painter().rect(
                pill_rect,
                Rounding::same(13.0),
                ACCENT_CYAN,
                Stroke::NONE,
            );
            ui.painter().text(
                pill_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Jump to latest ↓",
                egui::FontId::proportional(11.5),
                BG_MAIN,
            );
            if pill_resp.clicked() {
                state.stick_to_bottom = true;
                state.scroll_to_bottom_requested = true;
            }
        }

        // Drag-and-drop hover overlay
        if hovered_files {
            ui.painter().rect(
                feed_rect.shrink(12.0),
                Rounding::same(12.0),
                Color32::from_rgba_premultiplied(15, 40, 44, 210),
                Stroke::new(2.0_f32, ACCENT_CYAN),
            );
            ui.painter().text(
                feed_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop file or image to share with Ekip (max 50 MB)",
                egui::FontId::proportional(15.0),
                TEXT_PRIMARY,
            );
        }
    });

    // Bottom input bar
    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - input_bar_h),
        Pos2::new(rect.right(), rect.bottom()),
    );
    ui.painter().rect_filled(bar_rect, Rounding::ZERO, BG_SIDEBAR);
    ui.painter().line_segment(
        [bar_rect.left_top(), bar_rect.right_top()],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );

    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(bar_rect.shrink2(Vec2::new(16.0, 10.0))),
        |ui| {
            // Clipboard screenshot preview bar
            let mut clear_staged = false;
            if let Some(staged) = &state.staged_image {
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x14, 0x1A, 0x24))
                    .stroke(Stroke::new(1.0_f32, ACCENT_CYAN))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let thumb_sz = Vec2::new(42.0, 42.0);
                            ui.add(
                                egui::Image::new(egui::load::SizedTexture::new(
                                    staged.preview_tex.id(),
                                    thumb_sz,
                                ))
                                .rounding(Rounding::same(4.0)),
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Clipboard Screenshot")
                                        .size(12.0)
                                        .strong()
                                        .color(ACCENT_TEAL_TEXT),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{}x{}  ·  {}",
                                        staged.width,
                                        staged.height,
                                        format_bytes(staged.png_bytes.len() as u64)
                                    ))
                                    .size(11.0)
                                    .color(TEXT_SECONDARY),
                                );
                            });

                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("Cancel").clicked() {
                                    clear_staged = true;
                                }
                                let send_img_btn = egui::Button::new(
                                    RichText::new("Send Image")
                                        .size(12.0)
                                        .strong()
                                        .color(BG_MAIN),
                                )
                                .fill(ACCENT_EMERALD)
                                .rounding(Rounding::same(6.0));
                                if ui.add(send_img_btn).clicked() {
                                    action = ChatAction::SendStagedImage {
                                        file_name: staged.file_name.clone(),
                                        mime_type: staged.mime_type.clone(),
                                        bytes: staged.png_bytes.clone(),
                                    };
                                    clear_staged = true;
                                    state.stick_to_bottom = true;
                                    state.scroll_to_bottom_requested = true;
                                }
                            });
                        });
                    });
                ui.add_space(6.0);
            }
            if clear_staged {
                state.staged_image = None;
            }

            if show_rtl_preview {
                let shaped_preview = format_display_text(&state.draft);
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x14, 0x19, 0x24))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .rounding(Rounding::same(6.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 4.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("RTL:")
                                    .size(11.0)
                                    .strong()
                                    .color(ACCENT_TEAL_TEXT),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shaped_preview)
                                        .size(12.5)
                                        .color(TEXT_PRIMARY),
                                )
                                .truncate(),
                            );
                        });
                    });
                ui.add_space(6.0);
            }

            ui.horizontal(|ui| {
                // Attach file paperclip button
                let (clip_rect, clip_resp) =
                    ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
                if ui.is_rect_visible(clip_rect) {
                    ui.painter().rect(
                        clip_rect,
                        Rounding::same(8.0),
                        if clip_resp.hovered() {
                            BG_CARD_HOVER
                        } else {
                            BG_ELEVATED
                        },
                        Stroke::new(1.0_f32, BORDER_SUBTLE),
                    );
                    draw_paperclip_icon(
                        ui.painter(),
                        Rect::from_center_size(clip_rect.center(), Vec2::splat(20.0)),
                        TEXT_PRIMARY,
                    );
                }
                if clip_resp
                    .on_hover_text("Attach file or image (max 50 MB)")
                    .clicked()
                {
                    action = ChatAction::PickFileToSend;
                }

                let send_btn_w = 78.0;
                let edit_w = (ui.available_width() - send_btn_w - 10.0).max(80.0);
                let edit = egui::TextEdit::singleline(&mut state.draft)
                    .hint_text("Message Ekip... (Ctrl+V to paste image)")
                    .char_limit(500)
                    .margin(egui::Margin::symmetric(12.0, 10.0))
                    .desired_width(edit_w);
                let resp = ui.add_sized([edit_w, 38.0], edit);

                let enter_pressed = resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);

                let send_btn = egui::Button::new(
                    RichText::new("Send")
                        .size(13.5)
                        .strong()
                        .color(BG_MAIN),
                )
                .fill(ACCENT_CYAN)
                .rounding(Rounding::same(8.0))
                .min_size(Vec2::new(send_btn_w, 38.0));

                let clicked_send = ui.add(send_btn).clicked();

                if enter_pressed || clicked_send {
                    let trimmed = state.draft.trim();
                    if !trimmed.is_empty() {
                        action = ChatAction::SendMessage(trimmed.to_string());
                        state.draft.clear();
                        state.stick_to_bottom = true;
                        state.scroll_to_bottom_requested = true;
                    } else if let Some(staged) = state.staged_image.take() {
                        action = ChatAction::SendStagedImage {
                            file_name: staged.file_name,
                            mime_type: staged.mime_type,
                            bytes: staged.png_bytes,
                        };
                        state.stick_to_bottom = true;
                        state.scroll_to_bottom_requested = true;
                    }
                    if enter_pressed {
                        resp.request_focus();
                    }
                }
            });
        },
    );

    // Full-size Image Preview Modal
    if let Some(modal_id) = state.modal_preview_transfer_id {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.modal_preview_transfer_id = None;
        } else if let Some(cached) = attachment_cache.get(modal_id) {
            if let Some(tex) = ensure_image_texture(ui.ctx(), state, modal_id, &cached.bytes) {
                let mut open = true;
                let file_title = cached.info.file_name.clone();
                let size_str = format_bytes(cached.info.size_bytes);
                let natural = tex.size_vec2();
                let max_w = (ui.ctx().screen_rect().width() * 0.78).min(860.0).max(260.0);
                let max_h = (ui.ctx().screen_rect().height() * 0.72).min(640.0).max(200.0);
                let scale = (max_w / natural.x.max(1.0))
                    .min(max_h / natural.y.max(1.0))
                    .min(1.0);
                let disp = natural * scale;

                egui::Window::new(format!("Preview — {file_title}"))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .frame(
                        egui::Frame::window(&ui.ctx().style())
                            .fill(BG_ELEVATED)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(egui::Margin::same(14.0)),
                    )
                    .show(ui.ctx(), |ui| {
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::new(tex.id(), disp))
                                .rounding(Rounding::same(8.0)),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{file_title}  ·  {size_str}"))
                                    .size(12.0)
                                    .color(TEXT_SECONDARY),
                            );
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                let save_btn = egui::Button::new(
                                    RichText::new("Save As...").strong().color(BG_MAIN),
                                )
                                .fill(ACCENT_CYAN)
                                .rounding(Rounding::same(6.0));
                                if ui.add(save_btn).clicked() {
                                    action = ChatAction::SaveAttachmentAs(modal_id);
                                }
                            });
                        });
                    });

                if !open {
                    state.modal_preview_transfer_id = None;
                }
            } else {
                state.modal_preview_transfer_id = None;
            }
        } else {
            state.modal_preview_transfer_id = None;
        }
    }

    action
}

fn ensure_image_texture(
    ctx: &egui::Context,
    state: &mut ChatUiState,
    transfer_id: u64,
    bytes: &[u8],
) -> Option<egui::TextureHandle> {
    if let Some(tex) = state.textures.get(&transfer_id) {
        return Some(tex.clone());
    }
    if state.failed_image_decode.contains(&transfer_id) {
        return None;
    }
    match image::load_from_memory(bytes) {
        Ok(dyn_img) => {
            let rgba = dyn_img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(
                format!("ekip_att_{transfer_id}"),
                color_img,
                egui::TextureOptions::LINEAR,
            );
            state.textures.insert(transfer_id, tex.clone());
            Some(tex)
        }
        Err(_) => {
            state.failed_image_decode.insert(transfer_id);
            None
        }
    }
}

fn try_read_clipboard_image(ctx: &egui::Context) -> Option<StagedImage> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let img = cb.get_image().ok()?;
    if img.width == 0 || img.height == 0 {
        return None;
    }
    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            &img.bytes,
            img.width as u32,
            img.height as u32,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let color_img =
        egui::ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.bytes);
    let preview_tex = ctx.load_texture(
        format!("clipboard_preview_{ts}"),
        color_img,
        egui::TextureOptions::LINEAR,
    );
    Some(StagedImage {
        file_name: format!("screenshot_{ts}.png"),
        mime_type: "image/png".to_string(),
        png_bytes,
        width: img.width,
        height: img.height,
        preview_tex,
    })
}

fn render_system_notice_banner(ui: &mut egui::Ui, text: &str, feed_w: f32) {
    let banner_w = (feed_w - 36.0).max(200.0);
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        egui::Frame::none()
            .fill(Color32::from_rgb(0x13, 0x18, 0x21))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(8.0))
            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(banner_w - 24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format_display_text(text))
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                });
            });
    });
    ui.add_space(6.0);
}

#[allow(clippy::too_many_arguments)]
fn render_attachment_card(
    ui: &mut egui::Ui,
    state: &mut ChatUiState,
    sender_name: &str,
    is_host: bool,
    attachment: &AttachmentInfo,
    sent_at_unix_ms: u64,
    feed_w: f32,
    attachment_cache: &AttachmentCache,
) -> Option<ChatAction> {
    let mut act = None;
    let shaped_name = format_display_text(sender_name);
    let max_card_w = (feed_w - 56.0).max(240.0);
    let ts = format_local_hhmm(sent_at_unix_ms);
    let name_col = if is_host {
        ACCENT_TEAL_TEXT
    } else {
        avatar_color(sender_name)
    };

    ui.horizontal(|ui| {
        ui.add_space(18.0);
        egui::Frame::none()
            .fill(BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
            .show(ui, |ui| {
                ui.set_max_width(max_card_w);
                ui.horizontal(|ui| {
                    let (av_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    let av_center = av_rect.center();
                    let av_bg = if is_host {
                        Color32::from_rgb(0x16, 0x3D, 0x38)
                    } else {
                        Color32::from_rgb(0x28, 0x31, 0x42)
                    };
                    ui.painter().circle_filled(av_center, 14.0, av_bg);
                    let initial = sender_name
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string();
                    ui.painter().text(
                        av_center,
                        egui::Align2::CENTER_CENTER,
                        initial,
                        egui::FontId::proportional(12.0),
                        if is_host { ACCENT_TEAL_TEXT } else { TEXT_PRIMARY },
                    );

                    ui.add_space(4.0);

                    ui.vertical(|ui| {
                        ui.set_max_width((max_card_w - 64.0).max(160.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new(&shaped_name)
                                    .size(13.0)
                                    .strong()
                                    .color(name_col),
                            );
                            if is_host {
                                egui::Frame::none()
                                    .fill(HOST_BADGE_BG)
                                    .stroke(Stroke::new(1.0_f32, HOST_BADGE_BORDER))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("HOST")
                                                .size(9.5)
                                                .strong()
                                                .color(HOST_BADGE_TEXT),
                                        );
                                    });
                            }
                            ui.label(RichText::new(ts).size(10.5).color(TEXT_SECONDARY));
                        });
                        ui.add_space(4.0);

                        if let Some(&(done, total)) = state.transfer_progress.get(&attachment.transfer_id) {
                            let frac = if total > 0 {
                                (done as f32 / total as f32).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            egui::Frame::none()
                                .fill(BG_SIDEBAR)
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(egui::Margin::same(10.0))
                                .show(ui, |ui| {
                                    ui.set_width(270.0);
                                    ui.label(
                                        RichText::new(&attachment.file_name)
                                            .size(12.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .fill(ACCENT_EMERALD)
                                            .text(format!(
                                                "{} / {}",
                                                format_bytes(done),
                                                format_bytes(total)
                                            )),
                                    );
                                });
                        } else if let Some(cached) = attachment_cache.get(attachment.transfer_id) {
                            let mut rendered_image = false;
                            if attachment.kind == AttachmentKind::Image {
                                if let Some(tex) = ensure_image_texture(
                                    ui.ctx(),
                                    state,
                                    attachment.transfer_id,
                                    &cached.bytes,
                                ) {
                                    rendered_image = true;
                                    let nat = tex.size_vec2();
                                    let scale = (320.0 / nat.x.max(1.0))
                                        .min(240.0 / nat.y.max(1.0))
                                        .min(1.0);
                                    let disp = nat * scale;
                                    let img_resp = ui.add(
                                        egui::Image::new(egui::load::SizedTexture::new(
                                            tex.id(),
                                            disp,
                                        ))
                                        .rounding(Rounding::same(8.0))
                                        .sense(Sense::click()),
                                    );
                                    if img_resp
                                        .on_hover_text("Click to preview full image")
                                        .clicked()
                                    {
                                        state.modal_preview_transfer_id =
                                            Some(attachment.transfer_id);
                                    }
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}  ·  {}",
                                                attachment.file_name,
                                                format_bytes(attachment.size_bytes)
                                            ))
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                        );
                                        if ui.small_button("Save As...").clicked() {
                                            act = Some(ChatAction::SaveAttachmentAs(
                                                attachment.transfer_id,
                                            ));
                                        }
                                    });
                                }
                            }

                            if !rendered_image {
                                egui::Frame::none()
                                    .fill(BG_SIDEBAR)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .rounding(Rounding::same(8.0))
                                    .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let (icon_rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(28.0),
                                                Sense::hover(),
                                            );
                                            draw_file_icon(ui.painter(), icon_rect, ACCENT_CYAN);
                                            ui.add_space(4.0);
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    RichText::new(&attachment.file_name)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(TEXT_PRIMARY),
                                                );
                                                ui.label(
                                                    RichText::new(format_bytes(
                                                        attachment.size_bytes,
                                                    ))
                                                    .size(11.0)
                                                    .color(TEXT_SECONDARY),
                                                );
                                            });
                                            ui.add_space(12.0);
                                            let save_btn = egui::Button::new(
                                                RichText::new("Save As...")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(BG_MAIN),
                                            )
                                            .fill(ACCENT_CYAN)
                                            .rounding(Rounding::same(6.0));
                                            if ui.add(save_btn).clicked() {
                                                act = Some(ChatAction::SaveAttachmentAs(
                                                    attachment.transfer_id,
                                                ));
                                            }
                                        });
                                    });
                            }
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "[{}] ({}) — evicted from 150 MB session cache",
                                    attachment.file_name,
                                    format_bytes(attachment.size_bytes)
                                ))
                                .size(11.5)
                                .italics()
                                .color(TEXT_SECONDARY),
                            );
                        }
                    });
                });
            });
    });
    ui.add_space(8.0);
    act
}

fn render_chat_message_card(
    ui: &mut egui::Ui,
    sender_name: &str,
    is_host: bool,
    text: &str,
    sent_at_unix_ms: u64,
    feed_w: f32,
) {
    let shaped_name = format_display_text(sender_name);
    let shaped_body = format_display_text(text);
    let max_card_w = (feed_w - 56.0).max(200.0);
    let ts = format_local_hhmm(sent_at_unix_ms);
    let name_col = if is_host {
        ACCENT_TEAL_TEXT
    } else {
        avatar_color(sender_name)
    };

    ui.horizontal(|ui| {
        ui.add_space(18.0);
        egui::Frame::none()
            .fill(BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
            .show(ui, |ui| {
                ui.set_max_width(max_card_w);
                ui.horizontal(|ui| {
                    let (av_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    let av_center = av_rect.center();
                    let av_bg = if is_host {
                        Color32::from_rgb(0x16, 0x3D, 0x38)
                    } else {
                        Color32::from_rgb(0x28, 0x31, 0x42)
                    };
                    ui.painter().circle_filled(av_center, 14.0, av_bg);
                    let initial = sender_name
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string();
                    ui.painter().text(
                        av_center,
                        egui::Align2::CENTER_CENTER,
                        initial,
                        egui::FontId::proportional(12.0),
                        if is_host { ACCENT_TEAL_TEXT } else { TEXT_PRIMARY },
                    );

                    ui.add_space(4.0);

                    ui.vertical(|ui| {
                        ui.set_max_width((max_card_w - 64.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new(&shaped_name)
                                    .size(13.0)
                                    .strong()
                                    .color(name_col),
                            );
                            if is_host {
                                egui::Frame::none()
                                    .fill(HOST_BADGE_BG)
                                    .stroke(Stroke::new(1.0_f32, HOST_BADGE_BORDER))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("HOST")
                                                .size(9.5)
                                                .strong()
                                                .color(HOST_BADGE_TEXT),
                                        );
                                    });
                            }
                            ui.label(RichText::new(ts).size(10.5).color(TEXT_SECONDARY));
                        });
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&shaped_body).size(13.0).color(TEXT_PRIMARY),
                            )
                            .selectable(true)
                            .wrap(),
                        );
                    });
                });
            });
    });
    ui.add_space(8.0);
}

fn format_local_hhmm(unix_ms: u64) -> String {
    #[cfg(windows)]
    {
        if let Some((h, m)) = windows_unix_ms_to_local_hhmm(unix_ms) {
            return format!("{h:02}:{m:02}");
        }
    }
    let total_mins = (unix_ms / 1000) / 60;
    let h = (total_mins / 60) % 24;
    let m = total_mins % 60;
    format!("{h:02}:{m:02}")
}

#[cfg(windows)]
fn windows_unix_ms_to_local_hhmm(unix_ms: u64) -> Option<(u16, u16)> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    extern "system" {
        fn FileTimeToLocalFileTime(lp_ft: *const FileTime, lp_local_ft: *mut FileTime) -> i32;
        fn FileTimeToSystemTime(lp_ft: *const FileTime, lp_st: *mut SystemTimeWin) -> i32;
    }

    const UNIX_TO_WIN_SECS: u64 = 11_644_473_600;
    let ft_100ns = ((unix_ms / 1000).saturating_add(UNIX_TO_WIN_SECS)).saturating_mul(10_000_000);
    let utc_ft = FileTime {
        low: (ft_100ns & 0xFFFF_FFFF) as u32,
        high: (ft_100ns >> 32) as u32,
    };
    let mut local_ft = FileTime { low: 0, high: 0 };
    let mut st = SystemTimeWin::default();
    unsafe {
        if FileTimeToLocalFileTime(&utc_ft, &mut local_ft) == 0 {
            return None;
        }
        if FileTimeToSystemTime(&local_ft, &mut st) == 0 {
            return None;
        }
    }
    Some((st.hour, st.minute))
}
