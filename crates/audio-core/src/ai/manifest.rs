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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub role: String,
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
    pub required: bool,
    pub expected_bytes: u64,
    pub actual_bytes: u64,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsStatusSnapshot {
    pub all_ready: bool,
    pub total_bytes: u64,
    pub installed_bytes: u64,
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
    let mut total_bytes = 0u64;
    let mut installed_bytes = 0u64;
    let mut all_ready = true;
    let mut statuses = Vec::with_capacity(manifest.models.len());

    for entry in &manifest.models {
        total_bytes += entry.bytes;
        let path = models_dir.join(&entry.filename);
        let actual = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .unwrap_or(0);
        let installed = actual == entry.bytes && actual > 0;
        if installed {
            installed_bytes += actual;
        } else if entry.required {
            all_ready = false;
        }
        statuses.push(ModelFileStatus {
            id: entry.id.clone(),
            name: entry.name.clone(),
            filename: entry.filename.clone(),
            role: entry.role.clone(),
            required: entry.required,
            expected_bytes: entry.bytes,
            actual_bytes: actual,
            installed,
        });
    }

    ModelsStatusSnapshot {
        all_ready,
        total_bytes,
        installed_bytes,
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
    fn embedded_manifest_contains_all_four_v2_models() {
        let m = default_manifest();
        assert_eq!(m.models.len(), 4);
        let ids: Vec<&str> = m.models.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.contains(&"silero_vad"));
        assert!(ids.contains(&"gtcrn_simple"));
        assert!(ids.contains(&"voxlock_enroll"));
        assert!(ids.contains(&"voxlock_chunk_int8"));
        for entry in &m.models {
            assert_eq!(entry.sha256.len(), 64, "SHA256 must be 64 hex chars");
            assert!(entry.bytes > 100_000);
            assert!(entry.url.starts_with("https://"));
        }
    }
}
