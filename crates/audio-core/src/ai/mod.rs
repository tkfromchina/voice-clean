pub mod bypass;
pub mod denoise;
pub mod manifest;
pub mod pipeline;
pub mod profile;
pub mod vad;
pub mod vc_rvc;
pub mod vc_zeroshot;
pub mod voxlock;

pub use bypass::{BypassConverter, BypassIsolation};
pub use manifest::{
    check_models_status, compute_file_sha256, default_manifest, load_manifest_from_dir_or_embedded,
    verify_file_sha256, ModelEntry, ModelFileStatus, ModelManifest, ModelsStatusSnapshot,
};
pub use pipeline::{RealtimeVoiceIsolator, V2Config, V2Processor, V2SharedState};
pub use profile::{
    compute_waveform_peaks, extract_best_3s_profile, inspect_voice_profile, load_voice_profile_wav,
    resample_to_16k, save_voice_profile_wav, VoiceProfileInfo, PROFILE_DURATION_SECS,
    PROFILE_SAMPLES, PROFILE_SAMPLE_RATE, RECORDING_DURATION_SECS, VOICE_PROFILE_FILENAME,
};
pub use vc_rvc::{
    apply_rms_mix, f0_post, inspect_rvc_voice_model, open_vc_session, rmvpe_decode,
    scan_voice_models, validate_rvc_contract, ExecutionBackend, RealtimeRvcConverter, RvcConfig,
    RvcStreamProcessor, RvcVoiceContract, SolaStitcher, V3SharedState, VcQualityPreset,
    VcRuntimeParams, VoiceModelInfo, VoiceSidecarMeta,
};
pub use vc_zeroshot::{ZeroShotConfig, ZeroShotConverter};

use serde::{Deserialize, Serialize};

/// Initialize ONNX Runtime once. On Windows (`load-dynamic`), locates the bundled
/// DirectML-enabled `onnxruntime.dll` next to the executable (or via `ORT_DYLIB_PATH`).
pub fn ensure_ort_initialized() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::path::PathBuf;
        use std::sync::OnceLock;
        static ORT_INIT: OnceLock<Result<(), String>> = OnceLock::new();
        return ORT_INIT
            .get_or_init(|| {
                let mut candidates: Vec<PathBuf> = Vec::new();
                if let Ok(env_path) = std::env::var("ORT_DYLIB_PATH") {
                    candidates.push(PathBuf::from(env_path));
                }
                if let Ok(exe) = std::env::current_exe() {
                    if let Some(dir) = exe.parent() {
                        candidates.push(dir.join("onnxruntime.dll"));
                        candidates.push(dir.join("resources").join("onnxruntime.dll"));
                    }
                }
                candidates.push(PathBuf::from("onnxruntime.dll"));

                for path in &candidates {
                    if path.is_file() {
                        if let Ok(builder) = ort::init_from(path) {
                            builder.commit();
                            return Ok(());
                        }
                    }
                }
                // Fallback to system/PATH resolution
                ort::init_from("onnxruntime.dll")
                    .map(|b| {
                        b.commit();
                    })
                    .map_err(|e| {
                        format!(
                            "无法加载 onnxruntime.dll（请确认安装包完整且未删除程序目录下的 onnxruntime.dll）: {e}"
                        )
                    })
            })
            .clone();
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingMode {
    /// V1: 原声调音 (48kHz pure DSP, zero resampling / zero AI)
    OriginalDsp,
    /// V2: 仅留我声 (DSP + Silero VAD + optional GTCRN + VoxLock 16kHz CPU isolation)
    VoiceIsolate,
    /// V3: 自然女声 (DSP + Voice Isolation + MeanVC / RVC real-time conversion)
    NaturalFemale,
}

impl Default for ProcessingMode {
    fn default() -> Self {
        Self::OriginalDsp
    }
}

/// V2 AI Voice Isolation interface (Silero VAD + GTCRN + VoxLock).
/// Real-time implementations MUST be lock-free and allocation-free in `process_in_place`.
pub trait VoiceIsolationEngine: Send {
    fn name(&self) -> &'static str;
    fn is_ready(&self) -> bool;
    fn process_in_place(&mut self, samples_48k: &mut [f32]);
    fn reset(&mut self);
}

/// V3 Real-time Voice Conversion interface (MeanVC / RVC CUDA).
/// In V1/V2, `BypassConverter` is mounted as a zero-overhead passthrough.
pub trait VoiceConverter: Send {
    fn name(&self) -> &'static str;
    fn is_ready(&self) -> bool;
    fn process_in_place(&mut self, samples_48k: &mut [f32]);
    fn reset(&mut self);
}
