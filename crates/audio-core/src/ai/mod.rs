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
