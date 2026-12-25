use egui::{Align, Color32, Layout, Pos2, Rect, RichText, Rounding, Stroke, Vec2};

use crate::config_store::{
    AppConfig, BitratePreset, NoiseSuppressionMode, SpatialAudioMode, ThemeId, VoiceMode,
};
use ekip_core::net::events::AudioDeviceStatus;
use ekip_core::protocol::file_transfer::format_bytes;
use crate::ui::rtl::format_display_text;
use crate::ui::icons::{draw_check_icon, draw_github_icon, APP_VERSION, DEVELOPER_URL};
use crate::ui::theme::{active_theme, theme_for_id};
use crate::updater::{releases_page_url, ReleaseInfo};

#[derive(Debug, Clone, Default)]
pub enum SettingsUpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
        latest_tag: Option<String>,
        releases_url: String,
    },
    UpdateAvailable(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying {
        release: ReleaseInfo,
    },
    Applying {
        release: ReleaseInfo,
    },
    Error {
        message: String,
        release_url: String,
    },
}

pub struct SettingsModalState {
    pub open: bool,
    pub draft_config: AppConfig,
    pub available_inputs: Vec<String>,
    pub available_outputs: Vec<String>,
    pub input_status: AudioDeviceStatus,
    pub output_status: AudioDeviceStatus,
    pub hotkey_warning: Option<String>,
    pub mic_test_enabled: bool,
    pub recording_ptt_bind: bool,
    pub recording_whisper_bind: bool,
    pub recording_mute_bind: bool,
    pub recording_deafen_bind: bool,
    pub is_local_host: bool,
    pub require_approval: bool,
    pub update_status: SettingsUpdateStatus,
}

impl SettingsModalState {
    pub fn new(config: AppConfig) -> Self {
        Self {
            open: false,
            draft_config: config,
            available_inputs: Vec::new(),
            available_outputs: Vec::new(),
            input_status: AudioDeviceStatus::Ok,
            output_status: AudioDeviceStatus::Ok,
            hotkey_warning: None,
            mic_test_enabled: false,
            recording_ptt_bind: false,
            recording_whisper_bind: false,
            recording_mute_bind: false,
            recording_deafen_bind: false,
            is_local_host: false,
            require_approval: true,
            update_status: SettingsUpdateStatus::Idle,
        }
    }
}

pub enum SettingsAction {
    None,
    SelectTheme(ThemeId),
    RefreshDevices,
    SetMicTest(bool),
    SetRequireApproval(bool),
    ApplyAndSave(AppConfig),
    RevokeTrusted(String),
    UnbanPeer(String),
    CheckForUpdates,
    StartUpdateDownload(ReleaseInfo),
    CancelUpdateDownload,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginUpdateModalAction {
    None,
    StartUpdateDownload(ReleaseInfo),
    CancelUpdateDownload,
    Close,
}

enum UpdateCardAction {
    None,
    StartUpdateDownload(ReleaseInfo),
    CancelUpdateDownload,
}

pub fn render_settings_modal(
    ctx: &egui::Context,
    state: &mut SettingsModalState,
    mic_level_db: f32,
    local_speaking: bool,
    captured_ptt_bind: Option<Option<String>>,
    captured_global_bind: Option<Option<String>>,
) -> SettingsAction {
    if !state.open {
        return SettingsAction::None;
    }

    if state.recording_ptt_bind {
        if let Some(res) = captured_ptt_bind {
            if let Some(key_name) = res {
                state.draft_config.audio.ptt_key = key_name;
            }
            state.recording_ptt_bind = false;
        }
    } else if state.recording_whisper_bind {
        if let Some(res) = captured_ptt_bind {
            if let Some(key_name) = res {
                state.draft_config.audio.whisper_key = key_name;
            }
            state.recording_whisper_bind = false;
        }
    }
    if state.recording_mute_bind {
        if let Some(res) = captured_global_bind.clone() {
            if let Some(combo) = res {
                state.draft_config.hotkeys.toggle_mute = combo;
            }
            state.recording_mute_bind = false;
        }
    }
    if state.recording_deafen_bind {
        if let Some(res) = captured_global_bind {
            if let Some(combo) = res {
                state.draft_config.hotkeys.toggle_deafen = combo;
            }
            state.recording_deafen_bind = false;
        }
    }

    let t = active_theme();
    let any_recording = state.recording_ptt_bind
        || state.recording_whisper_bind
        || state.recording_mute_bind
        || state.recording_deafen_bind;
    let mut action = SettingsAction::None;
    let screen = ctx.screen_rect();
    let (modal_w, modal_h) = if screen.width() >= 520.0 && screen.height() >= 580.0 {
        (
            (screen.width() - 64.0).clamp(440.0, 560.0),
            (screen.height() - 64.0).clamp(380.0, 620.0),
        )
    } else {
        (
            (screen.width() - 24.0).clamp(320.0, 560.0),
            (screen.height() - 24.0).clamp(340.0, 620.0),
        )
    };
    let inner_w = (modal_w - 40.0).max(280.0);
    let inner_h = (modal_h - 32.0).max(280.0);

    // Subtle dim backdrop so modal separation stays crisp over both Lobby and Room UI
    egui::Area::new(egui::Id::new("ekip_settings_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (_, bg_resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(screen, Rounding::ZERO, t.backdrop_dim);
            if bg_resp.clicked() && !any_recording {
                action = SettingsAction::Close;
            }
        });

    if !any_recording && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = SettingsAction::Close;
    }

    let header_h = 42.0_f32;
    let footer_h = 98.0_f32;
    let scroll_h = (inner_h - header_h - footer_h - 12.0).max(120.0);

    let win_resp = egui::Window::new("Settings")
        .id(egui::Id::new("ekip_settings_modal"))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .default_size(Vec2::new(inner_w, inner_h))
        .fixed_size(Vec2::new(inner_w, inner_h))
        .max_size(Vec2::new(inner_w, inner_h))
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(t.bg_modal)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::symmetric(20.0, 16.0)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_height(inner_h);
            let is_narrow = inner_w < 420.0;
            let scroll_w = (inner_w - 22.0).max(240.0);

