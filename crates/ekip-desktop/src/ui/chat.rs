use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::time::Instant;

use bytes::Bytes;
use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Vec2};
use image::ImageEncoder;

use crate::diagnostics::{phase as hb_phase, UiHeartbeat};
use ekip_core::net::events::{AttachmentInfo, AttachmentKind, ChatEntry, PeerDisplay, SessionState};
use ekip_core::protocol::file_transfer::{
    format_bytes, validate_image_attachment, AttachmentCache, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION,
};
use crate::ui::rtl::{contains_arabic_or_persian, format_display_text, format_editor_text};
use crate::ui::icons::{
    draw_check_icon, draw_file_icon, draw_paperclip_icon, draw_shield_icon, draw_trash_icon,
    draw_whisper_icon,
};
use crate::ui::semibold_font;
use crate::ui::sidebar::avatar_color;
use crate::ui::theme::active_theme;

const MAX_CACHED_TEXTURES: usize = 32;
const MAX_SHAPED_TEXT_CACHE: usize = 256;
const MAX_PREVIEW_TEXTURE_DIM: u32 = 1600;
const MAX_IMAGE_DECODE_ALLOC_BYTES: u64 = 80 * 1024 * 1024; // 80 MiB strict cap
const MAX_CONCURRENT_IMAGE_DECODES: usize = 2;

enum DecodedImageResult {
    Ready {
        transfer_id: u64,
        color_image: egui::ColorImage,
    },
    Failed {
        transfer_id: u64,
    },
}

struct ImageDecodeJob {
    transfer_id: u64,
    bytes: Bytes,
    ctx: egui::Context,
}

#[derive(Default)]
pub struct ShapedTextCache {
    map: HashMap<String, String>,
    order: VecDeque<String>,
}

impl ShapedTextCache {
    pub fn format_cached<'a>(&'a mut self, raw: &'a str) -> String {
        if raw.is_ascii() {
            return raw.to_string();
        }
        if let Some(hit) = self.map.get(raw) {
            return hit.clone();
        }
        let shaped = format_display_text(raw);
        if self.map.len() >= MAX_SHAPED_TEXT_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        let key = raw.to_string();
        self.order.push_back(key.clone());
        self.map.insert(key, shaped.clone());
        shaped
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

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
    pub texture_order: VecDeque<u64>,
    pub failed_image_decode: HashSet<u64>,
    pub decoding_in_flight: HashSet<u64>,
    decode_tx: std_mpsc::SyncSender<ImageDecodeJob>,
    decode_rx: std_mpsc::Receiver<DecodedImageResult>,
    pub transfer_progress: HashMap<u64, (u64, u64)>,
    pub modal_preview_transfer_id: Option<u64>,
    pub shaped_cache: ShapedTextCache,
}

impl Default for ChatUiState {
    fn default() -> Self {
        let (job_tx, job_rx) = std_mpsc::sync_channel::<ImageDecodeJob>(16);
        let (res_tx, res_rx) = std_mpsc::channel::<DecodedImageResult>();
        let shared_rx = Arc::new(Mutex::new(job_rx));
        for idx in 0..MAX_CONCURRENT_IMAGE_DECODES {
            let rx = shared_rx.clone();
            let tx = res_tx.clone();
            std::thread::Builder::new()
                .name(format!("ekip-img-decode-{idx}"))
                .spawn(move || loop {
                    let job = match rx.lock() {
                        Ok(guard) => match guard.recv() {
                            Ok(j) => j,
                            Err(_) => break,
                        },
                        Err(_) => break,
                    };
                    let outcome = decode_image_bytes_bounded(job.transfer_id, &job.bytes);
                    let _ = tx.send(outcome);
                    job.ctx.request_repaint();
                })
                .ok();
        }
        Self {
            draft: String::new(),
            stick_to_bottom: true,
            last_seen_count: 0,
            scroll_to_bottom_requested: false,
            staged_image: None,
            textures: HashMap::new(),
            texture_order: VecDeque::new(),
            failed_image_decode: HashSet::new(),
            decoding_in_flight: HashSet::new(),
            decode_tx: job_tx,
            decode_rx: res_rx,
            transfer_progress: HashMap::new(),
            modal_preview_transfer_id: None,
            shaped_cache: ShapedTextCache::default(),
        }
    }
}

fn decode_image_bytes_bounded(transfer_id: u64, bytes: &[u8]) -> DecodedImageResult {
    let Ok((_w, _h, fmt)) = validate_image_attachment(bytes) else {
        return DecodedImageResult::Failed { transfer_id };
    };
    let img_fmt = match fmt {
        ekip_core::protocol::file_transfer::EkipImageFormat::Png => image::ImageFormat::Png,
        ekip_core::protocol::file_transfer::EkipImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ekip_core::protocol::file_transfer::EkipImageFormat::WebP => image::ImageFormat::WebP,
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), img_fmt);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    match reader.decode() {
        Ok(dyn_img) => {
            let scaled = if dyn_img.width() > MAX_PREVIEW_TEXTURE_DIM
                || dyn_img.height() > MAX_PREVIEW_TEXTURE_DIM
            {
                dyn_img.resize(
                    MAX_PREVIEW_TEXTURE_DIM,
                    MAX_PREVIEW_TEXTURE_DIM,
                    image::imageops::FilterType::Triangle,
                )
            } else {
                dyn_img
            };
            let rgba = scaled.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            DecodedImageResult::Ready {
                transfer_id,
                color_image,
            }
        }
        Err(_) => DecodedImageResult::Failed { transfer_id },
    }
}

