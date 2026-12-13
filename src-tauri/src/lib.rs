mod audio;
mod tray;

use audio::{AudioDevicesSnapshot, AudioEngineManager, EngineSnapshot, RoutingConfig, TelemetrySnapshot};
use audio_core::ai::ProcessingMode;
use audio_core::dsp::DspConfig;
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

#[tauri::command]
fn get_devices(engine: State<'_, AudioEngineManager>) -> AudioDevicesSnapshot {
    engine.list_devices()
}

#[tauri::command]
fn get_engine_state(engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.snapshot()
}

#[tauri::command]
fn get_telemetry(engine: State<'_, AudioEngineManager>) -> TelemetrySnapshot {
    engine.telemetry()
}

#[tauri::command]
fn set_engine_enabled(enabled: bool, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_enabled(enabled)
}

#[tauri::command]
fn set_engine_muted(muted: bool, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_muted(muted)
}

#[tauri::command]
fn set_processing_mode(mode: ProcessingMode, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_mode(mode)
}

#[tauri::command]
fn set_dsp_config(config: DspConfig, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_dsp_config(config)
}

#[tauri::command]
fn set_routing(routing: RoutingConfig, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_routing(routing)
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let launcher = app.autolaunch();
    if enabled {
        launcher.enable().map_err(|e| e.to_string())?;
    } else {
        launcher.disable().map_err(|e| e.to_string())?;
    }
    launcher.is_enabled().map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::reveal_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--silent"]),
        ))
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AudioEngineManager::new())
        .setup(|app| {
            tray::setup_tray(app.handle())?;
            // Support silent autostart to tray when launched with --silent
            if std::env::args().any(|arg| arg == "--silent") {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Close button minimizes to system tray instead of killing the audio pipeline
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_devices,
            get_engine_state,
            get_telemetry,
            set_engine_enabled,
            set_engine_muted,
            set_processing_mode,
            set_dsp_config,
            set_routing,
            get_autostart,
            set_autostart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running VoiceClean");
}
