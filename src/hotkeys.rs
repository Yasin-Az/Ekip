use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, RwLock};
use std::time::Duration;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tokio::sync::mpsc;
use tracing::warn;

use crate::config::{AppConfig, VoiceMode};
use crate::net::events::UiCommand;
use crate::secrets;
use crate::ui::{AppHooks, HotkeyTrigger};

#[derive(Debug, Clone)]
struct PttMonitorState {
    mode: VoiceMode,
    ptt_key: String,
}

pub struct DesktopHooks {
    manager: Option<GlobalHotKeyManager>,
    mute_hotkey: Option<HotKey>,
    deafen_hotkey: Option<HotKey>,
    rx: std_mpsc::Receiver<GlobalHotKeyEvent>,
    ptt_state: Arc<RwLock<PttMonitorState>>,
}

impl DesktopHooks {
    pub fn new(
        config: &AppConfig,
        egui_ctx: egui::Context,
        ui_tx: mpsc::Sender<UiCommand>,
        shutdown: Arc<AtomicBool>,
    ) -> (Self, Option<String>) {
        let (tx, rx) = std_mpsc::channel::<GlobalHotKeyEvent>();
        let ctx_hk = egui_ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |ev| {
            let _ = tx.send(ev);
            ctx_hk.request_repaint();
        }));

        let ptt_state = Arc::new(RwLock::new(PttMonitorState {
            mode: config.audio.voice_mode,
            ptt_key: config.audio.ptt_key.clone(),
        }));
        spawn_ptt_poll_thread(ptt_state.clone(), ui_tx, egui_ctx, shutdown);

        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(err) => {
                warn!("GlobalHotKeyManager init failed: {}", err);
                return (
                    Self {
                        manager: None,
                        mute_hotkey: None,
                        deafen_hotkey: None,
                        rx,
                        ptt_state,
                    },
                    Some("Global hotkeys unavailable on this system.".into()),
                );
            }
        };

        let mut hooks = Self {
            manager,
            mute_hotkey: None,
            deafen_hotkey: None,
            rx,
            ptt_state,
        };
        let warn = hooks.register_from_config(config);
        (hooks, warn)
    }

    fn register_from_config(&mut self, config: &AppConfig) -> Option<String> {
        let Some(mgr) = &self.manager else {
            return Some("Global hotkeys unavailable.".into());
        };

        if let Some(old) = self.mute_hotkey.take() {
            let _ = mgr.unregister(old);
        }
        if let Some(old) = self.deafen_hotkey.take() {
            let _ = mgr.unregister(old);
        }

        let mut warnings = Vec::new();

        let mute_str = config.hotkeys.toggle_mute.trim();
        if !mute_str.is_empty() {
            match HotKey::from_str(mute_str) {
                Ok(hk) => {
                    if let Err(err) = mgr.register(hk) {
                        warnings.push(format!("Mute hotkey '{mute_str}' conflict: {err}"));
                    } else {
                        self.mute_hotkey = Some(hk);
                    }
                }
                Err(err) => {
                    warnings.push(format!("Invalid mute hotkey '{mute_str}': {err}"));
                }
            }
        }

        let deafen_str = config.hotkeys.toggle_deafen.trim();
        if !deafen_str.is_empty() {
            match HotKey::from_str(deafen_str) {
                Ok(hk) => {
                    if let Err(err) = mgr.register(hk) {
                        warnings.push(format!("Deafen hotkey '{deafen_str}' conflict: {err}"));
                    } else {
                        self.deafen_hotkey = Some(hk);
                    }
                }
                Err(err) => {
                    warnings.push(format!("Invalid deafen hotkey '{deafen_str}': {err}"));
                }
            }
        }

        if warnings.is_empty() {
            None
        } else {
            Some(warnings.join(" | "))
        }
    }
}

impl AppHooks for DesktopHooks {
    fn on_remembered_password(&mut self, remember: bool, password: &str) {
        if remember {
            let _ = secrets::save_remembered_password(password);
        } else {
            secrets::clear_remembered_password();
        }
    }

    fn on_hotkeys_updated(&mut self, config: &AppConfig) -> Option<String> {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.mode = config.audio.voice_mode;
            guard.ptt_key = config.audio.ptt_key.clone();
        }
        self.register_from_config(config)
    }

    fn on_ptt_config_updated(&mut self, mode: VoiceMode, ptt_key: &str) {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.mode = mode;
            guard.ptt_key = ptt_key.to_string();
        }
    }

    fn poll_hotkey_events(&mut self) -> Vec<HotkeyTrigger> {
        let mut triggers = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            if ev.state() == HotKeyState::Pressed {
                if self.mute_hotkey.is_some_and(|h| h.id() == ev.id()) {
                    triggers.push(HotkeyTrigger::ToggleMute);
                } else if self.deafen_hotkey.is_some_and(|h| h.id() == ev.id()) {
                    triggers.push(HotkeyTrigger::ToggleDeafen);
                }
            }
        }
        triggers
    }

    fn is_ptt_key_down(&self, ptt_key: &str) -> bool {
        is_windows_vk_down(ptt_key)
    }

    fn poll_ptt_bind_capture(&mut self) -> Option<Option<String>> {
        poll_any_key_for_bind()
    }
}