fn drain_decoded_images(ctx: &egui::Context, state: &mut ChatUiState) {
    while let Ok(res) = state.decode_rx.try_recv() {
        match res {
            DecodedImageResult::Ready {
                transfer_id,
                color_image,
            } => {
                state.decoding_in_flight.remove(&transfer_id);
                let tex = ctx.load_texture(
                    format!("ekip_att_{transfer_id}"),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                while state.textures.len() >= MAX_CACHED_TEXTURES {
                    if let Some(evicted_id) = state.texture_order.pop_front() {
                        state.textures.remove(&evicted_id);
                    } else {
                        break;
                    }
                }
                state.texture_order.push_back(transfer_id);
                state.textures.insert(transfer_id, tex);
            }
            DecodedImageResult::Failed { transfer_id } => {
                state.decoding_in_flight.remove(&transfer_id);
                state.failed_image_decode.insert(transfer_id);
            }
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
    DeleteMessage(u64),
    CancelPendingJoin,
    RetryReconnect,
    LeaveRoom,
    CopySafetyCode(String),
}

#[allow(clippy::too_many_arguments)]
pub fn render_chat_area(
    ui: &mut egui::Ui,
    state: &mut ChatUiState,
    session: &SessionState,
    is_local_host: bool,
    has_joined_room: bool,
    local_node_id: &str,
    peers: &[PeerDisplay],
    messages: &[ChatEntry],
    attachment_cache: &AttachmentCache,
    safety_code: Option<&str>,
    room_key_active: bool,
    whisper_status_banner: Option<(String, bool)>,
    heartbeat: Option<&UiHeartbeat>,
) -> ChatAction {
    let mut action = ChatAction::None;
    let t = active_theme();
    drain_decoded_images(ui.ctx(), state);

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, Rounding::ZERO, t.bg_main);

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

    let show_staged = state.staged_image.is_some();
    let show_reconnect_bar = matches!(
        session,
        SessionState::WaitingForHost { .. }
            | SessionState::ReconnectPaused { .. }
            | SessionState::Migrating { .. }
    );
    let header_h = 34.0;
    let status_bar_h = if show_reconnect_bar { 40.0 } else { 0.0 };
    let whisper_bar_h = if whisper_status_banner.is_some() {
        32.0
    } else {
        0.0
    };
    let staged_h = if show_staged { 66.0 } else { 0.0 };
    let input_bar_h = 62.0 + staged_h;
    let feed_h =
        (ui.available_height() - header_h - status_bar_h - whisper_bar_h - input_bar_h).max(80.0);

    // Top section header: GROUP TEXT CHAT (left) + Session Safety Code pill (right)
    let hdr_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), header_h));
    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(hdr_rect.shrink2(Vec2::new(18.0, 0.0))),
        |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new("GROUP TEXT CHAT")
                        .font(semibold_font(ui.ctx(), 11.0))
                        .color(t.text_secondary),
                );
                if let Some(code) = safety_code {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let copied_id = egui::Id::new("ekip_safety_copied_until");
                        let sc_copied_until: Option<Instant> =
                            ui.ctx().memory(|m| m.data.get_temp(copied_id));
                        let is_copied = sc_copied_until.is_some_and(|u| Instant::now() < u);
                        if is_copied {
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(250));
                        }
                        let pill_label = if is_copied {
                            "Verified".to_string()
                        } else {
                            code.to_string()
                        };
                        let font = if is_copied {
                            semibold_font(ui.ctx(), 10.5)
                        } else {
                            egui::FontId::monospace(10.5)
                        };
                        let fg_base = if is_copied {
                            t.accent_voice
                        } else {
                            t.text_secondary
                        };
                        let bg_base = if is_copied {
                            t.live_pill_bg
                        } else {
                            t.bg_surface
                        };
                        let border = if is_copied {
                            t.live_pill_border
                        } else {
                            t.border_subtle
                        };
                        let galley = ui
                            .painter()
                            .layout_no_wrap(pill_label, font, fg_base);
                        let pad_x = 9.0_f32;
                        let icon_w = 11.0_f32;
                        let icon_gap = 5.5_f32;
                        let pill_w = (pad_x * 2.0 + icon_w + icon_gap + galley.size().x).ceil();
                        let pill_h = 22.0_f32;
                        let (sc_rect, sc_resp) =
                            ui.allocate_exact_size(Vec2::new(pill_w, pill_h), Sense::click());
                        if ui.is_rect_visible(sc_rect) {
                            let draw_bg = if sc_resp.hovered() && !is_copied {
                                t.bg_surface_hover
                            } else {
                                bg_base
                            };
                            let draw_fg = if sc_resp.hovered() && !is_copied {
                                t.text_primary
                            } else {
                                fg_base
                            };
                            ui.painter().rect(
                                sc_rect,
                                Rounding::same(11.0),
                                draw_bg,
                                Stroke::new(1.0_f32, border),
                            );
                            let icon_rect = Rect::from_center_size(
                                Pos2::new(sc_rect.left() + pad_x + icon_w * 0.5, sc_rect.center().y),
                                Vec2::splat(icon_w),
                            );
                            if is_copied {
                                draw_check_icon(ui.painter(), icon_rect, draw_fg);
                            } else {
                                draw_shield_icon(ui.painter(), icon_rect, draw_fg);
                            }
                            ui.painter().galley(
                                Pos2::new(
                                    sc_rect.left() + pad_x + icon_w + icon_gap,
                                    sc_rect.center().y - galley.size().y * 0.5,
                                ),
                                galley,
                                draw_fg,
                            );
                        }
                        let clicked = sc_resp.clicked();
                        sc_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!(
                                "Session Safety Code: {code}\n\nMatching this code with peers in the room confirms your voice, chat, and files are end-to-end encrypted without interception.\n\nClick to copy"
                            ));
                        if clicked {
                            ui.ctx().memory_mut(|m| {
                                m.data.insert_temp(
                                    copied_id,
                                    Instant::now() + std::time::Duration::from_secs(2),
                                );
                            });
                            action = ChatAction::CopySafetyCode(code.to_string());
                        }

                        ui.add_space(6.0);
                        let (pq_label, pq_fg, pq_bg, pq_border, pq_tip) = if room_key_active {
                            (
                                "PQ+PSK",
                                t.accent_voice,
                                t.live_pill_bg,
                                t.live_pill_border,
                                "Post-Quantum Hybrid + Out-of-Band Room Key (Protocol v7)\nX25519 + ML-KEM-768 (FIPS 203) + 256-bit Room Key PSK + ChaCha20-Poly1305\nThe Room Key is never transmitted over the network.",
                            )
                        } else {
                            (
                                "PQ",
                                t.accent_text,
                                t.accent_bg,
                                t.border_subtle,
                                "Post-Quantum Hybrid Encryption (Protocol v7)\nX25519 + ML-KEM-768 (FIPS 203) + ChaCha20-Poly1305\nAccess mode: Host Approval",
                            )
                        };
                        let pq_galley = ui.painter().layout_no_wrap(
                            pq_label.to_string(),
                            semibold_font(ui.ctx(), 10.0),
                            pq_fg,
                        );
                        let pq_w = (14.0 + pq_galley.size().x).ceil();
                        let (pq_rect, pq_resp) =
                            ui.allocate_exact_size(Vec2::new(pq_w, 22.0), Sense::hover());
                        if ui.is_rect_visible(pq_rect) {
                            ui.painter().rect(
                                pq_rect,
                                Rounding::same(11.0),
                                pq_bg,
                                Stroke::new(1.0_f32, pq_border),
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    pq_rect.center().x - pq_galley.size().x * 0.5,
                                    pq_rect.center().y - pq_galley.size().y * 0.5,
                                ),
                                pq_galley,
                                pq_fg,
                            );
                        }
                        pq_resp.on_hover_text(pq_tip);
                    });
                }
            });
        },
    );

    if show_reconnect_bar {
        let status_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + header_h),
            Vec2::new(rect.width(), status_bar_h),
        );
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(status_rect.shrink2(Vec2::new(16.0, 4.0))),
            |ui| {
                let (bg_col, border_col, fg_col) = match session {
                    SessionState::ReconnectPaused { .. } => {
                        (t.danger_pill_bg, t.danger_text, t.danger_pill_text)
                    }
                    _ => (t.warn_bg, t.warn_border, t.warn_text),
                };
                egui::Frame::none()
                    .fill(bg_col)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 5.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if !matches!(session, SessionState::ReconnectPaused { .. }) {
                                ui.spinner();
                                ui.add_space(4.0);
                            }
                            let status_msg = match session {
                                SessionState::WaitingForHost { attempt } => {
                                    if has_joined_room {
                                        format!("Reconnecting... (attempt {attempt})")
                                    } else {
                                        format!("Waiting for host to come online... (attempt {attempt})")
                                    }
                                }
                                SessionState::Migrating { target_name } => {
                                    format!("Migrating host to {target_name}...")
                                }
                                SessionState::ReconnectPaused { reason, .. } => {
                                    format!("Connection lost — {reason}")
                                }
                                _ => String::new(),
                            };
                            ui.label(RichText::new(status_msg).size(12.0).strong().color(fg_col));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let leave_btn = egui::Button::new(
                                    RichText::new("Leave")
                                        .size(11.5)
                                        .strong()
                                        .color(t.danger_pill_text),
                                )
                                .fill(t.danger_pill_bg)
                                .stroke(Stroke::new(1.0_f32, t.danger_text))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(62.0, 22.0));
                                if ui.add(leave_btn).clicked() {
                                    action = ChatAction::LeaveRoom;
                                }

                                if matches!(session, SessionState::ReconnectPaused { .. }) {
                                    let retry_btn = egui::Button::new(
                                        RichText::new("Retry")
                                            .size(11.5)
                                            .strong()
                                            .color(t.on_accent_text),
                                    )
                                    .fill(t.accent)
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(62.0, 22.0));
                                    if ui.add(retry_btn).clicked() {
                                        action = ChatAction::RetryReconnect;
                                    }
                                }
                            });
                        });
                    });
            },
        );
    }

    let new_messages_arrived = messages.len() > state.last_seen_count;
    if new_messages_arrived {
        state.last_seen_count = messages.len();
        if state.stick_to_bottom {
            state.scroll_to_bottom_requested = true;
        }
    }

    // Message feed area
    if let Some(hb) = heartbeat {
        hb.set_phase(hb_phase::UI_CHAT_FEED);
    }
    let feed_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + header_h + status_bar_h),
        Vec2::new(rect.width(), feed_h),
    );
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(feed_rect), |ui| {
        if matches!(session, SessionState::WaitingForApproval) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(350));
            ui.vertical_centered(|ui| {
                ui.add_space(((feed_rect.height() - 170.0) * 0.42).max(24.0));
                egui::Frame::none()
                    .fill(t.bg_surface)
                    .stroke(Stroke::new(1.0_f32, t.warn_border))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(egui::Margin::symmetric(24.0, 20.0))
                    .show(ui, |ui| {
                        ui.set_max_width(380.0);
                        ui.vertical_centered(|ui| {
                            ui.spinner();
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("Waiting for Host approval...")
                                    .size(16.0)
                                    .strong()
                                    .color(t.text_primary),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Waiting for the host to accept your join request.")
                                .size(12.5)
                                .color(t.text_secondary),
                            );
                            ui.add_space(14.0);
                            let cancel_btn = egui::Button::new(
                                RichText::new("Cancel")
                                    .size(13.0)
                                    .strong()
                                    .color(t.text_primary),
                            )
                            .fill(t.bg_sidebar)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .rounding(Rounding::same(8.0))
                            .min_size(Vec2::new(104.0, 32.0));
                            if ui.add(cancel_btn).clicked() {
                                action = ChatAction::CancelPendingJoin;
                            }
                        });
                    });
            });
            return;
        }

        let scroll_output = egui::ScrollArea::vertical()
            .id_salt("ekip_chat_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(state.stick_to_bottom)
            .show(ui, |ui| {
                ui.add_space(8.0);

                let top_banner = match session {
                    SessionState::Hosting { .. } => {
                        if room_key_active {
                            "Room is live! Share your EkipID and Room Key with your ekip."
                        } else {
                            "Room is live! Share your EkipID with your ekip (new peers wait for approval)."
                        }
                    }
                    SessionState::Connected => {
                        "Connected to Ekip voice & text room. Chat clears automatically when session ends."
                    }
                    SessionState::WaitingForHost { attempt } => {
                        let _ = attempt;
                        if has_joined_room {
                            "Connection interrupted — attempting to restore your session..."
                        } else {
                            "Waiting for host to come online..."
                        }
                    }
                    SessionState::Migrating { target_name } => {
                        let _ = target_name;
                        "Host left — seamlessly promoting the oldest member..."
                    }
                    SessionState::ReconnectPaused { .. } => {
                        "Disconnected from host. Chat history preserved — click Retry or Leave."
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

                ui.add_space(4.0);

                // Group consecutive messages from the same sender within 2 minutes (120,000 ms).
                let mut prev_sender: Option<(u16, &str, u64)> = None;
                for entry in messages {
                    match entry {
                        ChatEntry::System {
                            text,
                            sent_at_unix_ms,
                        } => {
                            prev_sender = None;
                            let ts = format_local_hhmm(*sent_at_unix_ms);
                            render_system_notice_banner(
                                ui,
                                &format!("[{ts}]  {text}"),
                                feed_rect.width(),
                            );
                        }
                        ChatEntry::User {
                            msg_id,
                            sender_id,
                            sender_node_id,
                            sender_name,
                            text,
                            sent_at_unix_ms,
                        } => {
                            let grouped = prev_sender.is_some_and(|(pid, pnode, pts)| {
                                pid == *sender_id
                                    && pnode == sender_node_id.as_str()
                                    && *sent_at_unix_ms >= pts
                                    && sent_at_unix_ms.saturating_sub(pts) <= 120_000
                            });
                            prev_sender =
                                Some((*sender_id, sender_node_id.as_str(), *sent_at_unix_ms));

                            let is_self =
                                !local_node_id.is_empty() && local_node_id == sender_node_id;
                            let is_host = peers
                                .iter()
                                .find(|p| p.peer_id == *sender_id)
                                .is_some_and(|p| p.is_host);
                            let can_delete = is_local_host || is_self;
                            ui.add_space(if grouped { 2.0 } else { 8.0 });
                            if render_chat_message_card(
                                ui,
                                *msg_id,
                                is_self,
                                sender_name,
                                is_host,
                                can_delete,
                                grouped,
                                text,
                                *sent_at_unix_ms,
                                feed_rect.width(),
                                Some(&mut state.shaped_cache),
                            ) {
                                action = ChatAction::DeleteMessage(*msg_id);
                            }
                        }
                        ChatEntry::Attachment {
                            msg_id,
                            sender_id,
                            sender_node_id,
                            sender_name,
                            caption: _,
                            attachment,
                            sent_at_unix_ms,
                        } => {
                            let grouped = prev_sender.is_some_and(|(pid, pnode, pts)| {
                                pid == *sender_id
                                    && pnode == sender_node_id.as_str()
                                    && *sent_at_unix_ms >= pts
                                    && sent_at_unix_ms.saturating_sub(pts) <= 120_000
                            });
                            prev_sender =
                                Some((*sender_id, sender_node_id.as_str(), *sent_at_unix_ms));

                            let is_self =
                                !local_node_id.is_empty() && local_node_id == sender_node_id;
                            let is_host = peers
                                .iter()
                                .find(|p| p.peer_id == *sender_id)
                                .is_some_and(|p| p.is_host);
                            let can_delete = is_local_host || is_self;
                            ui.add_space(if grouped { 2.0 } else { 8.0 });
                            if let Some(att_act) = render_attachment_card(
                                ui,
                                state,
                                *msg_id,
                                is_self,
                                sender_name,
                                is_host,
                                can_delete,
                                grouped,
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
                if pill_resp.hovered() {
                    t.accent_hover
                } else {
                    t.accent
                },
                Stroke::NONE,
            );
            ui.painter().text(
                pill_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Jump to latest ↓",
                egui::FontId::proportional(11.5),
                t.on_accent_text,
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
                if t.is_light {
                    Color32::from_rgba_unmultiplied(219, 234, 254, 220)
                } else {
                    Color32::from_rgba_premultiplied(15, 25, 35, 215)
                },
                Stroke::new(2.0_f32, t.accent),
            );
            ui.painter().text(
                feed_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop file or image to share with Ekip (max 50 MB)",
                egui::FontId::proportional(15.0),
                t.text_primary,
            );
        }
    });

    // Active Private Whisper Status Banner (directly above chat input bar)
    if let Some((target_name, blocked)) = whisper_status_banner {
        let w_rect = Rect::from_min_max(
            Pos2::new(rect.left(), rect.bottom() - input_bar_h - whisper_bar_h),
            Pos2::new(rect.right(), rect.bottom() - input_bar_h),
        );
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(w_rect.shrink2(Vec2::new(16.0, 3.0))),
            |ui| {
                let (bg, border, fg) = if blocked {
                    (t.warn_bg, t.warn_border, t.warn_text)
                } else {
                    (t.accent_bg, t.accent, t.accent_text)
                };
                egui::Frame::none()
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 3.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_centered(|ui| {
                            let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            draw_whisper_icon(ui.painter(), ic_r, fg);
                            ui.add_space(4.0);
                            let formatted_target = format_display_text(&target_name);
                            let msg = if blocked {
                                format!("Whisper blocked — unmute or undeafen to whisper to {formatted_target}")
                            } else {
                                format!("Whispering to {formatted_target} — private")
                            };
                            ui.label(RichText::new(msg).size(12.0).strong().color(fg));
                        });
                    });
            },
        );
    }

    // Bottom input bar
    if let Some(hb) = heartbeat {
        hb.set_phase(hb_phase::UI_CHAT_INPUT);
    }
    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - input_bar_h),
        Pos2::new(rect.right(), rect.bottom()),
    );
    ui.painter().rect_filled(bar_rect, Rounding::ZERO, t.bg_sidebar);
    ui.painter().line_segment(
        [bar_rect.left_top(), bar_rect.right_top()],
        Stroke::new(1.0_f32, t.border_subtle),
    );

    let input_enabled = matches!(
        session,
        SessionState::Hosting { .. } | SessionState::Connected
    );
    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(bar_rect.shrink2(Vec2::new(16.0, 10.0))),
        |ui| {
            ui.add_enabled_ui(input_enabled, |ui| {
                // Clipboard screenshot preview bar
            let mut clear_staged = false;
            if let Some(staged) = &state.staged_image {
                egui::Frame::none()
                    .fill(t.bg_surface)
                    .stroke(Stroke::new(1.0_f32, t.accent))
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
                                        .color(t.accent_text),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{}x{}  ·  {}",
                                        staged.width,
                                        staged.height,
                                        format_bytes(staged.png_bytes.len() as u64)
                                    ))
                                    .size(11.0)
                                    .color(t.text_secondary),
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
                                        .color(t.on_accent_text),
                                )
                                .fill(t.accent)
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

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let send_btn_w = 78.0;
                let row_h = 40.0;
                let pill_w = (ui.available_width() - send_btn_w - 8.0).max(120.0);

                // Unified input container: paperclip integrated inside left + borderless TextEdit + accent focus ring
                let mut enter_pressed = false;
                let mut edit_resp_opt: Option<egui::Response> = None;
                let input_focus_id = ui.id().with("chat_input_focused");
                let was_focused =
                    ui.memory(|m| m.data.get_temp::<bool>(input_focus_id).unwrap_or(false));
                let input_border = if was_focused {
                    t.accent
                } else {
                    t.border_subtle
                };

                egui::Frame::none()
                    .fill(t.bg_surface)
                    .stroke(Stroke::new(1.0_f32, input_border))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(6.0, 0.0))
                    .show(ui, |ui| {
                        ui.set_width((pill_w - 12.0).max(108.0));
                        ui.set_height(row_h);
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;

                            // Paperclip button integrated inside left side of input container
                            let (clip_rect, clip_resp) =
                                ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                            if ui.is_rect_visible(clip_rect) {
                                if clip_resp.hovered() {
                                    ui.painter().rect_filled(
                                        clip_rect,
                                        Rounding::same(7.0),
                                        t.bg_surface_hover,
                                    );
                                }
                                draw_paperclip_icon(
                                    ui.painter(),
                                    Rect::from_center_size(clip_rect.center(), Vec2::splat(17.0)),
                                    if clip_resp.hovered() {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    },
                                );
                            }
                            if clip_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Attach file or image (max 50 MB)")
                                .clicked()
                            {
                                action = ChatAction::PickFileToSend;
                            }

                            let edit_w = (ui.available_width() - 4.0).max(60.0);
                            let draft_is_rtl = contains_arabic_or_persian(&state.draft);
                            let mut persian_layouter =
                                |ui: &egui::Ui, string: &str, _wrap_width: f32| {
                                    let shaped = format_editor_text(string);
                                    let mut job = egui::text::LayoutJob::single_section(
                                        shaped,
                                        egui::TextFormat {
                                            font_id: egui::TextStyle::Body.resolve(ui.style()),
                                            color: t.text_primary,
                                            ..Default::default()
                                        },
                                    );
                                    // Singleline TextEdit handles horizontal scroll and right alignment
                                    // via TextEdit::horizontal_align; job.halign MUST stay Align::LEFT so
                                    // epaint keeps glyphs in positive [0..width] coordinates.
                                    job.wrap.max_width = f32::INFINITY;
                                    ui.fonts(|f| f.layout_job(job))
                                };
                            let edit = egui::TextEdit::singleline(&mut state.draft)
                                .id(egui::Id::new("ekip_chat_input"))
                                .frame(false)
                                .hint_text(
                                    RichText::new("Message Ekip... (Ctrl+V to paste image)")
                                        .color(t.text_muted),
                                )
                                .char_limit(500)
                                .horizontal_align(if draft_is_rtl {
                                    Align::RIGHT
                                } else {
                                    Align::LEFT
                                })
                                .vertical_align(Align::Center)
                                .margin(egui::Margin::symmetric(6.0, 8.0))
                                .desired_width(edit_w)
                                .layouter(&mut persian_layouter);
                            let resp = ui.add_sized([edit_w, row_h], edit);
                            enter_pressed = resp.lost_focus()
                                && ui
                                    .input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                            edit_resp_opt = Some(resp);
                        });
                    });

                let now_focused = edit_resp_opt.as_ref().is_some_and(|r| r.has_focus());
                ui.memory_mut(|m| m.data.insert_temp(input_focus_id, now_focused));

                let (send_rect, send_resp) = ui.allocate_exact_size(
                    Vec2::new(send_btn_w, row_h),
                    Sense::click(),
                );
                let send_fill = if send_resp.is_pointer_button_down_on() {
                    t.accent_active
                } else if send_resp.hovered() {
                    t.accent_hover
                } else {
                    t.accent
                };
                ui.painter()
                    .rect_filled(send_rect, Rounding::same(10.0), send_fill);
                let send_galley = egui::WidgetText::from(
                    RichText::new("Send")
                        .size(13.5)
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
                        send_rect.center().x - send_galley.size().x * 0.5,
                        send_rect.center().y - send_galley.size().y * 0.5,
                    ),
                    send_galley,
                    t.on_accent_text,
                );

                let clicked_send = send_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();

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
                        if let Some(resp) = edit_resp_opt {
                            resp.request_focus();
                        }
                    }
                }
            });
            });
        },
    );

    // Fullscreen Image Lightbox Overlay
    if let Some(modal_id) = state.modal_preview_transfer_id {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.modal_preview_transfer_id = None;
        } else if let Some(cached) = attachment_cache.get(modal_id) {
            if let Some(tex) = ensure_image_texture(ui.ctx(), state, modal_id, &cached.bytes) {
                let screen = ui.ctx().screen_rect();
                let file_title = cached.info.file_name.clone();
                let size_str = format_bytes(cached.info.size_bytes);
                let natural = tex.size_vec2();

                let mut close_lightbox = false;
                let mut save_clicked = false;

                egui::Area::new(egui::Id::new("ekip_image_lightbox"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(screen.min)
                    .show(ui.ctx(), |ui| {
                        ui.set_clip_rect(screen);
                        let (bg_rect, bg_resp) =
                            ui.allocate_exact_size(screen.size(), Sense::click());
                        ui.painter().rect_filled(
                            bg_rect,
                            Rounding::ZERO,
                            Color32::from_rgba_unmultiplied(8, 10, 14, 232),
                        );

                        // Top header bar (file info on left, Save As... and Close X on right)
                        let top_bar_h = 56.0;
                        let top_bar_rect =
                            Rect::from_min_size(screen.min, Vec2::new(screen.width(), top_bar_h));
                        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(top_bar_rect), |ui| {
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label(
                                    RichText::new(format!("{file_title}  ·  {size_str}"))
                                        .size(13.0)
                                        .strong()
                                        .color(t.text_primary),
                                );
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(18.0);
                                    let close_btn = egui::Button::new(
                                        RichText::new("X")
                                            .size(14.0)
                                            .strong()
                                            .color(t.text_primary),
                                    )
                                    .fill(t.bg_surface)
                                    .stroke(Stroke::new(1.0_f32, t.border_subtle))
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(34.0, 32.0));
                                    if ui
                                        .add(close_btn)
                                        .on_hover_text("Close (Esc)")
                                        .clicked()
                                    {
                                        close_lightbox = true;
                                    }

                                    ui.add_space(8.0);

                                    let save_btn = egui::Button::new(
                                        RichText::new("Save As...")
                                            .size(13.0)
                                            .strong()
                                            .color(t.on_accent_text),
                                    )
                                    .fill(t.accent)
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(96.0, 32.0));
                                    if ui.add(save_btn).clicked() {
                                        save_clicked = true;
                                    }
                                });
                            });
                        });

                        // Centered image scaled proportionally to fit the viewport
                        let content_area = Rect::from_min_max(
                            Pos2::new(screen.left() + 28.0, screen.top() + top_bar_h + 8.0),
                            Pos2::new(screen.right() - 28.0, screen.bottom() - 28.0),
                        );
                        let avail_w = content_area.width().max(120.0);
                        let avail_h = content_area.height().max(120.0);
                        let scale = (avail_w / natural.x.max(1.0))
                            .min(avail_h / natural.y.max(1.0))
                            .min(1.5);
                        let disp = natural * scale;
                        let img_rect = Rect::from_center_size(content_area.center(), disp);

                        ui.painter().rect(
                            img_rect.expand(2.0),
                            Rounding::same(8.0),
                            t.bg_main,
                            Stroke::new(1.0_f32, t.border_subtle),
                        );

                        let img_resp = ui
                            .allocate_new_ui(egui::UiBuilder::new().max_rect(img_rect), |ui| {
                                ui.add(
                                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), disp))
                                        .rounding(Rounding::same(8.0))
                                        .sense(Sense::click()),
                                )
                            })
                            .inner;

                        if bg_resp.clicked()
                            && !img_resp.hovered()
                            && !ui.rect_contains_pointer(top_bar_rect)
                        {
                            close_lightbox = true;
                        }
                    });

                if save_clicked {
                    action = ChatAction::SaveAttachmentAs(modal_id);
                }
                if close_lightbox {
                    state.modal_preview_transfer_id = None;
                }
            } else if state.decoding_in_flight.contains(&modal_id) {
                // Still decoding off-thread; keep modal open cleanly.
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
    bytes: &Bytes,
) -> Option<egui::TextureHandle> {
    if let Some(tex) = state.textures.get(&transfer_id) {
        return Some(tex.clone());
    }
    if state.failed_image_decode.contains(&transfer_id)
        || state.decoding_in_flight.contains(&transfer_id)
    {
        return None;
    }
    if state
        .decode_tx
        .try_send(ImageDecodeJob {
            transfer_id,
            bytes: bytes.clone(),
            ctx: ctx.clone(),
        })
        .is_ok()
    {
        state.decoding_in_flight.insert(transfer_id);
    }
    None
}

