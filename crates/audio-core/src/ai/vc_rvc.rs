//! Pure-Rust RVC v2 ONNX streaming voice conversion engine + SOLA stitching + GPU/CPU EP.
//! Reference: https://github.com/Ramo-Inc/rvc-realtime
//!
//! Pipeline (per streaming block):
//! `48kHz -> rubato 16kHz -> Silero VAD gate (skip on silence) -> ContentVec 768 + RMVPE F0`
//! `-> RVC v2 Generator ONNX -> RMS envelope mix -> SOLA stitcher -> rubato 48kHz`
//!
//! Strict safety rules:
//! - Never hardcodes/guesses ONNX tensor names: inspects `session.inputs`/`session.outputs`
//!   dynamically and returns clear Chinese diagnostics on incompatible `.onnx` models.
//! - Windows tries DirectML Execution Provider first (RTX 3060 without CUDA Toolkit),
//!   falling back cleanly to CPU; macOS/Linux use CPU with zero `nvcc` build dependency.
//! - Real-time callback (`process_in_place`) is 100% lock-free & allocation-free.

use super::vad::{SileroVad, VadDecision, VAD_CHUNK_SAMPLES};
use super::VoiceConverter;
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::{TensorRef, Value};
use realfft::{num_complex::Complex, RealFftPlanner};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{FftFixedIn, Resampler};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const VC_INTERNAL_RATE: u32 = 16_000;
const RING_CAPACITY_48K: usize = 32_768; // ~680ms @ 48kHz
const MAX_RT_BLOCK: usize = 4096;
const CROSSFADE_STEP: f32 = 1.0 / 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionBackend {
    DirectMl,
    Cuda,
    Cpu,
}

impl ExecutionBackend {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::DirectMl => 1,
            Self::Cuda => 2,
            Self::Cpu => 0,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::DirectMl,
            2 => Self::Cuda,
            _ => Self::Cpu,
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::DirectMl => "DirectML GPU",
            Self::Cuda => "CUDA",
            Self::Cpu => "CPU",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VcQualityPreset {
    /// 竞技低延迟 (~100ms)
    LowLatency,
    /// 均衡自然 (~160ms)
    Balanced,
    /// 对话高保真 (~240ms)
    HighFidelity,
}

impl Default for VcQualityPreset {
    fn default() -> Self {
        Self::Balanced
    }
}

impl VcQualityPreset {
    /// Returns `(block_ms, context_ms, sola_buffer_ms, sola_search_ms)`.
    pub fn window_params_ms(self) -> (usize, usize, usize, usize) {
        match self {
            Self::LowLatency => (80, 120, 24, 10),
            Self::Balanced => (120, 200, 32, 12),
            Self::HighFidelity => (180, 300, 40, 16),
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::LowLatency => 0,
            Self::Balanced => 1,
            Self::HighFidelity => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::LowLatency,
            2 => Self::HighFidelity,
            _ => Self::Balanced,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VcRuntimeParams {
    /// Semitone pitch shift (-12..=+16, male->female default +12)
    pub pitch_semitones: f32,
    /// RMS loudness envelope mix (0.0..=1.0, default 0.25 preserves natural dynamics)
    pub rms_mix: f32,
    /// Latency/quality preset
    pub quality_preset: VcQualityPreset,
    /// Chain V2 voice isolation (VoxLock) before VC to filter roommates
    pub with_isolation: bool,
    /// Selected `.onnx` voice filename inside `models/voices/`
    pub selected_voice: Option<String>,
    /// High-pitch protection (0.0..=0.5, default 0.33)
    #[serde(default = "default_protect")]
    pub protect: f32,
}

fn default_protect() -> f32 {
    0.33
}

impl Default for VcRuntimeParams {
    fn default() -> Self {
        Self {
            pitch_semitones: 12.0,
            rms_mix: 0.25,
            quality_preset: VcQualityPreset::Balanced,
            with_isolation: true,
            selected_voice: None,
            protect: 0.33,
        }
    }
}

/// Optional sidecar JSON metadata for a voice model (`<voice>.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSidecarMeta {
    pub display_name: Option<String>,
    pub default_pitch: Option<f32>,
    pub sample_rate: Option<u32>,
    pub notes: Option<String>,
}

/// Scanned `.onnx` voice model entry inside `models/voices/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceModelInfo {
    pub filename: String,
    pub display_name: String,
    pub path: String,
    pub bytes: u64,
    pub default_pitch: f32,
    pub sample_rate: u32,
    pub has_f0: bool,
    pub feature_dim: usize,
    pub compatible: bool,
    pub error: Option<String>,
}

/// Dynamically discovered ONNX tensor contract for an RVC voice generator `.onnx`.
#[derive(Debug, Clone)]
pub struct RvcVoiceContract {
    pub feature_input: String,
    pub feature_dim: usize,
    pub length_input: Option<String>,
    pub pitch_input: Option<String>,
    pub pitchf_input: Option<String>,
    pub speaker_input: Option<String>,
    pub rnd_input: Option<String>,
    pub audio_output: String,
}

/// Validate and extract tensor names & dimensions from an arbitrary RVC `.onnx` session.
/// Never guesses tensor names: inspects actual `inputs` and `outputs` metadata.
pub fn validate_rvc_contract(
    inputs: &[(String, Vec<i64>)],
    outputs: &[(String, Vec<i64>)],
) -> Result<RvcVoiceContract, String> {
    if inputs.is_empty() || outputs.is_empty() {
        return Err("ONNX 模型缺少输入或输出张量定义。".into());
    }

    let mut feature_input: Option<(String, usize)> = None;
    let mut length_input: Option<String> = None;
    let mut pitch_input: Option<String> = None;
    let mut pitchf_input: Option<String> = None;
    let mut speaker_input: Option<String> = None;
    let mut rnd_input: Option<String> = None;

    for (name, dims) in inputs {
        let lower = name.to_ascii_lowercase();
        if lower == "phone" || lower == "feats" || lower == "features" || lower.contains("hubert") {
            if dims.len() != 3 {
                return Err(format!(
                    "特征输入张量 `{name}` 维度不兼容：需要 3 维 [1, T, 768/256]，实际为 {:?}",
                    dims
                ));
            }
            let dim = match dims[2] {
                768 => 768,
                256 => 256,
                d if d <= 0 => 768, // dynamic last dim defaults to RVC v2 768
                other => {
                    return Err(format!(
                        "特征输入张量 `{name}` 特征维度为 {other}，当前仅支持 RVC v2 (768) 或 RVC v1 (256)。"
                    ));
                }
            };
            feature_input = Some((name.clone(), dim));
        } else if lower == "phone_lengths" || lower == "lengths" || lower == "p_len" {
            length_input = Some(name.clone());
        } else if lower == "pitch" || lower == "f0" {
            pitch_input = Some(name.clone());
        } else if lower == "pitchf" || lower == "nsff0" || lower == "f0f" {
            pitchf_input = Some(name.clone());
        } else if lower == "ds" || lower == "sid" || lower == "speaker_id" {
            speaker_input = Some(name.clone());
        } else if lower == "rnd" || lower == "noise" {
            rnd_input = Some(name.clone());
        }
    }

    let (feat_name, feat_dim) = feature_input.ok_or_else(|| {
        let found: Vec<&str> = inputs.iter().map(|(n, _)| n.as_str()).collect();
        format!(
            "不兼容的 RVC ONNX 模型：未找到特征输入张量（期望 phone / feats / features），实际输入为 {:?}",
            found
        )
    })?;

    let (audio_out_name, out_dims) = &outputs[0];
    if out_dims.is_empty() || out_dims.len() > 3 {
        return Err(format!(
            "不兼容的 RVC ONNX 输出 `{audio_out_name}`：期望 1~3 维音频波形，实际维度 {:?}",
            out_dims
        ));
    }

    Ok(RvcVoiceContract {
        feature_input: feat_name,
        feature_dim: feat_dim,
        length_input,
        pitch_input,
        pitchf_input,
        speaker_input,
        rnd_input,
        audio_output: audio_out_name.clone(),
    })
}

fn extract_session_io_meta(session: &Session) -> (Vec<(String, Vec<i64>)>, Vec<(String, Vec<i64>)>) {
    let inputs = session
        .inputs
        .iter()
        .map(|i| {
            let dims = i
                .input_type
                .tensor_shape()
                .map(|s| s.iter().copied().collect::<Vec<i64>>())
                .unwrap_or_default();
            (i.name.clone(), dims)
        })
        .collect();
    let outputs = session
        .outputs
        .iter()
        .map(|o| {
            let dims = o
                .output_type
                .tensor_shape()
                .map(|s| s.iter().copied().collect::<Vec<i64>>())
                .unwrap_or_default();
            (o.name.clone(), dims)
        })
        .collect();
    (inputs, outputs)
}

/// Build an ORT session preferring DirectML GPU on Windows, with automatic fallback to CPU.
pub fn open_vc_session(model_path: &Path, cpu_threads: usize) -> Result<(Session, ExecutionBackend), String> {
    super::ensure_ort_initialized()?;
    let threads = cpu_threads.clamp(1, 4);

    #[cfg(target_os = "windows")]
    {
        use ort::execution_providers::DirectMLExecutionProvider;
        let dml_attempt = Session::builder()
            .and_then(|b| b.with_optimization_level(GraphOptimizationLevel::Level3))
            .and_then(|b| b.with_intra_threads(threads))
            .and_then(|b| b.with_inter_threads(1))
            .and_then(|b| b.with_execution_providers([DirectMLExecutionProvider::default().build()]))
            .and_then(|b| b.commit_from_file(model_path));
        if let Ok(session) = dml_attempt {
            return Ok((session, ExecutionBackend::DirectMl));
        }
    }

    let session = Session::builder()
        .map_err(|e| format!("创建 ONNX SessionBuilder 失败: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| format!("设置 ONNX 优化级别失败: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| format!("设置 ONNX 线程数失败: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| format!("设置 ONNX inter 线程失败: {e}"))?
        .commit_from_file(model_path)
        .map_err(|e| format!("加载 ONNX 模型失败 ({}): {e}", model_path.display()))?;

    Ok((session, ExecutionBackend::Cpu))
}

/// Inspect a `.onnx` voice file dynamically without guessing tensor names.
pub fn inspect_rvc_voice_model(path: &Path) -> Result<RvcVoiceContract, String> {
    let (session, _) = open_vc_session(path, 1)?;
    let (inputs, outputs) = extract_session_io_meta(&session);
    validate_rvc_contract(&inputs, &outputs)
}

/// Scan `models/voices/` for `.onnx` voice models and read optional sidecar `.json` metadata.
pub fn scan_voice_models(voices_dir: &Path) -> Vec<VoiceModelInfo> {
    let Ok(entries) = std::fs::read_dir(voices_dir) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_onnx = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("onnx"));
        if !is_onnx {
            continue;
        }
        let filename = match path.file_name().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&filename)
            .to_string();
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);

        let sidecar: VoiceSidecarMeta = std::fs::read_to_string(path.with_extension("json"))
            .ok()
            .and_then(|txt| serde_json::from_str(&txt).ok())
            .unwrap_or_default();

        let (compatible, has_f0, feature_dim, error) = match inspect_rvc_voice_model(&path) {
            Ok(contract) => (
                true,
                contract.pitch_input.is_some() && contract.pitchf_input.is_some(),
                contract.feature_dim,
                None,
            ),
            Err(err) => (false, false, 768, Some(err)),
        };

        let sample_rate = sidecar.sample_rate.unwrap_or_else(|| {
            let lower = filename.to_ascii_lowercase();
            if lower.contains("32k") {
                32_000
            } else if lower.contains("48k") {
                48_000
            } else {
                40_000
            }
        });

        list.push(VoiceModelInfo {
            filename,
            display_name: sidecar.display_name.unwrap_or(stem),
            path: path.to_string_lossy().into_owned(),
            bytes,
            default_pitch: sidecar.default_pitch.unwrap_or(12.0),
            sample_rate,
            has_f0,
            feature_dim,
            compatible,
            error,
        });
    }
    list.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    list
}

/// Synchronized Overlap-Add (SOLA) stitcher for seamless frame-boundary joining without clicks.
pub struct SolaStitcher {
    sola_buffer: Vec<f32>,
    fade_in: Vec<f32>,
    fade_out: Vec<f32>,
    search_len: usize,
}

impl SolaStitcher {
    pub fn new(buffer_len: usize, search_len: usize) -> Self {
        let buf_len = buffer_len.max(16);
        let mut fade_in = Vec::with_capacity(buf_len);
        let mut fade_out = Vec::with_capacity(buf_len);
        for i in 0..buf_len {
            let t = i as f32 / buf_len as f32;
            let s = (0.5 * PI * t).sin();
            let fin = s * s;
            fade_in.push(fin);
            fade_out.push(1.0 - fin);
        }
        Self {
            sola_buffer: vec![0.0f32; buf_len],
            fade_in,
            fade_out,
            search_len: search_len.max(1),
        }
    }