            // 1. Fixed Header
            ui.allocate_ui(Vec2::new(inner_w, header_h), |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Settings")
                            .size(16.0)
                            .strong()
                            .color(t.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close_btn = egui::Button::new(
                            RichText::new("×").size(16.0).color(t.text_secondary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(26.0));
                        if ui.add(close_btn).on_hover_text("Close").clicked() {
                            action = SettingsAction::Close;
                        }
                    });
                });
                ui.add_space(6.0);
                let (h_div, _) = ui.allocate_exact_size(Vec2::new(inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment(
                    [h_div.left_center(), h_div.right_center()],
                    Stroke::new(1.0_f32, t.border_subtle),
                );
            });

            // 2. Bounded Scrollable Content Area
            ui.allocate_ui(Vec2::new(inner_w, scroll_h), |ui| {
                ui.set_max_width(inner_w);
                egui::ScrollArea::vertical()
                    .id_salt("ekip_settings_scroll")
                    .max_width(inner_w)
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                    ui.set_max_width(scroll_w);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);

                    // Appearance / Theme Switcher
                    section_heading(ui, "Theme");
                    for row in ThemeId::ALL.chunks(2) {
                        ui.columns(2, |cols| {
                            for (col_idx, &theme_id) in row.iter().enumerate() {
                                let preview = theme_for_id(theme_id);
                                let selected = state.draft_config.theme == theme_id;
                                let col_ui = &mut cols[col_idx];
                                let w = col_ui.available_width();
                                let (rect, resp) = col_ui.allocate_exact_size(
                                    Vec2::new(w, 36.0),
                                    egui::Sense::click(),
                                );
                                let fill = if selected {
                                    preview.accent_bg
                                } else if resp.hovered() {
                                    t.bg_surface_hover
                                } else {
                                    t.bg_surface
                                };
                                let stroke = if selected {
                                    Stroke::new(1.5_f32, preview.accent)
                                } else {
                                    Stroke::new(1.0_f32, t.border_subtle)
                                };
                                col_ui.painter().rect(
                                    rect,
                                    Rounding::same(8.0),
                                    fill,
                                    stroke,
                                );

                                // 3-color preview swatches: bg_main, accent, bubble_own_bg
                                let cy = rect.center().y;
                                let compact_tile = w < 185.0;
                                let r_dot = if compact_tile { 4.8 } else { 5.5 };
                                let s1 = Pos2::new(rect.left() + if compact_tile { 11.0 } else { 14.0 }, cy);
                                let s2 = Pos2::new(rect.left() + if compact_tile { 21.0 } else { 26.0 }, cy);
                                let s3 = Pos2::new(rect.left() + if compact_tile { 31.0 } else { 38.0 }, cy);
                                col_ui.painter().circle(
                                    s1,
                                    r_dot,
                                    preview.bg_main,
                                    Stroke::new(1.0_f32, t.border_hover),
                                );
                                col_ui.painter().circle_filled(s2, r_dot, preview.accent);
                                col_ui.painter().circle(
                                    s3,
                                    r_dot,
                                    preview.bubble_own_bg,
                                    Stroke::new(1.0_f32, preview.bubble_own_border),
                                );

                                let label_col = if selected {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                };
                                col_ui.painter().text(
                                    Pos2::new(rect.left() + if compact_tile { 42.0 } else { 52.0 }, cy),
                                    egui::Align2::LEFT_CENTER,
                                    preview.name,
                                    egui::FontId::proportional(if compact_tile { 11.5 } else { 12.0 }),
                                    label_col,
                                );

                                if selected {
                                    let chk_center_x = rect.right() - if compact_tile { 14.0 } else { 17.0 };
                                    let chk_rect = Rect::from_center_size(
                                        Pos2::new(chk_center_x, cy),
                                        Vec2::splat(12.0),
                                    );
                                    draw_check_icon(col_ui.painter(), chk_rect, preview.accent_text);
                                }

                                if resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    state.draft_config.theme = theme_id;
                                    action = SettingsAction::SelectTheme(theme_id);
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }

                    ui.add_space(10.0);

                    // Audio Devices
                    section_heading(ui, "Audio Devices");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Input (Mic)").color(t.text_secondary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Refresh").clicked() {
                                action = SettingsAction::RefreshDevices;
                            }
                            render_device_badge(ui, &state.input_status);
                        });
                    });
                    let selected_in = state
                        .draft_config
                        .audio
                        .input_device
                        .clone()
                        .unwrap_or_else(|| "System Default".to_string());
                    egui::ComboBox::from_id_salt("settings_input_dev")
                        .width(ui.available_width())
                        .selected_text(&selected_in)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    state.draft_config.audio.input_device.is_none(),
                                    "System Default",
                                )
                                .clicked()
                            {
                                state.draft_config.audio.input_device = None;
                            }
                            for dev in &state.available_inputs {
                                let is_sel = state.draft_config.audio.input_device.as_deref()
                                    == Some(dev.as_str());
                                if ui.selectable_label(is_sel, dev).clicked() {
                                    state.draft_config.audio.input_device = Some(dev.clone());
                                }
                            }
                        });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Output (Headphones)").color(t.text_secondary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            render_device_badge(ui, &state.output_status);
                        });
                    });
                    let selected_out = state
                        .draft_config
                        .audio
                        .output_device
                        .clone()
                        .unwrap_or_else(|| "System Default".to_string());
                    egui::ComboBox::from_id_salt("settings_output_dev")
                        .width(ui.available_width())
                        .selected_text(&selected_out)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    state.draft_config.audio.output_device.is_none(),
                                    "System Default",
                                )
                                .clicked()
                            {
                                state.draft_config.audio.output_device = None;
                            }
                            for dev in &state.available_outputs {
                                let is_sel = state.draft_config.audio.output_device.as_deref()
                                    == Some(dev.as_str());
                                if ui.selectable_label(is_sel, dev).clicked() {
                                    state.draft_config.audio.output_device = Some(dev.clone());
                                }
                            }
                        });

                    // Voice Processing & Mic Gain
                    ui.add_space(14.0);
                    section_heading(ui, "Voice Processing & Mic Gain");

                    let quiet_resp = ui.checkbox(
                        &mut state.draft_config.audio.quiet_mic_boost,
                        RichText::new("Quiet Mic Boost (Raw)").strong(),
                    );
                    if quiet_resp.changed() {
                        if state.draft_config.audio.quiet_mic_boost {
                            state.draft_config.audio.noise_suppression = NoiseSuppressionMode::Off;
                            state.draft_config.audio.voice_mode = VoiceMode::AlwaysOpen;
                            state.draft_config.audio.agc_enabled = false;
                            if state.draft_config.audio.mic_gain_db < 18.0 {
                                state.draft_config.audio.mic_gain_db = 18.0;
                            }
                        } else {
                            state.draft_config.audio.noise_suppression = NoiseSuppressionMode::Light;
                            state.draft_config.audio.voice_mode = VoiceMode::VoiceActivation;
                            state.draft_config.audio.agc_enabled = true;
                            if state.draft_config.audio.mic_gain_db > 12.0 {
                                state.draft_config.audio.mic_gain_db = 0.0;
                            }
                        }
                    }
                    ui.label(
                        RichText::new(
                            "Bypasses noise suppression & voice gate (Always Open) and boosts mic up to +30 dB (~3160%) for very quiet mics.",
                        )
                        .size(11.0)
                        .color(t.text_secondary),
                    );
                    ui.add_space(6.0);

                    let quiet_boost = state.draft_config.audio.quiet_mic_boost;
                    ui.add_enabled_ui(!quiet_boost, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Noise Suppression:").color(t.text_secondary));
                            ui.radio_value(
                                &mut state.draft_config.audio.noise_suppression,
                                NoiseSuppressionMode::Off,
                                "Off (Raw / Crisp)",
                            );
                            ui.radio_value(
                                &mut state.draft_config.audio.noise_suppression,
                                NoiseSuppressionMode::Light,
                                "Light (60% Mix)",
                            );
                            ui.radio_value(
                                &mut state.draft_config.audio.noise_suppression,
                                NoiseSuppressionMode::Strong,
                                "Strong (100% RNNoise)",
                            );
                        });
                    });

                    ui.add_space(6.0);
                    let render_gain_slider = |ui: &mut egui::Ui, state: &mut SettingsModalState, width_avail: f32| {
                        ui.spacing_mut().slider_width = (width_avail - 138.0).clamp(90.0, 190.0);
                        ui.add(
                            egui::Slider::new(
                                &mut state.draft_config.audio.mic_gain_db,
                                -6.0..=30.0,
                            )
                            .suffix(" dB")
                            .step_by(0.5),
                        );
                        let pct = (10.0_f32.powf(state.draft_config.audio.mic_gain_db / 20.0)
                            * 100.0)
                            .round() as u32;
                        ui.label(
                            RichText::new(format!("(~{pct}%)"))
                                .size(11.5)
                                .color(t.text_secondary),
                        );
                    };
                    if is_narrow {
                        ui.label(RichText::new("Mic Input Gain:").color(t.text_secondary));
                        let avail = ui.available_width();
                        ui.horizontal_wrapped(|ui| {
                            render_gain_slider(ui, state, avail);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mic Input Gain:").color(t.text_secondary));
                            let avail = ui.available_width();
                            render_gain_slider(ui, state, avail);
                        });
                    }

                    ui.add_enabled_ui(!quiet_boost, |ui| {
                        ui.checkbox(
                            &mut state.draft_config.audio.agc_enabled,
                            "Auto Gain Control (AGC — +20 dB max, -18 dBFS target, -1 dBFS limiter)",
                        );
                    });

                    ui.add_space(6.0);
                    let render_bitrate_combo = |ui: &mut egui::Ui, state: &mut SettingsModalState, combo_w: f32| {
                        egui::ComboBox::from_id_salt("settings_bitrate")
                            .width(combo_w)
                            .selected_text(state.draft_config.audio.bitrate.label())
                            .show_ui(ui, |ui| {
                                for preset in [
                                    BitratePreset::Balanced,
                                    BitratePreset::High,
                                    BitratePreset::Studio,
                                ] {
                                    ui.selectable_value(
                                        &mut state.draft_config.audio.bitrate,
                                        preset,
                                        preset.label(),
                                    );
                                }
                            });
                    };
                    if is_narrow {
                        ui.label(RichText::new("Audio Quality:").color(t.text_secondary));
                        let combo_w = ui.available_width().clamp(160.0, 260.0);
                        render_bitrate_combo(ui, state, combo_w);
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Audio Quality:").color(t.text_secondary));
                            let combo_w = (ui.available_width() - 8.0).clamp(160.0, 240.0);
                            render_bitrate_combo(ui, state, combo_w);
                        });
                    }

                    ui.add_space(8.0);
                    // Live mic level meter WITH overlaid VAD threshold marker
                    let norm_level = ((mic_level_db + 65.0) / 65.0).clamp(0.0, 1.0);
                    let norm_thresh =
                        ((state.draft_config.audio.vad_threshold_db + 65.0) / 65.0).clamp(0.0, 1.0);
                    let paint_mic_bar = |ui: &mut egui::Ui, bar_w: f32| {
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(bar_w, 14.0), egui::Sense::hover());
                        ui.painter().rect(
                            bar_rect,
                            Rounding::same(4.0),
                            t.bg_main,
                            Stroke::new(1.0_f32, t.border_subtle),
                        );
                        if norm_level > 0.01 {
                            let fill_rect = Rect::from_min_max(
                                bar_rect.min,
                                Pos2::new(
                                    bar_rect.left() + bar_rect.width() * norm_level,
                                    bar_rect.bottom(),
                                ),
                            );
                            let bar_col = if local_speaking {
                                t.accent_voice
                            } else {
                                t.accent
                            };
                            ui.painter()
                                .rect_filled(fill_rect, Rounding::same(4.0), bar_col);
                        }
                        if !quiet_boost
                            && state.draft_config.audio.voice_mode == VoiceMode::VoiceActivation
                        {
                            let tx = bar_rect.left() + bar_rect.width() * norm_thresh;
                            ui.painter().line_segment(
                                [
                                    Pos2::new(tx, bar_rect.top() - 2.0),
                                    Pos2::new(tx, bar_rect.bottom() + 2.0),
                                ],
                                Stroke::new(2.0_f32, t.warn_text),
                            );
                        }
                    };
                    if is_narrow {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mic Level:").color(t.text_secondary));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{mic_level_db:.0} dB"))
                                        .size(11.5)
                                        .color(t.text_secondary),
                                );
                            });
                        });
                        let bar_w = ui.available_width().max(120.0);
                        paint_mic_bar(ui, bar_w);
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mic Level:").color(t.text_secondary));
                            let bar_w = (ui.available_width() - 52.0).clamp(120.0, 240.0);
                            paint_mic_bar(ui, bar_w);
                            ui.label(
                                RichText::new(format!("{mic_level_db:.0} dB"))
                                    .size(11.5)
                                    .color(t.text_secondary),
                            );
                        });
                    }

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let btn_label = if state.mic_test_enabled {
                            "Stop Microphone Test"
                        } else {
                            "Test Microphone (Hear Yourself)"
                        };
                        let btn_w = ui.available_width().min(210.0);
                        let test_btn = egui::Button::new(
                            RichText::new(btn_label)
                                .size(12.0)
                                .strong()
                                .color(if state.mic_test_enabled {
                                    t.on_accent_text
                                } else {
                                    t.text_primary
                                }),
                        )
                        .fill(if state.mic_test_enabled {
                            t.accent_voice
                        } else {
                            t.bg_sidebar
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if state.mic_test_enabled {
                                t.accent_voice
                            } else {
                                t.border_subtle
                            },
                        ))
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::new(btn_w, 26.0));
                        if ui.add(test_btn).clicked() {
                            state.mic_test_enabled = !state.mic_test_enabled;
                            action = SettingsAction::SetMicTest(state.mic_test_enabled);
                        }
                        if state.mic_test_enabled {
                            ui.label(
                                RichText::new("Loopback active (remote TX paused)")
                                    .size(11.0)
                                    .color(t.accent_voice),
                            );
                        }
                    });

                    ui.add_space(8.0);
                    ui.add_enabled_ui(!quiet_boost, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Voice Mode:").color(t.text_secondary));
                            ui.radio_value(
                                &mut state.draft_config.audio.voice_mode,
                                VoiceMode::VoiceActivation,
                                "Voice Activity (VAD)",
                            );
                            ui.radio_value(
                                &mut state.draft_config.audio.voice_mode,
                                VoiceMode::PushToTalk,
                                "Push-to-Talk",
                            );
                            ui.radio_value(
                                &mut state.draft_config.audio.voice_mode,
                                VoiceMode::AlwaysOpen,
                                "Always Open",
                            );
                        });

                        match state.draft_config.audio.voice_mode {
                            VoiceMode::VoiceActivation => {
                                let render_vad_slider = |ui: &mut egui::Ui, state: &mut SettingsModalState, width_avail: f32| {
                                    ui.spacing_mut().slider_width = (width_avail - 88.0).clamp(110.0, 210.0);
                                    ui.add(
                                        egui::Slider::new(
                                            &mut state.draft_config.audio.vad_threshold_db,
                                            -65.0..=-15.0,
                                        )
                                        .suffix(" dB")
                                        .step_by(1.0),
                                    );
                                };
                                if is_narrow {
                                    ui.label(
                                        RichText::new("VAD Sensitivity / Threshold:")
                                            .color(t.text_secondary),
                                    );
                                    let avail = ui.available_width();
                                    ui.horizontal(|ui| {
                                        render_vad_slider(ui, state, avail);
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("VAD Sensitivity / Threshold:")
                                                .color(t.text_secondary),
                                        );
                                        let avail = ui.available_width();
                                        render_vad_slider(ui, state, avail);
                                    });
                                }
                            }
                            VoiceMode::PushToTalk => {
                                ui.add_space(4.0);
                                if is_narrow {
                                    ui.label(RichText::new("PTT Keybind:").color(t.text_secondary));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if !is_narrow {
                                        ui.label(RichText::new("PTT Keybind:").color(t.text_secondary));
                                    }
                                    let rec_text = if state.recording_ptt_bind {
                                        "Press key / Mouse4/5 (Esc)...".to_string()
                                    } else {
                                        format!("Bind: [ {} ]", state.draft_config.audio.ptt_key)
                                    };
                                    let bind_w = (scroll_w - 115.0).clamp(130.0, 170.0);
                                    let rec_btn = egui::Button::new(
                                        RichText::new(rec_text)
                                            .size(12.0)
                                            .strong()
                                            .color(if state.recording_ptt_bind {
                                                t.warn_text
                                            } else {
                                                t.text_primary
                                            }),
                                    )
                                    .fill(if state.recording_ptt_bind {
                                        t.warn_bg
                                    } else {
                                        t.bg_sidebar
                                    })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if state.recording_ptt_bind {
                                            t.warn_border
                                        } else {
                                            t.accent
                                        },
                                    ))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(bind_w, 26.0));
                                    if ui.add(rec_btn).clicked() {
                                        state.recording_ptt_bind = !state.recording_ptt_bind;
                                        state.recording_whisper_bind = false;
                                        state.recording_mute_bind = false;
                                        state.recording_deafen_bind = false;
                                    }

                                    let preset_w = (scroll_w * 0.28).clamp(86.0, 102.0);
                                    egui::ComboBox::from_id_salt("settings_ptt_preset")
                                        .width(preset_w)
                                        .selected_text("Presets")
                                        .show_ui(ui, |ui| {
                                            for key in [
                                                "Mouse4",
                                                "Mouse5",
                                                "Left Alt",
                                                "V",
                                                "CapsLock",
                                                "Backtick",
                                                "Space",
                                                "F9",
                                            ] {
                                                ui.selectable_value(
                                                    &mut state.draft_config.audio.ptt_key,
                                                    key.to_string(),
                                                    key,
                                                );
                                            }
                                        });
                                });
                                ui.checkbox(
                                    &mut state.draft_config.audio.ptt_cues_enabled,
                                    "Play subtle press/release Push-to-Talk cues (200ms release tail)",
                                );
                            }
                            VoiceMode::AlwaysOpen => {
                                ui.label(
                                    RichText::new("Microphone stays open continuously unless muted.")
                                        .size(11.5)
                                        .color(t.text_secondary),
                                );
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Spatial Audio (3D Positioning):")
                                .color(t.text_secondary),
                        );
                        ui.radio_value(
                            &mut state.draft_config.audio.spatial_audio,
                            SpatialAudioMode::Off,
                            "Off (Standard)",
                        );
                        ui.radio_value(
                            &mut state.draft_config.audio.spatial_audio,
                            SpatialAudioMode::Natural,
                            "Natural",
                        );
                        ui.radio_value(
                            &mut state.draft_config.audio.spatial_audio,
                            SpatialAudioMode::Wide,
                            "Wide (90/10)",
                        );
                    });

                    ui.add_space(6.0);
                    if is_narrow {
                        ui.label(RichText::new("Push-to-Whisper Keybind:").color(t.text_secondary));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if !is_narrow {
                            ui.label(
                                RichText::new("Push-to-Whisper Keybind:").color(t.text_secondary),
                            );
                        }
                        let w_rec_text = if state.recording_whisper_bind {
                            "Press key / Mouse4/5 (Esc)...".to_string()
                        } else {
                            format!("Bind: [ {} ]", state.draft_config.audio.whisper_key)
                        };
                        let w_bind_w = (scroll_w - 115.0).clamp(130.0, 170.0);
                        let w_rec_btn = egui::Button::new(
                            RichText::new(w_rec_text)
                                .size(12.0)
                                .strong()
                                .color(if state.recording_whisper_bind {
                                    t.warn_text
                                } else {
                                    t.text_primary
                                }),
                        )
                        .fill(if state.recording_whisper_bind {
                            t.warn_bg
                        } else {
                            t.bg_sidebar
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if state.recording_whisper_bind {
                                t.warn_border
                            } else {
                                t.accent
                            },
                        ))
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::new(w_bind_w, 26.0));
                        if ui.add(w_rec_btn).clicked() {
                            state.recording_whisper_bind = !state.recording_whisper_bind;
                            state.recording_ptt_bind = false;
                            state.recording_mute_bind = false;
                            state.recording_deafen_bind = false;
                        }

                        let w_preset_w = (scroll_w * 0.28).clamp(86.0, 102.0);
                        egui::ComboBox::from_id_salt("settings_whisper_preset")
                            .width(w_preset_w)
                            .selected_text("Presets")
                            .show_ui(ui, |ui| {
                                for key in [
                                    "Left Alt",
                                    "Right Alt",
                                    "Mouse4",
                                    "Mouse5",
                                    "CapsLock",
                                    "Backtick",
                                    "V",
                                    "F10",
                                ] {
                                    ui.selectable_value(
                                        &mut state.draft_config.audio.whisper_key,
                                        key.to_string(),
                                        key,
                                    );
                                }
                            });
                    });

                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut state.draft_config.audio.sound_cues_enabled,
                        "Play sound cues (Mute / Deafen / Join / Leave)",
                    );
                    ui.checkbox(
                        &mut state.draft_config.minimize_to_tray,
                        "Close button minimizes to System Tray",
                    );

                    ui.add_space(14.0);
                    section_heading(ui, "Peer Access Management (Host)");
                    if state.is_local_host {
                        let mut req_app = state.require_approval;
                        if ui
                            .checkbox(
                                &mut req_app,
                                "Require host approval for new members",
                            )
                            .on_hover_text(
                                "When enabled, new peers stay in a waiting state until you Accept them.",
                            )
                            .changed()
                        {
                            state.require_approval = req_app;
                            action = SettingsAction::SetRequireApproval(req_app);
                        }
                        ui.add_space(4.0);
                    }
                    ui.label(
                        RichText::new("Trusted Peers (1-click rejoin in Host Approval mode)")
                            .size(11.5)
                            .color(t.text_secondary),
                    );
                    if state.draft_config.trusted_peers.is_empty() {
                        ui.label(
                            RichText::new("No trusted peers yet.")
                                .size(11.5)
                                .italics()
                                .color(t.text_secondary),
                        );
                    } else {
                        for tp in state.draft_config.trusted_peers.clone() {
                            egui::Frame::none()
                                .fill(t.bg_sidebar)
                                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.set_max_width(ui.available_width());
                                        let short_id: String = tp.node_id.chars().take(10).collect();
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "{} ({short_id}...)",
                                                    format_display_text(&tp.display_name)
                                                ))
                                                .size(11.5)
                                                .color(t.text_primary),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("Revoke")
                                                                .size(11.0)
                                                                .color(t.warn_text),
                                                        )
                                                        .rounding(Rounding::same(5.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    action = SettingsAction::RevokeTrusted(
                                                        tp.node_id.clone(),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(3.0);
                        }
                    }

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Banned Peers (blocked from joining)")
                            .size(11.5)
                            .color(t.text_secondary),
                    );
                    if state.draft_config.banned_peers.is_empty() {
                        ui.label(
                            RichText::new("No banned peers.")
                                .size(11.5)
                                .italics()
                                .color(t.text_secondary),
                        );
                    } else {
                        for bp in state.draft_config.banned_peers.clone() {
                            egui::Frame::none()
                                .fill(t.danger_pill_bg)
                                .stroke(Stroke::new(1.0_f32, t.danger_text))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.set_max_width(ui.available_width());
                                        let short_id: String = bp.node_id.chars().take(10).collect();
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "{} ({short_id}...)",
                                                    format_display_text(&bp.display_name)
                                                ))
                                                .size(11.5)
                                                .color(t.text_primary),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("Unban")
                                                                .size(11.0)
                                                                .color(t.accent_voice),
                                                        )
                                                        .rounding(Rounding::same(5.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    action = SettingsAction::UnbanPeer(
                                                        bp.node_id.clone(),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(3.0);
                        }
                    }

                    ui.add_space(14.0);
                    section_heading(ui, "Global Hotkeys");
                    if let Some(warn) = &state.hotkey_warning {
                        ui.label(RichText::new(warn).size(11.5).color(t.warn_text));
                        ui.add_space(4.0);
                    }
                    let render_hotkey_row =
                        |ui: &mut egui::Ui,
                         label: &str,
                         val: &mut String,
                         hint: &str,
                         recording: &mut bool,
                         other1: &mut bool,
                         other2: &mut bool,
                         other3: &mut bool| {
                            let lbl_text = if *recording { "Press keys..." } else { "Bind" };
                            let btn = egui::Button::new(
                                RichText::new(lbl_text).size(11.5).color(if *recording {
                                    t.warn_text
                                } else {
                                    t.text_primary
                                }),
                            )
                            .fill(if *recording { t.warn_bg } else { t.bg_sidebar })
                            .rounding(Rounding::same(5.0))
                            .min_size(Vec2::new(72.0, 26.0));

                            if is_narrow {
                                ui.label(RichText::new(label).color(t.text_secondary));
                                ui.horizontal(|ui| {
                                    let edit_w = (ui.available_width() - 80.0).clamp(120.0, 260.0);
                                    ui.add_sized(
                                        [edit_w, 26.0],
                                        egui::TextEdit::singleline(val).hint_text(hint),
                                    );
                                    if ui.add(btn).clicked() {
                                        *recording = !*recording;
                                        *other1 = false;
                                        *other2 = false;
                                        *other3 = false;
                                    }
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(label).color(t.text_secondary));
                                    let edit_w = (ui.available_width() - 80.0).clamp(120.0, 180.0);
                                    ui.add_sized(
                                        [edit_w, 26.0],
                                        egui::TextEdit::singleline(val).hint_text(hint),
                                    );
                                    if ui.add(btn).clicked() {
                                        *recording = !*recording;
                                        *other1 = false;
                                        *other2 = false;
                                        *other3 = false;
                                    }
                                });
                            }
                        };

                    render_hotkey_row(
                        ui,
                        "Toggle Mute:",
                        &mut state.draft_config.hotkeys.toggle_mute,
                        "Ctrl+Shift+M or +",
                        &mut state.recording_mute_bind,
                        &mut state.recording_deafen_bind,
                        &mut state.recording_ptt_bind,
                        &mut state.recording_whisper_bind,
                    );
                    ui.add_space(4.0);
                    render_hotkey_row(
                        ui,
                        "Toggle Deafen:",
                        &mut state.draft_config.hotkeys.toggle_deafen,
                        "Ctrl+Shift+D or Numpad+",
                        &mut state.recording_deafen_bind,
                        &mut state.recording_mute_bind,
                        &mut state.recording_ptt_bind,
                        &mut state.recording_whisper_bind,
                    );

                    ui.add_space(14.0);
                    section_heading(ui, "Privacy & Network");
                    ui.checkbox(
                        &mut state.draft_config.network.traffic_masking,
                        "Traffic Masking (Constant-Rate)",
                    );
                    ui.label(
                        RichText::new(
                            "Sends fixed-size padded voice packets continuously (even when silent/muted) to hide speech patterns (~26–54 MB/hr).",
                        )
                        .size(11.0)
                        .color(t.text_muted),
                    );
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut state.draft_config.network.relay_only,
                        "Hide IP (Relay-Only)",
                    );
                    ui.label(
                        RichText::new(
                            "Routes all connections through the relay server so your IP is hidden from the Host and peers (adds latency). Takes effect on next room join/host.",
                        )
                        .size(11.0)
                        .color(t.text_muted),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Custom Relay URL (leave blank for default iroh relays)")
                            .size(12.0)
                            .color(t.text_secondary),
                    );
                    ui.add_space(4.0);
                    let mut relay_str = state
                        .draft_config
                        .network
                        .custom_relay_url
                        .clone()
                        .unwrap_or_default();
                    if ui
                        .add_sized(
                            [ui.available_width(), 28.0],
                            egui::TextEdit::singleline(&mut relay_str)
                                .hint_text("https://relay.example.com"),
                        )
                        .changed()
                    {
                        let trimmed = relay_str.trim();
                        state.draft_config.network.custom_relay_url = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        };
                    }
                    ui.add_space(14.0);
                    section_heading(ui, "Updates");
                    render_updates_section(ctx, ui, state, &mut action);

                    ui.add_space(6.0);
                });
            });

            // 3. Fixed Bottom Footer (Dividers + Buttons + Metadata Row with bottom breathing room)
            ui.allocate_ui(Vec2::new(inner_w, footer_h), |ui| {
                ui.add_space(8.0);
                let (f_div, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment(
                    [f_div.left_center(), f_div.right_center()],
                    Stroke::new(1.0_f32, t.border_subtle),
                );
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let save_btn = egui::Button::new(
                            RichText::new("Save & Apply").strong().color(t.on_accent_text),
                        )
                        .fill(t.accent)
                        .rounding(Rounding::same(7.0))
                        .min_size(Vec2::new(112.0, 32.0));
                        if ui.add(save_btn).clicked() {
                            action = SettingsAction::ApplyAndSave(state.draft_config.clone());
                        }

                        if ui
                            .add(
                                egui::Button::new("Cancel")
                                    .rounding(Rounding::same(7.0))
                                    .min_size(Vec2::new(76.0, 32.0)),
                            )
                            .clicked()
                        {
                            action = SettingsAction::Close;
                        }
                    });
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Ekip {APP_VERSION}"))
                            .size(11.5)
                            .color(t.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let link_id = ui.id().with("settings_dev_credit");
                        let hovered_prev =
                            ui.memory(|m| m.data.get_temp::<bool>(link_id).unwrap_or(false));
                        let link_col = if hovered_prev { t.accent } else { t.text_muted };

                        let resp = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let (gh_rect, gh_resp) =
                                    ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::click());
                                draw_github_icon(ui.painter(), gh_rect, link_col);
                                let mut txt =
                                    RichText::new("Built by Yasin").size(11.5).color(link_col);
                                if hovered_prev {
                                    txt = txt.underline();
                                }
                                let lbl_resp =
                                    ui.add(egui::Label::new(txt).sense(egui::Sense::click()));
                                gh_resp.union(lbl_resp)
                            })
                            .inner
                            .on_hover_cursor(egui::CursorIcon::PointingHand);

                        let is_hov = resp.hovered();
                        ui.memory_mut(|m| m.data.insert_temp(link_id, is_hov));
                        if resp.clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(DEVELOPER_URL));
                        }
                    });
                });
            });
        });

    #[cfg(test)]
    if let Some(ref wr) = win_resp {
        ctx.memory_mut(|m| {
            m.data
                .insert_temp(egui::Id::new("test_settings_modal_rect"), wr.response.rect);
        });
    }
    let _ = win_resp;

    action
}

fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .size(13.0)
            .strong()
            .color(active_theme().accent),
    );
    ui.add_space(4.0);
}

fn render_device_badge(ui: &mut egui::Ui, status: &AudioDeviceStatus) {
    let t = active_theme();
    match status {
        AudioDeviceStatus::Ok => {}
        AudioDeviceStatus::Recovering { reason } => {
            ui.label(
                RichText::new(format!("Recovering ({reason})"))
                    .size(11.0)
                    .color(t.warn_text),
            );
        }
        AudioDeviceStatus::Error { reason } => {
            ui.label(
                RichText::new(format!("Error: {reason}"))
                    .size(11.0)
                    .color(t.danger_text),
            );
        }
    }
}

fn render_updates_section(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    state: &mut SettingsModalState,
    action: &mut SettingsAction,
) {
    let t = active_theme();
    let status = state.update_status.clone();
    let is_busy = matches!(
        status,
        SettingsUpdateStatus::Checking
            | SettingsUpdateStatus::Downloading { .. }
            | SettingsUpdateStatus::Verifying { .. }
            | SettingsUpdateStatus::Applying { .. }
    );

    egui::Frame::none()
        .fill(t.bg_surface)
        .stroke(Stroke::new(1.0_f32, t.border_subtle))
        .rounding(Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Current version")
                            .size(11.5)
                            .color(t.text_muted),
                    );
                    ui.label(
                        RichText::new(APP_VERSION)
                            .size(13.5)
                            .strong()
                            .color(t.text_primary),
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let check_label = if matches!(status, SettingsUpdateStatus::Checking) {
                        "Checking..."
                    } else {
                        "Check for Updates"
                    };
                    let check_btn = egui::Button::new(
                        RichText::new(check_label)
                            .size(12.0)
                            .strong()
                            .color(if is_busy {
                                t.text_muted
                            } else {
                                t.text_primary
                            }),
                    )
                    .fill(t.bg_input)
                    .stroke(Stroke::new(1.0_f32, t.border_hover))
                    .rounding(Rounding::same(7.0))
                    .min_size(Vec2::new(132.0, 30.0));

                    if ui
                        .add_enabled(!is_busy, check_btn)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        *action = SettingsAction::CheckForUpdates;
                    }

                    if matches!(status, SettingsUpdateStatus::Checking) {
                        ui.add_space(4.0);
                        ui.spinner();
                    }
                });
            });

            match &status {
                SettingsUpdateStatus::Idle => {}
                SettingsUpdateStatus::Checking => {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Checking GitHub releases for Yasin-Az/Ekip...")
                            .size(11.5)
                            .color(t.text_secondary),
                    );
                }
                SettingsUpdateStatus::UpToDate {
                    current_version,
                    latest_tag,
                    releases_url,
                } => {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        let pill = egui::Frame::none()
                            .fill(t.live_pill_bg)
                            .stroke(Stroke::new(1.0_f32, t.live_pill_border))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(egui::Margin::symmetric(8.0, 3.0));
                        pill.show(ui, |ui| {
                            ui.label(
                                RichText::new("You're up to date")
                                    .size(11.0)
                                    .strong()
                                    .color(t.accent_voice),
                            );
                        });
                        let detail = if let Some(tag) = latest_tag {
                            format!("{current_version} (latest on GitHub: {tag})")
                        } else {
                            format!("{current_version} (no published releases found)")
                        };
                        ui.label(RichText::new(detail).size(11.5).color(t.text_secondary));
                        if ui
                            .add(
                                egui::Link::new(
                                    RichText::new("Releases").size(11.5).color(t.accent_text),
                                ),
                            )
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(releases_url));
                        }
                    });
                }
                SettingsUpdateStatus::UpdateAvailable(_)
                | SettingsUpdateStatus::Downloading { .. }
                | SettingsUpdateStatus::Verifying { .. }
                | SettingsUpdateStatus::Applying { .. }
                | SettingsUpdateStatus::Error { .. } => {
                    ui.add_space(8.0);
                    let div_y = ui.cursor().top();
                    let w = ui.available_width();
                    ui.painter().line_segment(
                        [Pos2::new(ui.cursor().left(), div_y), Pos2::new(ui.cursor().left() + w, div_y)],
                        Stroke::new(1.0_f32, t.border_subtle),
                    );
                    ui.add_space(8.0);
                    match render_update_status_body(ctx, ui, &status, "ekip_update_release_notes", 88.0) {
                        UpdateCardAction::None => {}
                        UpdateCardAction::StartUpdateDownload(rel) => {
                            *action = SettingsAction::StartUpdateDownload(rel);
                        }
                        UpdateCardAction::CancelUpdateDownload => {
                            *action = SettingsAction::CancelUpdateDownload;
                        }
                    }
                }
            }
        });
}

