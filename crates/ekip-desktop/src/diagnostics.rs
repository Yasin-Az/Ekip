use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

static LOG_WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn crash_log_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("ekip_crash.log")))
        .unwrap_or_else(|| PathBuf::from("ekip_crash.log"))
}

pub fn append_crash_log(kind: &str, details: &str) {
    let _guard = LOG_WRITE_LOCK.lock();
    let path = crash_log_path();
    let ts = format_timestamp();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{ts}] [{kind}] {details}");
        let _ = file.flush();
    }
}

pub fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown location>".to_string());

        append_crash_log(
            "PANIC",
            &format!("thread='{thread_name}' location={loc} message={payload}"),
        );
        prev_hook(info);
    }));
}

fn format_timestamp() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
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
            fn GetLocalTime(lp_system_time: *mut SystemTime);
        }
        let mut st = SystemTime::default();
        unsafe {
            GetLocalTime(&mut st);
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            st.year, st.month, st.day, st.hour, st.minute, st.second, st.milliseconds
        )
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("unix:{secs}")
    }
}

pub struct UiHeartbeat {
    start: Instant,
    enter_ms: AtomicU64,
    last_alive_ms: AtomicU64,
    visible: AtomicBool,
    phase: AtomicU8,
}

impl UiHeartbeat {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            enter_ms: AtomicU64::new(0),
            last_alive_ms: AtomicU64::new(0),
            visible: AtomicBool::new(true),
            phase: AtomicU8::new(0),
        })
    }

    fn elapsed_ms(&self) -> u64 {
        (self.start.elapsed().as_millis() as u64).max(1)
    }

    pub fn enter_update(&self, phase: u8) {
        let now = self.elapsed_ms();
        self.phase.store(phase, Ordering::Release);
        self.enter_ms.store(now, Ordering::Release);
        self.last_alive_ms.store(now, Ordering::Release);
    }

    pub fn set_phase(&self, phase: u8) {
        self.phase.store(phase, Ordering::Release);
    }

    pub fn exit_update(&self) {
        let now = self.elapsed_ms();
        self.last_alive_ms.store(now, Ordering::Release);
        self.enter_ms.store(0, Ordering::Release);
        self.phase.store(0, Ordering::Release);
    }

    pub fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Release);
    }
}

pub mod phase {
    pub const IDLE: u8 = 0;
    pub const DRAIN_EVENTS: u8 = 1;
    pub const TRAY_SYNC: u8 = 2;
    pub const HOTKEYS_POLL: u8 = 3;
    pub const UI_RENDER: u8 = 4;
    pub const SETTINGS_MODAL: u8 = 5;
    pub const ROOM_MODALS: u8 = 6;
    pub const UI_CONNECT: u8 = 10;
    pub const UI_TOP_BAR: u8 = 11;
    pub const UI_SIDEBAR: u8 = 12;
    pub const UI_CHAT_FEED: u8 = 13;
    pub const UI_CHAT_INPUT: u8 = 14;
    pub const UI_SEND_ACTION: u8 = 15;
}

fn phase_label(phase: u8) -> &'static str {
    match phase {
        phase::IDLE => "idle",
        phase::DRAIN_EVENTS => "drain_events",
        phase::TRAY_SYNC => "tray_sync",
        phase::HOTKEYS_POLL => "hotkeys_poll",
        phase::UI_RENDER => "ui_render",
        phase::SETTINGS_MODAL => "settings_modal",
        phase::ROOM_MODALS => "room_modals",
        phase::UI_CONNECT => "ui_render:connect",
        phase::UI_TOP_BAR => "ui_render:top_bar",
        phase::UI_SIDEBAR => "ui_render:sidebar",
        phase::UI_CHAT_FEED => "ui_render:chat_feed",
        phase::UI_CHAT_INPUT => "ui_render:chat_input",
        phase::UI_SEND_ACTION => "ui_render:send_action",
        _ => "unknown",
    }
}

pub fn spawn_ui_heartbeat_watchdog(
    hb: Arc<UiHeartbeat>,
    ctx: egui::Context,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("ekip-ui-heartbeat".into())
        .spawn(move || {
            let mut reported_stall_for_enter: u64 = 0;
            let mut probe_sent_at_ms: u64 = 0;
            let mut reported_loop_stall = false;

            loop {
                std::thread::sleep(Duration::from_secs(1));
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                if !hb.visible.load(Ordering::Acquire) {
                    probe_sent_at_ms = 0;
                    reported_loop_stall = false;
                    continue;
                }

                let now = hb.elapsed_ms();
                let enter = hb.enter_ms.load(Ordering::Acquire);
                if enter > 0 {
                    probe_sent_at_ms = 0;
                    reported_loop_stall = false;
                    let stalled_ms = now.saturating_sub(enter);
                    if stalled_ms > 5_000 && reported_stall_for_enter != enter {
                        reported_stall_for_enter = enter;
                        let ph = phase_label(hb.phase.load(Ordering::Acquire));
                        append_crash_log(
                            "UI_STALL",
                            &format!(
                                "EkipApp::update() blocked for {stalled_ms}ms inside phase='{ph}'"
                            ),
                        );
                    }
                    continue;
                }

                let last_alive = hb.last_alive_ms.load(Ordering::Acquire);
                if last_alive == 0 {
                    continue;
                }

                if now.saturating_sub(last_alive) > 5_000 {
                    if probe_sent_at_ms == 0 || probe_sent_at_ms < last_alive {
                        probe_sent_at_ms = now;
                        reported_loop_stall = false;
                        ctx.request_repaint();
                    } else if now.saturating_sub(probe_sent_at_ms) > 5_000 && !reported_loop_stall {
                        reported_loop_stall = true;
                        let stalled_ms = now.saturating_sub(last_alive);
                        append_crash_log(
                            "UI_STALL",
                            &format!(
                                "UI event loop did not repaint within 5000ms while visible (last update {stalled_ms}ms ago)"
                            ),
                        );
                    }
                } else {
                    probe_sent_at_ms = 0;
                    reported_loop_stall = false;
                }
            }
        })
        .ok();
}