fn try_read_clipboard_image(ctx: &egui::Context) -> Option<StagedImage> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let img = cb.get_image().ok()?;
    if img.width == 0
        || img.height == 0
        || img.width > MAX_IMAGE_DIMENSION as usize
        || img.height > MAX_IMAGE_DIMENSION as usize
    {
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
    if png_bytes.is_empty() || (png_bytes.len() as u64) > MAX_IMAGE_BYTES {
        return None;
    }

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
    let t = active_theme();
    let row_w = (feed_w - 36.0).max(200.0);
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, 18.0),
            egui::Layout::top_down(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(format_display_text(text))
                        .size(11.5)
                        .color(t.text_muted),
                );
            },
        );
    });
    ui.add_space(3.0);
}

#[allow(clippy::too_many_arguments)]
fn render_bubble_row(
    ui: &mut egui::Ui,
    hov_id: egui::Id,
    feed_w: f32,
    is_self: bool,
    grouped: bool,
    can_delete: bool,
    sender_name: &str,
    is_host: bool,
    ts: &str,
    content_w: f32,
    add_body: impl FnOnce(&mut egui::Ui),
) -> (bool, Rect) {
    let t = active_theme();
    let mut delete_clicked = false;
    let prev_hovered = ui.memory(|m| m.data.get_temp::<bool>(hov_id).unwrap_or(false));
    let row_w = (feed_w - 12.0).max(220.0);

    let max_bubble_w = (feed_w * 0.68).clamp(180.0, 620.0);
    let min_bubble_w = 72.0_f32;
    let bubble_w = (content_w + 24.0).clamp(min_bubble_w, max_bubble_w);
    let inner_w = (bubble_w - 24.0).max(48.0);

    let (fill, border, rounding, ts_col) = if is_self {
        (
            t.bubble_own_bg,
            t.bubble_own_border,
            Rounding {
                nw: 14.0,
                ne: 14.0,
                sw: 14.0,
                se: 4.0,
            },
            t.bubble_own_ts,
        )
    } else {
        (
            t.bubble_peer_bg,
            t.bubble_peer_border,
            Rounding {
                nw: 14.0,
                ne: 14.0,
                sw: 4.0,
                se: 14.0,
            },
            t.text_muted,
        )
    };

    let render_bubble_frame = |ui: &mut egui::Ui| -> Rect {
        let mut frame_rect = Rect::NOTHING;
        ui.allocate_ui_with_layout(
            Vec2::new(bubble_w, 0.0),
            egui::Layout::top_down(Align::Min),
            |ui| {
                ui.set_max_width(bubble_w);
                let resp = egui::Frame::none()
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(rounding)
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        if !is_self && !grouped {
                            let shaped_name = format_display_text(sender_name);
                            let name_col = if is_host {
                                t.accent_text
                            } else {
                                avatar_color(sender_name)
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(
                                    RichText::new(&shaped_name)
                                        .size(12.5)
                                        .strong()
                                        .color(name_col),
                                );
                                if is_host {
                                    egui::Frame::none()
                                        .fill(t.host_badge_bg)
                                        .stroke(Stroke::new(1.0_f32, t.host_badge_border))
                                        .rounding(Rounding::same(4.0))
                                        .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("HOST")
                                                    .size(9.0)
                                                    .strong()
                                                    .color(t.host_badge_text),
                                            );
                                        });
                                }
                            });
                            ui.add_space(3.0);
                        }

                        add_body(ui);

                        ui.add_space(3.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(inner_w, 13.0),
                            egui::Layout::right_to_left(Align::Center),
                            |ui| {
                                ui.set_max_width(inner_w);
                                ui.label(RichText::new(ts).size(10.0).color(ts_col));
                            },
                        );
                    })
                    .response;
                frame_rect = resp.rect;
            },
        );
        frame_rect
    };

    let render_delete_slot = |ui: &mut egui::Ui, clicked_out: &mut bool| {
        if !can_delete {
            return;
        }
        let (del_rect, del_resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
        if prev_hovered || del_resp.hovered() {
            let col = if del_resp.hovered() {
                t.danger_text
            } else {
                t.text_secondary
            };
            draw_trash_icon(ui.painter(), del_rect.shrink(3.5), col);
        }
        if del_resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Delete message")
            .clicked()
        {
            *clicked_out = true;
        }
    };

    let mut bubble_rect = Rect::NOTHING;
    let row_resp = ui
        .allocate_ui_with_layout(
            Vec2::new(row_w, 0.0),
            egui::Layout::top_down(Align::Min),
            |ui| {
                ui.set_max_width(row_w);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if is_self {
                        let del_total = if can_delete { 24.0 } else { 0.0 };
                        let left_spacer = (row_w - 12.0 - bubble_w - del_total).max(4.0);
                        ui.add_space(left_spacer);
                        render_delete_slot(ui, &mut delete_clicked);
                        if can_delete {
                            ui.add_space(4.0);
                        }
                        bubble_rect = render_bubble_frame(ui);
                    } else {
                        ui.add_space(12.0);
                        if !grouped {
                            let (av_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                            let av_center = av_rect.center();
                            let av_bg = if is_host {
                                t.accent_bg
                            } else {
                                t.bg_surface_hover
                            };
                            ui.painter().circle_filled(av_center, 13.5, av_bg);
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
                                egui::FontId::proportional(11.5),
                                if is_host {
                                    t.accent_text
                                } else {
                                    t.text_primary
                                },
                            );
                        } else {
                            ui.add_space(28.0);
                        }
                        ui.add_space(6.0);
                        bubble_rect = render_bubble_frame(ui);
                        if can_delete {
                            ui.add_space(4.0);
                            render_delete_slot(ui, &mut delete_clicked);
                        }
                    }
                });
            },
        )
        .response;

    let is_hovered = ui.rect_contains_pointer(row_resp.rect);
    ui.memory_mut(|m| {
        m.data.insert_temp(hov_id, is_hovered);
    });
    (delete_clicked, bubble_rect)
}

