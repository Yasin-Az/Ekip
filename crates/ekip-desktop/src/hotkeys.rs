use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, RwLock};
use std::time::Duration;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tokio::sync::mpsc;
use tracing::warn;

use crate::config_store::{AppConfig, VoiceMode};
use ekip_core::net::events::UiCommand;
use crate::secrets_win as secrets;
use crate::ui::{AppHooks, HotkeyTrigger};

#[derive(Debug, Clone, Copy)]
struct PttMonitorState {
    mode: VoiceMode,
    ptt_vks: &'static [i32],
    whisper_vks: &'static [i32],
    has_whisper_target: bool,
}

pub struct DesktopHooks {
    manager: Option<GlobalHotKeyManager>,
    mute_hotkeys: Vec<HotKey>,
    deafen_hotkeys: Vec<HotKey>,
    rx: std_mpsc::Receiver<GlobalHotKeyEvent>,
    ptt_state: Arc<RwLock<PttMonitorState>>,
    ptt_gen: Arc<AtomicU64>,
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
            ptt_vks: key_name_to_vks(&config.audio.ptt_key),
            whisper_vks: key_name_to_vks(&config.audio.whisper_key),
            has_whisper_target: false,
        }));
        let ptt_gen = Arc::new(AtomicU64::new(1));
        spawn_ptt_poll_thread(ptt_state.clone(), ptt_gen.clone(), ui_tx, egui_ctx, shutdown);

        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(err) => {
                warn!("GlobalHotKeyManager init failed: {}", err);
                return (
                    Self {
                        manager: None,
                        mute_hotkeys: Vec::new(),
                        deafen_hotkeys: Vec::new(),
                        rx,
                        ptt_state,
                        ptt_gen,
                    },
                    Some("Global hotkeys unavailable on this system.".into()),
                );
            }
        };

        let mut hooks = Self {
            manager,
            mute_hotkeys: Vec::new(),
            deafen_hotkeys: Vec::new(),
            rx,
            ptt_state,
            ptt_gen,
        };
        let warn = hooks.register_from_config(config);
        (hooks, warn)
    }

    fn unregister_all(&mut self) {
        let Some(mgr) = &self.manager else {
            return;
        };
        for hk in self.mute_hotkeys.drain(..) {
            let _ = mgr.unregister(hk);
        }
        for hk in self.deafen_hotkeys.drain(..) {
            let _ = mgr.unregister(hk);
        }
    }

    fn register_from_config(&mut self, config: &AppConfig) -> Option<String> {
        if self.manager.is_none() {
            return Some("Global hotkeys unavailable.".into());
        }

        // Always unregister active hotkeys first so runtime hot-reload leaves zero stale bindings.
        self.unregister_all();
        // Drain any stale queued hotkey events from previous bindings.
        while self.rx.try_recv().is_ok() {}

        let Some(mgr) = &self.manager else {
            return Some("Global hotkeys unavailable.".into());
        };

        let mut warnings = Vec::new();

        let mute_str = config.hotkeys.toggle_mute.trim();
        if !mute_str.is_empty() {
            match parse_hotkey_variants(mute_str) {
                Ok((_, list)) => {
                    let mut registered_any = false;
                    let mut last_err = None;
                    for hk in list {
                        if let Err(err) = mgr.register(hk) {
                            last_err = Some(err.to_string());
                        } else {
                            self.mute_hotkeys.push(hk);
                            registered_any = true;
                        }
                    }
                    if !registered_any {
                        if let Some(e) = last_err {
                            warnings.push(format!("Mute hotkey '{mute_str}' conflict: {e}"));
                        }
                    }
                }
                Err(err) => {
                    warnings.push(format!("Invalid mute hotkey '{mute_str}': {err}"));
                }
            }
        }

        let deafen_str = config.hotkeys.toggle_deafen.trim();
        if !deafen_str.is_empty() {
            match parse_hotkey_variants(deafen_str) {
                Ok((_, list)) => {
                    let mut registered_any = false;
                    let mut last_err = None;
                    for hk in list {
                        if let Err(err) = mgr.register(hk) {
                            last_err = Some(err.to_string());
                        } else {
                            self.deafen_hotkeys.push(hk);
                            registered_any = true;
                        }
                    }
                    if !registered_any {
                        if let Some(e) = last_err {
                            warnings.push(format!("Deafen hotkey '{deafen_str}' conflict: {e}"));
                        }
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
    fn on_remembered_room_key(&mut self, remember: bool, room_key: &str) {
        if remember {
            let _ = secrets::save_remembered_room_key(room_key);
        } else {
            secrets::clear_remembered_room_key();
        }
    }

    fn on_hotkeys_updated(&mut self, config: &AppConfig) -> Option<String> {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.mode = config.audio.voice_mode;
            guard.ptt_vks = key_name_to_vks(&config.audio.ptt_key);
            guard.whisper_vks = key_name_to_vks(&config.audio.whisper_key);
        }
        self.ptt_gen.fetch_add(1, Ordering::Release);
        self.register_from_config(config)
    }

    fn on_ptt_config_updated(&mut self, mode: VoiceMode, ptt_key: &str) {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.mode = mode;
            guard.ptt_vks = key_name_to_vks(ptt_key);
        }
        self.ptt_gen.fetch_add(1, Ordering::Release);
    }

    fn on_whisper_config_updated(&mut self, whisper_key: &str) {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.whisper_vks = key_name_to_vks(whisper_key);
        }
        self.ptt_gen.fetch_add(1, Ordering::Release);
    }

    fn on_whisper_target_updated(&mut self, has_target: bool) {
        if let Ok(mut guard) = self.ptt_state.write() {
            guard.has_whisper_target = has_target;
        }
        self.ptt_gen.fetch_add(1, Ordering::Release);
    }

    fn poll_hotkey_events(&mut self) -> Vec<HotkeyTrigger> {
        let mut triggers = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            if ev.state() == HotKeyState::Pressed {
                if self.mute_hotkeys.iter().any(|h| h.id() == ev.id()) {
                    triggers.push(HotkeyTrigger::ToggleMute);
                } else if self.deafen_hotkeys.iter().any(|h| h.id() == ev.id()) {
                    triggers.push(HotkeyTrigger::ToggleDeafen);
                }
            }
        }
        triggers
    }

    fn poll_ptt_bind_capture(&mut self) -> Option<Option<String>> {
        poll_any_key_for_bind()
    }

    fn poll_global_hotkey_bind_capture(&mut self) -> Option<Option<String>> {
        poll_global_combo_for_bind()
    }
}

