#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_cpal;
mod config_store;
mod diagnostics;
mod hotkeys;
mod secrets_win;
mod tray;
mod ui;
mod updater;
mod win32;

use std::sync::Arc;

use eframe::egui;
use ekip_core::EkipEngine;
use tracing::Level;

use crate::audio_cpal::CpalAudioBackend;
use crate::config_store::AppConfig;
use crate::hotkeys::DesktopHooks;
use crate::secrets_win::WinSecretStore;
use crate::ui::icons::generate_window_icon;
use crate::ui::EkipApp;

fn main() -> eframe::Result<()> {
    updater::cleanup_stale_old_executable();
    diagnostics::install_panic_hook();

    tracing_subscriber::fmt().with_max_level(Level::INFO).init();

    let config = AppConfig::load();
    let (initial_room_key, key_store_warn) = if config.remember_room_key {
        secrets_win::load_remembered_room_key()
    } else {
        (zeroize::Zeroizing::new(String::new()), None)
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ekip — Private Voice & Text Chat")
            .with_decorations(false)
            .with_inner_size([420.0, 540.0])
            .with_min_inner_size([420.0, 480.0])
            .with_resizable(false)
            .with_icon(generate_window_icon()),
        centered: true,
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Ekip",
        native_options,
        Box::new(move |cc| {
            let ctx_notify = cc.egui_ctx.clone();
            let on_notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                ctx_notify.request_repaint();
            });

            let engine = EkipEngine::new(
                config.audio.clone(),
                config.peer_prefs.clone(),
                config.network.traffic_masking,
                Arc::new(WinSecretStore::new()),
                Arc::new(CpalAudioBackend::new()),
                on_notify,
            )
            .expect("failed to initialize EkipEngine");

            let local_node_id = engine.local_node_id().to_string();
            let shutdown_threads = engine.shutdown_flag();
            let ui_tx = engine.command_sender();
            let core_warn = engine.startup_warning().map(str::to_string);

            let (hooks, hotkey_warn) = DesktopHooks::new(
                &config,
                cc.egui_ctx.clone(),
                ui_tx,
                shutdown_threads.clone(),
            );

            let warning_banner = match (core_warn.or(key_store_warn), hotkey_warn) {
                (Some(a), Some(b)) => Some(format!("{a} | {b}")),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };

            Ok(Box::new(EkipApp::new(
                cc,
                config,
                local_node_id,
                initial_room_key,
                warning_banner,
                engine,
                Box::new(hooks),
                shutdown_threads,
            )))
        }),
    )
}
