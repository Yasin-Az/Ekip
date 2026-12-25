use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};

use eframe::egui;
use tokio::sync::mpsc as tokio_mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config_store::AppConfig;
use ekip_core::net::events::UiCommand;
use crate::ui::LocalAudioState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ToggleMute,
    ToggleDeafen,
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualState {
    Normal,
    Muted,
    Deafened,
}

impl TrayVisualState {
    fn from_audio(audio: LocalAudioState) -> Self {
        if audio.deafened {
            Self::Deafened
        } else if audio.muted {
            Self::Muted
        } else {
            Self::Normal
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Normal => concat!("Ekip v", env!("CARGO_PKG_VERSION"), " — Connected / Ready"),
            Self::Muted => concat!("Ekip v", env!("CARGO_PKG_VERSION"), " — Muted"),
            Self::Deafened => concat!("Ekip v", env!("CARGO_PKG_VERSION"), " — Deafened"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TrayThreadCmd {
    SyncAudio(LocalAudioState),
    UpdateConfig(AppConfig),
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayUiEvent {
    SetAudioState(LocalAudioState),
}

/// Lock-free handle to the dedicated background Win32 tray thread (`ekip-tray-win32`).
/// UI thread communicates exclusively via non-blocking channels (`try_send` / `try_recv`).
pub struct TrayController {
    cmd_tx: mpsc::SyncSender<TrayThreadCmd>,
    ui_ev_rx: mpsc::Receiver<TrayUiEvent>,
    tray_thread_id: Arc<AtomicU32>,
    last_visual: TrayVisualState,
    last_sent_audio: LocalAudioState,
}

#[cfg(windows)]
const WM_APP_WAKE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;
#[cfg(windows)]
const WM_APP_SHUTDOWN: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 3;

impl TrayController {
    pub fn new(
        ctx: egui::Context,
        initial_config: AppConfig,
        initial_audio: LocalAudioState,
        ui_tx: tokio_mpsc::Sender<UiCommand>,
        force_quit: Arc<AtomicBool>,
        shutdown_threads: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let tray_thread_id = Arc::new(AtomicU32::new(0));
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<TrayThreadCmd>(64);
        let (ui_ev_tx, ui_ev_rx) = mpsc::sync_channel::<TrayUiEvent>(32);
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();

        let tid_bg = tray_thread_id.clone();

        std::thread::Builder::new()
            .name("ekip-tray-win32".into())
            .spawn(move || {
                run_tray_thread(
                    ctx,
                    initial_config,
                    initial_audio,
                    ui_tx,
                    force_quit,
                    shutdown_threads,
                    cmd_rx,
                    ui_ev_tx,
                    tid_bg,
                    init_tx,
                );
            })
            .map_err(|e| format!("spawn tray thread: {e}"))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                cmd_tx,
                ui_ev_rx,
                tray_thread_id,
                last_visual: TrayVisualState::from_audio(initial_audio),
                last_sent_audio: initial_audio,
            }),
            Ok(Err(err)) => Err(err),
            Err(err) => Err(format!("tray init channel closed: {err}")),
        }
    }

    pub fn update_config_snapshot(&self, cfg: &AppConfig) {
        let _ = self.cmd_tx.try_send(TrayThreadCmd::UpdateConfig(cfg.clone()));
        wake_win32_thread(self.tray_thread_id.load(Ordering::Acquire));
    }

    pub fn set_mute_deafen_now(&mut self, audio_state: LocalAudioState) {
        self.last_sent_audio = audio_state;
        self.last_visual = TrayVisualState::from_audio(audio_state);
        let _ = self.cmd_tx.try_send(TrayThreadCmd::SyncAudio(audio_state));
        wake_win32_thread(self.tray_thread_id.load(Ordering::Acquire));
    }

    /// Lock-free synchronization between `EkipApp` and the background tray thread.
    pub fn sync_state(&mut self, audio_state: &mut LocalAudioState, sync_peers: &mut bool) {
        while let Ok(ev) = self.ui_ev_rx.try_recv() {
            match ev {
                TrayUiEvent::SetAudioState(new_st) => {
                    *audio_state = new_st;
                    self.last_sent_audio = new_st;
                    self.last_visual = TrayVisualState::from_audio(new_st);
                    *sync_peers = true;
                }
            }
        }

        let visual = TrayVisualState::from_audio(*audio_state);
        if *audio_state != self.last_sent_audio || visual != self.last_visual {
            self.last_sent_audio = *audio_state;
            self.last_visual = visual;
            let _ = self.cmd_tx.try_send(TrayThreadCmd::SyncAudio(*audio_state));
            wake_win32_thread(self.tray_thread_id.load(Ordering::Acquire));
        }
    }

    pub fn shutdown_and_remove(&self) {
        let _ = self.cmd_tx.try_send(TrayThreadCmd::Shutdown);
        self.post_tray_msg(WM_APP_SHUTDOWN);
    }

    fn post_tray_msg(&self, msg: u32) {
        #[cfg(windows)]
        {
            let tid = self.tray_thread_id.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(tid, msg, 0, 0);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = msg;
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        self.shutdown_and_remove();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_tray_thread(
    ctx: egui::Context,
    mut current_config: AppConfig,
    mut current_audio: LocalAudioState,
    ui_tx: tokio_mpsc::Sender<UiCommand>,
    force_quit: Arc<AtomicBool>,
    shutdown_threads: Arc<AtomicBool>,
    cmd_rx: mpsc::Receiver<TrayThreadCmd>,
    ui_ev_tx: mpsc::SyncSender<TrayUiEvent>,
    tray_thread_id: Arc<AtomicU32>,
    init_tx: mpsc::Sender<Result<(), String>>,
) {
    let mut cached_hwnd: isize = 0;
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE};

        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Create the thread Win32 message queue before publishing thread_id.
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
        }
        let tid = unsafe { GetCurrentThreadId() };
        tray_thread_id.store(tid, Ordering::Release);
    }

    let icons = match TrayIcons::build_all() {
        Ok(i) => i,
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    let show_item = MenuItem::new("Show App", true, None);
    let mute_item = CheckMenuItem::new("Toggle Mute", true, current_audio.muted, None);
    let deafen_item = CheckMenuItem::new("Toggle Deafen", true, current_audio.deafened, None);
    let quit_item = MenuItem::new("Exit", true, None);

    let show_id: MenuId = show_item.id().clone();
    let mute_id: MenuId = mute_item.id().clone();
    let deafen_id: MenuId = deafen_item.id().clone();
    let quit_id: MenuId = quit_item.id().clone();

    let menu = Menu::new();
    for append_res in [
        menu.append(&show_item),
        menu.append(&PredefinedMenuItem::separator()),
        menu.append(&mute_item),
        menu.append(&deafen_item),
        menu.append(&PredefinedMenuItem::separator()),
        menu.append(&quit_item),
    ] {
        if let Err(e) = append_res {
            let _ = init_tx.send(Err(e.to_string()));
            return;
        }
    }

    let init_visual = TrayVisualState::from_audio(current_audio);
    let tray_icon = match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(init_visual.tooltip())
        .with_icon(icons.for_state(init_visual))
        .build()
    {
        Ok(t) => t,
        Err(e) => {
            let _ = init_tx.send(Err(e.to_string()));
            return;
        }
    };

    let (tx, rx) = mpsc::channel::<TrayAction>();

    let tx_tray = tx.clone();
    let tid_tray = tray_thread_id.load(Ordering::Acquire);
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let should_show = matches!(
            event,
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } | TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        );
        if should_show {
            let _ = tx_tray.send(TrayAction::ShowWindow);
            wake_win32_thread(tid_tray);
        }
    }));

    let tx_menu = tx;
    let tid_menu = tray_thread_id.load(Ordering::Acquire);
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
            wake_win32_thread(tid_menu);
        }
    })));

    let _ = init_tx.send(Ok(()));

    let mut last_applied_visual = init_visual;
    let mut last_muted = current_audio.muted;
    let mut last_deafened = current_audio.deafened;

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, TranslateMessage, MSG,
        };

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }

            if msg.message == WM_APP_SHUTDOWN {
                break;
            }

            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let mut exit_requested = false;
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    TrayThreadCmd::SyncAudio(st) => {
                        current_audio = st;
                        apply_tray_visuals(
                            &tray_icon,
                            &icons,
                            &mute_item,
                            &deafen_item,
                            current_audio,
                            &mut last_applied_visual,
                            &mut last_muted,
                            &mut last_deafened,
                        );
                    }
                    TrayThreadCmd::UpdateConfig(cfg) => {
                        current_config = cfg;
                    }
                    TrayThreadCmd::Shutdown => {
                        exit_requested = true;
                        break;
                    }
                }
            }
            if exit_requested {
                break;
            }

            while let Ok(action) = rx.try_recv() {
                match action {
                    TrayAction::ShowWindow => {
                        restore_and_focus_window(&mut cached_hwnd, &ctx);
                    }
                    TrayAction::ToggleMute | TrayAction::ToggleDeafen => {
                        let cue = if action == TrayAction::ToggleMute {
                            current_audio.toggle_mute()
                        } else {
                            current_audio.toggle_deafen()
                        };
                        let _ = ui_ev_tx.try_send(TrayUiEvent::SetAudioState(current_audio));
                        let _ = ui_tx.try_send(UiCommand::UpdateLocalMuteState {
                            muted: current_audio.muted,
                            deafened: current_audio.deafened,
                        });
                        if current_config.audio.sound_cues_enabled {
                            let _ = ui_tx.try_send(UiCommand::PlayCue(cue));
                        }
                        apply_tray_visuals(
                            &tray_icon,
                            &icons,
                            &mute_item,
                            &deafen_item,
                            current_audio,
                            &mut last_applied_visual,
                            &mut last_muted,
                            &mut last_deafened,
                        );
                        ctx.request_repaint();
                    }
                    TrayAction::QuitApp => {
                        force_quit.store(true, Ordering::SeqCst);
                        shutdown_threads.store(true, Ordering::SeqCst);
                        // Do NOT save tray's potentially stale config snapshot; EkipApp owns config.toml.
                        let _ = ui_tx.try_send(UiCommand::SetMicTest { enabled: false });
                        let _ = ui_tx.try_send(UiCommand::Disconnect);
                        drop(tray_icon);
                        // Brief grace window so HostMigrating / Disconnect can flush over QUIC.
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        std::process::exit(0);
                    }
                }
            }
        }
        drop(tray_icon);
    }

    #[cfg(not(windows))]
    {
        let _ = (&cmd_rx, &ui_ev_tx, &current_config, &mut current_audio);
        while let Ok(action) = rx.recv() {
            match action {
                TrayAction::ShowWindow => restore_and_focus_window(&mut cached_hwnd, &ctx),
                TrayAction::QuitApp => {
                    force_quit.store(true, Ordering::SeqCst);
                    shutdown_threads.store(true, Ordering::SeqCst);
                    let _ = ui_tx.try_send(UiCommand::SetMicTest { enabled: false });
                    let _ = ui_tx.try_send(UiCommand::Disconnect);
                    drop(tray_icon);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    std::process::exit(0);
                }
                _ => {}
            }
        }
    }
}