/// Parses hotkey strings such as `"Ctrl+Shift+M"`, `"Ctrl+Shift++"`, `"+"`, `"Numpad+"`, `"="`, `"F10"`.
/// Returns `(canonical_string, vec_of_HotKey)` so bare `"+"` binds both `NumpadAdd` (`VK_ADD`) and `Equal` (`VK_OEM_PLUS`).
pub fn parse_hotkey_variants(raw: &str) -> Result<(String, Vec<HotKey>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty hotkey".into());
    }

    // Handle '+' and 'Numpad+' keys cleanly without splitting inside the key name on '+'!
    let lower = trimmed.to_ascii_lowercase();
    let (mod_part, key_token) = if lower == "numpad+" {
        ("", "Numpad+")
    } else if lower.ends_with("+numpad+") {
        let split_at = trimmed.len() - "+numpad+".len();
        (&trimmed[..split_at], "Numpad+")
    } else if trimmed == "+" {
        ("", "+")
    } else if let Some(prefix) = trimmed.strip_suffix("++") {
        (prefix, "+")
    } else if let Some((left, right)) = trimmed.rsplit_once('+') {
        (left, right)
    } else {
        ("", trimmed)
    };

    let mut mods = Modifiers::empty();
    let mut mod_labels: Vec<&'static str> = Vec::new();
    if !mod_part.is_empty() {
        for raw_m in mod_part.split('+') {
            let m = raw_m.trim().to_ascii_lowercase();
            if m.is_empty() {
                continue;
            }
            match m.as_str() {
                "ctrl" | "control" => {
                    if !mods.contains(Modifiers::CONTROL) {
                        mods |= Modifiers::CONTROL;
                        mod_labels.push("Ctrl");
                    }
                }
                "shift" => {
                    if !mods.contains(Modifiers::SHIFT) {
                        mods |= Modifiers::SHIFT;
                        mod_labels.push("Shift");
                    }
                }
                "alt" => {
                    if !mods.contains(Modifiers::ALT) {
                        mods |= Modifiers::ALT;
                        mod_labels.push("Alt");
                    }
                }
                "super" | "win" | "meta" => {
                    if !mods.contains(Modifiers::SUPER) {
                        mods |= Modifiers::SUPER;
                        mod_labels.push("Super");
                    }
                }
                other => return Err(format!("unknown modifier '{other}'")),
            }
        }
    }

    let (canon_key, codes) = parse_key_codes(key_token.trim())?;
    let canon = if mod_labels.is_empty() {
        canon_key.to_string()
    } else {
        format!("{}+{}", mod_labels.join("+"), canon_key)
    };

    let maybe_mods = if mods.is_empty() { None } else { Some(mods) };
    let hks = codes
        .into_iter()
        .map(|code| HotKey::new(maybe_mods, code))
        .collect();
    Ok((canon, hks))
}

