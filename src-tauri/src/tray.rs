use crate::audio::AudioEngineManager;
use audio_core::ai::ProcessingMode;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "显示 VoiceClean", true, None::<&str>)?;
    let mute_item = MenuItem::with_id(app, "toggle_mute", "快速静音 / 取消静音", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let mode_dsp = MenuItem::with_id(app, "mode_dsp", "模式：原声调音", true, None::<&str>)?;
    let mode_iso = MenuItem::with_id(app, "mode_isolate", "模式：仅留我声", true, None::<&str>)?;
    let mode_vc = MenuItem::with_id(app, "mode_female", "模式：自然女声", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let check_update = MenuItem::with_id(app, "check_update", "检查更新", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 VoiceClean", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &mute_item,
            &sep1,
            &mode_dsp,
            &mode_iso,
            &mode_vc,
            &sep2,
            &check_update,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("VoiceClean — 实时人声净化")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let engine = app.state::<AudioEngineManager>();
            match event.id.as_ref() {
                "show" => reveal_main_window(app),
                "toggle_mute" => {
                    let snap = engine.toggle_muted();
                    let _ = app.emit("engine-state-changed", snap);
                }
                "mode_dsp" => {
                    let snap = engine.set_mode(ProcessingMode::OriginalDsp);
                    let _ = app.emit("engine-state-changed", snap);
                }
                "mode_isolate" => {
                    let snap = engine.set_mode(ProcessingMode::VoiceIsolate);
                    let _ = app.emit("engine-state-changed", snap);
                }
                "mode_female" => {
                    let snap = engine.set_mode(ProcessingMode::NaturalFemale);
                    let _ = app.emit("engine-state-changed", snap);
                }
                "check_update" => {
                    reveal_main_window(app);
                    let _ = app.emit("tray-check-update", ());
                }
                "quit" => {
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                reveal_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

pub fn reveal_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}