#[allow(clippy::too_many_arguments)]
fn render_attachment_card(
    ui: &mut egui::Ui,
    state: &mut ChatUiState,
    msg_id: u64,
    is_self: bool,
    sender_name: &str,
    is_host: bool,
    can_delete: bool,
    grouped: bool,
    attachment: &AttachmentInfo,
    sent_at_unix_ms: u64,
    feed_w: f32,
    attachment_cache: &AttachmentCache,
) -> Option<ChatAction> {
    let t = active_theme();
    let mut act = None;
    let ts = format_local_hhmm(sent_at_unix_ms);
    let card_hov_id = ui.id().with(("att_card_hov", msg_id));
    let max_bubble_w = (feed_w * 0.68).clamp(200.0, 580.0);
    let max_inner_w = (max_bubble_w - 24.0).max(160.0);

    let cached_opt = attachment_cache.get(attachment.transfer_id);
    let image_tex = if attachment.kind == AttachmentKind::Image
        && !state.transfer_progress.contains_key(&attachment.transfer_id)
    {
        cached_opt.and_then(|cached| {
            ensure_image_texture(ui.ctx(), state, attachment.transfer_id, &cached.bytes)
        })
    } else {
        None
    };

    let image_decoding = attachment.kind == AttachmentKind::Image
        && image_tex.is_none()
        && state.decoding_in_flight.contains(&attachment.transfer_id);

    let progress_opt = state
        .transfer_progress
        .get(&attachment.transfer_id)
        .copied();
    let mut content_w = if let Some(ref tex) = image_tex {
        let nat = tex.size_vec2();
        let img_max_w = max_inner_w.min(310.0);
        let scale = (img_max_w / nat.x.max(1.0))
            .min(240.0 / nat.y.max(1.0))
            .min(1.0);
        (nat.x * scale).max(180.0).min(max_inner_w)
    } else if progress_opt.is_some() {
        max_inner_w.min(265.0)
    } else if cached_opt.is_some() {
        max_inner_w.min(295.0)
    } else {
        max_inner_w.min(270.0)
    };

    if !is_self && !grouped {
        let shaped_sender = state.shaped_cache.format_cached(sender_name);
        let name_w = ui
            .painter()
            .layout_no_wrap(
                shaped_sender,
                egui::FontId::proportional(12.5),
                t.text_primary,
            )
            .size()
            .x
            + if is_host { 52.0 } else { 8.0 };
        content_w = content_w.max(name_w).min(max_inner_w);
    }

    let bubble_fg = if is_self {
        t.bubble_own_text
    } else {
        t.bubble_peer_text
    };
    let bubble_sub = if is_self {
        t.bubble_own_ts
    } else {
        t.text_secondary
    };

    let mut open_preview = false;
    let (delete_clicked, _) = render_bubble_row(
        ui,
        card_hov_id,
        feed_w,
        is_self,
        grouped,
        can_delete,
        sender_name,
        is_host,
        &ts,
        content_w,
        |ui| {
            if let Some((done, total)) = progress_opt {
                let frac = if total > 0 {
                    (done as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui.label(
                    RichText::new(&attachment.file_name)
                        .size(12.5)
                        .strong()
                        .color(bubble_fg),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new(frac)
                        .fill(t.accent_voice)
                        .text(format!("{} / {}", format_bytes(done), format_bytes(total))),
                );
            } else if let Some(ref tex) = image_tex {
                let nat = tex.size_vec2();
                let img_max_w = max_inner_w.min(310.0);
                let scale = (img_max_w / nat.x.max(1.0))
                    .min(240.0 / nat.y.max(1.0))
                    .min(1.0);
                let disp = nat * scale;
                let img_resp = ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), disp))
                        .rounding(Rounding::same(8.0))
                        .sense(Sense::click()),
                );
                if img_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Click to preview full image")
                    .clicked()
                {
                    open_preview = true;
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
                        .color(bubble_sub),
                    );
                    if ui.small_button("Save As...").clicked() {
                        act = Some(ChatAction::SaveAttachmentAs(attachment.transfer_id));
                    }
                });
            } else if image_decoding {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Loading image...")
                            .size(12.0)
                            .color(bubble_sub),
                    );
                });
            } else if cached_opt.is_some() {
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    draw_file_icon(
                        ui.painter(),
                        icon_rect,
                        if is_self { bubble_fg } else { t.accent },
                    );
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((content_w - 118.0).max(80.0));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&attachment.file_name)
                                    .size(12.5)
                                    .strong()
                                    .color(bubble_fg),
                            )
                            .truncate(),
                        );
                        ui.label(
                            RichText::new(format_bytes(attachment.size_bytes))
                                .size(11.0)
                                .color(bubble_sub),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let btn_fill = if is_self && t.is_light {
                            Color32::WHITE
                        } else {
                            t.accent
                        };
                        let btn_fg = if is_self && t.is_light {
                            t.accent
                        } else {
                            t.on_accent_text
                        };
                        let save_btn = egui::Button::new(
                            RichText::new("Save As...")
                                .size(11.5)
                                .strong()
                                .color(btn_fg),
                        )
                        .fill(btn_fill)
                        .rounding(Rounding::same(6.0));
                        if ui.add(save_btn).clicked() {
                            act = Some(ChatAction::SaveAttachmentAs(attachment.transfer_id));
                        }
                    });
                });
            } else {
                ui.label(
                    RichText::new(format!(
                        "[{}] ({}) — evicted from 150 MB session cache",
                        attachment.file_name,
                        format_bytes(attachment.size_bytes)
                    ))
                    .size(11.5)
                    .italics()
                    .color(bubble_sub),
                );
            }
        },
    );

    if open_preview {
        state.modal_preview_transfer_id = Some(attachment.transfer_id);
    }
    if delete_clicked && act.is_none() {
        act = Some(ChatAction::DeleteMessage(msg_id));
    }
    act
}

