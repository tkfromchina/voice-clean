//! VoxLock streaming target-speaker extraction (16kHz, INT8 ONNX, CPU 1~2 threads).
//! References:
//! - https://github.com/arbazsiddiqui/voxlock
//! - https://github.com/ChickenPige0n/Beeswax (src/model.rs & src/dsp.rs)
//!
//! Verified ONNX tensor interface (VoxLock 1.1):
//! 1. `enroll.onnx`:
//!    - Input : `"enroll"`     f32 `[1, 48000]` (3 seconds @ 16kHz)
//!    - Output: `"enroll_mag"` f32 `[1, 257, T_mag]`
//!    - Output: `"context"`    f32 `[1, 512, T_ctx]`
//! 2. `chunk_int8.onnx`:
//!    - Constants: FFT = 512, HOP = 128, BLOCK_FRAMES = 5, BLOCK_WAV_LEN = 1024, STATE_SHAPE = [6, 32, 256]
//!    - Inputs : `"wav"` `[1, 1024]`, `"enroll_mag"`, `"context"`, `"h"` `[6, 32, 256]`, `"c"` `[6, 32, 256]`
//!    - Outputs: `"frames"` `[1, 5, 512]`, `"h_out"` `[6, 32, 256]`, `"c_out"` `[6, 32, 256]`

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::{Tensor, TensorRef};
use std::f32::consts::TAU;
use std::path::Path;

pub const VOXLOCK_RATE: usize = 16_000;
pub const VOXLOCK_FFT: usize = 512;
pub const VOXLOCK_HOP: usize = 128;
pub const VOXLOCK_BLOCK_FRAMES: usize = 5;
pub const VOXLOCK_BLOCK_WAV_LEN: usize = (VOXLOCK_BLOCK_FRAMES - 1) * VOXLOCK_HOP + VOXLOCK_FFT; // 1024
pub const VOXLOCK_STATE_SHAPE: [usize; 3] = [6, 32, 256];
pub const VOXLOCK_STATE_LEN: usize = 6 * 32 * 256; // 49152

/// Weighted overlap-add matching VoxLock / Beeswax (`Hann^2` window, `-0.5 * sum / weight`).
struct OverlapAdd {
    sum: [f32; VOXLOCK_FFT],
    weight: [f32; VOXLOCK_FFT],
    window: [f32; VOXLOCK_FFT],
}

impl OverlapAdd {
    fn new() -> Self {
        let mut window = [0.0f32; VOXLOCK_FFT];
        for (i, slot) in window.iter_mut().enumerate() {
            let h = 0.5 - 0.5 * (TAU * i as f32 / VOXLOCK_FFT as f32).cos();
            *slot = h * h;
        }
        Self {
            sum: [0.0; VOXLOCK_FFT],
            weight: [0.0; VOXLOCK_FFT],
            window,
        }
    }

    fn reset(&mut self) {
        self.sum.fill(0.0);
        self.weight.fill(0.0);
    }

    fn push_into(&mut self, frames: &[f32], skip: &mut usize, out: &mut Vec<f32>) {
        debug_assert_eq!(frames.len() % VOXLOCK_FFT, 0);
        let num_frames = frames.len() / VOXLOCK_FFT;
        out.reserve(num_frames * VOXLOCK_HOP);

        for frame in frames.chunks_exact(VOXLOCK_FFT) {
            for i in 0..VOXLOCK_FFT {
                self.sum[i] += frame[i];
                self.weight[i] += self.window[i];
            }
            let drop = (*skip).min(VOXLOCK_HOP);
            *skip -= drop;
            for i in drop..VOXLOCK_HOP {
                let w = self.weight[i];
                let denom = if w > 1e-11 { w } else { 1.0 };
                out.push(-0.5 * self.sum[i] / denom);
            }
            self.sum.copy_within(VOXLOCK_HOP.., 0);
            self.weight.copy_within(VOXLOCK_HOP.., 0);
            self.sum[VOXLOCK_FFT - VOXLOCK_HOP..].fill(0.0);
            self.weight[VOXLOCK_FFT - VOXLOCK_HOP..].fill(0.0);
        }
    }
}

