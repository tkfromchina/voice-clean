//! Silero VAD v5/v6 streaming ONNX wrapper (16kHz, 512-sample chunks + 64-sample context).
//! Reference: https://github.com/snakers4/silero-vad (examples/rust-example/src/silero.rs)
//!
//! Verified ONNX tensor interface:
//! - Inputs:
//!   - `input` : f32 `[1, 576]` (64-sample context prepended to 512-sample 16kHz chunk)
//!   - `state` : f32 `[2, 1, 128]`
//!   - `sr`    : i64 `[1]` = `[16000]`
//! - Outputs:
//!   - `output`: f32 `[1, 1]` (speech probability in [0.0, 1.0])
//!   - `stateN`: f32 `[2, 1, 128]`

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::TensorRef;
use std::path::Path;

pub const VAD_SAMPLE_RATE: i64 = 16_000;
pub const VAD_CHUNK_SAMPLES: usize = 512; // 32 ms @ 16kHz
pub const VAD_CONTEXT_SAMPLES: usize = 64;
pub const VAD_INPUT_LEN: usize = VAD_CONTEXT_SAMPLES + VAD_CHUNK_SAMPLES; // 576
const VAD_STATE_LEN: usize = 2 * 1 * 128;

/// Action recommended by Silero VAD for downstream AI models (GTCRN / VoxLock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadDecision {
    /// Speech active (or inside hangover tail): run downstream AI normally.
    Active,
    /// Speech resumed after a long pause (>1s): reset downstream recurrent state, then run.
    ResumeAndReset,
    /// Sustained silence past hangover: sleep downstream AI to save CPU.
    Sleep,
}

pub struct SileroVad {
    session: Session,
    state: Vec<f32>,
    context: [f32; VAD_CONTEXT_SAMPLES],
    input_buf: [f32; VAD_INPUT_LEN],
    sr: [i64; 1],
    threshold: f32,
    hangover_chunks: usize,
    reset_after_chunks: usize,
    silent_chunks: usize,
    last_prob: f32,
}

impl SileroVad {
    pub fn from_file(model_path: &Path, threshold: f32) -> Result<Self, String> {
        super::ensure_ort_initialized()?;
        let session = Session::builder()
            .map_err(|e| format!("Silero VAD SessionBuilder 失败: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| format!("Silero VAD 优化级别设置失败: {e}"))?
            .with_intra_threads(1)
            .map_err(|e| format!("Silero VAD 线程设置失败: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| format!("Silero VAD inter 线程设置失败: {e}"))?
            .commit_from_file(model_path)
            .map_err(|e| format!("加载 Silero VAD 模型失败 ({}): {e}", model_path.display()))?;

        Ok(Self {
            session,
            state: vec![0.0f32; VAD_STATE_LEN],
            context: [0.0f32; VAD_CONTEXT_SAMPLES],
            input_buf: [0.0f32; VAD_INPUT_LEN],
            sr: [VAD_SAMPLE_RATE],
            threshold: threshold.clamp(0.05, 0.95),
            // 10 chunks * 32ms = 320ms hangover before sleeping downstream models
            hangover_chunks: 10,
            // 32 chunks * 32ms = ~1.02s silence triggers downstream recurrent reset on resume
            reset_after_chunks: 32,
            silent_chunks: 0,
            last_prob: 0.0,
        })
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold.clamp(0.05, 0.95);
    }

    pub fn last_probability(&self) -> f32 {
        self.last_prob
    }

    pub fn reset(&mut self) {
        self.state.fill(0.0);
        self.context.fill(0.0);
        self.silent_chunks = 0;
        self.last_prob = 0.0;
    }

    /// Evaluate a 512-sample (32ms @ 16kHz) chunk and return `(speech_prob, VadDecision)`.
    pub fn process_chunk_512(&mut self, chunk_512: &[f32]) -> Result<(f32, VadDecision), String> {
        if chunk_512.len() != VAD_CHUNK_SAMPLES {
            return Err(format!(
                "Silero VAD 需要 {} 采样，收到 {}",
                VAD_CHUNK_SAMPLES,
                chunk_512.len()
            ));
        }

        // Prepend 64-sample context + 512-sample current chunk
        self.input_buf[..VAD_CONTEXT_SAMPLES].copy_from_slice(&self.context);
        self.input_buf[VAD_CONTEXT_SAMPLES..].copy_from_slice(chunk_512);

        let input_tensor = TensorRef::from_array_view(([1usize, VAD_INPUT_LEN], &self.input_buf[..]))
            .map_err(|e| format!("Silero VAD input 张量构造失败: {e}"))?;
        let state_tensor = TensorRef::from_array_view(([2usize, 1, 128], &self.state[..]))
            .map_err(|e| format!("Silero VAD state 张量构造失败: {e}"))?;
        let sr_tensor = TensorRef::from_array_view(([1usize], &self.sr[..]))
            .map_err(|e| format!("Silero VAD sr 张量构造失败: {e}"))?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input" => input_tensor,
                "state" => state_tensor,
                "sr" => sr_tensor,
            ])
            .map_err(|e| format!("Silero VAD 推理失败: {e}"))?;

        let (_, prob_data) = outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 Silero VAD output 失败: {e}"))?;
        let (_, state_data) = outputs["stateN"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 Silero VAD stateN 失败: {e}"))?;

        if state_data.len() == VAD_STATE_LEN {
            self.state.copy_from_slice(state_data);
        }
        self.context
            .copy_from_slice(&chunk_512[VAD_CHUNK_SAMPLES - VAD_CONTEXT_SAMPLES..]);

        let prob = prob_data.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
        self.last_prob = prob;

        let decision = if prob >= self.threshold {
            let was_long_pause = self.silent_chunks > self.reset_after_chunks;
            self.silent_chunks = 0;
            if was_long_pause {
                VadDecision::ResumeAndReset
            } else {
                VadDecision::Active
            }
        } else {
            self.silent_chunks = self.silent_chunks.saturating_add(1);
            if self.silent_chunks > self.hangover_chunks {
                VadDecision::Sleep
            } else {
                VadDecision::Active
            }
        };

        Ok((prob, decision))
    }
}