fn spawn_ptt_poll_thread(
    state: Arc<RwLock<PttMonitorState>>,
    ui_tx: mpsc::Sender<UiCommand>,
    egui_ctx: egui::Context,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("ekip-ptt-poll".into())
        .spawn(move || {
            let mut last_active = false;
            loop {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                let (mode, key) = {
                    let guard = state.read().unwrap();
                    (guard.mode, guard.ptt_key.clone())
                };

                if mode == VoiceMode::PushToTalk {
                    let active = is_windows_vk_down(&key);
                    if active != last_active {
                        last_active = active;
                        let _ = ui_tx.try_send(UiCommand::SetPushToTalkActive { active });
                        egui_ctx.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(15));
                } else {
                    if last_active {
                        last_active = false;
                        let _ = ui_tx.try_send(UiCommand::SetPushToTalkActive { active: false });
                        egui_ctx.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }
            }
        })
        .expect("spawn ptt monitor thread");
}

#[cfg(windows)]
fn key_name_to_vk(ptt_key: &str) -> i32 {
    let norm = ptt_key.trim().to_ascii_lowercase();
    match norm.as_str() {
        "mouse4" | "xbutton1" => 0x05,
        "mouse5" | "xbutton2" => 0x06,
        "left alt" | "lalt" | "alt" => 0xA4,
        "right alt" | "ralt" => 0xA5,
        "left ctrl" | "lctrl" | "ctrl" => 0xA2,
        "right ctrl" | "rctrl" => 0xA3,
        "left shift" | "lshift" | "shift" => 0xA0,
        "right shift" | "rshift" => 0xA1,
        "capslock" | "caps lock" => 0x14,
        "backtick" | "grave" | "`" => 0xC0,
        "space" => 0x20,
        "tab" => 0x09,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_lowercase() {
                (b - b'a' + b'A') as i32
            } else if b.is_ascii_digit() {
                b as i32
            } else {
                0x56
            }
        }
        _ => 0x56,
    }
}

#[cfg(windows)]
fn is_vk_down(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

pub fn is_windows_vk_down(ptt_key: &str) -> bool {
    #[cfg(windows)]
    {
        is_vk_down(key_name_to_vk(ptt_key))
    }
    #[cfg(not(windows))]
    {
        let _ = ptt_key;
        false
    }
}

/// Polls Windows keys & side mouse buttons for interactive PTT keybind recording.
/// Returns `Some(None)` if Escape was pressed to cancel, `Some(Some(label))` if bound, or `None`.
pub fn poll_any_key_for_bind() -> Option<Option<String>> {
    #[cfg(windows)]
    {
        if is_vk_down(0x1B) {
            return Some(None);
        }
        const CANDIDATES: &[(i32, &str)] = &[
            (0x05, "Mouse4"),
            (0x06, "Mouse5"),
            (0xA4, "Left Alt"),
            (0xA5, "Right Alt"),
            (0xA2, "Left Ctrl"),
            (0xA3, "Right Ctrl"),
            (0xA0, "Left Shift"),
            (0xA1, "Right Shift"),
            (0x14, "CapsLock"),
            (0xC0, "Backtick"),
            (0x20, "Space"),
            (0x09, "Tab"),
            (0x2D, "Insert"),
            (0x2E, "Delete"),
            (0x24, "Home"),
            (0x23, "End"),
            (0x21, "PageUp"),
            (0x22, "PageDown"),
            (0x70, "F1"),
            (0x71, "F2"),
            (0x72, "F3"),
            (0x73, "F4"),
            (0x74, "F5"),
            (0x75, "F6"),
            (0x76, "F7"),
            (0x77, "F8"),
            (0x78, "F9"),
            (0x79, "F10"),
            (0x7A, "F11"),
            (0x7B, "F12"),
        ];
        for &(vk, name) in CANDIDATES {
            if is_vk_down(vk) {
                return Some(Some(name.to_string()));
            }
        }
        for c in b'A'..=b'Z' {
            if is_vk_down(c as i32) {
                return Some(Some((c as char).to_string()));
            }
        }
        for c in b'0'..=b'9' {
            if is_vk_down(c as i32) {
                return Some(Some((c as char).to_string()));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}
