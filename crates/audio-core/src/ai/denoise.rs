//! Ultra-lightweight streaming GTCRN speech denoiser (16kHz, CPU 1 thread).
//! Reference: https://github.com/Xiaobin-Rong/gtcrn (ladspa/src/model.rs & ladspa/src/stft.rs)
//!
//! Verified ONNX tensor interface (`gtcrn_simple.onnx`):
//! - STFT: NFFT = 512, HOP = 256 (16ms @ 16kHz), sqrt(Hann) periodic window
//! - Inputs (positional):
//!   - [0] mix         : f32 `[1, 257, 1, 2]` (real, imag)
//!   - [1] conv_cache  : f32 `[2, 1, 16, 16, 33]` (16896)
//!   - [2] tra_cache   : f32 `[2, 3, 1, 1, 16]` (96)
//!   - [3] inter_cache : f32 `[2, 1, 33, 16]` (1056)
//! - Outputs (positional):
//!   - [0] enh             : f32 `[1, 257, 1, 2]`
//!   - [1] conv_cache_out  : f32 `[2, 1, 16, 16, 33]`
//!   - [2] tra_cache_out   : f32 `[2, 3, 1, 1, 16]`
//!   - [3] inter_cache_out : f32 `[2, 1, 33, 16]`

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::TensorRef;
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;

pub const GTCRN_NFFT: usize = 512;
pub const GTCRN_HOP: usize = 256;
pub const GTCRN_FREQ_BINS: usize = GTCRN_NFFT / 2 + 1; // 257

const CONV_SIZE: usize = 2 * 1 * 16 * 16 * 33; // 16896
const TRA_SIZE: usize = 2 * 3 * 1 * 1 * 16; // 96
const INTER_SIZE: usize = 2 * 1 * 33 * 16; // 1056
const SPEC_INPUT_SIZE: usize = GTCRN_FREQ_BINS * 2; // 514

pub struct GtcrnDenoiser {
    session: Session,
    conv_cache: Vec<f32>,
    tra_cache: Vec<f32>,
    inter_cache: Vec<f32>,
    input_spec_buf: Vec<f32>,
    // STFT / iSTFT state
    window: [f32; GTCRN_NFFT],
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    analysis_ring: [f32; GTCRN_NFFT],
    fft_scratch: Vec<f32>,
    spec_scratch: Vec<Complex<f32>>,
    ifft_scratch: Vec<f32>,
    overlap_buf: [f32; GTCRN_NFFT],
    pending: Vec<f32>,
}