    pub fn buffer_len(&self) -> usize {
        self.sola_buffer.len()
    }

    pub fn search_len(&self) -> usize {
        self.search_len
    }

    pub fn reset(&mut self) {
        self.sola_buffer.fill(0.0);
    }

    /// Stitch `candidate` (length >= `block_len + buffer_len + search_len`) into `out_block` (`block_len`).
    /// Guarantees finite output (no NaN/Inf) and smooth crossfaded frame boundaries.
    pub fn stitch(&mut self, candidate: &[f32], block_len: usize, out_block: &mut Vec<f32>) {
        out_block.clear();
        out_block.reserve(block_len);

        let sb = self.sola_buffer.len();
        if candidate.len() < block_len + sb {
            for i in 0..block_len {
                let c = candidate.get(i).copied().unwrap_or(0.0);
                let clean = if c.is_finite() { c } else { 0.0 };
                let s = if i < sb {
                    clean * self.fade_in[i] + self.sola_buffer[i] * self.fade_out[i]
                } else {
                    clean
                };
                out_block.push(s);
            }
            self.sola_buffer.fill(0.0);
            return;
        }

        let max_offset = self
            .search_len
            .min(candidate.len().saturating_sub(block_len + sb));

        let mut best_offset = 0usize;
        let mut best_score = f64::NEG_INFINITY;

        for off in 0..=max_offset {
            let mut num = 0.0f64;
            let mut den = 1e-8f64;
            for i in 0..sb {
                let c = candidate[off + i];
                let c = if c.is_finite() { c as f64 } else { 0.0 };
                let b = self.sola_buffer[i] as f64;
                num += c * b;
                den += c * c;
            }
            let score = num / den.sqrt();
            if score > best_score {
                best_score = score;
                best_offset = off;
            }
        }

        let aligned = &candidate[best_offset..];
        for i in 0..block_len {
            let c = aligned[i];
            let clean = if c.is_finite() { c } else { 0.0 };
            let s = if i < sb {
                clean * self.fade_in[i] + self.sola_buffer[i] * self.fade_out[i]
            } else {
                clean
            };
            out_block.push(s);
        }

        for i in 0..sb {
            let tail = aligned[block_len + i];
            self.sola_buffer[i] = if tail.is_finite() { tail } else { 0.0 };
        }
    }

