pub mod bidi;
pub mod chat;
pub mod connect;
pub mod header;
pub mod icons;
pub mod settings;
pub mod sidebar;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, Rounding, Stroke, Visuals};
use tokio::sync::mpsc;
use tracing::warn;

use crate::config::{AppConfig, AudioConfig};
use crate::net::events::{
    AppEvent, AttachmentInfo, AttachmentKind, ChatEntry, CueKind, NetworkMetrics, PeerDisplay,
    SessionState, UiCommand,
};
use crate::protocol::file_transfer::{
    infer_attachment_kind, sanitize_file_name, AttachmentCache, MAX_FILE_TRANSFER_BYTES,
};
use crate::tray::TrayController;
use crate::ui::chat::{render_chat_area, ChatAction, ChatUiState};
use crate::ui::connect::{render_connect_screen, ConnectAction, ConnectFormState, ConnectTab};
use crate::ui::header::{render_top_header, HeaderAction};
use crate::ui::icons::{
    ACCENT_CYAN, BG_CARD_HOVER, BG_ELEVATED, BG_MAIN, BG_SIDEBAR, BORDER_SUBTLE, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::ui::settings::{render_settings_modal, SettingsAction, SettingsModalState};
use crate::ui::sidebar::{render_sidebar, SidebarAction, SidebarState};

/// Explicit Mute / Deafen state machine (SPEC.md Section 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalAudioState {
    pub muted: bool,
    pub deafened: bool,
    pub pre_deafen_muted: bool,
}

impl LocalAudioState {
    /// Toggle Mute:
    /// - If `deafened == true`: set `deafened = false` and `muted = false`.
    /// - Else: `muted = !muted`.
    /// Returns the cue to play.
    pub fn toggle_mute(&mut self) -> CueKind {
        if self.deafened {
            self.deafened = false;
            self.muted = false;
            CueKind::MuteOff
        } else {
            self.muted = !self.muted;
            if self.muted {
                CueKind::MuteOn
            } else {
                CueKind::MuteOff
            }
        }
    }

    /// Toggle Deafen:
    /// - If `deafened == false` (Activating): save `pre_deafen_muted = muted`, set `deafened = true`, `muted = true`.
    /// - If `deafened == true` (Disabling): set `deafened = false`, restore `muted = pre_deafen_muted`.
    /// Returns the cue to play.
    pub fn toggle_deafen(&mut self) -> CueKind {
        if !self.deafened {
            self.pre_deafen_muted = self.muted;
            self.deafened = true;
            self.muted = true;
            CueKind::DeafenOn
        } else {
            self.deafened = false;
            self.muted = self.pre_deafen_muted;
            CueKind::DeafenOff
        }
    }
}

pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut loaded_names: Vec<String> = Vec::new();

    for (name, path) in [
        ("tahoma", r"C:\Windows\Fonts\tahoma.ttf"),
        ("segoeui", r"C:\Windows\Fonts\segoeui.ttf"),
    ] {
        match std::fs::read(path) {
            Ok(bytes) => {
                fonts
                    .font_data
                    .insert(name.to_owned(), egui::FontData::from_owned(bytes));
                loaded_names.push(name.to_owned());
            }
            Err(err) => {
                warn!("Could not load Windows font {}: {}", path, err);
            }
        }
    }

    if !loaded_names.is_empty() {
        let prop = fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default();
        let insert_at = usize::from(!prop.is_empty());
        for (offset, name) in loaded_names.iter().enumerate() {
            prop.insert(insert_at + offset, name.clone());
        }

        let mono = fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default();
        for name in &loaded_names {
            mono.push(name.clone());
        }
    }

    ctx.set_fonts(fonts);
}

pub fn apply_dark_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_MAIN;
    visuals.window_fill = BG_ELEVATED;
    visuals.extreme_bg_color = Color32::from_rgb(0x11, 0x15, 0x1D);
    visuals.faint_bg_color = BG_SIDEBAR;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = Color32::from_rgba_premultiplied(20, 100, 90, 95);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_CYAN);

    visuals.widgets.noninteractive.bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.rounding = Rounding::same(6.0);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);

    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x36, 0x40, 0x52));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x22, 0x29, 0x38);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.active.rounding = Rounding::same(6.0);

    ctx.set_visuals(visuals);
}

