pub mod bypass;

pub use bypass::{BypassConverter, BypassIsolation};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingMode {
    /// V1: 原声调音 (48kHz pure DSP)
    OriginalDsp,
    /// V2: 仅留我声 (DSP + Silero VAD + GTCRN + VoxLock 16kHz CPU isolation)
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
/// In V1, `BypassIsolation` is mounted as a zero-overhead passthrough.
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