fn wake_win32_thread(tid: u32) {
    #[cfg(windows)]
    if tid != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                tid,
                WM_APP_WAKE,
                0,
                0,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = tid;
}

fn restore_and_focus_window(cached_hwnd: &mut isize, ctx: &egui::Context) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsWindow, SetForegroundWindow, ShowWindowAsync, SW_RESTORE, SW_SHOW,
        };

        if *cached_hwnd == 0 || unsafe { IsWindow(*cached_hwnd as HWND) } == 0 {
            *cached_hwnd = capture_ekip_hwnd().unwrap_or(0);
        }
        if *cached_hwnd != 0 {
            let hwnd = *cached_hwnd as HWND;
            unsafe {
                ShowWindowAsync(hwnd, SW_SHOW);
                ShowWindowAsync(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = cached_hwnd;

    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

pub fn capture_ekip_hwnd() -> Option<isize> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
        let title: Vec<u16> = "Ekip — Private Voice & Text Chat\0".encode_utf16().collect();
        let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if !hwnd.is_null() {
            return Some(hwnd as isize);
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_tray_visuals(
    tray_icon: &TrayIcon,
    icons: &TrayIcons,
    mute_item: &CheckMenuItem,
    deafen_item: &CheckMenuItem,
    audio: LocalAudioState,
    last_visual: &mut TrayVisualState,
    last_muted: &mut bool,
    last_deafened: &mut bool,
) {
    if audio.muted != *last_muted {
        mute_item.set_checked(audio.muted);
        *last_muted = audio.muted;
    }
    if audio.deafened != *last_deafened {
        deafen_item.set_checked(audio.deafened);
        *last_deafened = audio.deafened;
    }
    let visual = TrayVisualState::from_audio(audio);
    if visual != *last_visual {
        *last_visual = visual;
        let _ = tray_icon.set_icon(Some(icons.for_state(visual)));
        let _ = tray_icon.set_tooltip(Some(visual.tooltip()));
    }
}

struct TrayIcons {
    normal: Icon,
    muted: Icon,
    deafened: Icon,
}

impl TrayIcons {
    fn build_all() -> Result<Self, String> {
        let (norm_rgba, mut muted_rgba, mut deaf_rgba) = build_tray_rgba_variants()?;
        let normal = Icon::from_rgba(norm_rgba, 32, 32).map_err(|e| e.to_string())?;
        let muted = Icon::from_rgba(std::mem::take(&mut muted_rgba), 32, 32)
            .map_err(|e| e.to_string())?;
        let deafened = Icon::from_rgba(std::mem::take(&mut deaf_rgba), 32, 32)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            normal,
            muted,
            deafened,
        })
    }

    fn for_state(&self, state: TrayVisualState) -> Icon {
        match state {
            TrayVisualState::Normal => self.normal.clone(),
            TrayVisualState::Muted => self.muted.clone(),
            TrayVisualState::Deafened => self.deafened.clone(),
        }
    }
}

/// Generates 3 distinct 32x32 RGBA tray icon buffers from the embedded `assets/icon.png`:
/// Normal, Muted (red status badge/tint), and Deafened (amber status badge/tint).
pub fn build_tray_rgba_variants() -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), String> {
    let img = image::load_from_memory(crate::ui::icons::EMBEDDED_ICON_PNG)
        .map_err(|e| format!("decode embedded icon.png: {e}"))?;
    let resized = image::imageops::resize(
        &img.to_rgba8(),
        32,
        32,
        image::imageops::FilterType::Lanczos3,
    );
    let normal = resized.into_raw();
    let muted = apply_badge_variant(&normal, [0xEF, 0x44, 0x44], false);
    let deafened = apply_badge_variant(&normal, [0xF5, 0x9E, 0x0B], true);
    Ok((normal, muted, deafened))
}

fn apply_badge_variant(base: &[u8], badge_rgb: [u8; 3], slash_dot: bool) -> Vec<u8> {
    const W: usize = 32;
    const H: usize = 32;
    let mut out = base.to_vec();

    // Subtle colored corner/edge tint so state stays legible even at 16x16 DPI scaling
    for y in 0..H {
        for x in 0..W {
            let idx = (y * W + x) * 4;
            let a = out[idx + 3];
            if a > 40 && (x <= 2 || x >= W - 3 || y <= 2 || y >= H - 3) {
                out[idx] = ((out[idx] as u16 + badge_rgb[0] as u16) / 2) as u8;
                out[idx + 1] = ((out[idx + 1] as u16 + badge_rgb[1] as u16) / 2) as u8;
                out[idx + 2] = ((out[idx + 2] as u16 + badge_rgb[2] as u16) / 2) as u8;
            }
        }
    }

    // Crisp bottom-right status badge (cx=24.0, cy=24.0, outer cutout r=7.5, fill r=5.8)
    let cx = 24.0_f32;
    let cy = 24.0_f32;
    for y in 14..H {
        for x in 14..W {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            let idx = (y * W + x) * 4;
            if d <= 5.6 {
                out[idx] = badge_rgb[0];
                out[idx + 1] = badge_rgb[1];
                out[idx + 2] = badge_rgb[2];
                out[idx + 3] = 0xFF;
                // Crisp inner glyph: white horizontal bar for Muted, dark diagonal bar for Deafened
                let in_glyph = if slash_dot {
                    (dx - dy).abs() <= 1.15 && dx.abs() <= 3.0
                } else {
                    dy.abs() <= 1.0 && dx.abs() <= 3.0
                };
                if in_glyph {
                    out[idx] = 0xFF;
                    out[idx + 1] = 0xFF;
                    out[idx + 2] = 0xFF;
                }
            } else if d <= 7.4 {
                out[idx] = 0x0F;
                out[idx + 1] = 0x12;
                out[idx + 2] = 0x18;
                out[idx + 3] = 0xFF;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_three_distinct_tray_icon_variants() {
        let (norm, muted, deaf) = build_tray_rgba_variants().unwrap();
        assert_eq!(norm.len(), 32 * 32 * 4);
        assert_eq!(muted.len(), 32 * 32 * 4);
        assert_eq!(deaf.len(), 32 * 32 * 4);
        assert_ne!(norm, muted);
        assert_ne!(norm, deaf);
        assert_ne!(muted, deaf);
    }
}