/// Optional callback hook invoked by UI when hotkeys or remembered password preferences change.
pub trait AppHooks {
    fn on_remembered_password(&mut self, _remember: bool, _password: &str) {}
    fn on_hotkeys_updated(&mut self, _config: &AppConfig) -> Option<String> {
        None
    }
    fn on_ptt_config_updated(&mut self, _mode: crate::config::VoiceMode, _ptt_key: &str) {}
    fn poll_hotkey_events(&mut self) -> Vec<HotkeyTrigger> {
        Vec::new()
    }
    fn is_ptt_key_down(&self, _ptt_key: &str) -> bool {
        false
    }
    fn poll_ptt_bind_capture(&mut self) -> Option<Option<String>> {
        None
    }
}

enum BgUiAction {
    PreparedAttachment {
        file_name: String,
        mime_type: String,
        kind: AttachmentKind,
        bytes: Vec<u8>,
    },
    Warning(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyTrigger {
    ToggleMute,
    ToggleDeafen,
}

pub struct EkipApp {
    config: AppConfig,
    audio_state: LocalAudioState,
    in_room_view: bool,
    is_local_host: bool,
    active_room_code: String,
    session: SessionState,
    metrics: NetworkMetrics,
    local_peer_id: u16,
    peers: Vec<PeerDisplay>,
    chat_messages: Vec<ChatEntry>,
    attachment_cache: AttachmentCache,
    next_transfer_id: u64,
    local_speaking: bool,
    mic_level_db: f32,
    warning_banner: Option<String>,
    copied_until: Option<Instant>,

    connect_form: ConnectFormState,
    sidebar_state: SidebarState,
    chat_state: ChatUiState,
    settings_modal: SettingsModalState,
    last_preview_audio: AudioConfig,

    tray: Option<TrayController>,
    force_quit: Arc<AtomicBool>,
    shutdown_threads: Arc<AtomicBool>,

    ui_tx: mpsc::Sender<UiCommand>,
    app_rx: std_mpsc::Receiver<AppEvent>,
    bg_action_tx: std_mpsc::Sender<BgUiAction>,
    bg_action_rx: std_mpsc::Receiver<BgUiAction>,
    hooks: Box<dyn AppHooks>,
}

impl EkipApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        initial_password: String,
        warning_banner: Option<String>,
        ui_tx: mpsc::Sender<UiCommand>,
        app_rx: std_mpsc::Receiver<AppEvent>,
        hooks: Box<dyn AppHooks>,
        shutdown_threads: Arc<AtomicBool>,
    ) -> Self {
        configure_fonts(&cc.egui_ctx);
        apply_dark_theme(&cc.egui_ctx);

        let force_quit = Arc::new(AtomicBool::new(false));
        let audio_state = LocalAudioState::default();

        let tray = match TrayController::new(
            cc.egui_ctx.clone(),
            config.clone(),
            audio_state,
            ui_tx.clone(),
            force_quit.clone(),
            shutdown_threads.clone(),
        ) {
            Ok(t) => Some(t),
            Err(err) => {
                warn!("System tray init failed: {}", err);
                None
            }
        };

        let (bg_action_tx, bg_action_rx) = std_mpsc::channel();
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.as_nanos() as u64) & 0x00FF_FFFF_FFFF_FFFF)
            .unwrap_or(1)
            .max(1);

        let connect_form = ConnectFormState {
            tab: ConnectTab::Join,
            room_code: config.last_room_code.clone(),
            room_name: config.last_room_name.clone(),
            password: initial_password,
            show_password: false,
            remember_password: config.remember_password,
            status_error: None,
        };

        let settings_modal = SettingsModalState::new(config.clone());
        let last_preview_audio = config.audio.clone();

        let _ = ui_tx.try_send(UiCommand::RefreshDevices);

        Self {
            config,
            audio_state: LocalAudioState::default(),
            in_room_view: false,
            is_local_host: false,
            active_room_code: String::new(),
            session: SessionState::Disconnected,
            metrics: NetworkMetrics::default(),
            local_peer_id: 0,
            peers: Vec::new(),
            chat_messages: Vec::new(),
            attachment_cache: AttachmentCache::default(),
            next_transfer_id: seed,
            local_speaking: false,
            mic_level_db: -65.0,
            warning_banner,
            copied_until: None,
            connect_form,
            sidebar_state: SidebarState::default(),
            chat_state: ChatUiState::default(),
            settings_modal,
            last_preview_audio,
            tray,
            force_quit,
            shutdown_threads,
            ui_tx,
            app_rx,
            bg_action_tx,
            bg_action_rx,
            hooks,
        }
    }

    fn alloc_transfer_id(&mut self) -> u64 {
        self.next_transfer_id = self.next_transfer_id.wrapping_add(1).max(1);
        self.next_transfer_id
    }

    fn send_cmd(&self, cmd: UiCommand) {
        if let Err(err) = self.ui_tx.try_send(cmd) {
            warn!("UiCommand channel full or closed: {}", err);
        }
    }

    fn start_join_transition(
        &mut self,
        username: String,
        room_code: String,
        password: Option<String>,
        ctx: &egui::Context,
    ) {
        self.reset_room_state();
        self.in_room_view = true;
        self.is_local_host = false;
        self.active_room_code = room_code.clone();
        self.session = SessionState::Connecting;
        self.local_peer_id = 0;
        self.peers = vec![PeerDisplay {
            peer_id: 0,
            endpoint_id: String::new(),
            username: username.clone(),
            muted: self.audio_state.muted,
            deafened: self.audio_state.deafened,
            is_host: false,
            speaking: false,
        }];

        self.send_cmd(UiCommand::JoinRoom {
            username,
            room_code,
            password,
            custom_relay_url: self.config.network.custom_relay_url.clone(),
            muted: self.audio_state.muted,
            deafened: self.audio_state.deafened,
        });
        ctx.request_repaint();
    }

    fn apply_toggle_mute(&mut self) {
        let cue = self.audio_state.toggle_mute();
        self.send_cmd(UiCommand::UpdateLocalMuteState {
            muted: self.audio_state.muted,
            deafened: self.audio_state.deafened,
        });
        if self.config.audio.sound_cues_enabled {
            self.send_cmd(UiCommand::PlayCue(cue));
        }
        self.sync_local_peer_flags();
    }

    fn apply_toggle_deafen(&mut self) {
        let cue = self.audio_state.toggle_deafen();
        self.send_cmd(UiCommand::UpdateLocalMuteState {
            muted: self.audio_state.muted,
            deafened: self.audio_state.deafened,
        });
        if self.config.audio.sound_cues_enabled {
            self.send_cmd(UiCommand::PlayCue(cue));
        }
        self.sync_local_peer_flags();
    }

    fn sync_local_peer_flags(&mut self) {
        for peer in &mut self.peers {
            if peer.peer_id == self.local_peer_id {
                peer.muted = self.audio_state.muted;
                peer.deafened = self.audio_state.deafened;
            }
        }
    }

    fn reset_room_state(&mut self) {
        self.chat_messages.clear();
        self.attachment_cache.clear();
        self.chat_state.textures.clear();
        self.chat_state.failed_image_decode.clear();
        self.chat_state.transfer_progress.clear();
        self.chat_state.modal_preview_transfer_id = None;
        self.chat_state.staged_image = None;
        self.peers.clear();
        self.metrics = NetworkMetrics::default();
        self.local_peer_id = 0;
        self.sidebar_state.selected_peer_endpoint_id = None;
    }

    fn send_attachment_bytes(
        &mut self,
        file_name: String,
        mime_type: String,
        kind: AttachmentKind,
        bytes: Vec<u8>,
    ) {
        let transfer_id = self.alloc_transfer_id();
        self.send_cmd(UiCommand::SendAttachment {
            transfer_id,
            file_name,
            mime_type,
            kind,
            bytes,
        });
    }

    fn spawn_read_paths(&self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let tx = self.bg_action_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("ekip-file-read".into())
            .spawn(move || {
                for path in paths {
                    read_and_queue_file(&path, &tx, &ctx);
                }
            })
            .ok();
    }

    fn spawn_pick_file(&self, ctx: &egui::Context) {
        let tx = self.bg_action_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("ekip-file-pick".into())
            .spawn(move || {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    read_and_queue_file(&path, &tx, &ctx);
                }
            })
            .ok();
    }

    fn spawn_save_attachment(&self, transfer_id: u64, ctx: &egui::Context) {
        let Some(cached) = self.attachment_cache.get(transfer_id) else {
            return;
        };
        let file_name = cached.info.file_name.clone();
        let bytes = cached.bytes.clone();
        let tx = self.bg_action_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("ekip-file-save".into())
            .spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_file_name(&file_name)
                    .save_file()
                {
                    if let Err(err) = std::fs::write(&dest, &bytes) {
                        let _ = tx.send(BgUiAction::Warning(format!(
                            "Failed saving '{}': {err}",
                            file_name
                        )));
                        ctx.request_repaint();
                    }
                }
            })
            .ok();
    }

    fn upsert_attachment_entry(
        &mut self,
        sender_id: u16,
        sender_name: String,
        attachment: AttachmentInfo,
        sent_at_unix_ms: u64,
    ) {
        let exists = self.chat_messages.iter().any(|entry| {
            matches!(
                entry,
                ChatEntry::Attachment { attachment: a, .. } if a.transfer_id == attachment.transfer_id
            )
        });
        if !exists {
            self.chat_messages.push(ChatEntry::Attachment {
                sender_id,
                sender_name,
                caption: None,
                attachment,
                sent_at_unix_ms,
            });
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.app_rx.try_recv() {
            match ev {
                AppEvent::SessionChanged(new_state) => {
                    let was_in_room = matches!(
                        self.session,
                        SessionState::Hosting { .. } | SessionState::Connected { .. }
                    );
                    let now_waiting = matches!(new_state, SessionState::WaitingForHost { .. });
                    let now_disconnected = matches!(new_state, SessionState::Disconnected);

                    if was_in_room && now_waiting {
                        self.reset_room_state();
                    } else if now_disconnected {
                        self.reset_room_state();
                        self.in_room_view = false;
                        self.is_local_host = false;
                    }

                    match &new_state {
                        SessionState::Hosting { room_code, .. } => {
                            self.active_room_code = room_code.clone();
                            self.is_local_host = true;
                            self.connect_form.status_error = None;
                        }
                        SessionState::Connected { .. } => {
                            self.is_local_host = false;
                            self.connect_form.status_error = None;
                        }
                        _ => {}
                    }
                    self.session = new_state;
                }
                AppEvent::AuthRejected { reason } => {
                    self.in_room_view = false;
                    self.reset_room_state();
                    if reason == "Password required" {
                        self.connect_form.tab = ConnectTab::Join;
                        if !self.active_room_code.is_empty()
                            && self.active_room_code != "Initializing..."
                        {
                            self.connect_form.room_code = self.active_room_code.clone();
                        }
                        self.connect_form.password.clear();
                        self.connect_form.status_error =
                            Some("Password required — please enter the room password.".into());
                    } else {
                        self.connect_form.status_error = Some(reason);
                    }
                }
                AppEvent::SavedRoomSuccess {
                    room_name,
                    room_code,
                } => {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    self.config.upsert_saved_room(room_name, room_code, ts);
                    if let Err(e) = self.config.save() {
                        warn!("Failed saving saved_rooms: {}", e);
                    }
                    if let Some(tray) = &self.tray {
                        tray.update_config_snapshot(&self.config);
                    }
                }
                AppEvent::AccessListsUpdated {
                    trusted_peers,
                    banned_peers,
                } => {
                    self.config.trusted_peers = trusted_peers.clone();
                    self.config.banned_peers = banned_peers.clone();
                    self.settings_modal.draft_config.trusted_peers = trusted_peers;
                    self.settings_modal.draft_config.banned_peers = banned_peers;
                    if let Err(e) = self.config.save() {
                        warn!("Failed saving trusted/banned peers: {}", e);
                    }
                    if let Some(tray) = &self.tray {
                        tray.update_config_snapshot(&self.config);
                    }
                }
                AppEvent::NetworkError { message } => {
                    self.in_room_view = false;
                    self.reset_room_state();
                    self.connect_form.status_error = Some(message);
                }
                AppEvent::RosterReplaced {
                    local_peer_id,
                    peers,
                } => {
                    self.local_peer_id = local_peer_id;
                    self.peers = peers;
                    self.sync_local_peer_flags();
                }
                AppEvent::PeerJoined(peer) => {
                    if !self.peers.iter().any(|p| p.peer_id == peer.peer_id) {
                        self.peers.push(peer);
                        if self.config.audio.sound_cues_enabled {
                            self.send_cmd(UiCommand::PlayCue(CueKind::PeerJoin));
                        }
                    }
                }
                AppEvent::PeerLeft { peer_id, .. } => {
                    let had = self.peers.iter().any(|p| p.peer_id == peer_id);
                    self.peers.retain(|p| p.peer_id != peer_id);
                    if had && self.config.audio.sound_cues_enabled {
                        self.send_cmd(UiCommand::PlayCue(CueKind::PeerLeave));
                    }
                }
                AppEvent::PeerStateUpdated {
                    peer_id,
                    muted,
                    deafened,
                } => {
                    if let Some(p) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                        p.muted = muted;
                        p.deafened = deafened;
                    }
                }
                AppEvent::PeerSpeaking { peer_id, speaking } => {
                    if let Some(p) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                        p.speaking = speaking;
                    }
                }
                AppEvent::LocalSpeaking {
                    speaking,
                    mic_level_db,
                } => {
                    self.local_speaking = speaking;
                    self.mic_level_db = mic_level_db;
                    if let Some(p) = self
                        .peers
                        .iter_mut()
                        .find(|p| p.peer_id == self.local_peer_id)
                    {
                        p.speaking = speaking;
                    }
                }
                AppEvent::ChatReceived(entry) => {
                    self.chat_messages.push(entry);
                }
                AppEvent::MetricsUpdated(m) => {
                    self.metrics = m;
                }
                AppEvent::AudioDevicesEnumerated { inputs, outputs } => {
                    self.settings_modal.available_inputs = inputs;
                    self.settings_modal.available_outputs = outputs;
                }
                AppEvent::AudioDeviceStatusChanged { input, output } => {
                    self.settings_modal.input_status = input;
                    self.settings_modal.output_status = output;
                }
                AppEvent::NonBlockingWarning { message } => {
                    self.warning_banner = Some(message);
                }
                AppEvent::AttachmentProgress {
                    transfer_id,
                    sender_id,
                    sender_name,
                    file_name,
                    mime_type,
                    kind,
                    total_bytes,
                    bytes_transferred,
                    sent_at_unix_ms,
                } => {
                    self.chat_state
                        .transfer_progress
                        .insert(transfer_id, (bytes_transferred, total_bytes));
                    self.upsert_attachment_entry(
                        sender_id,
                        sender_name,
                        AttachmentInfo {
                            transfer_id,
                            file_name,
                            mime_type,
                            size_bytes: total_bytes,
                            kind,
                        },
                        sent_at_unix_ms,
                    );
                }
                AppEvent::AttachmentCompleted {
                    transfer_id,
                    sender_id,
                    sender_name,
                    file_name,
                    mime_type,
                    kind,
                    bytes,
                    sent_at_unix_ms,
                } => {
                    self.chat_state.transfer_progress.remove(&transfer_id);
                    let info = AttachmentInfo {
                        transfer_id,
                        file_name,
                        mime_type,
                        size_bytes: bytes.len() as u64,
                        kind,
                    };
                    self.attachment_cache.insert(info.clone(), bytes);
                    self.upsert_attachment_entry(
                        sender_id,
                        sender_name,
                        info,
                        sent_at_unix_ms,
                    );
                }
                AppEvent::AttachmentFailed {
                    transfer_id,
                    file_name,
                    reason,
                } => {
                    self.chat_state.transfer_progress.remove(&transfer_id);
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    self.chat_messages.push(ChatEntry::System {
                        text: format!("Attachment '{file_name}' failed: {reason}"),
                        sent_at_unix_ms: ts,
                    });
                }
            }
        }

        let mut queued_sends = Vec::new();
        while let Ok(bg) = self.bg_action_rx.try_recv() {
            match bg {
                BgUiAction::PreparedAttachment {
                    file_name,
                    mime_type,
                    kind,
                    bytes,
                } => {
                    queued_sends.push((file_name, mime_type, kind, bytes));
                }
                BgUiAction::Warning(msg) => {
                    self.warning_banner = Some(msg);
                }
            }
        }
        for (file_name, mime_type, kind, bytes) in queued_sends {
            self.send_attachment_bytes(file_name, mime_type, kind, bytes);
        }
    }
}