#[allow(clippy::too_many_arguments)]
fn render_chat_message_card(
    ui: &mut egui::Ui,
    msg_id: u64,
    is_self: bool,
    sender_name: &str,
    is_host: bool,
    can_delete: bool,
    grouped: bool,
    text: &str,
    sent_at_unix_ms: u64,
    feed_w: f32,
    shaped_cache: Option<&mut ShapedTextCache>,
) -> bool {
    render_chat_message_card_with_rect(
        ui,
        msg_id,
        is_self,
        sender_name,
        is_host,
        can_delete,
        grouped,
        text,
        sent_at_unix_ms,
        feed_w,
        shaped_cache,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
fn render_chat_message_card_with_rect(
    ui: &mut egui::Ui,
    msg_id: u64,
    is_self: bool,
    sender_name: &str,
    is_host: bool,
    can_delete: bool,
    grouped: bool,
    text: &str,
    sent_at_unix_ms: u64,
    feed_w: f32,
    shaped_cache: Option<&mut ShapedTextCache>,
) -> (bool, Rect) {
    let t = active_theme();
    let is_rtl = contains_arabic_or_persian(text);
    let (shaped_body, shaped_sender) = match shaped_cache {
        Some(cache) => (
            cache.format_cached(text),
            if !is_self && !grouped {
                cache.format_cached(sender_name)
            } else {
                String::new()
            },
        ),
        None => (
            format_display_text(text),
            if !is_self && !grouped {
                format_display_text(sender_name)
            } else {
                String::new()
            },
        ),
    };
    let ts = format_local_hhmm(sent_at_unix_ms);
    let card_hov_id = ui.id().with(("msg_card_hov", msg_id));

    let max_bubble_w = (feed_w * 0.68).clamp(180.0, 620.0);
    let min_inner_w = 48.0_f32;
    let max_inner_w = (max_bubble_w - 24.0).max(min_inner_w);

    let body_fg = if is_self {
        t.bubble_own_text
    } else {
        t.bubble_peer_text
    };
    let body_w = ui
        .painter()
        .layout(
            shaped_body.clone(),
            egui::FontId::proportional(13.0),
            body_fg,
            max_inner_w,
        )
        .size()
        .x;
    let ts_w = ui
        .painter()
        .layout_no_wrap(ts.clone(), egui::FontId::proportional(10.0), t.text_muted)
        .size()
        .x;
    let hdr_w = if !is_self && !grouped {
        ui.painter()
            .layout_no_wrap(
                shaped_sender,
                egui::FontId::proportional(12.5),
                t.text_primary,
            )
            .size()
            .x
            + if is_host { 52.0 } else { 8.0 }
    } else {
        0.0
    };

    let content_w = (body_w.max(ts_w + 8.0).max(hdr_w) + 6.0).clamp(min_inner_w, max_inner_w);
    let body_align = if is_rtl { Align::Max } else { Align::Min };

    render_bubble_row(
        ui,
        card_hov_id,
        feed_w,
        is_self,
        grouped,
        can_delete,
        sender_name,
        is_host,
        &ts,
        content_w,
        |ui| {
            let segments = parse_chat_segments(text);
            let has_url = segments.iter().any(|s| matches!(s, ChatSegment::Url(_)));
            if !has_url {
                let mut job = egui::text::LayoutJob::single_section(
                    shaped_body.clone(),
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(13.0),
                        color: body_fg,
                        ..Default::default()
                    },
                );
                job.wrap.max_width = content_w;
                job.halign = if is_rtl { Align::RIGHT } else { Align::LEFT };
                ui.with_layout(egui::Layout::top_down(body_align), |ui| {
                    ui.set_max_width(content_w);
                    ui.add(egui::Label::new(job).selectable(true).wrap());
                });
            } else {
                ui.with_layout(egui::Layout::top_down(body_align), |ui| {
                    ui.set_max_width(content_w);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for seg in segments {
                            match seg {
                                ChatSegment::Text(part) => {
                                    let shaped_part = format_display_text(part);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(shaped_part)
                                                .size(13.0)
                                                .color(body_fg),
                                        )
                                        .selectable(true)
                                        .wrap(),
                                    );
                                }
                                ChatSegment::Url(url) => {
                                    let resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(url)
                                                .size(13.0)
                                                .color(if is_self && t.is_light {
                                                    body_fg
                                                } else {
                                                    t.accent_text
                                                })
                                                .underline(),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if resp
                                        .clone()
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(url)
                                        .clicked()
                                    {
                                        open_url_safely(url);
                                    }
                                }
                            }
                        }
                    });
                });
            }
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatSegment<'a> {
    Text(&'a str),
    Url(&'a str),
}

pub(crate) use crate::win32::is_safe_http_url;

pub(crate) fn parse_chat_segments(text: &str) -> Vec<ChatSegment<'_>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while cursor < text.len() {
        let rem = &text[cursor..];
        let next_http = rem.find("http://");
        let next_https = rem.find("https://");
        let rel_start = match (next_http, next_https) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => {
                out.push(ChatSegment::Text(rem));
                break;
            }
        };
        let abs_start = cursor + rel_start;
        if abs_start > cursor {
            out.push(ChatSegment::Text(&text[cursor..abs_start]));
        }
        let after = &text[abs_start..];
        let raw_len = after
            .find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(after.len());
        let candidate = &after[..raw_len];
        let trimmed = candidate.trim_end_matches(['.', ',', ')', '!', '?']);
        if is_safe_http_url(trimmed) {
            out.push(ChatSegment::Url(trimmed));
            cursor = abs_start + trimmed.len();
        } else {
            // Not a valid URL — advance past the scheme prefix cleanly as plain text
            let advance = if after.starts_with("https://") { 8 } else { 7 };
            out.push(ChatSegment::Text(&text[abs_start..abs_start + advance]));
            cursor = abs_start + advance;
        }
    }
    out
}

