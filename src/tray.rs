use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc as tokio_mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config::AppConfig;
use crate::net::events::{CueKind, UiCommand};
use crate::ui::LocalAudioState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ToggleMute,
    ToggleDeafen,
    QuitApp,
}

#[derive(Debug, Clone)]
pub struct TraySharedState {
    pub config: AppConfig,
    pub audio_state: LocalAudioState,
    pub dirty_from_tray: bool,
    pub drop_tray_requested: bool,
}

pub struct TrayController {
    _tray_icon: TrayIcon,
    mute_item: CheckMenuItem,
    deafen_item: CheckMenuItem,
    shared: Arc<Mutex<TraySharedState>>,
    last_muted: bool,
    last_deafened: bool,
}

impl TrayController {
    pub fn new(
        ctx: egui::Context,
        initial_config: AppConfig,
        initial_audio: LocalAudioState,
        ui_tx: tokio_mpsc::Sender<UiCommand>,
        force_quit: Arc<AtomicBool>,
        shutdown_threads: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let show_item = MenuItem::new("Show Ekip", true, None);
        let mute_item = CheckMenuItem::new("Toggle Mute", true, initial_audio.muted, None);
        let deafen_item = CheckMenuItem::new("Toggle Deafen", true, initial_audio.deafened, None);
        let quit_item = MenuItem::new("Quit Ekip", true, None);

        let show_id: MenuId = show_item.id().clone();
        let mute_id: MenuId = mute_item.id().clone();
        let deafen_id: MenuId = deafen_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();

        let menu = Menu::new();
        menu.append(&show_item).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&mute_item).map_err(|e| e.to_string())?;
        menu.append(&deafen_item).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&quit_item).map_err(|e| e.to_string())?;

        let icon = build_tray_icon()?;
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Ekip — Private Voice & Text Chat")
            .with_icon(icon)
            .build()
            .map_err(|e| e.to_string())?;

        let shared = Arc::new(Mutex::new(TraySharedState {
            config: initial_config,
            audio_state: initial_audio,
            dirty_from_tray: false,
            drop_tray_requested: false,
        }));

        let (tx, rx) = mpsc::channel::<TrayAction>();

        let tx_tray = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let should_show = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if should_show {
                let _ = tx_tray.send(TrayAction::ShowWindow);
            }
        }));

        let tx_menu = tx;
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = if event.id == show_id {
                Some(TrayAction::ShowWindow)
            } else if event.id == mute_id {
                Some(TrayAction::ToggleMute)
            } else if event.id == deafen_id {
                Some(TrayAction::ToggleDeafen)
            } else if event.id == quit_id {
                Some(TrayAction::QuitApp)
            } else {
                None
            };
            if let Some(act) = action {
                let _ = tx_menu.send(act);
            }
        })));

        spawn_tray_event_thread(rx, ctx, ui_tx, force_quit, shutdown_threads, shared.clone());

        Ok(Self {
            _tray_icon: tray_icon,
            mute_item,
            deafen_item,
            shared,
            last_muted: initial_audio.muted,
            last_deafened: initial_audio.deafened,
        })
    }

    pub fn update_config_snapshot(&self, cfg: &AppConfig) {
        if let Ok(mut g) = self.shared.lock() {
            g.config = cfg.clone();
        }
    }

    /// Synchronizes Mute/Deafen state both ways between `EkipApp` and background tray handler.
    pub fn sync_state(
        &mut self,
        audio_state: &mut LocalAudioState,
        sync_peers: &mut bool,
    ) -> bool {
        let mut drop_tray = false;
        if let Ok(mut g) = self.shared.lock() {
            if g.dirty_from_tray {
                *audio_state = g.audio_state;
                g.dirty_from_tray = false;
                *sync_peers = true;
            } else {
                g.audio_state = *audio_state;
            }
            drop_tray = g.drop_tray_requested;
        }

        if audio_state.muted != self.last_muted {
            self.mute_item.set_checked(audio_state.muted);
            self.last_muted = audio_state.muted;
        }
        if audio_state.deafened != self.last_deafened {
            self.deafen_item.set_checked(audio_state.deafened);
            self.last_deafened = audio_state.deafened;
        }

        drop_tray
    }
}

/// Dedicated background listener that processes tray & menu events even while the window is hidden.
fn spawn_tray_event_thread(
    rx: mpsc::Receiver<TrayAction>,
    ctx: egui::Context,
    ui_tx: tokio_mpsc::Sender<UiCommand>,
    force_quit: Arc<AtomicBool>,
    shutdown_threads: Arc<AtomicBool>,
    shared: Arc<Mutex<TraySharedState>>,
) {
    std::thread::Builder::new()
        .name("ekip-tray-events".into())
        .spawn(move || {
            while let Ok(action) = rx.recv() {
                match action {
                    TrayAction::ShowWindow => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        ctx.request_repaint();
                    }
                    TrayAction::ToggleMute | TrayAction::ToggleDeafen => {
                        let maybe_cmd: Option<(bool, bool, CueKind, bool)> = {
                            shared.lock().ok().map(|mut g| {
                                let cue = if action == TrayAction::ToggleMute {
                                    g.audio_state.toggle_mute()
                                } else {
                                    g.audio_state.toggle_deafen()
                                };
                                g.dirty_from_tray = true;
                                (
                                    g.audio_state.muted,
                                    g.audio_state.deafened,
                                    cue,
                                    g.config.audio.sound_cues_enabled,
                                )
                            })
                        };
                        if let Some((muted, deafened, cue, play_cue)) = maybe_cmd {
                            let _ = ui_tx.try_send(UiCommand::UpdateLocalMuteState { muted, deafened });
                            if play_cue {
                                let _ = ui_tx.try_send(UiCommand::PlayCue(cue));
                            }
                            ctx.request_repaint();
                        }
                    }
                    TrayAction::QuitApp => {
                        force_quit.store(true, Ordering::SeqCst);
                        shutdown_threads.store(true, Ordering::SeqCst);

                        // Save config snapshot and mark tray for immediate drop on the UI thread.
                        if let Ok(mut g) = shared.lock() {
                            g.drop_tray_requested = true;
                            let _ = g.config.save();
                        }

                        // Disconnect active room / iroh endpoint cleanly with a short bounded grace period.
                        let _ = ui_tx.try_send(UiCommand::SetMicTest { enabled: false });
                        let _ = ui_tx.try_send(UiCommand::Disconnect);
                        std::thread::sleep(Duration::from_millis(250));

                        // Wake the Windows/eframe event loop if hidden so `on_exit` drops TrayIcon cleanly.
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ctx.request_repaint();

                        // Watchdog fallback guarantees process exit even if event loop stalls while hidden.
                        std::thread::spawn(|| {
                            std::thread::sleep(Duration::from_millis(500));
                            std::process::exit(0);
                        });
                        break;
                    }
                }
            }
        })
        .expect("spawn tray listener thread");
}

/// Resizes the embedded 256x256 `assets/icon.png` cleanly to a 32x32 RGBA Windows tray icon.
pub fn build_tray_icon() -> Result<Icon, String> {
    let img = image::load_from_memory(crate::ui::icons::EMBEDDED_ICON_PNG)
        .map_err(|e| format!("decode embedded icon.png: {e}"))?;
    let resized = image::imageops::resize(
        &img.to_rgba8(),
        32,
        32,
        image::imageops::FilterType::Lanczos3,
    );
    Icon::from_rgba(resized.into_raw(), 32, 32).map_err(|e| e.to_string())
}