fn read_and_queue_file(
    path: &std::path::Path,
    tx: &std_mpsc::Sender<BgUiAction>,
    ctx: &egui::Context,
) {
    let raw_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment.bin");
    let clean_name = sanitize_file_name(raw_name);

    match std::fs::metadata(path) {
        Ok(meta) => {
            if meta.len() == 0 {
                let _ = tx.send(BgUiAction::Warning(format!(
                    "Cannot send empty file '{clean_name}'."
                )));
                ctx.request_repaint();
                return;
            }
            if meta.len() > MAX_FILE_TRANSFER_BYTES {
                let _ = tx.send(BgUiAction::Warning(format!(
                    "File '{clean_name}' exceeds the 50 MB limit."
                )));
                ctx.request_repaint();
                return;
            }
        }
        Err(err) => {
            let _ = tx.send(BgUiAction::Warning(format!(
                "Unable to access '{clean_name}': {err}"
            )));
            ctx.request_repaint();
            return;
        }
    }

    match std::fs::read(path) {
        Ok(bytes) => {
            if bytes.len() as u64 > MAX_FILE_TRANSFER_BYTES {
                let _ = tx.send(BgUiAction::Warning(format!(
                    "File '{clean_name}' exceeds the 50 MB limit."
                )));
            } else {
                let (kind, mime_type) = infer_attachment_kind(&clean_name, None);
                let _ = tx.send(BgUiAction::PreparedAttachment {
                    file_name: clean_name,
                    mime_type,
                    kind,
                    bytes,
                });
            }
        }
        Err(err) => {
            let _ = tx.send(BgUiAction::Warning(format!(
                "Failed reading '{clean_name}': {err}"
            )));
        }
    }
    ctx.request_repaint();
}

