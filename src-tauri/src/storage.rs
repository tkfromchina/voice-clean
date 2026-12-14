//! Storage directory configuration — defaults strictly to `D:\VoiceCleanData` on Windows
//! whenever D:\ exists, avoiding C:\ drive bloat, and lets the user confirm/change the folder.

use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::path::Path;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

const CONFIG_FILENAME: &str = "storage_config.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConfig {
    pub data_dir: String,
    pub confirmed_by_user: bool,
}

/// Compute the preferred default data directory (D:\VoiceCleanData on Windows if D:\ exists).
pub fn default_preferred_data_dir(app: &AppHandle) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let d_root = Path::new("D:\\");
        if d_root.exists() {
            return PathBuf::from("D:\\VoiceCleanData");
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("VoiceCleanData");
            }
        }
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("VoiceCleanData"))
}

fn config_file_path(app: &AppHandle) -> PathBuf {
    // Keep the tiny (~80 bytes) pointer config in exe_dir or app_config_dir
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(CONFIG_FILENAME);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("voice-clean-cfg"));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(CONFIG_FILENAME)
}

pub fn load_storage_config(app: &AppHandle) -> StorageConfig {
    let cfg_path = config_file_path(app);
    if let Ok(text) = std::fs::read_to_string(&cfg_path) {
        if let Ok(parsed) = serde_json::from_str::<StorageConfig>(&text) {
            if !parsed.data_dir.trim().is_empty() {
                return parsed;
            }
        }
    }
    let preferred = default_preferred_data_dir(app);
    StorageConfig {
        data_dir: preferred.to_string_lossy().into_owned(),
        confirmed_by_user: false,
    }
}

pub fn save_storage_config(app: &AppHandle, cfg: &StorageConfig) -> Result<(), String> {
    let data_path = PathBuf::from(&cfg.data_dir);
    std::fs::create_dir_all(data_path.join("models").join("voices"))
        .map_err(|e| format!("无法创建所选存储目录 {}: {e}", data_path.display()))?;

    let cfg_path = config_file_path(app);
    if let Some(parent) = cfg_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("序列化存储配置失败: {e}"))?;
    std::fs::write(&cfg_path, text)
        .map_err(|e| format!("保存存储配置失败 ({}): {e}", cfg_path.display()))?;
    Ok(())
}

/// Locate bundled resources directory (`<exe_dir>/resources` or `<exe_dir>`).
pub fn resolve_bundled_resources_dir(app: &AppHandle) -> Option<PathBuf> {
    if let Ok(res_dir) = app.path().resource_dir() {
        if res_dir.is_dir() {
            return Some(res_dir);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}
