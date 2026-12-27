pub mod rtl;
pub mod chat;
pub mod connect;
pub mod header;
pub mod icons;

pub mod settings;
pub mod sidebar;
pub mod theme;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, Rounding, Stroke};
use ekip_core::EkipEngine;
use tracing::warn;
use zeroize::{Zeroize, Zeroizing};

use crate::config_store::{AppConfig, AudioConfig, HotkeysConfig};
use crate::diagnostics::{phase as hb_phase, spawn_ui_heartbeat_watchdog, UiHeartbeat};
use ekip_core::net::events::{
    AppEvent, AttachmentInfo, AttachmentKind, ChatEntry, CueKind, KnockDecision, NetworkMetrics,
    PeerDisplay, SessionState, UiCommand,
};
use ekip_core::protocol::file_transfer::{
    infer_attachment_kind, sanitize_file_name, validate_image_attachment, AttachmentCache,
    MAX_FILE_TRANSFER_BYTES, MAX_IMAGE_BYTES,
};
use crate::tray::TrayController;
use crate::ui::chat::{render_chat_area, ChatAction, ChatUiState};
use crate::ui::connect::{render_connect_screen, ConnectAction, ConnectFormState, ConnectTab};
use crate::ui::header::{render_top_header, HeaderAction};
use crate::ui::settings::{
    render_login_update_modal, render_settings_modal, LoginUpdateModalAction, SettingsAction,
    SettingsModalState, SettingsUpdateStatus,
};
use crate::ui::sidebar::{render_sidebar, SidebarAction, SidebarState};
use crate::ui::theme::{active_theme, apply_theme, set_active_theme};
use crate::updater::{UpdateCheckOutcome, UpdaterController, UpdaterEvent};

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

const SEMIBOLD_FONT_FAMILY: &str = "semibold";
const SEMIBOLD_READY_KEY: &str = "ekip_has_semibold_font";

/// Returns Segoe UI Semibold when loaded (with graceful fallback to Proportional in headless tests).
pub fn semibold_font(ctx: &egui::Context, size: f32) -> egui::FontId {
    let has_sb = ctx.memory(|m| {
        m.data
            .get_temp::<bool>(egui::Id::new(SEMIBOLD_READY_KEY))
            .unwrap_or(false)
    });
    if has_sb {
        egui::FontId::new(
            size,
            egui::FontFamily::Name(std::sync::Arc::from(SEMIBOLD_FONT_FAMILY)),
        )
    } else {
        egui::FontId::proportional(size)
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

    let mut has_semibold = false;
    match std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        Ok(bytes) => {
            fonts
                .font_data
                .insert("segoeui_sb".to_owned(), egui::FontData::from_owned(bytes));
            let mut sb_chain = vec!["segoeui_sb".to_owned()];
            if let Some(prop) = fonts.families.get(&egui::FontFamily::Proportional) {
                sb_chain.extend(prop.iter().cloned());
            }
            fonts.families.insert(
                egui::FontFamily::Name(std::sync::Arc::from(SEMIBOLD_FONT_FAMILY)),
                sb_chain,
            );
            has_semibold = true;
        }
        Err(err) => {
            warn!("Could not load Windows font seguisb.ttf: {}", err);
        }
    }

    ctx.set_fonts(fonts);
    ctx.memory_mut(|m| {
        m.data
            .insert_temp(egui::Id::new(SEMIBOLD_READY_KEY), has_semibold);
    });
}

pub fn apply_dark_theme(ctx: &egui::Context) {
    apply_theme(ctx, active_theme());
}