pub struct VoxLockExtractor {
    session: Session,
    enroll_mag: Tensor<f32>,
    context: Tensor<f32>,
    h: Vec<f32>,
    c: Vec<f32>,
    pending: Vec<f32>,
    tail: [f32; VOXLOCK_BLOCK_WAV_LEN],
    started: bool,
    skip: usize,
    ola: OverlapAdd,
}

impl VoxLockExtractor {
    /// Load `enroll.onnx` + `chunk_int8.onnx` from `models_dir` and enroll the 3s 16kHz profile.
    /// Uses CPU with `intra_threads` clamped to 1..=2 so GPU is never contended.
    pub fn from_files(
        enroll_path: &Path,
        chunk_path: &Path,
        profile_16k: &[f32],
        intra_threads: usize,
    ) -> Result<Self, String> {
        super::ensure_ort_initialized()?;
        if profile_16k.len() < VOXLOCK_RATE {
            return Err("VoxLock 声纹样本长度不足 1 秒。".into());
        }
        let threads = intra_threads.clamp(1, 2);

        // Step 1: Run enroll.onnx once to compute speaker conditioning tensors
        let mut enroll_session = Session::builder()
            .map_err(|e| format!("VoxLock enroll SessionBuilder 失败: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| format!("VoxLock enroll 优化设置失败: {e}"))?
            .with_intra_threads(threads)
            .map_err(|e| format!("VoxLock enroll 线程设置失败: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| format!("VoxLock enroll inter 线程设置失败: {e}"))?
            .commit_from_file(enroll_path)
            .map_err(|e| format!("加载 enroll.onnx 失败 ({}): {e}", enroll_path.display()))?;

        let enroll_input =
            TensorRef::from_array_view(([1usize, profile_16k.len()], profile_16k))
                .map_err(|e| format!("构造 enroll 张量失败: {e}"))?;
        let enroll_outputs = enroll_session
            .run(ort::inputs!["enroll" => enroll_input])
            .map_err(|e| format!("运行 enroll.onnx 失败: {e}"))?;

        let (mag_shape_ref, mag_vals) = enroll_outputs["enroll_mag"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 enroll_mag 失败: {e}"))?;
        let mag_shape: Vec<usize> = mag_shape_ref.iter().map(|&d| d as usize).collect();
        let mag_data: Vec<f32> = mag_vals.to_vec();

        let (ctx_shape_ref, ctx_vals) = enroll_outputs["context"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 context 失败: {e}"))?;
        let ctx_shape: Vec<usize> = ctx_shape_ref.iter().map(|&d| d as usize).collect();
        let ctx_data: Vec<f32> = ctx_vals.to_vec();

        drop(enroll_outputs);
        drop(enroll_session);

        let enroll_mag = Tensor::from_array((mag_shape, mag_data))
            .map_err(|e| format!("缓存 enroll_mag 张量失败: {e}"))?;
        let context = Tensor::from_array((ctx_shape, ctx_data))
            .map_err(|e| format!("缓存 context 张量失败: {e}"))?;

        // Step 2: Open streaming chunk_int8.onnx on CPU (1~2 threads)
        let session = Session::builder()
            .map_err(|e| format!("VoxLock chunk SessionBuilder 失败: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| format!("VoxLock chunk 优化设置失败: {e}"))?
            .with_intra_threads(threads)
            .map_err(|e| format!("VoxLock chunk 线程设置失败: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| format!("VoxLock chunk inter 线程设置失败: {e}"))?
            .commit_from_file(chunk_path)
            .map_err(|e| format!("加载 chunk_int8.onnx 失败 ({}): {e}", chunk_path.display()))?;

        Ok(Self {
            session,
            enroll_mag,
            context,
            h: vec![0.0; VOXLOCK_STATE_LEN],
            c: vec![0.0; VOXLOCK_STATE_LEN],
            pending: Vec::with_capacity(VOXLOCK_BLOCK_WAV_LEN * 4),
            tail: [0.0; VOXLOCK_BLOCK_WAV_LEN],
            started: false,
            skip: 256,
            ola: OverlapAdd::new(),
        })
    }

    /// Clear only LSTM recurrent states (after a long silence) without shifting overlap-add cadence.
    pub fn reset_state(&mut self) {
        self.h.fill(0.0);
        self.c.fill(0.0);
    }

    /// Full reset of streaming buffers and recurrent states.
    pub fn reset(&mut self) {
        self.reset_state();
        self.pending.clear();
        self.started = false;
        self.skip = 256;
        self.ola.reset();
    }

    /// Push 16kHz audio samples and append target-speaker extracted 16kHz samples into `out`.
    pub fn push_into(&mut self, samples_16k: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.pending.extend_from_slice(samples_16k);
        if !self.started {
            if self.pending.len() <= 256 {
                return Ok(());
            }
            let mut padded = Vec::with_capacity(256 + self.pending.len() + VOXLOCK_BLOCK_WAV_LEN);
            padded.extend(self.pending[1..257].iter().rev().copied());
            padded.extend_from_slice(&self.pending);
            self.pending = padded;
            self.started = true;
        }

        while self.pending.len() >= VOXLOCK_FFT {
            let count = (1 + (self.pending.len() - VOXLOCK_FFT) / VOXLOCK_HOP)
                .min(VOXLOCK_BLOCK_FRAMES);
            let len = (count - 1) * VOXLOCK_HOP + VOXLOCK_FFT;
            let wav_slice: &[f32] = if len == VOXLOCK_BLOCK_WAV_LEN {
                &self.pending[..len]
            } else {
                self.tail[..len].copy_from_slice(&self.pending[..len]);
                self.tail[len..].fill(0.0);
                &self.tail
            };

            let wav_t = TensorRef::from_array_view(([1usize, VOXLOCK_BLOCK_WAV_LEN], wav_slice))
                .map_err(|e| format!("VoxLock wav 张量失败: {e}"))?;
            let h_t = TensorRef::from_array_view((VOXLOCK_STATE_SHAPE, &self.h[..]))
                .map_err(|e| format!("VoxLock h 张量失败: {e}"))?;
            let c_t = TensorRef::from_array_view((VOXLOCK_STATE_SHAPE, &self.c[..]))
                .map_err(|e| format!("VoxLock c 张量失败: {e}"))?;

            let outputs = self
                .session
                .run(ort::inputs![
                    "wav" => wav_t,
                    "enroll_mag" => &self.enroll_mag,
                    "context" => &self.context,
                    "h" => h_t,
                    "c" => c_t,
                ])
                .map_err(|e| format!("VoxLock 推理失败: {e}"))?;

            let (_, all_frames) = outputs["frames"]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 VoxLock frames 失败: {e}"))?;

            if all_frames.len() != VOXLOCK_BLOCK_FRAMES * VOXLOCK_FFT
                || !all_frames[..count * VOXLOCK_FFT].iter().all(|x| x.is_finite())
            {
                return Err("VoxLock 模型输出包含非有限值或维度不匹配。".into());
            }

            self.ola
                .push_into(&all_frames[..count * VOXLOCK_FFT], &mut self.skip, out);

            if count == VOXLOCK_BLOCK_FRAMES {
                let (_, h_out) = outputs["h_out"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| format!("提取 VoxLock h_out 失败: {e}"))?;
                let (_, c_out) = outputs["c_out"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| format!("提取 VoxLock c_out 失败: {e}"))?;
                if h_out.len() == VOXLOCK_STATE_LEN {
                    self.h.copy_from_slice(h_out);
                }
                if c_out.len() == VOXLOCK_STATE_LEN {
                    self.c.copy_from_slice(c_out);
                }
            }

            let consumed = count * VOXLOCK_HOP;
            let remaining = self.pending.len() - consumed;
            self.pending.copy_within(consumed.., 0);
            self.pending.truncate(remaining);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_add_preserves_finite_reconstruction() {
        let mut ola = OverlapAdd::new();
        let mut skip = 256;
        let frames = vec![0.1f32; VOXLOCK_BLOCK_FRAMES * VOXLOCK_FFT];
        let mut out = Vec::new();
        ola.push_into(&frames, &mut skip, &mut out);
        assert_eq!(skip, 0);
        // 5 frames * 128 hop = 640 samples minus 256 skipped = 384 output samples
        assert_eq!(out.len(), 384);
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
