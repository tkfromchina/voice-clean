//! Zero-shot streaming voice conversion slot (MeanVC / MeanVC2 reference: https://github.com/m96-chan/babiniku.rs).
//!
//! Kept as a clean `VoiceConverter` trait implementation so a zero-shot reference-audio
//! voice cloning engine can be hot-swapped alongside the RVC v2 ONNX engine without touching
//! the audio pipeline or UI shell.

use super::VoiceConverter;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZeroShotConfig {
    pub reference_wav: Option<PathBuf>,
    pub diffusion_steps: usize,
    pub pitch_shift_semitones: f32,
}

impl Default for ZeroShotConfig {
    fn default() -> Self {
        Self {
            reference_wav: None,
            diffusion_steps: 4,
            pitch_shift_semitones: 0.0,
        }
    }
}

/// Zero-shot VoiceConverter placeholder (passthrough until MeanVC ONNX weights are mounted).
#[derive(Debug, Default)]
pub struct ZeroShotConverter {
    config: ZeroShotConfig,
}

impl ZeroShotConverter {
    pub fn new(config: ZeroShotConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ZeroShotConfig {
        &self.config
    }
}

impl VoiceConverter for ZeroShotConverter {
    fn name(&self) -> &'static str {
        "zeroshot-meanvc-placeholder"
    }

    fn is_ready(&self) -> bool {
        false
    }

    #[inline]
    fn process_in_place(&mut self, _samples_48k: &mut [f32]) {}

    fn reset(&mut self) {}
}