/// Optional callback hook invoked by UI when hotkeys or remembered Room Key preferences change.
pub trait AppHooks {
    fn on_remembered_room_key(&mut self, _remember: bool, _room_key: &str) {}
    fn on_hotkeys_updated(&mut self, _config: &AppConfig) -> Option<String> {
        None
    }
    fn on_ptt_config_updated(&mut self, _mode: crate::config_store::VoiceMode, _ptt_key: &str) {}
    fn on_whisper_config_updated(&mut self, _whisper_key: &str) {}
    fn on_whisper_target_updated(&mut self, _has_target: bool) {}
    fn poll_hotkey_events(&mut self) -> Vec<HotkeyTrigger> {
        Vec::new()
    }
    fn poll_ptt_bind_capture(&mut self) -> Option<Option<String>> {
        None
    }
    fn poll_global_hotkey_bind_capture(&mut self) -> Option<Option<String>> {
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

#[derive(Debug, Clone)]
pub struct PendingJoinRequest {
    pub request_id: u64,
    pub node_id: String,
    pub username: String,
}

pub struct EkipApp {
    config: AppConfig,
    local_node_id: String,
    audio_state: LocalAudioState,
    in_room_view: bool,
    last_window_room_mode: bool,
    pending_initial_center: bool,
    window_maximized: bool,
    saved_restore_rect: Option<(egui::Pos2, egui::Vec2)>,
    is_local_host: bool,
    has_joined_room: bool,
    room_locked: bool,
    require_approval: bool,
    qr_modal_open: bool,
    qr_modal_opened_frame: Option<u64>,
    qr_modal_mode: crate::ui::header::QrModalMode,
    safety_code: Option<String>,
    room_key_active: bool,
    active_room_key: Option<Zeroizing<String>>,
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
    whisper_target_peer_id: Option<u16>,
    mouse_whisper_target: Option<u16>,
    whisper_hotkey_down: bool,
    active_whisper_target: Option<u16>,
    whispering_to_me_peers: HashSet<u16>,
    warning_banner: Option<String>,
    copied_until: Option<Instant>,
    key_copied_until: Option<Instant>,

    connect_form: ConnectFormState,
    sidebar_state: SidebarState,
    chat_state: ChatUiState,
    settings_modal: SettingsModalState,
    login_update_modal_open: bool,
    login_update_status_reset_at: Option<Instant>,
    pending_kick: Option<(u16, String)>,
    pending_join_requests: Vec<PendingJoinRequest>,
    last_preview_audio: AudioConfig,
    last_preview_hotkeys: HotkeysConfig,

    tray: Option<TrayController>,
    force_quit: Arc<AtomicBool>,
    shutdown_threads: Arc<AtomicBool>,
    was_hidden_in_tray: bool,
    heartbeat: Arc<UiHeartbeat>,
    peer_prefs_dirty_until: Option<Instant>,

    engine: EkipEngine,
    bg_action_tx: std_mpsc::Sender<BgUiAction>,
    bg_action_rx: std_mpsc::Receiver<BgUiAction>,
    updater: UpdaterController,
    updater_rx: std_mpsc::Receiver<UpdaterEvent>,
    hooks: Box<dyn AppHooks>,
}

impl EkipApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        local_node_id: String,
        initial_room_key: Zeroizing<String>,
        warning_banner: Option<String>,
        engine: EkipEngine,
        hooks: Box<dyn AppHooks>,
        shutdown_threads: Arc<AtomicBool>,
    ) -> Self {
        configure_fonts(&cc.egui_ctx);
        set_active_theme(config.theme);
        apply_dark_theme(&cc.egui_ctx);

        let force_quit = Arc::new(AtomicBool::new(false));
        let audio_state = LocalAudioState::default();

        let tray = match TrayController::new(
            cc.egui_ctx.clone(),
            config.clone(),
            audio_state,
            engine.command_sender(),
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

        let initial_require_approval = true;
        let connect_form = ConnectFormState {
            tab: ConnectTab::Join,
            host_access_mode: config.host_access_mode,
            room_code: config.last_room_code.clone(),
            room_key: initial_room_key.as_str().to_string(),
            show_room_key: false,
            remember_room_key: config.remember_room_key,
            require_approval: initial_require_approval,
            room_key_require_approval: false,
            key_copied_until: None,
            status_error: None,
        };

        let mut settings_modal = SettingsModalState::new(config.clone());
        settings_modal.require_approval = initial_require_approval;
        let last_preview_audio = config.audio.clone();
        let last_preview_hotkeys = config.hotkeys.clone();
        let (updater, updater_rx) =
            UpdaterController::new(engine.runtime_handle(), cc.egui_ctx.clone());

        let _ = engine.send_command(UiCommand::RefreshDevices);
        let heartbeat = UiHeartbeat::new();
        spawn_ui_heartbeat_watchdog(
            heartbeat.clone(),
            cc.egui_ctx.clone(),
            shutdown_threads.clone(),
        );

        Self {
            config,
            local_node_id,
            audio_state: LocalAudioState::default(),
            in_room_view: false,
            last_window_room_mode: false,
            pending_initial_center: true,
            window_maximized: false,
            saved_restore_rect: None,
            is_local_host: false,
            has_joined_room: false,
            room_locked: false,
            require_approval: initial_require_approval,
            qr_modal_open: false,
            qr_modal_opened_frame: None,
            qr_modal_mode: crate::ui::header::QrModalMode::EkipIdOnly,
            safety_code: None,
            room_key_active: false,
            active_room_key: None,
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
            whisper_target_peer_id: None,
            mouse_whisper_target: None,
            whisper_hotkey_down: false,
            active_whisper_target: None,
            whispering_to_me_peers: HashSet::new(),
            warning_banner,
            copied_until: None,
            key_copied_until: None,
            connect_form,
            sidebar_state: SidebarState::default(),
            chat_state: ChatUiState::default(),
            settings_modal,
            login_update_modal_open: false,
            login_update_status_reset_at: None,
            pending_kick: None,
            pending_join_requests: Vec::new(),
            last_preview_audio,
            last_preview_hotkeys,
            tray,
            force_quit,
            shutdown_threads,
            was_hidden_in_tray: false,
            heartbeat,
            peer_prefs_dirty_until: None,
            engine,
            bg_action_tx,
            bg_action_rx,
            updater,
            updater_rx,
            hooks,
        }
    }

    fn alloc_transfer_id(&mut self) -> u64 {
        self.next_transfer_id = self.next_transfer_id.wrapping_add(1).max(1);
        self.next_transfer_id
    }

    fn request_window_close(&mut self, ctx: &egui::Context, from_os_close_request: bool) {
        if !self.force_quit.load(Ordering::SeqCst) && self.config.minimize_to_tray {
            self.heartbeat.set_visible(false);
            self.was_hidden_in_tray = true;
            // Flush any pending debounced peer_prefs save before hiding to tray.
            if self.peer_prefs_dirty_until.take().is_some() {
                if let Err(e) = self.config.save() {
                    warn!("Failed flushing config on minimize to tray: {}", e);
                }
            }
            // Keep microphone closed while hidden in the System Tray (outside active rooms).
            if self.settings_modal.mic_test_enabled {
                self.settings_modal.mic_test_enabled = false;
                self.send_cmd(UiCommand::SetMicTest { enabled: false });
            }
            self.send_cmd(UiCommand::SetMicMeterActive(false));
            if from_os_close_request {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            self.force_quit.store(true, Ordering::SeqCst);
            self.shutdown_threads.store(true, Ordering::SeqCst);
            self.reset_room_state();
            self.connect_form.room_key.zeroize();
            self.active_room_code.zeroize();
            let _ = self.config.save();
            if let Some(tray) = self.tray.take() {
                tray.shutdown_and_remove();
            }
            self.send_cmd(UiCommand::Disconnect);
            if !from_os_close_request {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn plan_maximize_toggle(
        currently_maximized: bool,
        current_rect: Option<(egui::Pos2, egui::Vec2)>,
        saved_restore_rect: Option<(egui::Pos2, egui::Vec2)>,
        work_area: egui::Rect,
    ) -> (
        bool,
        Option<(egui::Pos2, egui::Vec2)>,
        Vec<egui::ViewportCommand>,
    ) {
        if currently_maximized {
            let (restore_pos, restore_size) = saved_restore_rect.unwrap_or_else(|| {
                let (sz, _, pos) = compute_centered_window_rect(work_area, true);
                (pos, sz)
            });
            (
                false,
                None,
                vec![
                    egui::ViewportCommand::Maximized(false),
                    egui::ViewportCommand::InnerSize(restore_size),
                    egui::ViewportCommand::OuterPosition(restore_pos),
                ],
            )
        } else {
            let next_saved = current_rect.or(saved_restore_rect);
            (
                true,
                next_saved,
                vec![
                    egui::ViewportCommand::Maximized(false),
                    egui::ViewportCommand::OuterPosition(work_area.min),
                    egui::ViewportCommand::InnerSize(work_area.size()),
                ],
            )
        }
    }

    fn toggle_maximize(&mut self, ctx: &egui::Context) {
        let os_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let currently_maximized = self.window_maximized || os_max;
        let current_rect = ctx.input(|i| {
            match (i.viewport().outer_rect, i.viewport().inner_rect) {
                (Some(outer), Some(inner))
                    if inner.width() >= 400.0 && inner.height() >= 300.0 =>
                {
                    Some((outer.min, inner.size()))
                }
                _ => None,
            }
        });
        let work_area = active_monitor_work_area_logical(ctx);
        let (next_max, next_saved, cmds) = Self::plan_maximize_toggle(
            currently_maximized,
            current_rect,
            self.saved_restore_rect,
            work_area,
        );
        self.window_maximized = next_max;
        self.saved_restore_rect = next_saved;
        for cmd in cmds {
            ctx.send_viewport_cmd(cmd);
        }
        ctx.request_repaint();
    }

    fn sync_window_mode(&mut self, ctx: &egui::Context) {
        let mode_changed = self.last_window_room_mode != self.in_room_view;
        let initial_center = self.pending_initial_center && !self.in_room_view;
        if !mode_changed && !initial_center {
            return;
        }
        self.pending_initial_center = false;
        self.last_window_room_mode = self.in_room_view;
        if mode_changed {
            self.window_maximized = false;
            self.saved_restore_rect = None;
        }

        let work_area = active_monitor_work_area_logical(ctx);
        let (target_size, min_size, pos) = compute_centered_window_rect(work_area, self.in_room_view);

        if self.in_room_view {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_size));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        } else {
            if mode_changed {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_size));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(false));
        }
        ctx.request_repaint();
    }

    fn send_cmd(&self, cmd: UiCommand) {
        if let Err(err) = self.engine.send_command(cmd) {
            warn!("UiCommand channel full or closed: {}", err);
        }
    }

    fn start_join_transition(
        &mut self,
        username: String,
        room_code: String,
        room_key: Option<String>,
        ctx: &egui::Context,
    ) {
        self.reset_room_state();
        self.in_room_view = true;
        self.is_local_host = false;
        self.room_key_active = room_key.is_some();
        self.active_room_key = room_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .map(|k| Zeroizing::new(k.trim().to_string()));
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
            room_key,
            custom_relay_url: self.config.network.custom_relay_url.clone(),
            relay_only: self.config.network.relay_only,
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
        if let Some(tray) = &mut self.tray {
            tray.set_mute_deafen_now(self.audio_state);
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
        if let Some(tray) = &mut self.tray {
            tray.set_mute_deafen_now(self.audio_state);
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
        for entry in &mut self.chat_messages {
            zeroize_chat_entry(entry);
        }
        self.chat_messages.clear();
        self.attachment_cache.clear();
        self.chat_state.textures.clear();
        self.chat_state.texture_order.clear();
        self.chat_state.failed_image_decode.clear();
        self.chat_state.decoding_in_flight.clear();
        self.chat_state.transfer_progress.clear();
        self.chat_state.shaped_cache.clear();
        self.chat_state.modal_preview_transfer_id = None;
        if self.settings_modal.mic_test_enabled {
            self.settings_modal.mic_test_enabled = false;
            self.send_cmd(UiCommand::SetMicTest { enabled: false });
        }
        self.send_cmd(UiCommand::SetMicMeterActive(false));
        self.chat_state.draft.zeroize();
        if let Some(mut staged) = self.chat_state.staged_image.take() {
            staged.png_bytes.zeroize();
            staged.file_name.zeroize();
        }
        if let Some(mut code) = self.safety_code.take() {
            code.zeroize();
        }
        clear_active_room_key_state(
            &mut self.room_key_active,
            &mut self.active_room_key,
            &mut self.key_copied_until,
        );
        self.room_locked = false;
        self.has_joined_room = false;
        self.qr_modal_open = false;
        self.qr_modal_opened_frame = None;
        self.qr_modal_mode = crate::ui::header::QrModalMode::EkipIdOnly;
        self.settings_modal.is_local_host = false;
        self.login_update_modal_open = false;
        self.peers.clear();
        self.metrics = NetworkMetrics::default();
        self.local_peer_id = 0;
        self.sidebar_state.selected_peer_endpoint_id = None;
        self.sidebar_state.mouse_whisper_pressed = None;
        self.sidebar_state.mouse_whisper_active_peer = None;
        self.whisper_target_peer_id = None;
        self.mouse_whisper_target = None;
        self.whisper_hotkey_down = false;
        self.active_whisper_target = None;
        self.whispering_to_me_peers.clear();
        self.hooks.on_whisper_target_updated(false);
        self.pending_kick = None;
        self.pending_join_requests.clear();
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
        sender_node_id: String,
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
                msg_id: attachment.transfer_id,
                sender_id,
                sender_node_id,
                sender_name,
                caption: None,
                attachment,
                sent_at_unix_ms,
            });
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Some(ev) = self.engine.try_recv_event() {
            match ev {
                AppEvent::SessionChanged(new_state) => {
                    let now_disconnected = matches!(new_state, SessionState::Disconnected);

                    if now_disconnected {
                        self.reset_room_state();
                        self.in_room_view = false;
                        self.is_local_host = false;
                    }

                    match &new_state {
                        SessionState::Hosting { room_code, .. } => {
                            self.in_room_view = true;
                            self.has_joined_room = true;
                            self.active_room_code = room_code.clone();
                            self.is_local_host = true;
                            self.settings_modal.is_local_host = true;
                            self.connect_form.status_error = None;
                            ctx.request_repaint();
                        }
                        SessionState::Connected => {
                            self.in_room_view = true;
                            self.has_joined_room = true;
                            self.is_local_host = false;
                            self.settings_modal.is_local_host = false;
                            self.connect_form.status_error = None;
                            ctx.request_repaint();
                        }
                        SessionState::WaitingForHost { .. }
                        | SessionState::Migrating { .. }
                        | SessionState::ReconnectPaused { .. } => {
                            if self.has_joined_room {
                                self.in_room_view = true;
                            }
                            ctx.request_repaint();
                        }
                        _ => {}
                    }
                    self.session = new_state;
                }
                AppEvent::AuthRejected { reason } => {
                    self.in_room_view = false;
                    self.reset_room_state();
                    if reason.contains("256-bit Room Key") {
                        self.connect_form.tab = ConnectTab::Join;
                        if !self.active_room_code.is_empty()
                            && self.active_room_code != "Initializing..."
                        {
                            self.connect_form.room_code = self.active_room_code.clone();
                        }
                        self.connect_form.room_key.zeroize();
                        self.connect_form.status_error = Some(reason);
                    } else {
                        self.connect_form.status_error = Some(reason);
                    }
                }
                AppEvent::SavedRoomSuccess {
                    host_name,
                    room_code,
                } => {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    self.config.upsert_saved_room(host_name, room_code, ts);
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
                    if !self.is_local_host
                        && !self.active_room_code.is_empty()
                        && self.active_room_code != "Initializing..."
                    {
                        if let Some(host_peer) = self
                            .peers
                            .iter()
                            .find(|p| p.is_host && !p.username.trim().is_empty())
                        {
                            let ts = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0);
                            self.config.upsert_saved_room(
                                host_peer.username.trim().to_string(),
                                self.active_room_code.clone(),
                                ts,
                            );
                            if let Err(e) = self.config.save() {
                                warn!("Failed updating saved room host name: {}", e);
                            }
                        }
                    }
                    if !matches!(self.session, SessionState::Disconnected) {
                        self.in_room_view = true;
                        self.connect_form.status_error = None;
                        ctx.request_repaint();
                    }
                    if let Some(wt) = self.whisper_target_peer_id {
                        let still_present = self
                            .peers
                            .iter()
                            .any(|p| p.peer_id == wt && p.peer_id != self.local_peer_id);
                        if !still_present {
                            self.whisper_target_peer_id = None;
                            self.hooks.on_whisper_target_updated(false);
                            self.send_cmd(UiCommand::SetWhisperTarget {
                                target_peer_id: None,
                            });
                        }
                    }
                    if let Some(mt) = self.mouse_whisper_target {
                        let still_present = self
                            .peers
                            .iter()
                            .any(|p| p.peer_id == mt && p.peer_id != self.local_peer_id);
                        if !still_present {
                            self.mouse_whisper_target = None;
                            self.send_cmd(UiCommand::SetMouseWhisperTarget {
                                target_peer_id: None,
                            });
                        }
                    }
                    self.whispering_to_me_peers
                        .retain(|pid| self.peers.iter().any(|p| p.peer_id == *pid));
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
                    self.whispering_to_me_peers.remove(&peer_id);
                    if self.whisper_target_peer_id == Some(peer_id) {
                        self.whisper_target_peer_id = None;
                        self.hooks.on_whisper_target_updated(false);
                        self.send_cmd(UiCommand::SetWhisperTarget {
                            target_peer_id: None,
                        });
                    }
                    if self.mouse_whisper_target == Some(peer_id) {
                        self.mouse_whisper_target = None;
                        self.send_cmd(UiCommand::SetMouseWhisperTarget {
                            target_peer_id: None,
                        });
                    }
                    if self.active_whisper_target == Some(peer_id) {
                        self.active_whisper_target = None;
                    }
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
                AppEvent::PeerWhispering {
                    peer_id,
                    whispering,
                } => {
                    if whispering {
                        self.whispering_to_me_peers.insert(peer_id);
                    } else {
                        self.whispering_to_me_peers.remove(&peer_id);
                    }
                }
                AppEvent::LocalWhisperState {
                    active_target_peer_id,
                    hotkey_down,
                } => {
                    self.active_whisper_target = active_target_peer_id;
                    self.whisper_hotkey_down = hotkey_down;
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
                    let should_flash = matches!(
                        &entry,
                        ChatEntry::User { sender_id, .. } if *sender_id != self.local_peer_id
                    );
                    self.chat_messages.push(entry);
                    if should_flash {
                        flash_taskbar_if_unfocused(ctx, self.audio_state.deafened);
                    }
                }
                AppEvent::MessageDeleted { msg_id } => {
                    let mut deleted_tid = None;
                    let mut i = 0;
                    while i < self.chat_messages.len() {
                        let remove = match &self.chat_messages[i] {
                            ChatEntry::User { msg_id: id, .. } => *id == msg_id,
                            ChatEntry::Attachment {
                                msg_id: id,
                                attachment,
                                ..
                            } => {
                                if *id == msg_id {
                                    deleted_tid = Some(attachment.transfer_id);
                                    true
                                } else {
                                    false
                                }
                            }
                            ChatEntry::System { .. } => false,
                        };
                        if remove {
                            let mut removed = self.chat_messages.remove(i);
                            zeroize_chat_entry(&mut removed);
                        } else {
                            i += 1;
                        }
                    }
                    if let Some(tid) = deleted_tid {
                        self.attachment_cache.remove(tid);
                        self.chat_state.textures.remove(&tid);
                        self.chat_state.texture_order.retain(|&x| x != tid);
                        self.chat_state.failed_image_decode.remove(&tid);
                        self.chat_state.decoding_in_flight.remove(&tid);
                        self.chat_state.transfer_progress.remove(&tid);
                        if self.chat_state.modal_preview_transfer_id == Some(tid) {
                            self.chat_state.modal_preview_transfer_id = None;
                        }
                    }
                    ctx.request_repaint();
                }
                AppEvent::JoinRequestReceived {
                    request_id,
                    node_id,
                    username,
                } => {
                    self.pending_join_requests
                        .retain(|r| r.request_id != request_id && r.node_id != node_id);
                    self.pending_join_requests.push(PendingJoinRequest {
                        request_id,
                        node_id,
                        username,
                    });
                    if self.config.audio.sound_cues_enabled {
                        self.send_cmd(UiCommand::PlayCue(CueKind::JoinRequest));
                    }
                    flash_taskbar_if_unfocused(ctx, self.audio_state.deafened);
                    ctx.request_repaint();
                }
                AppEvent::JoinRequestCleared { request_id } => {
                    self.pending_join_requests
                        .retain(|r| r.request_id != request_id);
                    ctx.request_repaint();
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
                    sender_node_id,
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
                        sender_node_id,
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
                    sender_node_id,
                    sender_name,
                    file_name,
                    mime_type,
                    kind,
                    bytes,
                    sent_at_unix_ms,
                } => {
                    self.chat_state.transfer_progress.remove(&transfer_id);
                    let from_other = sender_id != self.local_peer_id;
                    if from_other {
                        flash_taskbar_if_unfocused(ctx, self.audio_state.deafened);
                    }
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
                        sender_node_id,
                        sender_name,
                        info,
                        sent_at_unix_ms,
                    );
                }
                AppEvent::SafetyCodeUpdated(code) => {
                    if let Some(mut prev) = self.safety_code.take() {
                        prev.zeroize();
                    }
                    self.safety_code = code;
                    ctx.request_repaint();
                }
                AppEvent::RoomSecurityModeChanged { room_key_active } => {
                    self.room_key_active = room_key_active;
                    ctx.request_repaint();
                }
                AppEvent::RoomLockChanged(locked) => {
                    self.room_locked = locked;
                    ctx.request_repaint();
                }
                AppEvent::RequireApprovalChanged(enabled) => {
                    self.require_approval = enabled;
                    self.settings_modal.require_approval = enabled;
                    ctx.request_repaint();
                }
                AppEvent::HostMigrated {
                    new_host_name,
                    new_room_code,
                    local_promoted,
                } => {
                    self.is_local_host = local_promoted;
                    self.settings_modal.is_local_host = local_promoted;
                    self.active_room_code = new_room_code.clone();
                    if !local_promoted
                        && !new_room_code.is_empty()
                        && !new_host_name.trim().is_empty()
                    {
                        let ts = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        self.config.upsert_saved_room(
                            new_host_name.trim().to_string(),
                            new_room_code,
                            ts,
                        );
                        if let Err(e) = self.config.save() {
                            warn!("Failed saving migrated room host: {}", e);
                        }
                    }
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    self.chat_messages.push(ChatEntry::System {
                        text: format!(
                            "{new_host_name} is now the Host — EkipID updated for new invites"
                        ),
                        sent_at_unix_ms: ts,
                    });
                    ctx.request_repaint();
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

        let mut restart_for_update = false;
        while let Ok(up_ev) = self.updater_rx.try_recv() {
            match up_ev {
                UpdaterEvent::CheckSucceeded(outcome) => match outcome {
                    UpdateCheckOutcome::UpToDate {
                        current_version,
                        latest_tag,
                        releases_url,
                    } => {
                        self.settings_modal.update_status = SettingsUpdateStatus::UpToDate {
                            current_version,
                            latest_tag,
                            releases_url,
                        };
                        if !self.in_room_view && !self.settings_modal.open {
                            let deadline = Instant::now() + std::time::Duration::from_secs(4);
                            self.login_update_status_reset_at = Some(deadline);
                            ctx.request_repaint_after(std::time::Duration::from_secs(4));
                        }
                    }
                    UpdateCheckOutcome::UpdateAvailable(rel) => {
                        self.settings_modal.update_status =
                            SettingsUpdateStatus::UpdateAvailable(rel);
                        self.login_update_status_reset_at = None;
                        if !self.in_room_view && !self.settings_modal.open {
                            self.login_update_modal_open = true;
                        }
                    }
                },
                UpdaterEvent::CheckFailed {
                    message,
                    releases_url,
                } => {
                    self.settings_modal.update_status = SettingsUpdateStatus::Error {
                        message,
                        release_url: releases_url,
                    };
                    if !self.in_room_view
                        && !self.settings_modal.open
                        && !self.login_update_modal_open
                    {
                        let deadline = Instant::now() + std::time::Duration::from_secs(6);
                        self.login_update_status_reset_at = Some(deadline);
                        ctx.request_repaint_after(std::time::Duration::from_secs(6));
                    }
                }
                UpdaterEvent::DownloadProgress {
                    downloaded_bytes,
                    total_bytes,
                } => {
                    if let SettingsUpdateStatus::Downloading {
                        downloaded_bytes: dl,
                        total_bytes: tot,
                        ..
                    } = &mut self.settings_modal.update_status
                    {
                        *dl = downloaded_bytes;
                        if total_bytes.is_some() {
                            *tot = total_bytes;
                        }
                    }
                }
                UpdaterEvent::Verifying => {
                    if let SettingsUpdateStatus::Downloading { release, .. } =
                        self.settings_modal.update_status.clone()
                    {
                        self.settings_modal.update_status =
                            SettingsUpdateStatus::Verifying { release };
                    }
                }
                UpdaterEvent::ApplyingUpdate => {
                    let rel_opt = match self.settings_modal.update_status.clone() {
                        SettingsUpdateStatus::Verifying { release }
                        | SettingsUpdateStatus::Downloading { release, .. } => Some(release),
                        _ => None,
                    };
                    if let Some(release) = rel_opt {
                        self.settings_modal.update_status =
                            SettingsUpdateStatus::Applying { release };
                    }
                }
                UpdaterEvent::DownloadCancelled => {
                    let rel_opt = match self.settings_modal.update_status.clone() {
                        SettingsUpdateStatus::Downloading { release, .. }
                        | SettingsUpdateStatus::Verifying { release } => Some(release),
                        _ => None,
                    };
                    self.settings_modal.update_status = match rel_opt {
                        Some(rel) => SettingsUpdateStatus::UpdateAvailable(rel),
                        None => SettingsUpdateStatus::Idle,
                    };
                }
                UpdaterEvent::DownloadFailed {
                    message,
                    release_url,
                } => {
                    self.settings_modal.update_status = SettingsUpdateStatus::Error {
                        message,
                        release_url,
                    };
                }
                UpdaterEvent::RestartRequired => {
                    restart_for_update = true;
                }
            }
        }
        if restart_for_update {
            self.force_quit.store(true, Ordering::SeqCst);
            self.shutdown_threads.store(true, Ordering::SeqCst);
            let _ = self.config.save();
            if let Some(tray) = self.tray.take() {
                tray.shutdown_and_remove();
            }
            self.send_cmd(UiCommand::Disconnect);
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(180));
                std::process::exit(0);
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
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

    let (kind, mime_type) = infer_attachment_kind(&clean_name, None);
    let max_allowed = if matches!(kind, AttachmentKind::Image) {
        MAX_IMAGE_BYTES
    } else {
        MAX_FILE_TRANSFER_BYTES
    };
    let max_label = if matches!(kind, AttachmentKind::Image) {
        "8 MB"
    } else {
        "50 MB"
    };

    match std::fs::metadata(path) {
        Ok(meta) => {
            if meta.len() == 0 {
                let _ = tx.send(BgUiAction::Warning(format!(
                    "Cannot send empty file '{clean_name}'."
                )));
                ctx.request_repaint();
                return;
            }
            if meta.len() > max_allowed {
                let _ = tx.send(BgUiAction::Warning(format!(
                    "File '{clean_name}' exceeds the {max_label} limit."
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
        Ok(mut bytes) => {
            if bytes.len() as u64 > max_allowed {
                bytes.zeroize();
                let _ = tx.send(BgUiAction::Warning(format!(
                    "File '{clean_name}' exceeds the {max_label} limit."
                )));
            } else if matches!(kind, AttachmentKind::Image) {
                if let Err(err) = validate_image_attachment(&bytes) {
                    bytes.zeroize();
                    let _ = tx.send(BgUiAction::Warning(format!(
                        "Blocked unsafe or invalid image '{clean_name}': {err}"
                    )));
                } else {
                    let _ = tx.send(BgUiAction::PreparedAttachment {
                        file_name: clean_name,
                        mime_type,
                        kind,
                        bytes,
                    });
                }
            } else {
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
        self.heartbeat.enter_update(1);
        let is_minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.heartbeat.set_visible(!is_minimized);
        if self.was_hidden_in_tray && !is_minimized {
            self.was_hidden_in_tray = false;
            if self.settings_modal.open {
                self.send_cmd(UiCommand::SetMicMeterActive(true));
            }
        }

        self.drain_events(ctx);
        self.sync_window_mode(ctx);

        if let Some(save_at) = self.peer_prefs_dirty_until {
            if Instant::now() >= save_at {
                self.peer_prefs_dirty_until = None;
                if let Err(e) = self.config.save() {
                    warn!("Failed saving peer pref: {}", e);
                }
            }
        }

        if let Some(reset_at) = self.login_update_status_reset_at {
            if Instant::now() >= reset_at {
                self.login_update_status_reset_at = None;
                if !self.settings_modal.open
                    && !self.login_update_modal_open
                    && matches!(
                        self.settings_modal.update_status,
                        SettingsUpdateStatus::UpToDate { .. } | SettingsUpdateStatus::Error { .. }
                    )
                {
                    self.settings_modal.update_status = SettingsUpdateStatus::Idle;
                }
            }
        }

        // Lock-free synchronization with dedicated background tray thread (no Win32 calls on UI thread)
        self.heartbeat.set_phase(2);
        let mut sync_peers = false;
        if let Some(tray) = &mut self.tray {
            tray.sync_state(&mut self.audio_state, &mut sync_peers);
            if self.force_quit.load(Ordering::SeqCst) {
                tray.shutdown_and_remove();
                self.tray.take();
            }
        }
        if sync_peers {
            self.sync_local_peer_flags();
        }

        // Close (X) minimizes to tray ONLY when !force_quit && minimize_to_tray is enabled
        if ctx.input(|i| i.viewport().close_requested()) {
            self.request_window_close(ctx, true);
        }

        // Poll global hotkeys
        self.heartbeat.set_phase(3);
        for trigger in self.hooks.poll_hotkey_events() {
            match trigger {
                HotkeyTrigger::ToggleMute => self.apply_toggle_mute(),
                HotkeyTrigger::ToggleDeafen => self.apply_toggle_deafen(),
            }
        }

        self.heartbeat.set_phase(hb_phase::UI_RENDER);

        if !self.in_room_view {
            self.heartbeat.set_phase(hb_phase::UI_CONNECT);
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(active_theme().bg_main))
                .show(ctx, |ui| {
                    let act = render_connect_screen(
                        ui,
                        &mut self.config.username,
                        &mut self.connect_form,
                        &self.session,
                        &self.config.saved_rooms,
                        self.warning_banner.as_deref(),
                        &self.settings_modal.update_status,
                    );
                    match act {
                        ConnectAction::None => {}
                        ConnectAction::CheckForUpdates => {
                            self.login_update_status_reset_at = None;
                            self.settings_modal.update_status = SettingsUpdateStatus::Checking;
                            self.updater.check_for_updates();
                            ctx.request_repaint();
                        }
                        ConnectAction::OpenUpdateModal => {
                            self.login_update_status_reset_at = None;
                            self.login_update_modal_open = true;
                        }
                        ConnectAction::StartHost {
                            username,
                            room_key,
                            host_access_mode,
                            require_approval,
                        } => {
                            self.config.username = username.clone();
                            self.config.host_access_mode = host_access_mode;
                            self.config.remember_room_key = self.connect_form.remember_room_key;
                            self.hooks.on_remembered_room_key(
                                self.connect_form.remember_room_key,
                                room_key.as_deref().unwrap_or(""),
                            );
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }

                            // Instant (<50ms) non-blocking transition into Room UI while background tasks initialize
                            self.reset_room_state();
                            self.in_room_view = true;
                            self.is_local_host = true;
                            self.room_key_active = room_key.is_some();
                            self.active_room_key = room_key
                                .as_deref()
                                .filter(|k| !k.trim().is_empty())
                                .map(|k| Zeroizing::new(k.trim().to_string()));
                            self.require_approval = require_approval;
                            self.settings_modal.is_local_host = true;
                            self.settings_modal.require_approval = require_approval;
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
                                room_key,
                                require_approval,
                                custom_relay_url: self.config.network.custom_relay_url.clone(),
                                relay_only: self.config.network.relay_only,
                                muted: self.audio_state.muted,
                                deafened: self.audio_state.deafened,
                                trusted_peers: self.config.trusted_peers.clone(),
                                banned_peers: self.config.banned_peers.clone(),
                            });
                            if !self.connect_form.remember_room_key {
                                self.connect_form.room_key.zeroize();
                            }
                            ctx.request_repaint();
                        }
                        ConnectAction::JoinRoom {
                            username,
                            room_code,
                            room_key,
                        } => {
                            self.config.username = username.clone();
                            self.config.last_room_code = room_code.clone();
                            self.config.remember_room_key = self.connect_form.remember_room_key;
                            self.hooks.on_remembered_room_key(
                                self.connect_form.remember_room_key,
                                room_key.as_deref().unwrap_or(""),
                            );
                            if let Err(e) = self.config.save() {
                                warn!("Failed saving config: {}", e);
                            }

                            self.start_join_transition(username, room_code, room_key, ctx);
                            if !self.connect_form.remember_room_key {
                                self.connect_form.room_key.zeroize();
                            }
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
                            self.is_local_host = false;
                            self.active_room_code.clear();
                            self.reset_room_state();
                            self.session = SessionState::Disconnected;
                            self.send_cmd(UiCommand::Disconnect);
                            ctx.request_repaint();
                        }
                        ConnectAction::OpenSettings => {
                            self.login_update_modal_open = false;
                            self.settings_modal.draft_config = self.config.clone();
                            self.settings_modal.is_local_host = false;
                            self.last_preview_audio = self.config.audio.clone();
                            self.last_preview_hotkeys = self.config.hotkeys.clone();
                            self.settings_modal.open = true;
                            self.send_cmd(UiCommand::SetMicMeterActive(true));
                            self.send_cmd(UiCommand::RefreshDevices);
                        }
                        ConnectAction::MinimizeWindow => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        ConnectAction::CloseWindow => {
                            self.request_window_close(ctx, false);
                        }
                    }
                });

            if !self.settings_modal.open && self.login_update_modal_open {
                match render_login_update_modal(ctx, &self.settings_modal.update_status) {
                    LoginUpdateModalAction::None => {}
                    LoginUpdateModalAction::StartUpdateDownload(release) => {
                        let total_bytes = release
                            .exe_asset
                            .as_ref()
                            .and_then(|a| (a.size > 0).then_some(a.size));
                        self.settings_modal.update_status = SettingsUpdateStatus::Downloading {
                            release: release.clone(),
                            downloaded_bytes: 0,
                            total_bytes,
                        };
                        self.updater.start_download_and_apply(release);
                    }
                    LoginUpdateModalAction::CancelUpdateDownload => {
                        self.updater.cancel_download();
                    }
                    LoginUpdateModalAction::Close => {
                        self.login_update_modal_open = false;
                        if matches!(
                            self.settings_modal.update_status,
                            SettingsUpdateStatus::Error { .. }
                        ) {
                            self.settings_modal.update_status = SettingsUpdateStatus::Idle;
                        }
                    }
                }
            }
        } else {
            // Top Full-Width Header Bar
            let t = active_theme();
            self.heartbeat.set_phase(hb_phase::UI_TOP_BAR);
            egui::TopBottomPanel::top("ekip_top_header")
                .exact_height(60.0)
                .frame(egui::Frame::none().fill(t.bg_sidebar))
                .show(ctx, |ui| {
                    match render_top_header(
                        ui,
                        &self.session,
                        &self.metrics,
                        &self.active_room_code,
                        self.active_room_key.is_some(),
                        self.room_locked,
                        self.require_approval,
                        self.is_local_host,
                        self.window_maximized,
                        self.config.audio.bitrate,
                        &mut self.copied_until,
                        &mut self.key_copied_until,
                    ) {
                        HeaderAction::None => {}
                        HeaderAction::CopyRoomCode(code) => {
                            ctx.copy_text(code);
                        }
                        HeaderAction::CopyRoomKey => {
                            if let Some(key) = &self.active_room_key {
                                ctx.copy_text(key.as_str().to_string());
                            }
                        }
                        HeaderAction::ShowQrCode => {
                            self.qr_modal_open = true;
                            self.qr_modal_opened_frame = Some(ctx.cumulative_pass_nr());
                            self.qr_modal_mode = crate::ui::header::QrModalMode::EkipIdOnly;
                            ctx.request_repaint();
                        }
                        HeaderAction::ToggleRequireApproval(enabled) => {
                            self.require_approval = enabled;
                            self.settings_modal.require_approval = enabled;
                            self.send_cmd(UiCommand::SetRequireApproval { enabled });
                        }
                        HeaderAction::LeaveRoom => {
                            self.in_room_view = false;
                            self.is_local_host = false;
                            self.active_room_code.clear();
                            self.reset_room_state();
                            self.session = SessionState::Disconnected;
                            self.send_cmd(UiCommand::Disconnect);
                            ctx.request_repaint();
                        }
                        HeaderAction::MinimizeWindow => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        HeaderAction::ToggleMaximizeWindow => {
                            self.toggle_maximize(ctx);
                        }
                        HeaderAction::CloseWindow => {
                            self.request_window_close(ctx, false);
                        }
                    }
                });

            // Left Sidebar (240px fixed): MEMBERS + Bottom-Left User Bar
            self.heartbeat.set_phase(hb_phase::UI_SIDEBAR);
            let active_whisper_tx = self
                .mouse_whisper_target
                .or(if self.whisper_hotkey_down {
                    self.whisper_target_peer_id
                } else {
                    None
                })
                .or(self.active_whisper_target);
            egui::SidePanel::left("ekip_sidebar")
                .exact_width(240.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::none().fill(t.bg_sidebar))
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
                        self.room_locked,
                        self.config.audio.spatial_audio,
                        self.whisper_target_peer_id,
                        active_whisper_tx,
                        &self.whispering_to_me_peers,
                        self.config.audio.bitrate,
                        &self.peers,
                        &self.config.peer_prefs,
                    );
                    if self.sidebar_state.mouse_whisper_active_peer != self.mouse_whisper_target {
                        self.mouse_whisper_target = self.sidebar_state.mouse_whisper_active_peer;
                        self.send_cmd(UiCommand::SetMouseWhisperTarget {
                            target_peer_id: self.mouse_whisper_target,
                        });
                    }
                    match act {
                        SidebarAction::None => {}
                        SidebarAction::ToggleMute => self.apply_toggle_mute(),
                        SidebarAction::ToggleDeafen => self.apply_toggle_deafen(),
                        SidebarAction::OpenSettings => {
                            self.login_update_modal_open = false;
                            self.settings_modal.draft_config = self.config.clone();
                            self.settings_modal.is_local_host = self.is_local_host;
                            self.settings_modal.require_approval = self.require_approval;
                            self.last_preview_audio = self.config.audio.clone();
                            self.last_preview_hotkeys = self.config.hotkeys.clone();
                            self.settings_modal.open = true;
                            self.send_cmd(UiCommand::SetMicMeterActive(true));
                            self.send_cmd(UiCommand::RefreshDevices);
                        }
                        SidebarAction::ToggleRoomLock(locked) => {
                            self.send_cmd(UiCommand::SetRoomLocked { locked });
                        }
                        SidebarAction::KickPeer(peer_id) => {
                            let username = self
                                .peers
                                .iter()
                                .find(|p| p.peer_id == peer_id)
                                .map(|p| p.username.clone())
                                .unwrap_or_else(|| format!("Peer #{peer_id}"));
                            self.pending_kick = Some((peer_id, username));
                        }
                        SidebarAction::ToggleWhisperTarget(peer_id) => {
                            let next = if self.whisper_target_peer_id == Some(peer_id) {
                                None
                            } else {
                                Some(peer_id)
                            };
                            self.whisper_target_peer_id = next;
                            self.hooks.on_whisper_target_updated(next.is_some());
                            self.send_cmd(UiCommand::SetWhisperTarget {
                                target_peer_id: next,
                            });
                        }
                        SidebarAction::UpdatePeerPref { endpoint_id, pref } => {
                            self.config.set_peer_pref(endpoint_id.clone(), pref.clone());
                            self.peer_prefs_dirty_until =
                                Some(Instant::now() + std::time::Duration::from_millis(400));
                            ctx.request_repaint_after(std::time::Duration::from_millis(420));
                            self.send_cmd(UiCommand::UpdatePeerPref { endpoint_id, pref });
                        }
                    }
                });

            // Right Main Area: GROUP TEXT CHAT
            self.heartbeat.set_phase(hb_phase::UI_CHAT_FEED);
            let whisper_banner_target = self
                .mouse_whisper_target
                .or(if self.whisper_hotkey_down {
                    self.whisper_target_peer_id
                } else {
                    None
                })
                .or(self.active_whisper_target);
            let whisper_status_banner = whisper_banner_target.and_then(|pid| {
                self.peers
                    .iter()
                    .find(|p| p.peer_id == pid)
                    .map(|p| (p.username.clone(), self.audio_state.muted || self.audio_state.deafened))
            });
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(t.bg_main))
                .show(ctx, |ui| {
                    let chat_act = render_chat_area(
                        ui,
                        &mut self.chat_state,
                        &self.session,
                        self.is_local_host,
                        self.has_joined_room,
                        &self.local_node_id,
                        &self.peers,
                        &self.chat_messages,
                        &self.attachment_cache,
                        self.safety_code.as_deref(),
                        self.room_key_active,
                        whisper_status_banner,
                        Some(&self.heartbeat),
                    );
                    self.heartbeat.set_phase(hb_phase::UI_SEND_ACTION);
                    match chat_act {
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
                        ChatAction::DeleteMessage(msg_id) => {
                            self.send_cmd(UiCommand::DeleteMessage { msg_id });
                        }
                        ChatAction::CancelPendingJoin | ChatAction::LeaveRoom => {
                            self.in_room_view = false;
                            self.is_local_host = false;
                            self.active_room_code.clear();
                            self.reset_room_state();
                            self.session = SessionState::Disconnected;
                            self.send_cmd(UiCommand::Disconnect);
                            ctx.request_repaint();
                        }
                        ChatAction::RetryReconnect => {
                            self.send_cmd(UiCommand::RetryReconnect);
                        }
                        ChatAction::CopySafetyCode(code) => {
                            ctx.copy_text(code);
                        }
                    }
                });
        }

        // Settings Modal (live preview of audio + immediate hotkey hot-reload while open)
        self.heartbeat.set_phase(5);
        let captured_ptt_bind = if self.settings_modal.open
            && (self.settings_modal.recording_ptt_bind
                || self.settings_modal.recording_whisper_bind)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            self.hooks.poll_ptt_bind_capture()
        } else {
            None
        };
        let captured_global_bind = if self.settings_modal.open
            && (self.settings_modal.recording_mute_bind
                || self.settings_modal.recording_deafen_bind)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            self.hooks.poll_global_hotkey_bind_capture()
        } else {
            None
        };
        let settings_act = render_settings_modal(
            ctx,
            &mut self.settings_modal,
            self.mic_level_db,
            self.local_speaking,
            captured_ptt_bind,
            captured_global_bind,
        );
        if self.settings_modal.open && self.settings_modal.draft_config.audio != self.last_preview_audio {
            self.last_preview_audio = self.settings_modal.draft_config.audio.clone();
            self.hooks.on_ptt_config_updated(
                self.last_preview_audio.voice_mode,
                &self.last_preview_audio.ptt_key,
            );
            self.hooks
                .on_whisper_config_updated(&self.last_preview_audio.whisper_key);
            self.send_cmd(UiCommand::UpdateAudioConfig {
                audio: self.last_preview_audio.clone(),
            });
        }
        if self.settings_modal.open
            && self.settings_modal.draft_config.hotkeys != self.last_preview_hotkeys
        {
            self.last_preview_hotkeys = self.settings_modal.draft_config.hotkeys.clone();
            self.settings_modal.hotkey_warning =
                self.hooks.on_hotkeys_updated(&self.settings_modal.draft_config);
        }
        match settings_act {
            SettingsAction::None => {}
            SettingsAction::SelectTheme(theme_id) => {
                set_active_theme(theme_id);
                apply_theme(ctx, active_theme());
                self.config.theme = theme_id;
                if let Err(e) = self.config.save() {
                    warn!("Failed saving selected theme: {}", e);
                }
                if let Some(tray) = &self.tray {
                    tray.update_config_snapshot(&self.config);
                }
                ctx.request_repaint();
            }
            SettingsAction::RefreshDevices => {
                self.send_cmd(UiCommand::RefreshDevices);
            }
            SettingsAction::SetMicTest(enabled) => {
                self.send_cmd(UiCommand::SetMicTest { enabled });
            }
            SettingsAction::SetRequireApproval(enabled) => {
                self.require_approval = enabled;
                self.send_cmd(UiCommand::SetRequireApproval { enabled });
            }
            SettingsAction::ApplyAndSave(mut new_cfg) => {
                if let Ok((canon, _)) =
                    crate::hotkeys::parse_hotkey_variants(&new_cfg.hotkeys.toggle_mute)
                {
                    new_cfg.hotkeys.toggle_mute = canon;
                }
                if let Ok((canon, _)) =
                    crate::hotkeys::parse_hotkey_variants(&new_cfg.hotkeys.toggle_deafen)
                {
                    new_cfg.hotkeys.toggle_deafen = canon;
                }
                self.config = new_cfg;
                set_active_theme(self.config.theme);
                apply_theme(ctx, active_theme());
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
                self.settings_modal.recording_whisper_bind = false;
                self.settings_modal.recording_mute_bind = false;
                self.settings_modal.recording_deafen_bind = false;
                self.settings_modal.hotkey_warning = self.hooks.on_hotkeys_updated(&self.config);
                self.hooks.on_ptt_config_updated(
                    self.config.audio.voice_mode,
                    &self.config.audio.ptt_key,
                );
                self.hooks
                    .on_whisper_config_updated(&self.config.audio.whisper_key);
                self.send_cmd(UiCommand::UpdateAudioConfig {
                    audio: self.config.audio.clone(),
                });
                self.send_cmd(UiCommand::UpdateTrafficMasking(
                    self.config.network.traffic_masking,
                ));
                self.send_cmd(UiCommand::UpdateAccessLists {
                    trusted_peers: self.config.trusted_peers.clone(),
                    banned_peers: self.config.banned_peers.clone(),
                });
                self.send_cmd(UiCommand::SetMicMeterActive(false));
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
            SettingsAction::CheckForUpdates => {
                self.login_update_status_reset_at = None;
                self.settings_modal.update_status = SettingsUpdateStatus::Checking;
                self.updater.check_for_updates();
            }
            SettingsAction::StartUpdateDownload(release) => {
                let total_bytes = release
                    .exe_asset
                    .as_ref()
                    .and_then(|a| (a.size > 0).then_some(a.size));
                self.settings_modal.update_status = SettingsUpdateStatus::Downloading {
                    release: release.clone(),
                    downloaded_bytes: 0,
                    total_bytes,
                };
                self.updater.start_download_and_apply(release);
            }
            SettingsAction::CancelUpdateDownload => {
                self.updater.cancel_download();
            }
            SettingsAction::Close => {
                if self.settings_modal.mic_test_enabled {
                    self.settings_modal.mic_test_enabled = false;
                    self.send_cmd(UiCommand::SetMicTest { enabled: false });
                }
                self.settings_modal.recording_ptt_bind = false;
                self.settings_modal.recording_whisper_bind = false;
                self.settings_modal.recording_mute_bind = false;
                self.settings_modal.recording_deafen_bind = false;
                self.settings_modal.hotkey_warning = self.hooks.on_hotkeys_updated(&self.config);
                self.hooks.on_ptt_config_updated(
                    self.config.audio.voice_mode,
                    &self.config.audio.ptt_key,
                );
                self.hooks
                    .on_whisper_config_updated(&self.config.audio.whisper_key);
                self.send_cmd(UiCommand::UpdateAudioConfig {
                    audio: self.config.audio.clone(),
                });
                self.send_cmd(UiCommand::UpdateTrafficMasking(
                    self.config.network.traffic_masking,
                ));
                self.send_cmd(UiCommand::SetMicMeterActive(false));
                self.settings_modal.open = false;
            }
        }

        // Non-blocking Host Join Request (Knock) Notification Popup
        self.heartbeat.set_phase(6);
        if self.in_room_view && self.is_local_host && !self.pending_join_requests.is_empty() {
            let t = active_theme();
            let mut responses: Vec<(u64, KnockDecision)> = Vec::new();
            egui::Area::new(egui::Id::new("ekip_knock_requests"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_TOP, egui::Vec2::new(-18.0, 70.0))
                .show(ctx, |ui| {
                    ui.set_max_width(360.0);
                    for req in &self.pending_join_requests {
                        let req_name = crate::ui::rtl::format_display_text(&req.username);
                        let short_id: String = req.node_id.chars().take(12).collect();
                        egui::Frame::none()
                            .fill(t.bg_surface)
                            .stroke(Stroke::new(1.2_f32, t.accent))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(egui::Margin::symmetric(14.0, 12.0))
                            .show(ui, |ui| {
                                ui.set_width(332.0);
                                ui.label(
                                    egui::RichText::new(format!("\"{req_name}\" wants to join"))
                                        .size(14.0)
                                        .strong()
                                        .color(t.text_primary),
                                );
                                ui.add_space(2.0);
                                ui.label(
                                    egui::RichText::new(format!("Peer ID: {short_id}..."))
                                        .size(11.0)
                                        .monospace()
                                        .color(t.text_secondary),
                                );
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let accept_btn = egui::Button::new(
                                        egui::RichText::new("Accept")
                                            .size(12.0)
                                            .strong()
                                            .color(t.on_accent_text),
                                    )
                                    .fill(t.accent_voice)
                                    .rounding(Rounding::same(6.0))
                                    .min_size(egui::Vec2::new(76.0, 28.0));
                                    if ui.add(accept_btn).clicked() {
                                        responses.push((req.request_id, KnockDecision::Accept));
                                    }

                                    let trust_btn = egui::Button::new(
                                        egui::RichText::new("Accept & Trust")
                                            .size(12.0)
                                            .strong()
                                            .color(t.accent_text),
                                    )
                                    .fill(t.accent_bg)
                                    .stroke(Stroke::new(1.0_f32, t.accent))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(egui::Vec2::new(112.0, 28.0));
                                    if ui.add(trust_btn).clicked() {
                                        responses.push((
                                            req.request_id,
                                            KnockDecision::AcceptAndTrust,
                                        ));
                                    }

                                    let reject_btn = egui::Button::new(
                                        egui::RichText::new("Reject")
                                            .size(12.0)
                                            .strong()
                                            .color(t.danger_pill_text),
                                    )
                                    .fill(t.danger_pill_bg)
                                    .stroke(Stroke::new(1.0_f32, t.danger_text))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(egui::Vec2::new(72.0, 28.0));
                                    if ui.add(reject_btn).clicked() {
                                        responses.push((req.request_id, KnockDecision::Reject));
                                    }
                                });
                            });
                        ui.add_space(8.0);
                    }
                });

            if !responses.is_empty() {
                for (request_id, decision) in responses {
                    self.pending_join_requests
                        .retain(|r| r.request_id != request_id);
                    self.send_cmd(UiCommand::RespondJoinRequest {
                        request_id,
                        decision,
                    });
                }
                ctx.request_repaint();
            }
        }

        // Kick Peer Confirmation Modal
        if let Some((kick_peer_id, kick_username)) = self.pending_kick.clone() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.pending_kick = None;
            } else {
                let t = active_theme();
                let mut open = true;
                let mut confirmed = false;
                let display_name = crate::ui::rtl::format_display_text(&kick_username);
                egui::Window::new("Confirm Kick")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .fixed_size(egui::Vec2::new(340.0, 130.0))
                    .frame(
                        egui::Frame::window(&ctx.style())
                            .fill(t.bg_sidebar)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(egui::Margin::symmetric(20.0, 16.0)),
                    )
                    .show(ctx, |ui| {
                        ui.label(
                            egui::RichText::new(format!("Kick {display_name}?"))
                                .size(15.0)
                                .strong()
                                .color(t.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "They will be disconnected immediately and banned from rejoining this room session.",
                            )
                            .size(12.5)
                            .color(t.text_secondary),
                        );
                        ui.add_space(14.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let confirm_btn = egui::Button::new(
                                egui::RichText::new("Confirm Kick")
                                    .size(13.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(t.danger_text)
                            .rounding(Rounding::same(6.0))
                            .min_size(egui::Vec2::new(112.0, 32.0));
                            if ui.add(confirm_btn).clicked() {
                                confirmed = true;
                            }

                            ui.add_space(6.0);

                            let cancel_btn = egui::Button::new(
                                egui::RichText::new("Cancel").size(13.0).color(t.text_primary),
                            )
                            .fill(t.bg_surface)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .rounding(Rounding::same(6.0))
                            .min_size(egui::Vec2::new(82.0, 32.0));
                            if ui.add(cancel_btn).clicked() {
                                self.pending_kick = None;
                            }
                        });
                    });

                if confirmed {
                    self.send_cmd(UiCommand::KickPeer {
                        peer_id: kick_peer_id,
                    });
                    self.pending_kick = None;
                } else if !open {
                    self.pending_kick = None;
                }
            }
        }

        if self.in_room_view && self.qr_modal_open {
            let allow_outside_close =
                self.qr_modal_opened_frame != Some(ctx.cumulative_pass_nr());
            let key_opt = self.active_room_key.as_ref().map(|z| z.as_str());
            if !crate::ui::header::render_ekip_qr_modal(
                ctx,
                &self.active_room_code,
                key_opt,
                &mut self.qr_modal_mode,
                allow_outside_close,
            ) {
                self.qr_modal_open = false;
                self.qr_modal_opened_frame = None;
                self.qr_modal_mode = crate::ui::header::QrModalMode::EkipIdOnly;
            }
        }

        let is_maximized =
            self.window_maximized || ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if self.in_room_view && !is_maximized {
            let t = active_theme();
            render_frameless_resize_handles(ctx);
            ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("ekip_room_frameless_border"),
            ))
            .rect_stroke(
                ctx.screen_rect().shrink(0.5),
                Rounding::ZERO,
                Stroke::new(1.0_f32, t.window_border),
            );
        }

        self.heartbeat.exit_update();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.force_quit.store(true, Ordering::SeqCst);
        self.shutdown_threads.store(true, Ordering::SeqCst);
        self.reset_room_state();
        self.connect_form.room_key.zeroize();
        self.active_room_code.zeroize();
        let _ = self.config.save();
        self.tray.take();
        self.send_cmd(UiCommand::Disconnect);
    }
}