impl eframe::App for EkipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        // Sync tray state & drop TrayIcon cleanly if quit was triggered
        if let Some(tray) = &mut self.tray {
            let mut sync_peers = false;
            let drop_tray = tray.sync_state(&mut self.audio_state, &mut sync_peers);
            if sync_peers {
                self.sync_local_peer_flags();
            }
            if drop_tray || self.force_quit.load(Ordering::SeqCst) {
                self.tray.take();
            }
        }

        // Close (X) minimizes to tray ONLY when !force_quit && minimize_to_tray is enabled
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.force_quit.load(Ordering::SeqCst) && self.config.minimize_to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.force_quit.store(true, Ordering::SeqCst);
                self.shutdown_threads.store(true, Ordering::SeqCst);
                let _ = self.config.save();
                self.tray.take();
                self.send_cmd(UiCommand::Disconnect);
            }
        }

        // Poll global hotkeys
        for trigger in self.hooks.poll_hotkey_events() {
            match trigger {
                HotkeyTrigger::ToggleMute => self.apply_toggle_mute(),
                HotkeyTrigger::ToggleDeafen => self.apply_toggle_deafen(),
            }
        }

        if !self.in_room_view {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(BG_MAIN))
                .show(ctx, |ui| {
                    let act = render_connect_screen(
                        ui,
                        &mut self.config.username,
                        &mut self.connect_form,
                        &self.session,
                        &self.config.saved_rooms,
                        self.warning_banner.as_deref(),
                    );
                    match act {
                        ConnectAction::None => {}
                        ConnectAction::StartHost {
                            username,
                            room_name,
                            password,
                        } => {
                            self.config.username = username.clone();
                            self.config.last_room_name = room_name.clone();
                            self.config.remember_password = self.connect_form.remember_password;
                            self.hooks
                                .on_remembered_password(self.connect_form.remember_password, &password);
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }

                            // Instant (<50ms) non-blocking transition into Room UI while background tasks initialize
                            self.reset_room_state();
                            self.in_room_view = true;
                            self.is_local_host = true;
                            self.active_room_code = "Initializing...".to_string();
                            self.session = SessionState::Connecting;
                            self.local_peer_id = 1;
                            self.peers = vec![PeerDisplay {
                                peer_id: 1,
                                endpoint_id: String::new(),
                                username: username.clone(),
                                muted: self.audio_state.muted,
                                deafened: self.audio_state.deafened,
                                is_host: true,
                                speaking: false,
                            }];

                            self.send_cmd(UiCommand::StartHost {
                                username,
                                room_name,
                                password,
                                custom_relay_url: self.config.network.custom_relay_url.clone(),
                                muted: self.audio_state.muted,
                                deafened: self.audio_state.deafened,
                                trusted_peers: self.config.trusted_peers.clone(),
                                banned_peers: self.config.banned_peers.clone(),
                            });
                            ctx.request_repaint();
                        }
                        ConnectAction::JoinRoom {
                            username,
                            room_code,
                            password,
                        } => {
                            self.config.username = username.clone();
                            self.config.last_room_code = room_code.clone();
                            self.config.remember_password = self.connect_form.remember_password;
                            self.hooks
                                .on_remembered_password(self.connect_form.remember_password, &password);
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }

                            self.start_join_transition(username, room_code, Some(password), ctx);
                        }
                        ConnectAction::JoinSavedRoom {
                            username,
                            room_code,
                        } => {
                            self.config.username = username.clone();
                            self.config.last_room_code = room_code.clone();
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }

                            self.start_join_transition(username, room_code, None, ctx);
                        }
                        ConnectAction::RemoveSavedRoom(code) => {
                            self.config.remove_saved_room(&code);
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }
                        }
                        ConnectAction::CancelConnect => {
                            self.in_room_view = false;
                            self.send_cmd(UiCommand::Disconnect);
                        }
                        ConnectAction::OpenSettings => {
                            self.settings_modal.draft_config = self.config.clone();
                            self.last_preview_audio = self.config.audio.clone();
                            self.settings_modal.open = true;
                            self.send_cmd(UiCommand::RefreshDevices);
                        }
                    }
                });
        } else {
            // Top Full-Width Header Bar
            egui::TopBottomPanel::top("ekip_top_header")
                .exact_height(68.0)
                .frame(
                    egui::Frame::none()
                        .fill(BG_SIDEBAR)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
                )
                .show(ctx, |ui| {
                    match render_top_header(
                        ui,
                        &self.session,
                        &self.metrics,
                        &self.active_room_code,
                        self.is_local_host,
                        &mut self.copied_until,
                    ) {
                        HeaderAction::None => {}
                        HeaderAction::CopyRoomCode(code) => {
                            ctx.copy_text(code);
                        }
                        HeaderAction::LeaveRoom => {
                            self.in_room_view = false;
                            self.is_local_host = false;
                            self.reset_room_state();
                            self.session = SessionState::Disconnected;
                            self.send_cmd(UiCommand::Disconnect);
                            ctx.request_repaint();
                        }
                    }
                });

            // Left Sidebar (270px): MEMBERS + Bottom-Left User Bar
            egui::SidePanel::left("ekip_sidebar")
                .exact_width(270.0)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(BG_SIDEBAR)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
                )
                .show(ctx, |ui| {
                    let act = render_sidebar(
                        ui,
                        &mut self.sidebar_state,
                        self.local_peer_id,
                        &self.config.username,
                        self.audio_state.muted,
                        self.audio_state.deafened,
                        self.local_speaking,
                        self.is_local_host,
                        self.config.audio.bitrate,
                        &self.peers,
                        &self.config.peer_prefs,
                    );
                    match act {
                        SidebarAction::None => {}
                        SidebarAction::ToggleMute => self.apply_toggle_mute(),
                        SidebarAction::ToggleDeafen => self.apply_toggle_deafen(),
                        SidebarAction::OpenSettings => {
                            self.settings_modal.draft_config = self.config.clone();
                            self.last_preview_audio = self.config.audio.clone();
                            self.settings_modal.open = true;
                            self.send_cmd(UiCommand::RefreshDevices);
                        }
                        SidebarAction::KickPeer(peer_id) => {
                            self.send_cmd(UiCommand::KickPeer { peer_id });
                        }
                        SidebarAction::UpdatePeerPref { endpoint_id, pref } => {
                            self.config.set_peer_pref(endpoint_id.clone(), pref.clone());
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving peer pref: {}", e);
                            }
                            self.send_cmd(UiCommand::UpdatePeerPref { endpoint_id, pref });
                        }
                    }
                });

            // Right Main Area: GROUP TEXT CHAT
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(BG_MAIN))
                .show(ctx, |ui| {
                    match render_chat_area(
                        ui,
                        &mut self.chat_state,
                        &self.session,
                        &self.peers,
                        &self.chat_messages,
                        &self.attachment_cache,
                    ) {
                        ChatAction::None => {}
                        ChatAction::SendMessage(text) => {
                            self.send_cmd(UiCommand::SendChat { text });
                        }
                        ChatAction::PickFileToSend => {
                            self.spawn_pick_file(ctx);
                        }
                        ChatAction::SendPaths(paths) => {
                            self.spawn_read_paths(paths, ctx);
                        }
                        ChatAction::SendStagedImage {
                            file_name,
                            mime_type,
                            bytes,
                        } => {
                            self.send_attachment_bytes(
                                file_name,
                                mime_type,
                                AttachmentKind::Image,
                                bytes,
                            );
                        }
                        ChatAction::SaveAttachmentAs(transfer_id) => {
                            self.spawn_save_attachment(transfer_id, ctx);
                        }
                    }
                });
        }

        // Settings Modal (live preview of mic gain / VAD / AGC / PTT while open)
        let captured_ptt_bind = if self.settings_modal.open && self.settings_modal.recording_ptt_bind
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            self.hooks.poll_ptt_bind_capture()
        } else {
            None
        };
        let settings_act = render_settings_modal(
            ctx,
            &mut self.settings_modal,
            self.mic_level_db,
            self.local_speaking,
            captured_ptt_bind,
        );
        if self.settings_modal.open && self.settings_modal.draft_config.audio != self.last_preview_audio {
            self.last_preview_audio = self.settings_modal.draft_config.audio.clone();
            self.hooks.on_ptt_config_updated(
                self.last_preview_audio.voice_mode,
                &self.last_preview_audio.ptt_key,
            );
            self.send_cmd(UiCommand::UpdateAudioConfig {
                audio: self.last_preview_audio.clone(),
            });
        }
        match settings_act {
            SettingsAction::None => {}
            SettingsAction::RefreshDevices => {
                self.send_cmd(UiCommand::RefreshDevices);
            }
            SettingsAction::SetMicTest(enabled) => {
                self.send_cmd(UiCommand::SetMicTest { enabled });
            }
            SettingsAction::ApplyAndSave(new_cfg) => {
                self.config = new_cfg;
                if let Err(e) = self.config.save() {
                    warn!("Failed saving config: {}", e);
                }
                if let Some(tray) = &self.tray {
                    tray.update_config_snapshot(&self.config);
                }
                if self.settings_modal.mic_test_enabled {
                    self.settings_modal.mic_test_enabled = false;
                    self.send_cmd(UiCommand::SetMicTest { enabled: false });
                }
                self.settings_modal.recording_ptt_bind = false;
                self.settings_modal.hotkey_warning = self.hooks.on_hotkeys_updated(&self.config);
                self.hooks.on_ptt_config_updated(
                    self.config.audio.voice_mode,
                    &self.config.audio.ptt_key,
                );
                self.send_cmd(UiCommand::UpdateAudioConfig {
                    audio: self.config.audio.clone(),
                });
                self.send_cmd(UiCommand::UpdateAccessLists {
                    trusted_peers: self.config.trusted_peers.clone(),
                    banned_peers: self.config.banned_peers.clone(),
                });
                self.settings_modal.open = false;
            }
            SettingsAction::RevokeTrusted(node_id) => {
                self.config.trusted_peers.retain(|t| t.node_id != node_id);
                self.settings_modal
                    .draft_config
                    .trusted_peers
                    .retain(|t| t.node_id != node_id);
                if let Err(e) = self.config.save() {
                    warn!("Failed saving config: {}", e);
                }
                self.send_cmd(UiCommand::UpdateAccessLists {
                    trusted_peers: self.config.trusted_peers.clone(),
                    banned_peers: self.config.banned_peers.clone(),
                });
            }
            SettingsAction::UnbanPeer(node_id) => {
                self.config.banned_peers.retain(|b| b.node_id != node_id);
                self.settings_modal
                    .draft_config
                    .banned_peers
                    .retain(|b| b.node_id != node_id);
                if let Err(e) = self.config.save() {
                    warn!("Failed saving config: {}", e);
                }
                self.send_cmd(UiCommand::UpdateAccessLists {
                    trusted_peers: self.config.trusted_peers.clone(),
                    banned_peers: self.config.banned_peers.clone(),
                });
            }
            SettingsAction::Close => {
                if self.settings_modal.mic_test_enabled {
                    self.settings_modal.mic_test_enabled = false;
                    self.send_cmd(UiCommand::SetMicTest { enabled: false });
                }
                self.settings_modal.recording_ptt_bind = false;
                self.hooks.on_ptt_config_updated(
                    self.config.audio.voice_mode,
                    &self.config.audio.ptt_key,
                );
                self.send_cmd(UiCommand::UpdateAudioConfig {
                    audio: self.config.audio.clone(),
                });
                self.settings_modal.open = false;
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.force_quit.store(true, Ordering::SeqCst);
        self.shutdown_threads.store(true, Ordering::SeqCst);
        let _ = self.config.save();
        self.tray.take();
        self.send_cmd(UiCommand::Disconnect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_deafen_state_machine_matches_spec() {
        let mut s = LocalAudioState::default();
        assert!(!s.muted && !s.deafened);

        // Toggle Mute: unmuted -> muted -> unmuted
        assert_eq!(s.toggle_mute(), CueKind::MuteOn);
        assert!(s.muted && !s.deafened);
        assert_eq!(s.toggle_mute(), CueKind::MuteOff);
        assert!(!s.muted && !s.deafened);

        // Toggle Deafen when unmuted: saves pre_deafen_muted=false, sets deafened=true & muted=true
        assert_eq!(s.toggle_deafen(), CueKind::DeafenOn);
        assert!(s.deafened && s.muted && !s.pre_deafen_muted);

        // Toggle Deafen again: restores muted=false
        assert_eq!(s.toggle_deafen(), CueKind::DeafenOff);
        assert!(!s.deafened && !s.muted);

        // Toggle Deafen when already muted: saves pre_deafen_muted=true, restores muted=true
        assert_eq!(s.toggle_mute(), CueKind::MuteOn);
        assert_eq!(s.toggle_deafen(), CueKind::DeafenOn);
        assert!(s.deafened && s.muted && s.pre_deafen_muted);
        assert_eq!(s.toggle_deafen(), CueKind::DeafenOff);
        assert!(!s.deafened && s.muted);

        // Toggle Mute while deafened: clears BOTH deafened and muted
        assert_eq!(s.toggle_deafen(), CueKind::DeafenOn);
        assert!(s.deafened && s.muted);
        assert_eq!(s.toggle_mute(), CueKind::MuteOff);
        assert!(!s.deafened && !s.muted);
    }
}