    /// Emit a smooth fade-out silence block when Silero VAD skips inference.
    pub fn emit_silence_block(&mut self, block_len: usize, out_block: &mut Vec<f32>) {
        out_block.clear();
        out_block.resize(block_len, 0.0);
        let sb = self.sola_buffer.len().min(block_len);
        for i in 0..sb {
            out_block[i] = self.sola_buffer[i] * self.fade_out[i];
        }
        self.sola_buffer.fill(0.0);
    }
}

/// Blend synthesized waveform loudness envelope with input speech RMS envelope.
/// `rms_mix = 0.0` matches input envelope fully; `rms_mix = 1.0` keeps pure model envelope.
pub fn apply_rms_mix(input: &[f32], synth: &mut [f32], rms_mix: f32, hop: usize) {
    let mix = rms_mix.clamp(0.0, 1.0);
    if mix >= 0.999 || synth.is_empty() || input.is_empty() {
        return;
    }
    let frame = (hop * 4).max(64);
    let rms_in = compute_rms_curve(input, frame, hop.max(16));
    let rms_out = compute_rms_curve(synth, frame, hop.max(16));
    let env_in = interp_linear(&rms_in, synth.len());
    let env_out = interp_linear(&rms_out, synth.len());
    let exp = 1.0 - mix;

    for i in 0..synth.len() {
        let ratio = (env_in[i] / env_out[i].max(1e-3)).clamp(0.1, 4.0);
        let scale = ratio.powf(exp);
        let y = synth[i] * scale;
        synth[i] = if y.is_finite() { y } else { 0.0 };
    }
}

fn compute_rms_curve(y: &[f32], frame: usize, hop: usize) -> Vec<f32> {
    let pad = frame / 2;
    let padded = y.len() + 2 * pad;
    let n = 1 + padded.saturating_sub(frame) / hop;
    (0..n.max(1))
        .map(|i| {
            let mut acc = 0.0f64;
            for k in 0..frame {
                let idx = i * hop + k;
                let v = if idx < pad || idx >= pad + y.len() {
                    0.0
                } else {
                    y[idx - pad] as f64
                };
                acc += v * v;
            }
            (acc / frame as f64).sqrt() as f32
        })
        .collect()
}

fn interp_linear(curve: &[f32], target_len: usize) -> Vec<f32> {
    if curve.is_empty() {
        return vec![0.0; target_len];
    }
    if curve.len() == 1 || target_len <= 1 {
        return vec![curve[0]; target_len];
    }
    let scale = (curve.len() - 1) as f32 / (target_len - 1) as f32;
    (0..target_len)
        .map(|i| {
            let pos = scale * i as f32;
            let i0 = (pos.floor() as usize).min(curve.len() - 1);
            let i1 = (i0 + 1).min(curve.len() - 1);
            let frac = pos - i0 as f32;
            curve[i0] * (1.0 - frac) + curve[i1] * frac
        })
        .collect()
}

/// RMVPE local-average-cents pitch decoding (`hidden`: `[frames, 360]` -> F0 in Hz, 0 = unvoiced).
pub fn rmvpe_decode(hidden: &[f32], frames: usize, threshold: f32) -> Vec<f32> {
    const BINS: usize = 360;
    let cents_pad = |k: usize| -> f64 {
        if (4..4 + BINS).contains(&k) {
            20.0 * (k - 4) as f64 + 1997.3794084376191
        } else {
            0.0
        }
    };
    (0..frames)
        .map(|f| {
            let start = f * BINS;
            if start + BINS > hidden.len() {
                return 0.0;
            }
            let row = &hidden[start..start + BINS];
            let (mut center, mut maxv) = (0usize, f32::NEG_INFINITY);
            for (i, &v) in row.iter().enumerate() {
                if v > maxv {
                    maxv = v;
                    center = i;
                }
            }
            if maxv <= threshold {
                return 0.0;
            }
            let (mut prod, mut weight) = (0.0f64, 0.0f64);
            for k in center..center + 9 {
                let s = if (4..4 + BINS).contains(&k) {
                    row[k - 4] as f64
                } else {
                    0.0
                };
                prod += s * cents_pad(k);
                weight += s;
            }
            if weight <= 1e-12 {
                return 0.0;
            }
            let cents = prod / weight;
            let f0 = 10.0 * 2.0f64.powf(cents / 1200.0);
            if f0 <= 10.01 { 0.0 } else { f0 as f32 }
        })
        .collect()
}

/// Shift F0 by `pitch_semitones` and quantize into RVC coarse pitch (`1..=255` i64) + continuous `f0` (f32).
pub fn f0_post(mut f0: Vec<f32>, pitch_semitones: f32) -> (Vec<i64>, Vec<f32>) {
    let f0_min = 50.0f32;
    let f0_max = 1100.0f32;
    let factor = 2.0f32.powf(pitch_semitones.clamp(-24.0, 24.0) / 12.0);
    for v in &mut f0 {
        if *v > 0.0 {
            *v *= factor;
        }
    }
    let mel_min = 1127.0 * (1.0 + f0_min / 700.0).ln();
    let mel_max = 1127.0 * (1.0 + f0_max / 700.0).ln();
    let coarse = f0
        .iter()
        .map(|&v| {
            let mut mel = 1127.0 * (1.0 + v / 700.0).ln();
            if mel > 0.0 {
                mel = (mel - mel_min) * 254.0 / (mel_max - mel_min) + 1.0;
            }
            mel.clamp(1.0, 255.0).round() as i64
        })
        .collect();
    (coarse, f0)
}

/// Filter isolated single-frame F0 glitches and soft-limit sharp high-pitch spikes with tanh.
pub fn apply_high_pitch_protection(f0: &mut [f32], protect: f32) {
    let protect = protect.clamp(0.0, 0.5);
    if protect <= 0.0 || f0.is_empty() {
        return;
    }

    if f0.len() >= 3 {
        let orig = f0.to_vec();
        for i in 1..(f0.len() - 1) {
            if orig[i] > 0.0 && orig[i - 1] <= 0.0 && orig[i + 1] <= 0.0 {
                f0[i] = 0.0;
            }
        }
    }

    let ceiling = 780.0 - protect * 420.0;
    let headroom = 160.0f32;
    for v in f0.iter_mut() {
        if *v > ceiling {
            let excess = *v - ceiling;
            *v = ceiling + headroom * (excess / headroom).tanh();
        }
    }
}

/// 128-bin log-mel spectrogram matching RMVPE (16kHz, n_fft=1024, hop=160, fmin=30, fmax=8000).
struct RmvpeMelExtractor {
    fft: Arc<dyn realfft::RealToComplex<f32>>,
    window: [f32; 1024],
    mel_basis: Vec<[f32; 513]>, // 128 x 513
}

impl RmvpeMelExtractor {
    fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(1024);
        let mut window = [0.0f32; 1024];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / 1024.0).cos());
        }
        let mel_basis = build_mel_filterbank(16_000.0, 1024, 128, 30.0, 8000.0);
        Self {
            fft,
            window,
            mel_basis,
        }
    }

    /// Returns `(mel_flat [128 * padded_frames], orig_frames, padded_frames)`.
    fn compute(&self, audio_16k: &[f32]) -> (Vec<f32>, usize, usize) {
        let hop = 160usize;
        let n_fft = 1024usize;
        let pad = n_fft / 2;
        let orig_frames = (audio_16k.len() / hop) + 1;
        // RMVPE U-Net requires time frames to be a multiple of 32
        let padded_frames = ((orig_frames + 31) / 32) * 32;

        let mut mel = vec![-11.512925f32; 128 * padded_frames]; // ln(1e-5)
        let mut time_buf = vec![0.0f32; n_fft];
        let mut spec_buf = vec![Complex::new(0.0f32, 0.0); 513];

        for f in 0..orig_frames {
            let center = f * hop;
            for i in 0..n_fft {
                let idx = center as isize + i as isize - pad as isize;
                let s = if idx >= 0 && (idx as usize) < audio_16k.len() {
                    audio_16k[idx as usize]
                } else {
                    0.0
                };
                time_buf[i] = s * self.window[i];
            }
            if self.fft.process(&mut time_buf, &mut spec_buf).is_ok() {
                let mut mag = [0.0f32; 513];
                for (b, c) in spec_buf.iter().enumerate() {
                    mag[b] = (c.re * c.re + c.im * c.im).sqrt();
                }
                for m in 0..128 {
                    let mut sum = 0.0f32;
                    let row = &self.mel_basis[m];
                    for b in 0..513 {
                        sum += row[b] * mag[b];
                    }
                    mel[m * padded_frames + f] = sum.max(1e-5).ln();
                }
            }
        }
        (mel, orig_frames, padded_frames)
    }
}