fn parse_key_codes(tok: &str) -> Result<(&'static str, Vec<Code>), String> {
    let lower = tok.to_ascii_lowercase();
    let res: (&'static str, Vec<Code>) = match lower.as_str() {
        "+" | "plus" => ("+", vec![Code::NumpadAdd, Code::Equal]),
        "numpad+" | "numpadplus" | "numpadadd" | "numadd" | "numplus" => {
            ("Numpad+", vec![Code::NumpadAdd])
        }
        "=" | "equal" => ("=", vec![Code::Equal]),
        "numpad=" | "numpadequal" => ("Numpad=", vec![Code::NumpadEqual]),
        "-" | "minus" => ("-", vec![Code::Minus, Code::NumpadSubtract]),
        "numpad-" | "numpadsubtract" | "numsub" => ("Numpad-", vec![Code::NumpadSubtract]),
        "*" | "numpad*" | "numpadmultiply" => ("Numpad*", vec![Code::NumpadMultiply]),
        "/" | "slash" => ("/", vec![Code::Slash, Code::NumpadDivide]),
        "numpad/" | "numpaddivide" => ("Numpad/", vec![Code::NumpadDivide]),
        "[" | "bracketleft" => ("[", vec![Code::BracketLeft]),
        "]" | "bracketright" => ("]", vec![Code::BracketRight]),
        ";" | "semicolon" => (";", vec![Code::Semicolon]),
        "'" | "quote" => ("'", vec![Code::Quote]),
        "," | "comma" => (",", vec![Code::Comma]),
        "." | "period" => (".", vec![Code::Period]),
        "\\" | "backslash" => ("\\", vec![Code::Backslash]),
        "`" | "backtick" | "grave" | "backquote" => ("Backtick", vec![Code::Backquote]),
        "space" => ("Space", vec![Code::Space]),
        "tab" => ("Tab", vec![Code::Tab]),
        "capslock" | "caps lock" => ("CapsLock", vec![Code::CapsLock]),
        "insert" => ("Insert", vec![Code::Insert]),
        "delete" | "del" => ("Delete", vec![Code::Delete]),
        "home" => ("Home", vec![Code::Home]),
        "end" => ("End", vec![Code::End]),
        "pageup" => ("PageUp", vec![Code::PageUp]),
        "pagedown" => ("PageDown", vec![Code::PageDown]),
        "up" | "arrowup" => ("Up", vec![Code::ArrowUp]),
        "down" | "arrowdown" => ("Down", vec![Code::ArrowDown]),
        "left" | "arrowleft" => ("Left", vec![Code::ArrowLeft]),
        "right" | "arrowright" => ("Right", vec![Code::ArrowRight]),
        "pause" => ("Pause", vec![Code::Pause]),
        "scrolllock" => ("ScrollLock", vec![Code::ScrollLock]),
        "numpad0" => ("Numpad0", vec![Code::Numpad0]),
        "numpad1" => ("Numpad1", vec![Code::Numpad1]),
        "numpad2" => ("Numpad2", vec![Code::Numpad2]),
        "numpad3" => ("Numpad3", vec![Code::Numpad3]),
        "numpad4" => ("Numpad4", vec![Code::Numpad4]),
        "numpad5" => ("Numpad5", vec![Code::Numpad5]),
        "numpad6" => ("Numpad6", vec![Code::Numpad6]),
        "numpad7" => ("Numpad7", vec![Code::Numpad7]),
        "numpad8" => ("Numpad8", vec![Code::Numpad8]),
        "numpad9" => ("Numpad9", vec![Code::Numpad9]),
        "f1" => ("F1", vec![Code::F1]),
        "f2" => ("F2", vec![Code::F2]),
        "f3" => ("F3", vec![Code::F3]),
        "f4" => ("F4", vec![Code::F4]),
        "f5" => ("F5", vec![Code::F5]),
        "f6" => ("F6", vec![Code::F6]),
        "f7" => ("F7", vec![Code::F7]),
        "f8" => ("F8", vec![Code::F8]),
        "f9" => ("F9", vec![Code::F9]),
        "f10" => ("F10", vec![Code::F10]),
        "f11" => ("F11", vec![Code::F11]),
        "f12" => ("F12", vec![Code::F12]),
        "f13" => ("F13", vec![Code::F13]),
        "f14" => ("F14", vec![Code::F14]),
        "f15" => ("F15", vec![Code::F15]),
        "f16" => ("F16", vec![Code::F16]),
        "f17" => ("F17", vec![Code::F17]),
        "f18" => ("F18", vec![Code::F18]),
        "f19" => ("F19", vec![Code::F19]),
        "f20" => ("F20", vec![Code::F20]),
        "f21" => ("F21", vec![Code::F21]),
        "f22" => ("F22", vec![Code::F22]),
        "f23" => ("F23", vec![Code::F23]),
        "f24" => ("F24", vec![Code::F24]),
        "a" => ("A", vec![Code::KeyA]),
        "b" => ("B", vec![Code::KeyB]),
        "c" => ("C", vec![Code::KeyC]),
        "d" => ("D", vec![Code::KeyD]),
        "e" => ("E", vec![Code::KeyE]),
        "f" => ("F", vec![Code::KeyF]),
        "g" => ("G", vec![Code::KeyG]),
        "h" => ("H", vec![Code::KeyH]),
        "i" => ("I", vec![Code::KeyI]),
        "j" => ("J", vec![Code::KeyJ]),
        "k" => ("K", vec![Code::KeyK]),
        "l" => ("L", vec![Code::KeyL]),
        "m" => ("M", vec![Code::KeyM]),
        "n" => ("N", vec![Code::KeyN]),
        "o" => ("O", vec![Code::KeyO]),
        "p" => ("P", vec![Code::KeyP]),
        "q" => ("Q", vec![Code::KeyQ]),
        "r" => ("R", vec![Code::KeyR]),
        "s" => ("S", vec![Code::KeyS]),
        "t" => ("T", vec![Code::KeyT]),
        "u" => ("U", vec![Code::KeyU]),
        "v" => ("V", vec![Code::KeyV]),
        "w" => ("W", vec![Code::KeyW]),
        "x" => ("X", vec![Code::KeyX]),
        "y" => ("Y", vec![Code::KeyY]),
        "z" => ("Z", vec![Code::KeyZ]),
        "0" => ("0", vec![Code::Digit0]),
        "1" => ("1", vec![Code::Digit1]),
        "2" => ("2", vec![Code::Digit2]),
        "3" => ("3", vec![Code::Digit3]),
        "4" => ("4", vec![Code::Digit4]),
        "5" => ("5", vec![Code::Digit5]),
        "6" => ("6", vec![Code::Digit6]),
        "7" => ("7", vec![Code::Digit7]),
        "8" => ("8", vec![Code::Digit8]),
        "9" => ("9", vec![Code::Digit9]),
        _ => return Err(format!("unrecognized key '{tok}'")),
    };
    Ok(res)
}