fn flash_taskbar_if_unfocused(ctx: &egui::Context, deafened: bool) {
    crate::win32::flash_taskbar_if_unfocused(ctx, deafened);
}

fn clear_active_room_key_state(
    room_key_active: &mut bool,
    active_room_key: &mut Option<Zeroizing<String>>,
    key_copied_until: &mut Option<Instant>,
) {
    *room_key_active = false;
    if let Some(mut k) = active_room_key.take() {
        k.zeroize();
    }
    *key_copied_until = None;
}

fn zeroize_chat_entry(entry: &mut ChatEntry) {
    match entry {
        ChatEntry::System { text, .. } => text.zeroize(),
        ChatEntry::User {
            sender_node_id,
            sender_name,
            text,
            ..
        } => {
            sender_node_id.zeroize();
            sender_name.zeroize();
            text.zeroize();
        }
        ChatEntry::Attachment {
            sender_node_id,
            sender_name,
            caption,
            attachment,
            ..
        } => {
            sender_node_id.zeroize();
            sender_name.zeroize();
            attachment.file_name.zeroize();
            attachment.mime_type.zeroize();
            if let Some(c) = caption.as_mut() {
                c.zeroize();
            }
        }
    }
}

fn render_frameless_resize_handles(ctx: &egui::Context) {
    use egui::viewport::ResizeDirection;

    let r = ctx.screen_rect();
    let edge = 5.0_f32;
    let corner = 10.0_f32;
    let inner_w = (r.width() - corner * 2.0).max(20.0);
    let inner_h = (r.height() - corner * 2.0).max(20.0);

    let handles = [
        (
            "nw",
            egui::Rect::from_min_size(r.min, egui::Vec2::splat(corner)),
            ResizeDirection::NorthWest,
            egui::CursorIcon::ResizeNwSe,
        ),
        (
            "ne",
            egui::Rect::from_min_size(
                egui::pos2(r.right() - corner, r.top()),
                egui::Vec2::splat(corner),
            ),
            ResizeDirection::NorthEast,
            egui::CursorIcon::ResizeNeSw,
        ),
        (
            "sw",
            egui::Rect::from_min_size(
                egui::pos2(r.left(), r.bottom() - corner),
                egui::Vec2::splat(corner),
            ),
            ResizeDirection::SouthWest,
            egui::CursorIcon::ResizeNeSw,
        ),
        (
            "se",
            egui::Rect::from_min_size(
                egui::pos2(r.right() - corner, r.bottom() - corner),
                egui::Vec2::splat(corner),
            ),
            ResizeDirection::SouthEast,
            egui::CursorIcon::ResizeNwSe,
        ),
        (
            "n",
            egui::Rect::from_min_size(
                egui::pos2(r.left() + corner, r.top()),
                egui::vec2(inner_w, edge),
            ),
            ResizeDirection::North,
            egui::CursorIcon::ResizeVertical,
        ),
        (
            "s",
            egui::Rect::from_min_size(
                egui::pos2(r.left() + corner, r.bottom() - edge),
                egui::vec2(inner_w, edge),
            ),
            ResizeDirection::South,
            egui::CursorIcon::ResizeVertical,
        ),
        (
            "w",
            egui::Rect::from_min_size(
                egui::pos2(r.left(), r.top() + corner),
                egui::vec2(edge, inner_h),
            ),
            ResizeDirection::West,
            egui::CursorIcon::ResizeHorizontal,
        ),
        (
            "e",
            egui::Rect::from_min_size(
                egui::pos2(r.right() - edge, r.top() + corner),
                egui::vec2(edge, inner_h),
            ),
            ResizeDirection::East,
            egui::CursorIcon::ResizeHorizontal,
        ),
    ];

    for (salt, rect, dir, cursor) in handles {
        egui::Area::new(egui::Id::new(("ekip_resize_handle", salt)))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
                let resp = resp.on_hover_cursor(cursor);
                if resp.drag_started_by(egui::PointerButton::Primary)
                    || (resp.is_pointer_button_down_on()
                        && ctx.input(|i| i.pointer.primary_pressed()))
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                }
            });
    }
}