fn hz_to_mel(hz: f32) -> f32 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f32) -> f32 {
    700.0 * (10.0f32.powf(mel / 2595.0) - 1.0)
}

fn build_mel_filterbank(sr: f32, n_fft: usize, n_mels: usize, fmin: f32, fmax: f32) -> Vec<[f32; 513]> {
    let n_bins = n_fft / 2 + 1;
    let m_min = hz_to_mel(fmin);
    let m_max = hz_to_mel(fmax);
    let mut points = Vec::with_capacity(n_mels + 2);
    for i in 0..(n_mels + 2) {
        let m = m_min + (m_max - m_min) * (i as f32 / (n_mels + 1) as f32);
        points.push(mel_to_hz(m));
    }
    let mut bank = vec![[0.0f32; 513]; n_mels];
    for m in 0..n_mels {
        let f_left = points[m];
        let f_center = points[m + 1];
        let f_right = points[m + 2];
        let norm = 2.0 / (f_right - f_left).max(1e-6);
        for b in 0..n_bins {
            let freq = b as f32 * sr / n_fft as f32;
            let w = if freq >= f_left && freq <= f_center {
                (freq - f_left) / (f_center - f_left).max(1e-6)
            } else if freq > f_center && freq <= f_right {
                (f_right - freq) / (f_right - f_center).max(1e-6)
            } else {
                0.0
            };
            bank[m][b] = w * norm;
        }
    }
    bank
}

/// Shared lock-free telemetry & runtime parameters for the V3 RVC worker.
pub struct V3SharedState {
    pub vc_ready: AtomicBool,
    pub backend: AtomicU8,
    pub vc_frame_us: AtomicU32,
    pub pitch_bits: AtomicU32,
    pub rms_mix_bits: AtomicU32,
    pub protect_bits: AtomicU32,
    pub quality_preset: AtomicU8,
    pub with_isolation: AtomicBool,
    pub vad_skipped_frames: AtomicU32,
    pub last_error: Mutex<Option<String>>,
}

impl Default for V3SharedState {
    fn default() -> Self {
        Self {
            vc_ready: AtomicBool::new(false),
            backend: AtomicU8::new(ExecutionBackend::Cpu.as_u8()),
            vc_frame_us: AtomicU32::new(0),
            pitch_bits: AtomicU32::new(12.0f32.to_bits()),
            rms_mix_bits: AtomicU32::new(0.25f32.to_bits()),
            protect_bits: AtomicU32::new(0.33f32.to_bits()),
            quality_preset: AtomicU8::new(VcQualityPreset::Balanced.as_u8()),
            with_isolation: AtomicBool::new(true),
            vad_skipped_frames: AtomicU32::new(0),
            last_error: Mutex::new(None),
        }
    }
}

