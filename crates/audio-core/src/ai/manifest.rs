use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

/// Embedded model manifest from repository root `models/manifest.json`.
pub const EMBEDDED_MANIFEST_JSON: &str = include_str!("../../../../models/manifest.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub version: u32,
    pub models: Vec<ModelEntry>,
}

fn default_group() -> String {
    "v2".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub role: String,
    #[serde(default = "default_group")]
    pub group: String,
    pub required: bool,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFileStatus {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub role: String,
    pub group: String,
    pub required: bool,
    pub expected_bytes: u64,
    pub actual_bytes: u64,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsStatusSnapshot {
    /// True when all V2 isolation models (Silero VAD, GTCRN, VoxLock) are installed.
    pub all_ready: bool,
    /// True when all V3 base VC models (ContentVec 768 + RMVPE) are installed.
    pub v3_ready: bool,
    /// Total bytes for V2 isolation models.
    pub total_bytes: u64,
    /// Installed bytes for V2 isolation models.
    pub installed_bytes: u64,
    /// Total bytes for V3 base VC models.
    pub v3_total_bytes: u64,
    /// Installed bytes for V3 base VC models.
    pub v3_installed_bytes: u64,
    pub models_dir: String,
    pub models: Vec<ModelFileStatus>,
}

pub fn default_manifest() -> &'static ModelManifest {
    static MANIFEST: OnceLock<ModelManifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(EMBEDDED_MANIFEST_JSON)
            .expect("models/manifest.json must be valid JSON")
    })
}

pub fn load_manifest_from_dir_or_embedded(dir: &Path) -> ModelManifest {
    let disk_path = dir.join("manifest.json");
    if let Ok(text) = std::fs::read_to_string(&disk_path) {
        if let Ok(parsed) = serde_json::from_str::<ModelManifest>(&text) {
            return parsed;
        }
    }
    default_manifest().clone()
}

pub fn check_models_status(models_dir: &Path) -> ModelsStatusSnapshot {
    let manifest = load_manifest_from_dir_or_embedded(models_dir);
    let mut v2_total = 0u64;
    let mut v2_installed = 0u64;
    let mut v3_total = 0u64;
    let mut v3_installed = 0u64;
    let mut v2_ready = true;
    let mut v3_ready = true;
    let mut statuses = Vec::with_capacity(manifest.models.len());

    for entry in &manifest.models {
        let path = if entry.role == "vc_voice" {
            models_dir.join("voices").join(&entry.filename)
        } else {
            models_dir.join(&entry.filename)
        };
        let actual = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .unwrap_or(0);
        let installed = actual == entry.bytes && actual > 0;

        if entry.group == "v3" {
            v3_total += entry.bytes;
            if installed {
                v3_installed += actual;
            } else {
                v3_ready = false;
            }
        } else {
            v2_total += entry.bytes;
            if installed {
                v2_installed += actual;
            } else if entry.required {
                v2_ready = false;
            }
        }

        statuses.push(ModelFileStatus {
            id: entry.id.clone(),
            name: entry.name.clone(),
            filename: entry.filename.clone(),
            role: entry.role.clone(),
            group: entry.group.clone(),
            required: entry.required,
            expected_bytes: entry.bytes,
            actual_bytes: actual,
            installed,
        });
    }

    ModelsStatusSnapshot {
        all_ready: v2_ready,
        v3_ready,
        total_bytes: v2_total,
        installed_bytes: v2_installed,
        v3_total_bytes: v3_total,
        v3_installed_bytes: v3_installed,
        models_dir: models_dir.to_string_lossy().into_owned(),
        models: statuses,
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法打开文件 {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件 {} 失败: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let actual = compute_file_sha256(path)?;
    if !actual.eq_ignore_ascii_case(expected_hex) {
        return Err(format!(
            "SHA256 校验失败（{}）：期望 {}，实际 {}",
            path.display(),
            expected_hex,
            actual
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_manifest_contains_v2_and_v3_models() {
        let m = default_manifest();
        assert_eq!(m.models.len(), 8);
        let ids: Vec<&str> = m.models.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.contains(&"silero_vad"));
        assert!(ids.contains(&"gtcrn_simple"));
        assert!(ids.contains(&"voxlock_enroll"));
        assert!(ids.contains(&"voxlock_chunk_int8"));
        assert!(ids.contains(&"rvc_contentvec"));
        assert!(ids.contains(&"rvc_rmvpe"));
        assert!(ids.contains(&"voice_natural_gentle"));
        assert!(ids.contains(&"voice_natural_sweet"));
        for entry in &m.models {
            assert_eq!(entry.sha256.len(), 64, "SHA256 must be 64 hex chars");
            assert!(entry.bytes > 100_000);
            assert!(entry.url.starts_with("https://"));
        }
    }
}
