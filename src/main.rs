#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod diagnostics;
mod hotkeys;
mod net;
mod protocol;
mod secrets;
mod tray;
mod ui;
mod updater;

use std::sync::atomic::AtomicBool;
use std::sync::{mpsc as std_mpsc, Arc};

use bytes::Bytes;
use tokio::sync::mpsc;
use tracing::Level;

use crate::audio::supervisor::AudioSupervisor;
use crate::config::AppConfig;
use crate::hotkeys::DesktopHooks;
use crate::net::events::{AppEvent, UiCommand};
use crate::net::spawn_network_supervisor;
use crate::ui::icons::generate_window_icon;
use crate::ui::EkipApp;

fn main() -> eframe::Result<()> {
    diagnostics::install_panic_hook();
    updater::cleanup_stale_old_executable();
    tracing_subscriber::fmt().with_max_level(Level::INFO).init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create Tokio runtime");
    let _rt_guard = runtime.enter();

    let config = AppConfig::load();
    let (secret_key, key_warn) = secrets::load_or_create_identity();
    let (initial_room_key, key_store_warn) = if config.remember_room_key {
        secrets::load_remembered_room_key()
    } else {
        (String::new(), None)
    };
    let warning_banner = key_warn.or(key_store_warn);

    let (ui_tx, ui_rx) = mpsc::channel::<UiCommand>(64);
    let (app_tx, app_rx) = std_mpsc::channel::<AppEvent>();
    let (voice_out_tx, voice_out_rx) = mpsc::channel::<Bytes>(64);
    let (voice_in_tx, voice_in_rx) = mpsc::channel::<Bytes>(128);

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
            let shutdown_threads = Arc::new(AtomicBool::new(false));
            let (hooks, hotkey_warn) = DesktopHooks::new(
                &config,
                cc.egui_ctx.clone(),
                ui_tx.clone(),
                shutdown_threads.clone(),
            );
            let audio_sup = AudioSupervisor::start(
                config.audio.clone(),
                config.peer_prefs.clone(),
                voice_out_tx,
                voice_in_rx,
                app_tx.clone(),
                cc.egui_ctx.clone(),
                shutdown_threads.clone(),
            );
            crate::net::AudioBackendSink::on_traffic_masking(
                audio_sup.as_ref(),
                config.network.traffic_masking,
            );
            let local_node_id = secret_key.public().to_string();
            spawn_network_supervisor(
                secret_key,
                ui_rx,
                app_tx,
                cc.egui_ctx.clone(),
                voice_out_rx,
                voice_in_tx,
                audio_sup,
            );
            let combined_warn = match (warning_banner, hotkey_warn) {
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
                combined_warn,
                ui_tx,
                app_rx,
                Box::new(hooks),
                shutdown_threads,
            )))
        }),
    )
}