pub fn compute_centered_window_rect(
    work_area: egui::Rect,
    room_mode: bool,
) -> (egui::Vec2, egui::Vec2, egui::Pos2) {
    let wa_w = work_area.width().max(420.0);
    let wa_h = work_area.height().max(480.0);

    let (target_size, min_size) = if room_mode {
        let w = 1150.0_f32.min(wa_w * 0.92).max(760.0_f32.min(wa_w * 0.92));
        let h = 740.0_f32.min(wa_h * 0.90).max(500.0_f32.min(wa_h * 0.90));
        (
            egui::vec2(w.round(), h.round()),
            egui::vec2(760.0_f32.min(w), 500.0_f32.min(h)),
        )
    } else {
        let w = 420.0_f32.min(wa_w * 0.92);
        let h = 540.0_f32.min(wa_h * 0.90);
        (
            egui::vec2(w.round(), h.round()),
            egui::vec2(w.min(420.0), h.min(480.0)),
        )
    };

    let pos_x = work_area.left() + ((wa_w - target_size.x) * 0.5).max(0.0);
    let pos_y = work_area.top() + ((wa_h - target_size.y) * 0.5).max(0.0);
    (target_size, min_size, egui::pos2(pos_x.round(), pos_y.round()))
}

fn active_monitor_work_area_logical(ctx: &egui::Context) -> egui::Rect {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct WinRect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        #[repr(C)]
        struct MonitorInfo {
            cb_size: u32,
            rc_monitor: WinRect,
            rc_work: WinRect,
            dw_flags: u32,
        }
        extern "system" {
            fn MonitorFromWindow(hwnd: isize, dw_flags: u32) -> isize;
            fn GetMonitorInfoW(hmonitor: isize, lpmi: *mut MonitorInfo) -> i32;
            fn SystemParametersInfoW(
                ui_action: u32,
                ui_param: u32,
                pv_param: *mut WinRect,
                f_win_ini: u32,
            ) -> i32;
        }
        const MONITOR_DEFAULTTONEAREST: u32 = 2;
        const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
        const SPI_GETWORKAREA: u32 = 0x0030;

        let ppp = ctx.pixels_per_point().max(1.0);
        unsafe {
            let hmon = if let Some(hwnd) = crate::win32::capture_ekip_hwnd() {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(0, MONITOR_DEFAULTTOPRIMARY)
            };
            if hmon != 0 {
                let mut mi = MonitorInfo {
                    cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                    rc_monitor: WinRect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    },
                    rc_work: WinRect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    },
                    dw_flags: 0,
                };
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let r = mi.rc_work;
                    if r.right > r.left && r.bottom > r.top {
                        return egui::Rect::from_min_max(
                            egui::pos2(r.left as f32 / ppp, r.top as f32 / ppp),
                            egui::pos2(r.right as f32 / ppp, r.bottom as f32 / ppp),
                        );
                    }
                }
            }
            let mut wr = WinRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wr, 0) != 0
                && wr.right > wr.left
                && wr.bottom > wr.top
            {
                return egui::Rect::from_min_max(
                    egui::pos2(wr.left as f32 / ppp, wr.top as f32 / ppp),
                    egui::pos2(wr.right as f32 / ppp, wr.bottom as f32 / ppp),
                );
            }
        }
    }

    let fallback = ctx
        .input(|i| i.viewport().monitor_size)
        .unwrap_or(egui::vec2(1280.0, 720.0));
    egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(fallback.x, (fallback.y - 40.0).max(400.0)),
    )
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

    #[test]
    fn centered_window_rect_clamps_to_work_area_and_centers() {
        // Standard 1080p work area (taskbar 40px at bottom)
        let wa_1080 = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1040.0));
        let (sz_login, _, pos_login) = compute_centered_window_rect(wa_1080, false);
        assert_eq!(sz_login, egui::vec2(420.0, 540.0));
        assert_eq!(pos_login, egui::pos2(750.0, 250.0));

        let (sz_room, _, pos_room) = compute_centered_window_rect(wa_1080, true);
        assert_eq!(sz_room, egui::vec2(1150.0, 740.0));
        assert_eq!(pos_room, egui::pos2(385.0, 150.0));

        // 1080p @ 150% DPI (~1280x693 logical work area) -> height clamps to ~90% so bottom stays above taskbar
        let wa_150 = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 693.0));
        let (sz_dpi, _, pos_dpi) = compute_centered_window_rect(wa_150, true);
        assert!(sz_dpi.y <= 693.0 * 0.90 + 1.0);
        assert!(pos_dpi.y > 0.0 && pos_dpi.y + sz_dpi.y < wa_150.bottom());

        // Secondary monitor offset to the right
        let wa_mon2 = egui::Rect::from_min_size(egui::pos2(1920.0, 0.0), egui::vec2(1920.0, 1040.0));
        let (_, _, pos_mon2) = compute_centered_window_rect(wa_mon2, false);
        assert!(pos_mon2.x > 1920.0);
    }

    #[test]
    fn maximize_toggle_fits_work_area_and_restores_windowed_rect() {
        let wa = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1920.0, 1040.0));
        let orig = Some((egui::pos2(385.0, 150.0), egui::vec2(1150.0, 740.0)));

        // Maximize strictly fits work_area (never enters Fullscreen, keeping taskbar visible)
        let (max_state, saved, enter_cmds) = EkipApp::plan_maximize_toggle(false, orig, None, wa);
        assert!(max_state);
        assert_eq!(saved, orig);
        assert_eq!(
            enter_cmds,
            vec![
                egui::ViewportCommand::Maximized(false),
                egui::ViewportCommand::OuterPosition(wa.min),
                egui::ViewportCommand::InnerSize(wa.size()),
            ]
        );

        // Restore brings back previous windowed size & position cleanly
        let (restored_state, cleared_saved, exit_cmds) =
            EkipApp::plan_maximize_toggle(max_state, None, saved, wa);
        assert!(!restored_state);
        assert_eq!(cleared_saved, None);
        assert_eq!(
            exit_cmds,
            vec![
                egui::ViewportCommand::Maximized(false),
                egui::ViewportCommand::InnerSize(egui::vec2(1150.0, 740.0)),
                egui::ViewportCommand::OuterPosition(egui::pos2(385.0, 150.0)),
            ]
        );
    }

    #[test]
    fn active_room_key_is_cleared_on_disconnect_reset() {
        let key = ekip_core::protocol::auth::generate_room_key().unwrap();
        let mut room_key_active = true;
        let mut active_room_key = Some(key);
        let mut key_copied_until = Some(Instant::now() + std::time::Duration::from_secs(2));

        clear_active_room_key_state(
            &mut room_key_active,
            &mut active_room_key,
            &mut key_copied_until,
        );
        assert!(!room_key_active);
        assert!(active_room_key.is_none());
        assert!(key_copied_until.is_none());
    }

    #[test]
    fn startup_updater_controller_via_engine_handle_works_without_ambient_tokio_runtime() {
        // Guard against regressions where `Handle::current()` is called on the synchronous UI thread.
        assert!(tokio::runtime::Handle::try_current().is_err());

        let engine = EkipEngine::new(
            ekip_core::config::AudioConfig::default(),
            std::collections::HashMap::new(),
            false,
            Arc::new(ekip_core::InMemorySecretStore::new()),
            Arc::new(ekip_core::audio::NullAudioBackend::new()),
            Arc::new(|| {}),
        )
        .expect("EkipEngine must initialize cleanly outside a Tokio runtime");

        let ctx = egui::Context::default();
        let (_updater, _updater_rx) = UpdaterController::new(engine.runtime_handle(), ctx);

        engine.shutdown();
    }

    #[test]
    fn version_string_matches_release_tag() {
        assert_eq!(crate::ui::icons::APP_VERSION, concat!("v", env!("CARGO_PKG_VERSION")));
    }
}