fn spawn_ptt_poll_thread(
    state: Arc<RwLock<PttMonitorState>>,
    state_gen: Arc<AtomicU64>,
    ui_tx: mpsc::Sender<UiCommand>,
    egui_ctx: egui::Context,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("ekip-ptt-poll".into())
        .spawn(move || {
            let mut last_active = false;
            let mut last_whisper_active = false;
            let mut local_gen = 0u64;
            let mut cached = PttMonitorState {
                mode: VoiceMode::VoiceActivation,
                ptt_vks: &[],
                whisper_vks: &[],
                has_whisper_target: false,
            };
            loop {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                // Lock-free generation check: zero RwLock reads, String clones, or parsing on steady ticks.
                let gen_now = state_gen.load(Ordering::Acquire);
                if gen_now != local_gen {
                    if let Ok(guard) = state.read() {
                        cached = *guard;
                        local_gen = gen_now;
                    }
                }

                let mut fast_poll = false;
                if cached.mode == VoiceMode::PushToTalk {
                    fast_poll = true;
                    let active = is_vk_slice_down(cached.ptt_vks);
                    if active != last_active {
                        last_active = active;
                        let _ = ui_tx.try_send(UiCommand::SetPushToTalkActive { active });
                        egui_ctx.request_repaint();
                    }
                } else if last_active {
                    last_active = false;
                    let _ = ui_tx.try_send(UiCommand::SetPushToTalkActive { active: false });
                    egui_ctx.request_repaint();
                }

                if cached.has_whisper_target {
                    fast_poll = true;
                    let w_active = is_vk_slice_down(cached.whisper_vks);
                    if w_active != last_whisper_active {
                        last_whisper_active = w_active;
                        let _ = ui_tx.try_send(UiCommand::SetWhisperHotkeyActive { active: w_active });
                        egui_ctx.request_repaint();
                    }
                } else if last_whisper_active {
                    last_whisper_active = false;
                    let _ = ui_tx.try_send(UiCommand::SetWhisperHotkeyActive { active: false });
                    egui_ctx.request_repaint();
                }

                std::thread::sleep(Duration::from_millis(if fast_poll { 15 } else { 80 }));
            }
        })
        .expect("spawn ptt monitor thread");
}

