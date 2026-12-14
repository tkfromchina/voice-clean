mod audio;
mod models;
mod storage;
mod tray;

use audio::{
    AudioDevicesSnapshot, AudioEngineManager, EngineSnapshot, RecordingStatusSnapshot,
    RoutingConfig, TelemetrySnapshot, VirtualMicStatus,
};
use audio_core::ai::{
    ModelsStatusSnapshot, ProcessingMode, VcRuntimeParams, VoiceModelInfo, VoiceProfileInfo,
};
use audio_core::dsp::DspConfig;
use base64::Engine as _;
use models::ModelDownloader;
use std::path::PathBuf;
use storage::{
    load_storage_config, resolve_bundled_resources_dir, save_storage_config, StorageConfig,
};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

#[tauri::command]
fn get_devices(engine: State<'_, AudioEngineManager>) -> AudioDevicesSnapshot {
    engine.list_devices()
}

#[tauri::command]
fn get_virtual_mic_status(engine: State<'_, AudioEngineManager>) -> VirtualMicStatus {
    engine.virtual_mic_status()
}

#[tauri::command]
fn get_storage_config(app: AppHandle) -> StorageConfig {
    load_storage_config(&app)
}

#[tauri::command]
fn pick_storage_dir(app: AppHandle) -> Option<String> {
    let current = load_storage_config(&app);
    let mut dialog = rfd::FileDialog::new().set_title("选择 VoiceClean 引擎与数据存储目录（推荐 D 盘）");
    let cur_path = PathBuf::from(&current.data_dir);
    if cur_path.is_dir() {
        dialog = dialog.set_directory(&cur_path);
    }
    dialog.pick_folder().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
fn confirm_storage_dir(
    app: AppHandle,
    dir: String,
    engine: State<'_, AudioEngineManager>,
    downloader: State<'_, ModelDownloader>,
) -> Result<StorageConfig, String> {
    let trimmed = dir.trim().to_string();
    if trimmed.is_empty() {
        return Err("存储目录路径不能为空。".into());
    }
    let cfg = StorageConfig {
        data_dir: trimmed.clone(),
        confirmed_by_user: true,
    };
    save_storage_config(&app, &cfg)?;
    let _ = engine.set_data_dir(PathBuf::from(&trimmed))?;

    // Immediately unpack bundled models and auto-download all remaining V2 + V3 engines into chosen dir
    let models_dir = engine.models_dir();
    let bundled = resolve_bundled_resources_dir(&app);
    let app_for_reload = app.clone();
    let _ = downloader.download_missing_models(app, models_dir, bundled, "all".into(), move || {
        let eng = app_for_reload.state::<AudioEngineManager>();
        let snap = eng.reload_ai_engine();
        let _ = app_for_reload.emit("engine-state-changed", snap);
    });

    Ok(cfg)
}

#[tauri::command]
async fn install_virtual_mic(
    app: AppHandle,
) -> Result<(String, EngineSnapshot), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let bundled = resolve_bundled_resources_dir(&app);
        let eng = app.state::<AudioEngineManager>();
        eng.install_and_bind_virtual_mic(bundled.as_deref())
    })
    .await
    .map_err(|e| format!("安装任务异常中断: {e}"))?
}

#[tauri::command]
fn set_virtual_mic_default(engine: State<'_, AudioEngineManager>) -> Result<VirtualMicStatus, String> {
    engine.set_virtual_mic_as_default()
}