impl GtcrnDenoiser {
    pub fn from_file(model_path: &Path) -> Result<Self, String> {
        super::ensure_ort_initialized()?;
        let session = Session::builder()
            .map_err(|e| format!("GTCRN SessionBuilder 失败: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| format!("GTCRN 优化级别设置失败: {e}"))?
            .with_intra_threads(1)
            .map_err(|e| format!("GTCRN 线程设置失败: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| format!("GTCRN inter 线程设置失败: {e}"))?
            .commit_from_file(model_path)
            .map_err(|e| format!("加载 GTCRN 模型失败 ({}): {e}", model_path.display()))?;

        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(GTCRN_NFFT);
        let ifft = planner.plan_fft_inverse(GTCRN_NFFT);

        // Periodic sqrt(Hann) window matching PyTorch GTCRN STFT
        let mut window = [0.0f32; GTCRN_NFFT];
        for (i, w) in window.iter_mut().enumerate() {
            let phase = 2.0 * PI * i as f32 / GTCRN_NFFT as f32;
            let hann = 0.5 * (1.0 - phase.cos());
            *w = hann.sqrt();
        }

        Ok(Self {
            session,
            conv_cache: vec![0.0; CONV_SIZE],
            tra_cache: vec![0.0; TRA_SIZE],
            inter_cache: vec![0.0; INTER_SIZE],
            input_spec_buf: vec![0.0; SPEC_INPUT_SIZE],
            window,
            fft,
            ifft,
            analysis_ring: [0.0; GTCRN_NFFT],
            fft_scratch: vec![0.0; GTCRN_NFFT],
            spec_scratch: vec![Complex::new(0.0, 0.0); GTCRN_FREQ_BINS],
            ifft_scratch: vec![0.0; GTCRN_NFFT],
            overlap_buf: [0.0; GTCRN_NFFT],
            pending: Vec::with_capacity(GTCRN_NFFT * 4),
        })
    }

    /// Reset only recurrent caches (after long silence) while preserving STFT cadence.
    pub fn reset_recurrent_state(&mut self) {
        self.conv_cache.fill(0.0);
        self.tra_cache.fill(0.0);
        self.inter_cache.fill(0.0);
    }

    /// Full reset of recurrent caches and STFT overlap buffers.
    pub fn reset(&mut self) {
        self.reset_recurrent_state();
        self.analysis_ring.fill(0.0);
        self.overlap_buf.fill(0.0);
        self.pending.clear();
    }

    /// Push arbitrary 16kHz samples and append denoised 16kHz samples into `out`.
    pub fn push_into(&mut self, samples_16k: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.pending.extend_from_slice(samples_16k);
        let mut consumed = 0usize;

        while self.pending.len() - consumed >= GTCRN_HOP {
            // Shift analysis buffer left by HOP and copy new HOP samples
            self.analysis_ring.copy_within(GTCRN_HOP.., 0);
            self.analysis_ring[GTCRN_NFFT - GTCRN_HOP..]
                .copy_from_slice(&self.pending[consumed..consumed + GTCRN_HOP]);
            consumed += GTCRN_HOP;

            // Windowed forward FFT
            for i in 0..GTCRN_NFFT {
                self.fft_scratch[i] = self.analysis_ring[i] * self.window[i];
            }
            self.fft
                .process(&mut self.fft_scratch, &mut self.spec_scratch)
                .map_err(|e| format!("GTCRN 正向 FFT 失败: {e}"))?;

            for (i, c) in self.spec_scratch.iter().enumerate() {
                self.input_spec_buf[i * 2] = c.re;
                self.input_spec_buf[i * 2 + 1] = c.im;
            }

            // Run GTCRN ONNX inference
            let input_t = TensorRef::from_array_view((
                [1usize, GTCRN_FREQ_BINS, 1, 2],
                &self.input_spec_buf[..],
            ))
            .map_err(|e| format!("GTCRN input 张量失败: {e}"))?;
            let conv_t =
                TensorRef::from_array_view(([2usize, 1, 16, 16, 33], &self.conv_cache[..]))
                    .map_err(|e| format!("GTCRN conv 张量失败: {e}"))?;
            let tra_t = TensorRef::from_array_view(([2usize, 3, 1, 1, 16], &self.tra_cache[..]))
                .map_err(|e| format!("GTCRN tra 张量失败: {e}"))?;
            let inter_t =
                TensorRef::from_array_view(([2usize, 1, 33, 16], &self.inter_cache[..]))
                    .map_err(|e| format!("GTCRN inter 张量失败: {e}"))?;

            let outputs = self
                .session
                .run(ort::inputs![input_t, conv_t, tra_t, inter_t])
                .map_err(|e| format!("GTCRN 推理失败: {e}"))?;

            let (_, enh_data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 GTCRN enh 失败: {e}"))?;
            let (_, conv_out) = outputs[1]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 GTCRN conv_out 失败: {e}"))?;
            let (_, tra_out) = outputs[2]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 GTCRN tra_out 失败: {e}"))?;
            let (_, inter_out) = outputs[3]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 GTCRN inter_out 失败: {e}"))?;

            if conv_out.len() == CONV_SIZE {
                self.conv_cache.copy_from_slice(conv_out);
            }
            if tra_out.len() == TRA_SIZE {
                self.tra_cache.copy_from_slice(tra_out);
            }
            if inter_out.len() == INTER_SIZE {
                self.inter_cache.copy_from_slice(inter_out);
            }

            // Reconstruct complex spectrum
            for i in 0..GTCRN_FREQ_BINS {
                let re = enh_data.get(i * 2).copied().unwrap_or(0.0);
                let im = enh_data.get(i * 2 + 1).copied().unwrap_or(0.0);
                self.spec_scratch[i] = Complex::new(re, im);
            }
            self.spec_scratch[0].im = 0.0;
            self.spec_scratch[GTCRN_FREQ_BINS - 1].im = 0.0;

            // Inverse FFT + synthesis window + overlap-add
            self.ifft
                .process(&mut self.spec_scratch, &mut self.ifft_scratch)
                .map_err(|e| format!("GTCRN 逆向 FFT 失败: {e}"))?;

            let scale = 1.0 / GTCRN_NFFT as f32;
            for i in 0..GTCRN_NFFT {
                self.overlap_buf[i] += self.ifft_scratch[i] * scale * self.window[i];
            }

            out.extend_from_slice(&self.overlap_buf[..GTCRN_HOP]);
            self.overlap_buf.copy_within(GTCRN_HOP.., 0);
            self.overlap_buf[GTCRN_NFFT - GTCRN_HOP..].fill(0.0);
        }

        if consumed > 0 {
            let remaining = self.pending.len() - consumed;
            self.pending.copy_within(consumed.., 0);
            self.pending.truncate(remaining);
        }

        Ok(())
    }
}