#[cfg(windows)]
fn key_name_to_vks(ptt_key: &str) -> &'static [i32] {
    let norm = ptt_key.trim().to_ascii_lowercase();
    match norm.as_str() {
        "mouse4" | "xbutton1" => &[0x05],
        "mouse5" | "xbutton2" => &[0x06],
        "left alt" | "lalt" | "alt" => &[0xA4],
        "right alt" | "ralt" => &[0xA5],
        "left ctrl" | "lctrl" | "ctrl" => &[0xA2],
        "right ctrl" | "rctrl" => &[0xA3],
        "left shift" | "lshift" | "shift" => &[0xA0],
        "right shift" | "rshift" => &[0xA1],
        "capslock" | "caps lock" => &[0x14],
        "backtick" | "grave" | "backquote" | "`" => &[0xC0],
        "+" | "plus" => &[0x6B, 0xBB], // Both Numpad + (VK_ADD) and main =/+ (VK_OEM_PLUS)
        "numpad+" | "numpadplus" | "numpadadd" | "numadd" | "numplus" => &[0x6B],
        "=" | "equal" => &[0xBB],
        "-" | "minus" => &[0xBD, 0x6D],
        "numpad-" | "numpadsubtract" => &[0x6D],
        "*" | "numpad*" | "numpadmultiply" => &[0x6A],
        "/" | "slash" => &[0xBF, 0x6F],
        "numpad/" | "numpaddivide" => &[0x6F],
        "[" | "bracketleft" => &[0xDB],
        "]" | "bracketright" => &[0xDD],
        ";" | "semicolon" => &[0xBA],
        "'" | "quote" => &[0xDE],
        "," | "comma" => &[0xBC],
        "." | "period" => &[0xBE],
        "\\" | "backslash" => &[0xDC],
        "space" => &[0x20],
        "tab" => &[0x09],
        "insert" => &[0x2D],
        "delete" | "del" => &[0x2E],
        "home" => &[0x24],
        "end" => &[0x23],
        "pageup" => &[0x21],
        "pagedown" => &[0x22],
        "up" | "arrowup" => &[0x26],
        "down" | "arrowdown" => &[0x28],
        "left" | "arrowleft" => &[0x25],
        "right" | "arrowright" => &[0x27],
        "numpad0" => &[0x60],
        "numpad1" => &[0x61],
        "numpad2" => &[0x62],
        "numpad3" => &[0x63],
        "numpad4" => &[0x64],
        "numpad5" => &[0x65],
        "numpad6" => &[0x66],
        "numpad7" => &[0x67],
        "numpad8" => &[0x68],
        "numpad9" => &[0x69],
        "f1" => &[0x70],
        "f2" => &[0x71],
        "f3" => &[0x72],
        "f4" => &[0x73],
        "f5" => &[0x74],
        "f6" => &[0x75],
        "f7" => &[0x76],
        "f8" => &[0x77],
        "f9" => &[0x78],
        "f10" => &[0x79],
        "f11" => &[0x7A],
        "f12" => &[0x7B],
        "f13" => &[0x7C],
        "f14" => &[0x7D],
        "f15" => &[0x7E],
        "f16" => &[0x7F],
        "f17" => &[0x80],
        "f18" => &[0x81],
        "f19" => &[0x82],
        "f20" => &[0x83],
        "f21" => &[0x84],
        "f22" => &[0x85],
        "f23" => &[0x86],
        "f24" => &[0x87],
        "a" => &[0x41],
        "b" => &[0x42],
        "c" => &[0x43],
        "d" => &[0x44],
        "e" => &[0x45],
        "f" => &[0x46],
        "g" => &[0x47],
        "h" => &[0x48],
        "i" => &[0x49],
        "j" => &[0x4A],
        "k" => &[0x4B],
        "l" => &[0x4C],
        "m" => &[0x4D],
        "n" => &[0x4E],
        "o" => &[0x4F],
        "p" => &[0x50],
        "q" => &[0x51],
        "r" => &[0x52],
        "s" => &[0x53],
        "t" => &[0x54],
        "u" => &[0x55],
        "v" => &[0x56],
        "w" => &[0x57],
        "x" => &[0x58],
        "y" => &[0x59],
        "z" => &[0x5A],
        "0" => &[0x30],
        "1" => &[0x31],
        "2" => &[0x32],
        "3" => &[0x33],
        "4" => &[0x34],
        "5" => &[0x35],
        "6" => &[0x36],
        "7" => &[0x37],
        "8" => &[0x38],
        "9" => &[0x39],
        _ => &[0x56],
    }
}