impl V3SharedState {
    pub fn apply_params(&self, p: &VcRuntimeParams) {
        self.pitch_bits
            .store(p.pitch_semitones.clamp(-12.0, 16.0).to_bits(), Ordering::Relaxed);
        self.rms_mix_bits
            .store(p.rms_mix.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.quality_preset
            .store(p.quality_preset.as_u8(), Ordering::Relaxed);
        self.protect_bits
            .store(p.protect.clamp(0.0, 0.5).to_bits(), Ordering::Relaxed);
        self.with_isolation.store(p.with_isolation, Ordering::Relaxed);
    }

    pub fn is_ready(&self) -> bool {
        self.vc_ready.load(Ordering::Relaxed)
    }

    pub fn backend(&self) -> ExecutionBackend {
        ExecutionBackend::from_u8(self.backend.load(Ordering::Relaxed))
    }

    pub fn vc_frame_ms(&self) -> f32 {
        self.vc_frame_us.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn pitch_semitones(&self) -> f32 {
        f32::from_bits(self.pitch_bits.load(Ordering::Relaxed))
    }

    pub fn rms_mix(&self) -> f32 {
        f32::from_bits(self.rms_mix_bits.load(Ordering::Relaxed))
    }

    pub fn protect(&self) -> f32 {
        f32::from_bits(self.protect_bits.load(Ordering::Relaxed))
    }

    pub fn quality_preset(&self) -> VcQualityPreset {
        VcQualityPreset::from_u8(self.quality_preset.load(Ordering::Relaxed))
    }

    pub fn with_isolation(&self) -> bool {
        self.with_isolation.load(Ordering::Relaxed)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_error(&self, err: Option<String>) {
        if let Ok(mut g) = self.last_error.lock() {
            *g = err;
        }
    }
}

/// Configuration for synchronous `RvcStreamProcessor`.
#[derive(Debug, Clone)]
pub struct RvcConfig {
    pub input_sample_rate: u32,
    pub voice_sample_rate: u32,
    pub models_dir: PathBuf,
    pub voice_model_path: PathBuf,
    pub pitch_semitones: f32,
    pub rms_mix: f32,
    pub quality_preset: VcQualityPreset,
    pub vad_threshold: f32,
}

/// Synchronous RVC v2 streaming processor (used both in real-time worker thread & `offline_test`).
pub struct RvcStreamProcessor {
    input_rate: u32,
    voice_rate: u32,
    backend: ExecutionBackend,
    vad: Option<SileroVad>,
    contentvec: Session,
    contentvec_in: String,
    contentvec_rank: usize,
    contentvec_out: String,
    rmvpe: Session,
    rmvpe_in: String,
    rmvpe_out: String,
    rmvpe_mel: RmvpeMelExtractor,
    generator: Session,
    contract: RvcVoiceContract,
    sola: SolaStitcher,
    history_16k: Vec<f32>,
    pending_16k: Vec<f32>,
    block_16k: usize,
    context_16k: usize,
    pitch_semitones: f32,
    rms_mix: f32,
    protect: f32,
    downsampler: Option<FftFixedIn<f32>>,
    upsampler: Option<FftFixedIn<f32>>,
    down_pending: Vec<f32>,
    down_in_buf: Vec<Vec<f32>>,
    down_out_buf: Vec<Vec<f32>>,
    up_pending: Vec<f32>,
    up_in_buf: Vec<Vec<f32>>,
    up_out_buf: Vec<Vec<f32>>,
    pub skipped_silent_blocks: usize,
    pub inferred_blocks: usize,
    rng_state: u64,
}

impl RvcStreamProcessor {
    pub fn from_config(cfg: &RvcConfig) -> Result<Self, String> {
        let contentvec_path = cfg.models_dir.join("contentvec_768.onnx");
        let rmvpe_path = cfg.models_dir.join("rmvpe.onnx");
        let vad_path = cfg.models_dir.join("silero_vad.onnx");

        if !contentvec_path.is_file() {
            return Err("缺少基础特征模型 contentvec_768.onnx，请先一键下载 RVC 基础引擎。".into());
        }
        if !rmvpe_path.is_file() {
            return Err("缺少音高提取模型 rmvpe.onnx，请先一键下载 RVC 基础引擎。".into());
        }
        if !cfg.voice_model_path.is_file() {
            return Err(format!(
                "找不到音色模型 {}，请先导入或选择有效的 .onnx 音色文件。",
                cfg.voice_model_path.display()
            ));
        }

        let (contentvec, backend_cv) = open_vc_session(&contentvec_path, 2)?;
        let (cv_in_meta, cv_out_meta) = extract_session_io_meta(&contentvec);
        let (cv_in, cv_dims) = cv_in_meta
            .first()
            .ok_or("contentvec_768.onnx 缺少输入张量定义")?;
        let (cv_out, _) = cv_out_meta
            .first()
            .ok_or("contentvec_768.onnx 缺少输出张量定义")?;

        let (rmvpe, _) = open_vc_session(&rmvpe_path, 2)?;
        let (rm_in_meta, rm_out_meta) = extract_session_io_meta(&rmvpe);
        let (rm_in, _) = rm_in_meta
            .first()
            .ok_or("rmvpe.onnx 缺少输入张量定义")?;
        let (rm_out, _) = rm_out_meta
            .first()
            .ok_or("rmvpe.onnx 缺少输出张量定义")?;

        let (generator, backend_gen) = open_vc_session(&cfg.voice_model_path, 2)?;
        let (gen_in_meta, gen_out_meta) = extract_session_io_meta(&generator);
        let contract = validate_rvc_contract(&gen_in_meta, &gen_out_meta)?;

        let vad = if vad_path.is_file() {
            Some(SileroVad::from_file(&vad_path, cfg.vad_threshold)?)
        } else {
            None
        };

        let (block_ms, context_ms, sola_buf_ms, sola_search_ms) =
            cfg.quality_preset.window_params_ms();
        let block_16k = (VC_INTERNAL_RATE as usize * block_ms) / 1000;
        let context_16k = (VC_INTERNAL_RATE as usize * context_ms) / 1000;
        let sola_buf = (cfg.voice_sample_rate as usize * sola_buf_ms) / 1000;
        let sola_search = (cfg.voice_sample_rate as usize * sola_search_ms) / 1000;

        let down_chunk = ((cfg.input_sample_rate as usize) / 100).max(160);
        let (downsampler, down_in_buf, down_out_buf) = if cfg.input_sample_rate == VC_INTERNAL_RATE
        {
            (None, Vec::new(), Vec::new())
        } else {
            let r = FftFixedIn::<f32>::new(
                cfg.input_sample_rate as usize,
                VC_INTERNAL_RATE as usize,
                down_chunk,
                2,
                1,
            )
            .map_err(|e| format!("初始化 V3 降采样器失败: {e}"))?;
            let ob = r.output_buffer_allocate(true);
            (Some(r), vec![vec![0.0f32; down_chunk]], ob)
        };

        let up_chunk = ((cfg.voice_sample_rate as usize) / 100).max(160);
        let (upsampler, up_in_buf, up_out_buf) = if cfg.voice_sample_rate == cfg.input_sample_rate {
            (None, Vec::new(), Vec::new())
        } else {
            let r = FftFixedIn::<f32>::new(
                cfg.voice_sample_rate as usize,
                cfg.input_sample_rate as usize,
                up_chunk,
                2,
                1,
            )
            .map_err(|e| format!("初始化 V3 升采样器失败: {e}"))?;
            let ob = r.output_buffer_allocate(true);
            (Some(r), vec![vec![0.0f32; up_chunk]], ob)
        };

        let backend = if backend_gen != ExecutionBackend::Cpu {
            backend_gen
        } else {
            backend_cv
        };

        Ok(Self {
            input_rate: cfg.input_sample_rate,
            voice_rate: cfg.voice_sample_rate,
            backend,
            vad,
            contentvec,
            contentvec_in: cv_in.clone(),
            contentvec_rank: cv_dims.len().max(2),
            contentvec_out: cv_out.clone(),
            rmvpe,
            rmvpe_in: rm_in.clone(),
            rmvpe_out: rm_out.clone(),
            rmvpe_mel: RmvpeMelExtractor::new(),
            generator,
            contract,
            sola: SolaStitcher::new(sola_buf, sola_search),
            history_16k: vec![0.0f32; context_16k + block_16k],
            pending_16k: Vec::with_capacity(block_16k * 4),
            block_16k,
            context_16k,
            pitch_semitones: cfg.pitch_semitones,
            rms_mix: cfg.rms_mix,
            protect: 0.33,
            downsampler,
            upsampler,
            down_pending: Vec::with_capacity(down_chunk * 4),
            down_in_buf,
            down_out_buf,
            up_pending: Vec::with_capacity(up_chunk * 4),
            up_in_buf,
            up_out_buf,
            skipped_silent_blocks: 0,
            inferred_blocks: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
        })
    }

    pub fn backend(&self) -> ExecutionBackend {
        self.backend
    }

    pub fn set_params(&mut self, pitch_semitones: f32, rms_mix: f32) {
        self.pitch_semitones = pitch_semitones.clamp(-12.0, 16.0);
        self.rms_mix = rms_mix.clamp(0.0, 1.0);
    }

    pub fn set_protect(&mut self, protect: f32) {
        self.protect = protect.clamp(0.0, 0.5);
    }

    pub fn reset(&mut self) {
        self.history_16k.fill(0.0);
        self.pending_16k.clear();
        self.down_pending.clear();
        self.up_pending.clear();
        self.sola.reset();
        if let Some(ref mut v) = self.vad {
            v.reset();
        }
    }

    fn next_gaussian(&mut self) -> f32 {
        // Fast deterministic Box-Muller PRNG for RVC generator `rnd` latent
        let mut next_u = || -> f32 {
            self.rng_state = self
                .rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let bits = (self.rng_state >> 40) as u32;
            ((bits as f32) + 1.0) / ((1u32 << 24) as f32 + 1.0)
        };
        let u1 = next_u().max(1e-7);
        let u2 = next_u();
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }

    fn is_block_speech(&mut self, block_16k: &[f32]) -> bool {
        // Fast RMS floor check first (-55 dBFS)
        let rms = (block_16k.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>()
            / block_16k.len().max(1) as f64)
            .sqrt() as f32;
        if rms < 0.0018 {
            return false;
        }
        if let Some(ref mut vad) = self.vad {
            let mut active = false;
            for sub in block_16k.chunks_exact(VAD_CHUNK_SAMPLES) {
                if let Ok((_, decision)) = vad.process_chunk_512(sub) {
                    if decision != VadDecision::Sleep {
                        active = true;
                    }
                }
            }
            return active;
        }
        true
    }

    /// Process mono samples at `input_rate` and append converted samples at `input_rate` to `out`.
    pub fn process_chunk(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        // 1. Downsample to 16kHz
        if let Some(ref mut ds) = self.downsampler {
            self.down_pending.extend_from_slice(input);
            let chunk_in = self.down_in_buf[0].len();
            let mut consumed = 0usize;
            while self.down_pending.len() - consumed >= chunk_in {
                self.down_in_buf[0].copy_from_slice(&self.down_pending[consumed..consumed + chunk_in]);
                consumed += chunk_in;
                let (_, n_out) = ds
                    .process_into_buffer(&self.down_in_buf, &mut self.down_out_buf, None)
                    .map_err(|e| format!("V3 降采样失败: {e}"))?;
                self.pending_16k.extend_from_slice(&self.down_out_buf[0][..n_out]);
            }
            if consumed > 0 {
                let rem = self.down_pending.len() - consumed;
                self.down_pending.copy_within(consumed.., 0);
                self.down_pending.truncate(rem);
            }
        } else {
            self.pending_16k.extend_from_slice(input);
        }

        // 2. Process full RVC blocks
        let voice_block_len = (self.block_16k * self.voice_rate as usize) / VC_INTERNAL_RATE as usize;
        let mut block_16k_buf = vec![0.0f32; self.block_16k];
        let mut stitched = Vec::with_capacity(voice_block_len);

        while self.pending_16k.len() >= self.block_16k {
            block_16k_buf.copy_from_slice(&self.pending_16k[..self.block_16k]);
            let rem = self.pending_16k.len() - self.block_16k;
            self.pending_16k.copy_within(self.block_16k.., 0);
            self.pending_16k.truncate(rem);

            // Shift context ring
            let keep = self.context_16k;
            self.history_16k.copy_within(self.block_16k.., 0);
            self.history_16k[keep..keep + self.block_16k].copy_from_slice(&block_16k_buf);

            // Hard Silero VAD gate: skip inference completely on silence (prevents electric noise)
            if !self.is_block_speech(&block_16k_buf) {
                self.skipped_silent_blocks += 1;
                self.sola.emit_silence_block(voice_block_len, &mut stitched);
            } else {
                self.inferred_blocks += 1;
                let synth_full = self.infer_rvc_window()?;
                let tail_need = voice_block_len + self.sola.buffer_len() + self.sola.search_len();
                let start = synth_full.len().saturating_sub(tail_need);
                let mut candidate = synth_full[start..].to_vec();
                let hop_voice = (self.voice_rate as usize / 100).max(160);
                apply_rms_mix(&block_16k_buf, &mut candidate, self.rms_mix, hop_voice);
                self.sola.stitch(&candidate, voice_block_len, &mut stitched);
            }

            // 3. Upsample voice_rate -> input_rate (e.g., 40kHz -> 48kHz)
            if let Some(ref mut us) = self.upsampler {
                self.up_pending.extend_from_slice(&stitched);
                let chunk_in = self.up_in_buf[0].len();
                let mut consumed = 0usize;
                while self.up_pending.len() - consumed >= chunk_in {
                    self.up_in_buf[0].copy_from_slice(&self.up_pending[consumed..consumed + chunk_in]);
                    consumed += chunk_in;
                    let (_, n_out) = us
                        .process_into_buffer(&self.up_in_buf, &mut self.up_out_buf, None)
                        .map_err(|e| format!("V3 升采样失败: {e}"))?;
                    out.extend_from_slice(&self.up_out_buf[0][..n_out]);
                }
                if consumed > 0 {
                    let rem = self.up_pending.len() - consumed;
                    self.up_pending.copy_within(consumed.., 0);
                    self.up_pending.truncate(rem);
                }
            } else {
                out.extend_from_slice(&stitched);
            }
        }

        Ok(())
    }

    fn infer_rvc_window(&mut self) -> Result<Vec<f32>, String> {
        let wav = &self.history_16k;

        // A. ContentVec 768 feature extraction (20ms stride -> upsample 2x to 10ms RVC frames)
        let cv_out = if self.contentvec_rank == 3 {
            let t = TensorRef::from_array_view(([1usize, 1, wav.len()], wav.as_slice()))
                .map_err(|e| format!("ContentVec 输入张量失败: {e}"))?;
            self.contentvec
                .run(ort::inputs![self.contentvec_in.as_str() => t])
                .map_err(|e| format!("ContentVec 推理失败: {e}"))?
        } else {
            let t = TensorRef::from_array_view(([1usize, wav.len()], wav.as_slice()))
                .map_err(|e| format!("ContentVec 输入张量失败: {e}"))?;
            self.contentvec
                .run(ort::inputs![self.contentvec_in.as_str() => t])
                .map_err(|e| format!("ContentVec 推理失败: {e}"))?
        };
        let (feat_shape, feat_raw) = cv_out[self.contentvec_out.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 ContentVec 输出失败: {e}"))?;
        if feat_shape.len() != 3 {
            return Err(format!("ContentVec 输出维度异常: {:?}", feat_shape));
        }
        let raw_frames = feat_shape[1] as usize;
        let raw_dim = feat_shape[2] as usize;
        let target_dim = self.contract.feature_dim;
        // 2x nearest upsample along time axis (ContentVec 50Hz -> RVC 100Hz)
        let p_len = raw_frames * 2;
        let mut phone_data = vec![0.0f32; p_len * target_dim];
        let copy_dim = raw_dim.min(target_dim);
        for f in 0..raw_frames {
            let src = &feat_raw[f * raw_dim..f * raw_dim + copy_dim];
            let dst0 = (f * 2) * target_dim;
            let dst1 = (f * 2 + 1) * target_dim;
            phone_data[dst0..dst0 + copy_dim].copy_from_slice(src);
            phone_data[dst1..dst1 + copy_dim].copy_from_slice(src);
        }
        drop(cv_out);

        // B. RMVPE F0 extraction (when the voice model expects pitch/pitchf)
        let (pitch_i64, mut pitchf_f32) = if self.contract.pitch_input.is_some()
            || self.contract.pitchf_input.is_some()
        {
            let (mel, orig_frames, padded_frames) = self.rmvpe_mel.compute(wav);
            let mel_t = TensorRef::from_array_view(([1usize, 128, padded_frames], mel.as_slice()))
                .map_err(|e| format!("RMVPE mel 张量失败: {e}"))?;
            let rm_out = self
                .rmvpe
                .run(ort::inputs![self.rmvpe_in.as_str() => mel_t])
                .map_err(|e| format!("RMVPE 音高推理失败: {e}"))?;
            let (_, hidden) = rm_out[self.rmvpe_out.as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("提取 RMVPE 输出失败: {e}"))?;
            let mut f0 = rmvpe_decode(hidden, orig_frames, 0.03);
            f0.resize(p_len, 0.0);
            f0_post(f0, self.pitch_semitones)
        } else {
            (vec![1i64; p_len], vec![0.0f32; p_len])
        };
        apply_high_pitch_protection(&mut pitchf_f32, self.protect);

        // C. RVC v2 Generator ONNX synthesis using dynamically inspected tensor names
        let mut inputs: Vec<(String, Value)> = Vec::with_capacity(6);
        let phone_val = Value::from_array(([1usize, p_len, target_dim], phone_data))
            .map_err(|e| format!("构造 RVC phone 张量失败: {e}"))?;
        inputs.push((self.contract.feature_input.clone(), phone_val.into_dyn()));

        if let Some(ref len_name) = self.contract.length_input {
            let v = Value::from_array(([1usize], vec![p_len as i64]))
                .map_err(|e| format!("构造 RVC lengths 张量失败: {e}"))?;
            inputs.push((len_name.clone(), v.into_dyn()));
        }
        if let Some(ref p_name) = self.contract.pitch_input {
            let v = Value::from_array(([1usize, p_len], pitch_i64))
                .map_err(|e| format!("构造 RVC pitch 张量失败: {e}"))?;
            inputs.push((p_name.clone(), v.into_dyn()));
        }
        if let Some(ref pf_name) = self.contract.pitchf_input {
            let v = Value::from_array(([1usize, p_len], pitchf_f32))
                .map_err(|e| format!("构造 RVC pitchf 张量失败: {e}"))?;
            inputs.push((pf_name.clone(), v.into_dyn()));
        }
        if let Some(ref ds_name) = self.contract.speaker_input {
            let v = Value::from_array(([1usize], vec![0i64]))
                .map_err(|e| format!("构造 RVC speaker_id 张量失败: {e}"))?;
            inputs.push((ds_name.clone(), v.into_dyn()));
        }
        if let Some(rnd_name) = self.contract.rnd_input.clone() {
            let mut rnd = Vec::with_capacity(192 * p_len);
            for _ in 0..(192 * p_len) {
                rnd.push(self.next_gaussian() * 0.66666);
            }
            let v = Value::from_array(([1usize, 192, p_len], rnd))
                .map_err(|e| format!("构造 RVC rnd 张量失败: {e}"))?;
            inputs.push((rnd_name, v.into_dyn()));
        }

        let gen_out = self
            .generator
            .run(inputs)
            .map_err(|e| format!("RVC Generator 推理失败: {e}"))?;
        let (_, audio) = gen_out[self.contract.audio_output.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("提取 RVC 输出音频失败: {e}"))?;
        Ok(audio.to_vec())
    }

    pub fn flush_offline(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let pad_len = (self.input_rate as usize) / 4; // 250ms zero tail
        let zeros = vec![0.0f32; pad_len];
        self.process_chunk(&zeros, out)
    }
}

/// Real-time lock-free V3 RVC Voice Converter implementing `VoiceConverter`.
///
/// Audio callback thread (`process_in_place`) performs ZERO heap allocations and ZERO blocking.
/// All ContentVec / RMVPE / RVC ONNX inference runs on a dedicated background OS thread via `rtrb`
/// SPSC ring buffers. On timeout or missing models, smoothly degrades to dry passthrough.
pub struct RealtimeRvcConverter {
    in_tx: Producer<f32>,
    out_rx: Consumer<f32>,
    shared: Arc<V3SharedState>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    rt_scratch: Vec<f32>,
    wet_gain: f32,
}

impl RealtimeRvcConverter {
    pub fn spawn(
        input_sample_rate: u32,
        models_dir: &Path,
        voice_model_path: Option<PathBuf>,
        voice_sample_rate: u32,
        shared: Arc<V3SharedState>,
    ) -> Self {
        let (in_tx, in_rx) = RingBuffer::<f32>::new(RING_CAPACITY_48K);
        let (out_tx, out_rx) = RingBuffer::<f32>::new(RING_CAPACITY_48K);
        let stop_flag = Arc::new(AtomicBool::new(false));

        let models_dir_owned = models_dir.to_path_buf();
        let flag_clone = stop_flag.clone();
        let shared_clone = shared.clone();

        let worker = thread::Builder::new()
            .name("voiceclean-vc-worker".into())
            .spawn(move || {
                run_vc_worker(
                    input_sample_rate,
                    voice_sample_rate,
                    models_dir_owned,
                    voice_model_path,
                    in_rx,
                    out_tx,
                    shared_clone,
                    flag_clone,
                );
            })
            .ok();

        Self {
            in_tx,
            out_rx,
            shared,
            stop_flag,
            worker,
            rt_scratch: vec![0.0f32; MAX_RT_BLOCK],
            wet_gain: 0.0,
        }
    }
}

impl Drop for RealtimeRvcConverter {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.shared.vc_ready.store(false, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl VoiceConverter for RealtimeRvcConverter {
    fn name(&self) -> &'static str {
        "v3-rvc-v2-onnx"
    }

    fn is_ready(&self) -> bool {
        self.shared.is_ready()
    }

    fn process_in_place(&mut self, samples_48k: &mut [f32]) {
        let n = samples_48k.len();
        if n == 0 || n > self.rt_scratch.len() {
            return;
        }

        if let Ok(chunk) = self.in_tx.write_chunk_uninit(n) {
            chunk.fill_from_iter(samples_48k.iter().copied());
        }

        let ready = self.shared.is_ready();
        let have_output = ready && self.out_rx.slots() >= n;

        if have_output {
            if let Ok(chunk) = self.out_rx.read_chunk(n) {
                let (s1, s2) = chunk.as_slices();
                let l1 = s1.len();
                self.rt_scratch[..l1].copy_from_slice(s1);
                self.rt_scratch[l1..l1 + s2.len()].copy_from_slice(s2);
                chunk.commit_all();

                for i in 0..n {
                    self.wet_gain = (self.wet_gain + CROSSFADE_STEP).min(1.0);
                    let dry = samples_48k[i];
                    let wet = self.rt_scratch[i];
                    samples_48k[i] = dry * (1.0 - self.wet_gain) + wet * self.wet_gain;
                }
                return;
            }
        }

        if self.wet_gain > 0.0 {
            for _ in 0..n {
                self.wet_gain = (self.wet_gain - CROSSFADE_STEP).max(0.0);
            }
        }
    }

    fn reset(&mut self) {
        self.wet_gain = 0.0;
        let avail = self.out_rx.slots();
        if avail > 0 {
            if let Ok(chunk) = self.out_rx.read_chunk(avail) {
                chunk.commit_all();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_vc_worker(
    input_sample_rate: u32,
    voice_sample_rate: u32,
    models_dir: PathBuf,
    voice_model_path: Option<PathBuf>,
    mut in_rx: Consumer<f32>,
    mut out_tx: Producer<f32>,
    shared: Arc<V3SharedState>,
    stop_flag: Arc<AtomicBool>,
) {
    shared.vc_ready.store(false, Ordering::Relaxed);
    let Some(voice_path) = voice_model_path else {
        shared.set_error(None);
        return;
    };

    let cfg = RvcConfig {
        input_sample_rate,
        voice_sample_rate,
        models_dir,
        voice_model_path: voice_path,
        pitch_semitones: shared.pitch_semitones(),
        rms_mix: shared.rms_mix(),
        quality_preset: shared.quality_preset(),
        vad_threshold: 0.45,
    };

    let mut processor = match RvcStreamProcessor::from_config(&cfg) {
        Ok(p) => {
            shared.set_error(None);
            shared.backend.store(p.backend().as_u8(), Ordering::Relaxed);
            p
        }
        Err(err) => {
            shared.set_error(Some(err.clone()));
            eprintln!("[VoiceClean V3 Worker] init skipped/failed: {err}");
            return;
        }
    };

    shared.vc_ready.store(true, Ordering::Relaxed);

    let step_samples = ((input_sample_rate as usize) / 50).max(320); // 20ms chunks
    let mut in_buf = vec![0.0f32; step_samples * 8];
    let mut out_buf = Vec::<f32>::with_capacity(step_samples * 16);

    while !stop_flag.load(Ordering::Relaxed) {
        let avail = in_rx.slots();
        if avail < step_samples {
            thread::sleep(Duration::from_millis(3));
            continue;
        }

        // Prevent runaway latency if GPU/CPU temporarily lags (>400ms backlog)
        let max_backlog = (input_sample_rate as usize * 2) / 5;
        if avail > max_backlog {
            let drop_n = avail - step_samples;
            if let Ok(chunk) = in_rx.read_chunk(drop_n) {
                chunk.commit_all();
            }
        }

        let to_read = in_rx.slots().min(in_buf.len());
        if let Ok(chunk) = in_rx.read_chunk(to_read) {
            let (s1, s2) = chunk.as_slices();
            in_buf[..s1.len()].copy_from_slice(s1);
            in_buf[s1.len()..s1.len() + s2.len()].copy_from_slice(s2);
            chunk.commit_all();
        } else {
            continue;
        }

        processor.set_params(shared.pitch_semitones(), shared.rms_mix());
        processor.set_protect(shared.protect());
        out_buf.clear();

        let t0 = Instant::now();
        match processor.process_chunk(&in_buf[..to_read], &mut out_buf) {
            Ok(()) => {
                let elapsed_us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
                if !out_buf.is_empty() {
                    shared.vc_frame_us.store(elapsed_us, Ordering::Relaxed);
                    shared
                        .vad_skipped_frames
                        .store(processor.skipped_silent_blocks as u32, Ordering::Relaxed);
                    let writable = out_tx.slots().min(out_buf.len());
                    if writable > 0 {
                        if let Ok(chunk) = out_tx.write_chunk_uninit(writable) {
                            chunk.fill_from_iter(out_buf[..writable].iter().copied());
                        }
                    }
                }
            }
            Err(err) => {
                shared.set_error(Some(err.clone()));
                eprintln!("[VoiceClean V3 Worker] inference error: {err}");
                processor.reset();
            }
        }
    }

    shared.vc_ready.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sola_stitcher_maintains_continuity_without_nan_or_clicks() {
        let sr = 40_000.0f32;
        let block_len = 1600usize; // 40ms
        let sola_buf = 400usize; // 10ms
        let sola_search = 160usize; // 4ms
        let mut sola = SolaStitcher::new(sola_buf, sola_search);

        let mut stitched_stream = Vec::new();
        let mut out_block = Vec::new();
        let cand_len = block_len + sola_buf + sola_search;

        // Feed 6 consecutive phase-shifted 220Hz sine chunks with slight jitter
        for b in 0..6 {
            let jitter = (b % 3) * 17;
            let start = b * block_len + jitter;
            let cand: Vec<f32> = (0..cand_len)
                .map(|i| 0.5 * (2.0 * PI * 220.0 * ((start + i) as f32 / sr)).sin())
                .collect();
            sola.stitch(&cand, block_len, &mut out_block);
            assert_eq!(out_block.len(), block_len);
            assert!(out_block.iter().all(|v| v.is_finite()));
            stitched_stream.extend_from_slice(&out_block);
        }

        // Check max sample-to-sample jump across all boundaries (no hard clicks/pops)
        let mut max_delta = 0.0f32;
        for w in stitched_stream.windows(2) {
            max_delta = max_delta.max((w[1] - w[0]).abs());
        }
        assert!(
            max_delta < 0.08,
            "SOLA boundary jump too large (possible click): {max_delta:.4}"
        );
    }

    #[test]
    fn sola_silence_fadeout_produces_zero_nan_and_smooth_tail() {
        let mut sola = SolaStitcher::new(128, 64);
        let cand = vec![0.4f32; 512];
        let mut out = Vec::new();
        sola.stitch(&cand, 256, &mut out);
        // Now trigger VAD silence fade-out
        sola.emit_silence_block(256, &mut out);
        assert_eq!(out.len(), 256);
        assert!(out.iter().all(|v| v.is_finite()));
        assert!(out[0].abs() > 0.2, "start of fade-out should connect smoothly to tail");
        assert!(out[255].abs() < 1e-6, "end of silence block must be zero");
    }

    #[test]
    fn dynamic_rvc_contract_accepts_v2_and_rejects_incompatible_models() {
        let valid_inputs = vec![
            ("phone".to_string(), vec![1, -1, 768]),
            ("phone_lengths".to_string(), vec![1]),
            ("pitch".to_string(), vec![1, -1]),
            ("pitchf".to_string(), vec![1, -1]),
            ("ds".to_string(), vec![1]),
            ("rnd".to_string(), vec![1, 192, -1]),
        ];
        let valid_outputs = vec![("audio".to_string(), vec![1, 1, -1])];
        let c = validate_rvc_contract(&valid_inputs, &valid_outputs).expect("valid RVC v2");
        assert_eq!(c.feature_input, "phone");
        assert_eq!(c.feature_dim, 768);
        assert_eq!(c.pitch_input.as_deref(), Some("pitch"));
        assert_eq!(c.audio_output, "audio");

        // Reject unrelated ONNX model (e.g. wrong input tensor name)
        let bad_inputs = vec![("image_rgb".to_string(), vec![1, 3, 224, 224])];
        let err = validate_rvc_contract(&bad_inputs, &valid_outputs).unwrap_err();
        assert!(err.contains("不兼容"), "error should explain incompatibility: {err}");

        // Reject wrong feature dim
        let bad_dim = vec![("phone".to_string(), vec![1, 100, 512])];
        let err2 = validate_rvc_contract(&bad_dim, &valid_outputs).unwrap_err();
        assert!(err2.contains("512"), "error should report actual dim: {err2}");
    }

    #[test]
    fn f0_post_shifts_pitch_by_12_semitones_and_keeps_unvoiced_zero() {
        let f0 = vec![0.0, 120.0, 220.0];
        let (coarse, shifted) = f0_post(f0, 12.0);
        assert_eq!(shifted[0], 0.0);
        assert!((shifted[1] - 240.0).abs() < 0.5);
        assert!((shifted[2] - 440.0).abs() < 0.5);
        assert!(coarse.iter().all(|&c| (1..=255).contains(&c)));
    }

    #[test]
    fn rms_mix_preserves_finite_loudness_envelope() {
        let input: Vec<f32> = (0..1600)
            .map(|i| 0.2 * (2.0 * PI * 220.0 * (i as f32 / 16000.0)).sin())
            .collect();
        let mut synth: Vec<f32> = (0..1600)
            .map(|i| 0.6 * (2.0 * PI * 440.0 * (i as f32 / 16000.0)).sin())
            .collect();
        apply_rms_mix(&input, &mut synth, 0.25, 160);
        assert!(synth.iter().all(|v| v.is_finite()));
        let out_rms = (synth.iter().map(|v| v * v).sum::<f32>() / synth.len() as f32).sqrt();
        assert!(
            out_rms < 0.35 && out_rms > 0.1,
            "RMS mix should pull synth loudness toward input envelope, got {out_rms:.3}"
        );
    }

    #[test]
    fn realtime_rvc_converter_degrades_gracefully_without_voice_model() {
        let shared = Arc::new(V3SharedState::default());
        let mut vc = RealtimeRvcConverter::spawn(
            48_000,
            Path::new("/nonexistent/models"),
            None,
            40_000,
            shared,
        );
        thread::sleep(Duration::from_millis(20));
        assert!(!vc.is_ready());
        let mut block = [0.3f32; 480];
        let orig = block;
        vc.process_in_place(&mut block);
        assert_eq!(block, orig);
    }

    #[test]
    fn high_pitch_protection_removes_glitches_and_soft_limits_spikes() {
        let mut f0 = vec![0.0, 620.0, 0.0, 350.0, 420.0, 980.0, 980.0, 0.0];
        let protect = 0.33;
        let ceiling = 780.0 - protect * 420.0;
        apply_high_pitch_protection(&mut f0, protect);

        assert_eq!(f0[1], 0.0, "isolated single-frame glitch should be zeroed");
        assert_eq!(f0[3], 350.0, "normal pitch below ceiling should be unchanged");
        assert_eq!(f0[4], 420.0, "normal pitch below ceiling should be unchanged");
        assert!(
            f0[5] > ceiling && f0[5] < 980.0,
            "high-pitch spike should be soft-limited above ceiling, got {}",
            f0[5]
        );
        assert_eq!(f0[5], f0[6]);
    }
}