/// Renders the shared interactive release card (notes, progress, verification, and error fallback)
/// so Settings and the Login update modal stay 100% consistent.
fn render_update_status_body(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    status: &SettingsUpdateStatus,
    notes_scroll_salt: &str,
    notes_max_h: f32,
) -> UpdateCardAction {
    let t = active_theme();
    let mut action = UpdateCardAction::None;

    match status {
        SettingsUpdateStatus::Idle
        | SettingsUpdateStatus::Checking
        | SettingsUpdateStatus::UpToDate { .. } => {}
        SettingsUpdateStatus::UpdateAvailable(rel) => {
            ui.horizontal(|ui| {
                egui::Frame::none()
                    .fill(t.accent_bg)
                    .stroke(Stroke::new(1.0_f32, t.live_pill_border))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(8.0, 3.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{} available", rel.tag_name))
                                .size(11.0)
                                .strong()
                                .color(t.accent_text),
                        );
                    });

                if rel.prerelease {
                    egui::Frame::none()
                        .fill(t.warn_bg)
                        .stroke(Stroke::new(1.0_f32, t.warn_border))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(egui::Margin::symmetric(7.0, 3.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Beta")
                                    .size(10.5)
                                    .strong()
                                    .color(t.warn_text),
                            );
                        });
                }

                if let Some(asset) = &rel.exe_asset {
                    if asset.size > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format_bytes(asset.size))
                                    .size(11.5)
                                    .color(t.text_muted),
                            );
                        });
                    }
                }
            });

            ui.add_space(6.0);
            egui::Frame::none()
                .fill(t.bg_input)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(6.0))
                .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(notes_scroll_salt)
                        .max_height(notes_max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let notes = if rel.body.trim().is_empty() {
                                "No release notes provided for this version."
                            } else {
                                rel.body.as_str()
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(notes)
                                        .size(11.5)
                                        .color(t.text_secondary),
                                )
                                .wrap(),
                            );
                        });
                });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if rel.exe_asset.is_some() {
                    let dl_btn = egui::Button::new(
                        RichText::new("Download & Update")
                            .size(12.0)
                            .strong()
                            .color(t.on_accent_text),
                    )
                    .fill(t.accent)
                    .rounding(Rounding::same(7.0))
                    .min_size(Vec2::new(138.0, 30.0));
                    if ui
                        .add(dl_btn)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = UpdateCardAction::StartUpdateDownload(rel.clone());
                    }
                } else {
                    ui.label(
                        RichText::new("No .exe asset attached to this release.")
                            .size(11.5)
                            .color(t.warn_text),
                    );
                }

                ui.add_space(6.0);
                let open_btn = egui::Button::new(
                    RichText::new("Open in Browser")
                        .size(12.0)
                        .color(t.accent_text),
                )
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(7.0))
                .min_size(Vec2::new(118.0, 30.0));
                if ui
                    .add(open_btn)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    if crate::updater::is_allowed_update_url_str(&rel.html_url) {
                        ctx.open_url(egui::OpenUrl::new_tab(&rel.html_url));
                    } else {
                        ctx.open_url(egui::OpenUrl::new_tab(releases_page_url()));
                    }
                }
            });
        }
        SettingsUpdateStatus::Downloading {
            release,
            downloaded_bytes,
            total_bytes,
        } => {
            let dl_mb = (*downloaded_bytes as f64) / 1_048_576.0;
            let frac_opt =
                total_bytes.map(|tot| ((*downloaded_bytes as f32) / (tot.max(1) as f32)).clamp(0.0, 1.0));

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Downloading {}...", release.tag_name))
                        .size(12.0)
                        .strong()
                        .color(t.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if let Some(tot) = total_bytes {
                        let tot_mb = (*tot as f64) / 1_048_576.0;
                        let pct = frac_opt.unwrap_or(0.0) * 100.0;
                        format!("{pct:.0}%  ({dl_mb:.1} / {tot_mb:.1} MB)")
                    } else {
                        format!("{dl_mb:.1} MB downloaded")
                    };
                    ui.label(
                        RichText::new(label)
                            .size(11.5)
                            .color(t.text_secondary),
                    );
                });
            });

            ui.add_space(5.0);
            let bar_w = ui.available_width();
            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(bar_w, 10.0), egui::Sense::hover());
            if ui.is_rect_visible(bar_rect) {
                ui.painter().rect(
                    bar_rect,
                    Rounding::same(5.0),
                    t.bg_input,
                    Stroke::new(1.0_f32, t.border_subtle),
                );
                let inner_bar = bar_rect.shrink(1.0);
                if let Some(frac) = frac_opt {
                    let fill_w = (inner_bar.width() * frac).max(if frac > 0.0 { 4.0 } else { 0.0 });
                    if fill_w > 0.0 {
                        let fill_rect = Rect::from_min_size(
                            inner_bar.min,
                            Vec2::new(fill_w, inner_bar.height()),
                        );
                        ui.painter().rect_filled(fill_rect, Rounding::same(4.0), t.accent);
                    }
                } else {
                    let pulse = (ui.ctx().input(|i| i.time as f32) * 0.9).fract();
                    let seg_w = inner_bar.width() * 0.28;
                    let x = inner_bar.left() + (inner_bar.width() - seg_w) * pulse;
                    let fill_rect = Rect::from_min_size(
                        Pos2::new(x, inner_bar.top()),
                        Vec2::new(seg_w, inner_bar.height()),
                    );
                    ui.painter().rect_filled(fill_rect, Rounding::same(4.0), t.accent);
                    ui.ctx().request_repaint();
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let cancel_btn = egui::Button::new(
                    RichText::new("Cancel")
                        .size(12.0)
                        .strong()
                        .color(t.danger_pill_text),
                )
                .fill(t.danger_pill_bg)
                .stroke(Stroke::new(1.0_f32, t.danger_text))
                .rounding(Rounding::same(7.0))
                .min_size(Vec2::new(82.0, 28.0));
                if ui
                    .add(cancel_btn)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = UpdateCardAction::CancelUpdateDownload;
                }
            });
        }
        SettingsUpdateStatus::Verifying { release } => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(format!(
                        "Verifying {} executable & SHA-256 checksum...",
                        release.tag_name
                    ))
                    .size(12.0)
                    .color(t.text_secondary),
                );
            });
        }
        SettingsUpdateStatus::Applying { release } => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(format!(
                        "Installing {} and restarting Ekip...",
                        release.tag_name
                    ))
                    .size(12.0)
                    .strong()
                    .color(t.accent_text),
                );
            });
        }
        SettingsUpdateStatus::Error {
            message,
            release_url,
        } => {
            egui::Frame::none()
                .fill(t.danger_pill_bg)
                .stroke(Stroke::new(1.0_f32, t.danger_text))
                .rounding(Rounding::same(6.0))
                .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(message).size(11.5).color(t.danger_pill_text),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let open_url = if release_url.is_empty() {
                    releases_page_url()
                } else {
                    release_url.clone()
                };
                let open_btn = egui::Button::new(
                    RichText::new("Open Release Page")
                        .size(12.0)
                        .strong()
                        .color(t.on_accent_text),
                )
                .fill(t.accent)
                .rounding(Rounding::same(7.0))
                .min_size(Vec2::new(140.0, 28.0));
                if ui
                    .add(open_btn)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    if crate::updater::is_allowed_update_url_str(&open_url) {
                        ctx.open_url(egui::OpenUrl::new_tab(open_url));
                    } else {
                        ctx.open_url(egui::OpenUrl::new_tab(releases_page_url()));
                    }
                }
            });
        }
    }

    action
}