#[cfg(not(windows))]
fn key_name_to_vks(_ptt_key: &str) -> &'static [i32] {
    &[]
}

#[cfg(windows)]
fn is_vk_down(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

#[inline]
fn is_vk_slice_down(vks: &[i32]) -> bool {
    #[cfg(windows)]
    {
        vks.iter().any(|&vk| is_vk_down(vk))
    }
    #[cfg(not(windows))]
    {
        let _ = vks;
        false
    }
}

#[cfg(windows)]
const BINDABLE_KEYS: &[(i32, &str)] = &[
    (0x6B, "Numpad+"),
    (0xBB, "+"),
    (0x6D, "Numpad-"),
    (0xBD, "-"),
    (0x6A, "Numpad*"),
    (0x6F, "Numpad/"),
    (0xBF, "/"),
    (0xDB, "["),
    (0xDD, "]"),
    (0xBA, ";"),
    (0xDE, "'"),
    (0xBC, ","),
    (0xBE, "."),
    (0xDC, "\\"),
    (0xC0, "Backtick"),
    (0x14, "CapsLock"),
    (0x20, "Space"),
    (0x09, "Tab"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x26, "Up"),
    (0x28, "Down"),
    (0x25, "Left"),
    (0x27, "Right"),
    (0x60, "Numpad0"),
    (0x61, "Numpad1"),
    (0x62, "Numpad2"),
    (0x63, "Numpad3"),
    (0x64, "Numpad4"),
    (0x65, "Numpad5"),
    (0x66, "Numpad6"),
    (0x67, "Numpad7"),
    (0x68, "Numpad8"),
    (0x69, "Numpad9"),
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
    (0x7C, "F13"),
    (0x7D, "F14"),
    (0x7E, "F15"),
    (0x7F, "F16"),
    (0x80, "F17"),
    (0x81, "F18"),
    (0x82, "F19"),
    (0x83, "F20"),
    (0x84, "F21"),
    (0x85, "F22"),
    (0x86, "F23"),
    (0x87, "F24"),
];

/// Polls Windows keys & side mouse buttons for interactive PTT keybind recording.
/// Returns `Some(None)` if Escape was pressed to cancel, `Some(Some(label))` if bound, or `None`.
pub fn poll_any_key_for_bind() -> Option<Option<String>> {
    #[cfg(windows)]
    {
        if is_vk_down(0x1B) {
            return Some(None);
        }
        const PTT_ONLY: &[(i32, &str)] = &[
            (0x05, "Mouse4"),
            (0x06, "Mouse5"),
            (0xA4, "Left Alt"),
            (0xA5, "Right Alt"),
            (0xA2, "Left Ctrl"),
            (0xA3, "Right Ctrl"),
            (0xA0, "Left Shift"),
            (0xA1, "Right Shift"),
        ];
        for &(vk, name) in PTT_ONLY.iter().chain(BINDABLE_KEYS.iter()) {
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

/// Polls Windows modifiers + non-modifier key for interactive Global Hotkey recording (e.g. `Ctrl+Shift++`).
pub fn poll_global_combo_for_bind() -> Option<Option<String>> {
    #[cfg(windows)]
    {
        if is_vk_down(0x1B) {
            return Some(None);
        }

        let mut trigger_key: Option<String> = None;
        for &(vk, name) in BINDABLE_KEYS {
            if is_vk_down(vk) {
                trigger_key = Some(name.to_string());
                break;
            }
        }
        if trigger_key.is_none() {
            for c in b'A'..=b'Z' {
                if is_vk_down(c as i32) {
                    trigger_key = Some((c as char).to_string());
                    break;
                }
            }
        }
        if trigger_key.is_none() {
            for c in b'0'..=b'9' {
                if is_vk_down(c as i32) {
                    trigger_key = Some((c as char).to_string());
                    break;
                }
            }
        }

        let key = trigger_key?;
        let mut parts: Vec<String> = Vec::new();
        if is_vk_down(0x11) || is_vk_down(0xA2) || is_vk_down(0xA3) {
            parts.push("Ctrl".into());
        }
        if is_vk_down(0x10) || is_vk_down(0xA0) || is_vk_down(0xA1) {
            parts.push("Shift".into());
        }
        if is_vk_down(0x12) || is_vk_down(0xA4) || is_vk_down(0xA5) {
            parts.push("Alt".into());
        }
        if is_vk_down(0x5B) || is_vk_down(0x5C) {
            parts.push("Super".into());
        }
        parts.push(key);
        Some(Some(parts.join("+")))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plus_and_numpad_plus_hotkeys() {
        let (c1, h1) = parse_hotkey_variants("+").unwrap();
        assert_eq!(c1, "+");
        assert_eq!(h1.len(), 2); // Both NumpadAdd (0x6B) and Equal (0xBB)

        let (c2, h2) = parse_hotkey_variants("Ctrl+Shift++").unwrap();
        assert_eq!(c2, "Ctrl+Shift++");
        assert_eq!(h2.len(), 2);

        let (c3, h3) = parse_hotkey_variants("ctrl+shift+numpad+").unwrap();
        assert_eq!(c3, "Ctrl+Shift+Numpad+");
        assert_eq!(h3.len(), 1);

        let (c3b, h3b) = parse_hotkey_variants("Numpad+").unwrap();
        assert_eq!(c3b, "Numpad+");
        assert_eq!(h3b.len(), 1);

        let (c4, h4) = parse_hotkey_variants("Alt+=").unwrap();
        assert_eq!(c4, "Alt+=");
        assert_eq!(h4.len(), 1);
    }
}