fn open_url_safely(url: &str) {
    if !is_safe_http_url(url) {
        return;
    }
    crate::win32::open_url_safely(url);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::configure_fonts;

    #[test]
    fn url_extractor_accepts_http_https_trims_punct_and_rejects_unsafe() {
        let segs = parse_chat_segments("Check https://github.com/Yasin-Az/Ekip, and http://example.com/a)!");
        assert_eq!(
            segs,
            vec![
                ChatSegment::Text("Check "),
                ChatSegment::Url("https://github.com/Yasin-Az/Ekip"),
                ChatSegment::Text(", and "),
                ChatSegment::Url("http://example.com/a"),
                ChatSegment::Text(")!"),
            ]
        );
        assert!(is_safe_http_url("https://example.com"));
        assert!(is_safe_http_url("http://example.com/path?x=1"));
        assert!(!is_safe_http_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_safe_http_url("javascript:alert(1)"));
        assert!(!is_safe_http_url("https://bad url.com"));
        assert!(!is_safe_http_url("https://"));

        // Non-URL Persian text stays intact as a single Text segment
        let fa = parse_chat_segments("سلام دنیا https://example.com خوبی؟");
        assert_eq!(
            fa,
            vec![
                ChatSegment::Text("سلام دنیا "),
                ChatSegment::Url("https://example.com"),
                ChatSegment::Text(" خوبی؟"),
            ]
        );
    }

    #[test]
    fn chat_render_send_english_and_persian_never_blocks() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut state = ChatUiState::default();
        let cache = AttachmentCache::default();
        let session = SessionState::Hosting {
            room_code: "ekip1:test".into(),
        };
        let peers = vec![PeerDisplay {
            peer_id: 1,
            endpoint_id: "host_node".into(),
            username: "Host".into(),
            muted: false,
            deafened: false,
            is_host: true,
            speaking: false,
        }];
        let mut messages: Vec<ChatEntry> = Vec::new();

        for (step, draft_text) in ["hello world", "سلام چخبر", "grouped msg"].iter().enumerate() {
            state.draft = (*draft_text).to_string();
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("ekip_chat_input")));
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 560.0))),
                ..Default::default()
            };
            raw.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let mut sent_text = None;
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let ChatAction::SendMessage(txt) = render_chat_area(
                        ui,
                        &mut state,
                        &session,
                        true,
                        true,
                        "host_node",
                        &peers,
                        &messages,
                        &cache,
                        Some("F2D8-15D0-F77F-FAFD"),
                        false,
                        None,
                        None,
                    ) {
                        sent_text = Some(txt);
                    }
                });
            });
            assert_eq!(sent_text.as_deref(), Some(*draft_text));

            messages.push(ChatEntry::User {
                msg_id: (step as u64) + 1,
                sender_id: 1,
                sender_node_id: "host_node".into(),
                sender_name: "Host".into(),
                text: (*draft_text).to_string(),
                sent_at_unix_ms: 1_700_000_000_000 + (step as u64) * 5_000,
            });

            let raw2 = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 560.0))),
                ..Default::default()
            };
            let _ = ctx.run(raw2, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = render_chat_area(
                        ui,
                        &mut state,
                        &session,
                        true,
                        true,
                        "host_node",
                        &peers,
                        &messages,
                        &cache,
                        Some("F2D8-15D0-F77F-FAFD"),
                        true,
                        None,
                        None,
                    );
                });
            });
        }

        // Also include an incoming peer bubble + attachment entry to test both bubble sides
        messages.push(ChatEntry::User {
            msg_id: 50,
            sender_id: 2,
            sender_node_id: "peer_node".into(),
            sender_name: "TestPeer".into(),
            text: "Looks great on my end!".into(),
            sent_at_unix_ms: 1_700_000_020_000,
        });
        messages.push(ChatEntry::Attachment {
            msg_id: 99,
            sender_id: 1,
            sender_node_id: "host_node".into(),
            sender_name: "Host".into(),
            caption: None,
            attachment: AttachmentInfo {
                transfer_id: 99,
                file_name: "notes.txt".into(),
                mime_type: "text/plain".into(),
                size_bytes: 128,
                kind: AttachmentKind::File,
            },
            sent_at_unix_ms: 1_700_000_030_000,
        });
        let raw_att = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 560.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw_att, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = render_chat_area(
                    ui,
                    &mut state,
                    &session,
                    true,
                    true,
                    "host_node",
                    &peers,
                    &messages,
                    &cache,
                    None,
                    false,
                    None,
                    None,
                );
            });
        });

        // Verify reconnect-paused banner keeps existing chat entries visible
        let paused_session = SessionState::ReconnectPaused {
            last_attempt: 5,
            reason: "Network dropped".into(),
        };
        let raw_paused = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 560.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw_paused, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let act = render_chat_area(
                    ui,
                    &mut state,
                    &paused_session,
                    false,
                    true,
                    "peer_node",
                    &peers,
                    &messages,
                    &cache,
                    None,
                    false,
                    None,
                    None,
                );
                assert!(matches!(act, ChatAction::None));
            });
        });
    }

    #[test]
    fn bubble_layout_self_right_peer_left_compact_and_max_width() {
        let ctx = egui::Context::default();
        let feed_w = 800.0_f32;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(feed_w, 500.0))),
            ..Default::default()
        };

        let mut self_short_rect = Rect::NOTHING;
        let mut peer_short_rect = Rect::NOTHING;
        let mut self_long_rect = Rect::NOTHING;
        let mut self_persian_rect = Rect::NOTHING;

        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                self_short_rect = render_chat_message_card_with_rect(
                    ui,
                    1001,
                    true,
                    "Me",
                    true,
                    true,
                    false,
                    "hello",
                    1_700_000_000_000,
                    feed_w,
                    None,
                )
                .1;
                peer_short_rect = render_chat_message_card_with_rect(
                    ui,
                    1002,
                    false,
                    "Peer",
                    false,
                    true,
                    false,
                    "hi",
                    1_700_000_010_000,
                    feed_w,
                    None,
                )
                .1;
                self_long_rect = render_chat_message_card_with_rect(
                    ui,
                    1003,
                    true,
                    "Me",
                    true,
                    true,
                    false,
                    "This is a much longer multi-line chat message designed to verify that wrapping respects the 68 percent maximum width rule without stretching across the full chat pane.",
                    1_700_000_020_000,
                    feed_w,
                    None,
                )
                .1;
                self_persian_rect = render_chat_message_card_with_rect(
                    ui,
                    1004,
                    true,
                    "Me",
                    true,
                    true,
                    false,
                    "سلام بچه‌ها، صدا چطوره؟",
                    1_700_000_030_000,
                    feed_w,
                    None,
                )
                .1;
            });
        });

        // Short own "hello": compact (>= 72px, < 160px) and right-aligned
        assert!(self_short_rect.width() >= 71.0 && self_short_rect.width() < 160.0);
        assert!(self_short_rect.left() > feed_w * 0.65);
        assert!(self_short_rect.right() > feed_w - 40.0);

        // Short peer "hi": compact and left-aligned
        assert!(peer_short_rect.width() >= 71.0 && peer_short_rect.width() < 160.0);
        assert!(peer_short_rect.left() < 70.0);

        // Long own message: capped at 68% max width and right-aligned
        let max_allowed = feed_w * 0.68 + 2.0;
        assert!(self_long_rect.width() <= max_allowed);
        assert!(self_long_rect.right() > feed_w - 40.0);

        // Persian message: compact and right-aligned for self
        assert!(self_persian_rect.width() <= max_allowed);
        assert!(self_persian_rect.left() > feed_w * 0.50);
    }

    #[test]
    fn persian_input_galley_stays_in_positive_bounds_and_visible() {
        let ctx = egui::Context::default();
        crate::ui::configure_fonts(&ctx);
        for theme_id in crate::config_store::ThemeId::ALL {
            crate::ui::theme::set_active_theme(theme_id);
            crate::ui::theme::apply_theme(&ctx, crate::ui::theme::active_theme());
            let mut draft = "سلام، خوبی؟".to_string();
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 200.0))),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let t = crate::ui::theme::active_theme();
                    let draft_is_rtl = contains_arabic_or_persian(&draft);
                    let mut persian_layouter = |ui: &egui::Ui, string: &str, _wrap_width: f32| {
                        let shaped = format_editor_text(string);
                        let mut job = egui::text::LayoutJob::single_section(
                            shaped,
                            egui::TextFormat {
                                font_id: egui::TextStyle::Body.resolve(ui.style()),
                                color: t.text_primary,
                                ..Default::default()
                            },
                        );
                        job.wrap.max_width = f32::INFINITY;
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let output = egui::TextEdit::singleline(&mut draft)
                        .desired_width(400.0)
                        .horizontal_align(if draft_is_rtl {
                            Align::RIGHT
                        } else {
                            Align::LEFT
                        })
                        .layouter(&mut persian_layouter)
                        .show(ui);

                    assert_eq!(output.galley.rows.len(), 1);
                    assert!(
                        output.galley.rect.min.x >= 0.0,
                        "TextEdit galley must keep glyphs at x >= 0 (found {})",
                        output.galley.rect.min.x
                    );
                    assert!(
                        output.galley_pos.x >= output.text_clip_rect.left() - 1.0,
                        "RTL TextEdit text shifted left outside clip rect: galley_pos={} clip_left={}",
                        output.galley_pos.x,
                        output.text_clip_rect.left()
                    );
                    assert!(
                        output.galley_pos.x + output.galley.size().x
                            <= output.text_clip_rect.right() + 2.0
                    );
                });
            });
        }
    }
}