#[tauri::command]
fn restore_physical_mic_default(
    engine: State<'_, AudioEngineManager>,
) -> Result<VirtualMicStatus, String> {
    engine.restore_physical_mic_as_default()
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
fn set_gtcrn_enabled(enabled: bool, engine: State<'_, AudioEngineManager>) -> EngineSnapshot {
    engine.set_gtcrn_enabled(enabled)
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
fn get_models_status(engine: State<'_, AudioEngineManager>) -> ModelsStatusSnapshot {
    engine.models_status()
}

#[tauri::command]
fn download_models(
    app: AppHandle,
    engine: State<'_, AudioEngineManager>,
    downloader: State<'_, ModelDownloader>,
) -> Result<ModelsStatusSnapshot, String> {
    let models_dir = engine.models_dir();
    let bundled = resolve_bundled_resources_dir(&app);
    let app_for_reload = app.clone();
    downloader.download_missing_models(app, models_dir, bundled, "v2".into(), move || {
        let eng = app_for_reload.state::<AudioEngineManager>();
        let snap = eng.reload_ai_engine();
        let _ = app_for_reload.emit("engine-state-changed", snap);
    })
}

#[tauri::command]
fn download_v3_models(
    app: AppHandle,
    engine: State<'_, AudioEngineManager>,
    downloader: State<'_, ModelDownloader>,
) -> Result<ModelsStatusSnapshot, String> {
    let models_dir = engine.models_dir();
    let bundled = resolve_bundled_resources_dir(&app);
    let app_for_reload = app.clone();
    downloader.download_missing_models(app, models_dir, bundled, "v3".into(), move || {
        let eng = app_for_reload.state::<AudioEngineManager>();
        let snap = eng.reload_ai_engine();
        let _ = app_for_reload.emit("engine-state-changed", snap);
    })
}

#[tauri::command]
fn download_all_models(
    app: AppHandle,
    engine: State<'_, AudioEngineManager>,
    downloader: State<'_, ModelDownloader>,
) -> Result<ModelsStatusSnapshot, String> {
    let models_dir = engine.models_dir();
    let bundled = resolve_bundled_resources_dir(&app);
    let app_for_reload = app.clone();
    downloader.download_missing_models(app, models_dir, bundled, "all".into(), move || {
        let eng = app_for_reload.state::<AudioEngineManager>();
        let snap = eng.reload_ai_engine();
        let _ = app_for_reload.emit("engine-state-changed", snap);
    })
}

#[tauri::command]
fn list_voice_models(engine: State<'_, AudioEngineManager>) -> Vec<VoiceModelInfo> {
    engine.list_voice_models()
}

#[tauri::command]
fn pick_and_import_voice_model(
    engine: State<'_, AudioEngineManager>,
) -> Result<Option<VoiceModelInfo>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择 RVC v2 音色模型 (.onnx)")
        .add_filter("ONNX Voice Model", &["onnx"])
        .pick_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    engine.import_voice_model(path).map(Some)
}

#[tauri::command]
fn open_voices_dir(engine: State<'_, AudioEngineManager>) -> Result<(), String> {
    let dir = engine.voices_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建音色目录: {e}"))?;
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("打开文件夹失败: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("打开文件夹失败: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("打开文件夹失败: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
fn set_vc_params(
    params: VcRuntimeParams,
    engine: State<'_, AudioEngineManager>,
) -> EngineSnapshot {
    engine.set_vc_params(params)
}

#[tauri::command]
fn get_voice_profile_info(engine: State<'_, AudioEngineManager>) -> VoiceProfileInfo {
    engine.profile_info()
}

#[tauri::command]
fn start_profile_recording(
    app: AppHandle,
    engine: State<'_, AudioEngineManager>,
) -> Result<RecordingStatusSnapshot, String> {
    let app_for_reload = app.clone();
    engine.start_profile_recording(move || {
        let eng = app_for_reload.state::<AudioEngineManager>();
        let snap = eng.reload_ai_engine();
        let _ = app_for_reload.emit("engine-state-changed", snap);
    })
}

#[tauri::command]
fn cancel_profile_recording(engine: State<'_, AudioEngineManager>) -> RecordingStatusSnapshot {
    engine.cancel_profile_recording()
}

#[tauri::command]
fn get_recording_status(engine: State<'_, AudioEngineManager>) -> RecordingStatusSnapshot {
    engine.recording_status()
}

#[tauri::command]
fn get_voice_profile_audio(engine: State<'_, AudioEngineManager>) -> Result<String, String> {
    let path = engine.profile_path();
    if !path.is_file() {
        return Err("尚未录制个人声纹样本。".into());
    }
    let bytes =
        std::fs::read(&path).map_err(|e| format!("读取声纹音频失败 ({}): {e}", path.display()))?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:audio/wav;base64,{encoded}"))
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
        .manage(ModelDownloader::default())
        .setup(|app| {
            let storage_cfg = load_storage_config(app.handle());
            let data_dir = PathBuf::from(&storage_cfg.data_dir);
            app.manage(AudioEngineManager::new(data_dir));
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
            get_storage_config,
            pick_storage_dir,
            confirm_storage_dir,
            get_virtual_mic_status,
            install_virtual_mic,
            set_virtual_mic_default,
            restore_physical_mic_default,
            get_engine_state,
            get_telemetry,
            set_engine_enabled,
            set_engine_muted,
            set_processing_mode,
            set_gtcrn_enabled,
            set_dsp_config,
            set_routing,
            get_models_status,
            download_models,
            download_v3_models,
            download_all_models,
            list_voice_models,
            pick_and_import_voice_model,
            open_voices_dir,
            set_vc_params,
            get_voice_profile_info,
            start_profile_recording,
            cancel_profile_recording,
            get_recording_status,
            get_voice_profile_audio,
            get_autostart,
            set_autostart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running VoiceClean");
}