/// Compact modal overlay displayed directly over the Login screen when an update is found
/// or actively downloading/installing.
pub fn render_login_update_modal(
    ctx: &egui::Context,
    status: &SettingsUpdateStatus,
) -> LoginUpdateModalAction {
    let t = active_theme();
    let mut action = LoginUpdateModalAction::None;
    let screen = ctx.screen_rect();
    let card_w = (screen.width() - 36.0).clamp(280.0, 372.0);
    let can_dismiss = !matches!(status, SettingsUpdateStatus::Applying { .. });

    egui::Area::new(egui::Id::new("ekip_login_update_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (_, bg_resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(screen, Rounding::ZERO, t.backdrop_dim);
            if can_dismiss && bg_resp.clicked() {
                action = LoginUpdateModalAction::Close;
            }
        });

    if can_dismiss && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = LoginUpdateModalAction::Close;
    }

    let title = match status {
        SettingsUpdateStatus::UpdateAvailable(_) => "Update Available",
        SettingsUpdateStatus::Downloading { .. } => "Downloading Update",
        SettingsUpdateStatus::Verifying { .. } => "Verifying Update",
        SettingsUpdateStatus::Applying { .. } => "Installing Update",
        SettingsUpdateStatus::Error { .. } => "Update Failed",
        _ => "Software Update",
    };

    let inner_w = (card_w - 32.0).max(248.0);
    egui::Window::new("Login Update")
        .id(egui::Id::new("ekip_login_update_modal"))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .fixed_size(Vec2::new(inner_w, 0.0))
        .max_width(inner_w)
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(t.bg_modal)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::symmetric(16.0, 14.0)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new(title)
                            .size(15.0)
                            .strong()
                            .color(t.text_primary),
                    );
                    ui.label(
                        RichText::new(format!("Current: {APP_VERSION}"))
                            .size(11.0)
                            .color(t.text_muted),
                    );
                });
                if can_dismiss {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close_btn = egui::Button::new(
                            RichText::new("×").size(16.0).color(t.text_secondary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(26.0));
                        if ui
                            .add(close_btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Close")
                            .clicked()
                        {
                            action = LoginUpdateModalAction::Close;
                        }
                    });
                }
            });

            ui.add_space(6.0);
            let (div_rect, _) =
                ui.allocate_exact_size(Vec2::new(inner_w, 1.0), egui::Sense::hover());
            ui.painter().line_segment(
                [div_rect.left_center(), div_rect.right_center()],
                Stroke::new(1.0_f32, t.border_subtle),
            );
            ui.add_space(10.0);

            match render_update_status_body(ctx, ui, status, "ekip_login_update_notes", 118.0) {
                UpdateCardAction::None => {}
                UpdateCardAction::StartUpdateDownload(rel) => {
                    action = LoginUpdateModalAction::StartUpdateDownload(rel);
                }
                UpdateCardAction::CancelUpdateDownload => {
                    action = LoginUpdateModalAction::CancelUpdateDownload;
                }
            }
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{ReleaseAssetInfo, ReleaseInfo};
    use semver::Version;

    #[test]
    fn updates_section_renders_cleanly_across_all_themes() {
        let sample_rel = ReleaseInfo {
            tag_name: "v1.3.0-beta".to_string(),
            version: Version::parse("1.3.0-beta").unwrap(),
            name: "Ekip v1.3.0-beta".to_string(),
            body: "- Added feature\n- Improved stability across themes".to_string(),
            html_url: "https://github.com/Yasin-Az/Ekip/releases/tag/v1.3.0-beta".to_string(),
            prerelease: true,
            exe_asset: Some(ReleaseAssetInfo {
                name: "Ekip-v1.3.0-beta.exe".to_string(),
                download_url: "https://github.com/Yasin-Az/Ekip/releases/download/v1.3.0-beta/Ekip-v1.3.0-beta.exe".to_string(),
                size: 24_500_000,
            }),
            checksum_asset: None,
        };

        let statuses = vec![
            SettingsUpdateStatus::Idle,
            SettingsUpdateStatus::Checking,
            SettingsUpdateStatus::UpToDate {
                current_version: APP_VERSION.to_string(),
                latest_tag: Some("v1.2.1-beta".to_string()),
                releases_url: releases_page_url(),
            },
            SettingsUpdateStatus::UpdateAvailable(sample_rel.clone()),
            SettingsUpdateStatus::Downloading {
                release: sample_rel.clone(),
                downloaded_bytes: 12_250_000,
                total_bytes: Some(24_500_000),
            },
            SettingsUpdateStatus::Error {
                message: "Cannot rename running executable: folder is write-protected."
                    .to_string(),
                release_url: sample_rel.html_url.clone(),
            },
        ];

        for theme in ThemeId::ALL {
            crate::ui::theme::set_active_theme(theme);
            for status in &statuses {
                let ctx = egui::Context::default();
                crate::ui::theme::apply_theme(&ctx, theme_for_id(theme));
                let mut state = SettingsModalState::new(AppConfig::default());
                state.open = true;
                state.update_status = status.clone();
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 740.0))),
                    ..Default::default()
                };
                let _ = ctx.run(raw, |ctx| {
                    let _ = render_settings_modal(ctx, &mut state, -45.0, false, None, None);
                    if !matches!(status, SettingsUpdateStatus::Idle | SettingsUpdateStatus::Checking | SettingsUpdateStatus::UpToDate { .. }) {
                        let _ = render_login_update_modal(ctx, status);
                    }
                });
            }
        }
    }

    #[test]
    fn settings_modal_fits_inside_narrow_login_window_without_overflow() {
        for mode in [
            VoiceMode::VoiceActivation,
            VoiceMode::PushToTalk,
            VoiceMode::AlwaysOpen,
        ] {
            for is_host in [false, true] {
                let ctx = egui::Context::default();
                crate::ui::theme::set_active_theme(ThemeId::NordicFrost);
                crate::ui::theme::apply_theme(&ctx, theme_for_id(ThemeId::NordicFrost));
                let mut cfg = AppConfig::default();
                cfg.audio.voice_mode = mode;
                cfg.trusted_peers.push(crate::config_store::TrustedPeer {
                    node_id: "abcdef1234567890abcdef1234567890".into(),
                    display_name: "VeryLongPeerDisplayNameForWrappingTest".into(),
                    added_at: 1,
                });
                cfg.banned_peers.push(crate::config_store::BannedPeer {
                    node_id: "1234567890abcdef1234567890abcdef".into(),
                    display_name: "BannedUserExampleName".into(),
                });
                let mut state = SettingsModalState::new(cfg);
                state.open = true;
                state.is_local_host = is_host;
                state.mic_test_enabled = true;

                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 540.0))),
                    ..Default::default()
                };
                for _ in 0..2 {
                    let _ = ctx.run(raw.clone(), |ctx| {
                        let _ = render_settings_modal(ctx, &mut state, -32.0, true, None, None);
                    });
                }

                let rect = ctx
                    .memory(|m| m.data.get_temp::<Rect>(egui::Id::new("test_settings_modal_rect")))
                    .expect("settings modal rect recorded");
                assert!(
                    rect.left() >= 0.0 && rect.right() <= 420.0 && rect.width() <= 398.0,
                    "Settings modal overflowed 420px Login window (mode={mode:?}, is_host={is_host}): rect={rect:?}"
                );
                assert!(
                    rect.top() >= 0.0 && rect.bottom() <= 540.0,
                    "Settings modal overflowed 540px Login height: rect={rect:?}"
                );
            }
        }
    }
}
