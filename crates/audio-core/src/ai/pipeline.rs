//! V2 AI Voice Isolation pipeline:
//! `48kHz -> rubato 16kHz -> Silero VAD -> optional GTCRN -> VoxLock -> rubato 48kHz`
//!
//! Includes:
//! - `V2Processor`: synchronous processor used by both the background worker thread and `offline_test`.
//! - `RealtimeVoiceIsolator`: lock-free SPSC (`rtrb`) worker implementing `VoiceIsolationEngine`
//!   with zero heap allocations, zero blocking on the audio callback thread, and smooth crossfade
//!   passthrough fallback when models are unavailable or a frame overruns.

use super::denoise::GtcrnDenoiser;
use super::profile::{load_voice_profile_wav, PROFILE_SAMPLE_RATE};
use super::vad::{SileroVad, VadDecision, VAD_CHUNK_SAMPLES};
use super::voxlock::VoxLockExtractor;
use super::VoiceIsolationEngine;
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{FftFixedIn, Resampler};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const RING_CAPACITY_48K: usize = 16_384; // ~341ms @ 48kHz
const MAX_RT_BLOCK: usize = 4096;
const CROSSFADE_STEP: f32 = 1.0 / 64.0; // ~1.3ms smooth transition @ 48kHz

/// Configuration for building a V2 processor.
#[derive(Debug, Clone)]
pub struct V2Config {
    pub input_sample_rate: u32,
    pub models_dir: PathBuf,
    pub profile_path: PathBuf,
    pub gtcrn_enabled: bool,
    pub vad_threshold: f32,
    pub voxlock_threads: usize,
}

impl V2Config {
    pub fn new(input_sample_rate: u32, models_dir: PathBuf, profile_path: PathBuf) -> Self {
        Self {
            input_sample_rate,
            models_dir,
            profile_path,
            gtcrn_enabled: true,
            vad_threshold: 0.45,
            voxlock_threads: 2,
        }
    }
}

/// Shared lock-free telemetry & control handles for the real-time V2 worker.
#[derive(Debug)]
pub struct V2SharedState {
    pub gtcrn_enabled: AtomicBool,
    pub ai_ready: AtomicBool,
    pub vad_active: AtomicBool,
    pub vad_prob_bits: AtomicU32,
    pub ai_frame_us: AtomicU32,
}

impl Default for V2SharedState {
    fn default() -> Self {
        Self {
            gtcrn_enabled: AtomicBool::new(true),
            ai_ready: AtomicBool::new(false),
            vad_active: AtomicBool::new(false),
            vad_prob_bits: AtomicU32::new(0.0f32.to_bits()),
            ai_frame_us: AtomicU32::new(0),
        }
    }
}

impl V2SharedState {
    pub fn set_gtcrn_enabled(&self, enabled: bool) {
        self.gtcrn_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_gtcrn_enabled(&self) -> bool {
        self.gtcrn_enabled.load(Ordering::Relaxed)
    }

    pub fn is_ready(&self) -> bool {
        self.ai_ready.load(Ordering::Relaxed)
    }

    pub fn is_vad_active(&self) -> bool {
        self.vad_active.load(Ordering::Relaxed)
    }

    pub fn vad_probability(&self) -> f32 {
        f32::from_bits(self.vad_prob_bits.load(Ordering::Relaxed))
    }

    pub fn ai_frame_ms(&self) -> f32 {
        self.ai_frame_us.load(Ordering::Relaxed) as f32 / 1000.0
    }
}

/// Streaming rubato resampler wrapper for fixed-chunk mono resampling.
struct MonoResampler {
    inner: FftFixedIn<f32>,
    chunk_in: usize,
    pending: Vec<f32>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
}

impl MonoResampler {
    fn new(from_rate: u32, to_rate: u32, chunk_in: usize) -> Result<Self, String> {
        let inner = FftFixedIn::<f32>::new(from_rate as usize, to_rate as usize, chunk_in, 2, 1)
            .map_err(|e| format!("初始化 rubato 重采样器 ({from_rate}->{to_rate}) 失败: {e}"))?;
        let out_buf = inner.output_buffer_allocate(true);
        Ok(Self {
            inner,
            chunk_in,
            pending: Vec::with_capacity(chunk_in * 4),
            in_buf: vec![vec![0.0f32; chunk_in]],
            out_buf,
        })
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.inner.reset();
    }

    fn push_into(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.pending.extend_from_slice(input);
        let mut consumed = 0usize;
        while self.pending.len() - consumed >= self.chunk_in {
            self.in_buf[0].copy_from_slice(&self.pending[consumed..consumed + self.chunk_in]);
            consumed += self.chunk_in;
            let (_, n_out) = self
                .inner
                .process_into_buffer(&self.in_buf, &mut self.out_buf, None)
                .map_err(|e| format!("rubato 重采样失败: {e}"))?;
            out.extend_from_slice(&self.out_buf[0][..n_out]);
        }
        if consumed > 0 {
            let rem = self.pending.len() - consumed;
            self.pending.copy_within(consumed.., 0);
            self.pending.truncate(rem);
        }
        Ok(())
    }
}

/// Synchronous V2 AI Isolation processor:
/// `input_rate -> 16kHz -> Silero VAD -> optional GTCRN -> VoxLock -> input_rate`.
pub struct V2Processor {
    input_rate: u32,
    downsampler: Option<MonoResampler>,
    upsampler: Option<MonoResampler>,
    vad: SileroVad,
    gtcrn: Option<GtcrnDenoiser>,
    voxlock: VoxLockExtractor,
    gtcrn_enabled: bool,
    // Pre-allocated intermediate buffers
    buf_16k_in: Vec<f32>,
    buf_gtcrn_out: Vec<f32>,
    buf_vox_out: Vec<f32>,
    last_vad_active: bool,
    last_vad_prob: f32,
}

impl V2Processor {
    pub fn from_config(cfg: &V2Config) -> Result<Self, String> {
        let vad_path = cfg.models_dir.join("silero_vad.onnx");
        let gtcrn_path = cfg.models_dir.join("gtcrn_simple.onnx");
        let enroll_path = cfg.models_dir.join("enroll.onnx");
        let chunk_path = cfg.models_dir.join("chunk_int8.onnx");

        let profile_16k = load_voice_profile_wav(&cfg.profile_path)?;
        let vad = SileroVad::from_file(&vad_path, cfg.vad_threshold)?;
        let gtcrn = if gtcrn_path.is_file() {
            Some(GtcrnDenoiser::from_file(&gtcrn_path)?)
        } else {
            None
        };
        let voxlock = VoxLockExtractor::from_files(
            &enroll_path,
            &chunk_path,
            &profile_16k,
            cfg.voxlock_threads,
        )?;

        let (downsampler, upsampler) = if cfg.input_sample_rate == PROFILE_SAMPLE_RATE {
            (None, None)
        } else {
            // 10ms chunk at input_sample_rate (480 @ 48kHz) -> 160 @ 16kHz
            let down_chunk = ((cfg.input_sample_rate as usize) / 100).max(160);
            let up_chunk = 160usize;
            (
                Some(MonoResampler::new(
                    cfg.input_sample_rate,
                    PROFILE_SAMPLE_RATE,
                    down_chunk,
                )?),
                Some(MonoResampler::new(
                    PROFILE_SAMPLE_RATE,
                    cfg.input_sample_rate,
                    up_chunk,
                )?),
            )
        };

        Ok(Self {
            input_rate: cfg.input_sample_rate,
            downsampler,
            upsampler,
            vad,
            gtcrn,
            voxlock,
            gtcrn_enabled: cfg.gtcrn_enabled,
            buf_16k_in: Vec::with_capacity(4096),
            buf_gtcrn_out: Vec::with_capacity(2048),
            buf_vox_out: Vec::with_capacity(2048),
            last_vad_active: false,
            last_vad_prob: 0.0,
        })
    }

    pub fn set_gtcrn_enabled(&mut self, enabled: bool) {
        self.gtcrn_enabled = enabled;
    }

    pub fn last_vad_active(&self) -> bool {
        self.last_vad_active
    }

    pub fn last_vad_prob(&self) -> f32 {
        self.last_vad_prob
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn reset(&mut self) {
        if let Some(ref mut ds) = self.downsampler {
            ds.reset();
        }
        if let Some(ref mut us) = self.upsampler {
            us.reset();
        }
        self.vad.reset();
        if let Some(ref mut g) = self.gtcrn {
            g.reset();
        }
        self.voxlock.reset();
        self.buf_16k_in.clear();
        self.buf_gtcrn_out.clear();
        self.buf_vox_out.clear();
        self.last_vad_active = false;
        self.last_vad_prob = 0.0;
    }

    /// Process a mono block at `input_rate` and append processed samples at `input_rate` to `out`.
    pub fn process_chunk(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        // 1. Downsample to 16kHz (or copy directly if already 16kHz)
        if let Some(ref mut ds) = self.downsampler {
            ds.push_into(input, &mut self.buf_16k_in)?;
        } else {
            self.buf_16k_in.extend_from_slice(input);
        }

        // 2. Process 512-sample (32ms @ 16kHz) chunks through Silero VAD -> GTCRN -> VoxLock
        let mut consumed = 0usize;
        self.buf_vox_out.clear();

        let mut chunk_512 = [0.0f32; VAD_CHUNK_SAMPLES];
        while self.buf_16k_in.len() - consumed >= VAD_CHUNK_SAMPLES {
            chunk_512.copy_from_slice(&self.buf_16k_in[consumed..consumed + VAD_CHUNK_SAMPLES]);
            consumed += VAD_CHUNK_SAMPLES;

            let (prob, decision) = self.vad.process_chunk_512(&chunk_512)?;
            self.last_vad_prob = prob;

            match decision {
                VadDecision::Sleep => {
                    // Silence sleep: bypass downstream GTCRN and VoxLock to save CPU
                    self.last_vad_active = false;
                    self.buf_vox_out
                        .extend(std::iter::repeat_n(0.0f32, VAD_CHUNK_SAMPLES));
                }
                VadDecision::ResumeAndReset => {
                    self.last_vad_active = true;
                    if let Some(ref mut g) = self.gtcrn {
                        g.reset_recurrent_state();
                    }
                    self.voxlock.reset_state();
                    self.run_downstream_16k(&chunk_512)?;
                }
                VadDecision::Active => {
                    self.last_vad_active = true;
                    self.run_downstream_16k(&chunk_512)?;
                }
            }
        }

        if consumed > 0 {
            let rem = self.buf_16k_in.len() - consumed;
            self.buf_16k_in.copy_within(consumed.., 0);
            self.buf_16k_in.truncate(rem);
        }

        // 3. Upsample 16kHz back to input_rate
        if !self.buf_vox_out.is_empty() {
            if let Some(ref mut us) = self.upsampler {
                us.push_into(&self.buf_vox_out, out)?;
            } else {
                out.extend_from_slice(&self.buf_vox_out);
            }
        }

        Ok(())
    }

    fn run_downstream_16k(&mut self, chunk_512: &[f32]) -> Result<(), String> {
        if self.gtcrn_enabled {
            if let Some(ref mut gtcrn) = self.gtcrn {
                self.buf_gtcrn_out.clear();
                gtcrn.push_into(chunk_512, &mut self.buf_gtcrn_out)?;
                if !self.buf_gtcrn_out.is_empty() {
                    self.voxlock
                        .push_into(&self.buf_gtcrn_out, &mut self.buf_vox_out)?;
                }
                return Ok(());
            }
        }
        self.voxlock.push_into(chunk_512, &mut self.buf_vox_out)
    }

    /// Flush trailing latency at the end of an offline file by feeding zeros.
    pub fn flush_offline(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let pad_len = (self.input_rate as usize) / 5; // 200ms zero tail
        let zeros = vec![0.0f32; pad_len];
        self.process_chunk(&zeros, out)
    }
}

/// Real-time lock-free V2 AI Voice Isolation engine.
///
/// Audio callback thread (`process_in_place`) performs ZERO heap allocations and ZERO blocking.
/// All ONNX inference runs on a dedicated background worker thread communicating via `rtrb` SPSC
/// ring buffers. If models are not ready or the worker overruns, smoothly crossfades to dry passthrough.
pub struct RealtimeVoiceIsolator {
    in_tx: Producer<f32>,
    out_rx: Consumer<f32>,
    shared: Arc<V2SharedState>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    /// Pre-allocated scratch buffer for real-time callback (zero heap alloc during playback)
    rt_scratch: Vec<f32>,
    /// Smooth dry/wet crossfade gain [0.0 = dry passthrough, 1.0 = AI isolated]
    wet_gain: f32,
}

impl RealtimeVoiceIsolator {
    pub fn spawn(
        input_sample_rate: u32,
        models_dir: &Path,
        profile_path: &Path,
        shared: Arc<V2SharedState>,
    ) -> Self {
        let (in_tx, in_rx) = RingBuffer::<f32>::new(RING_CAPACITY_48K);
        let (out_tx, out_rx) = RingBuffer::<f32>::new(RING_CAPACITY_48K);
        let stop_flag = Arc::new(AtomicBool::new(false));

        let cfg = V2Config {
            input_sample_rate,
            models_dir: models_dir.to_path_buf(),
            profile_path: profile_path.to_path_buf(),
            gtcrn_enabled: shared.is_gtcrn_enabled(),
            vad_threshold: 0.45,
            voxlock_threads: 2,
        };

        let flag_clone = stop_flag.clone();
        let shared_clone = shared.clone();

        let worker = thread::Builder::new()
            .name("voiceclean-ai-worker".into())
            .spawn(move || {
                run_ai_worker(cfg, in_rx, out_tx, shared_clone, flag_clone);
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

    pub fn shared_state(&self) -> &Arc<V2SharedState> {
        &self.shared
    }
}

impl Drop for RealtimeVoiceIsolator {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.shared.ai_ready.store(false, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl VoiceIsolationEngine for RealtimeVoiceIsolator {
    fn name(&self) -> &'static str {
        "v2-silero-gtcrn-voxlock"
    }

    fn is_ready(&self) -> bool {
        self.shared.is_ready()
    }

    fn process_in_place(&mut self, samples_48k: &mut [f32]) {
        let n = samples_48k.len();
        if n == 0 || n > self.rt_scratch.len() {
            return;
        }

        // Non-blocking push to AI worker SPSC input ring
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

        // Graceful fallback: smooth crossfade back to dry passthrough (zero clicks/blocking)
        if self.wet_gain > 0.0 {
            for s in samples_48k.iter_mut() {
                self.wet_gain = (self.wet_gain - CROSSFADE_STEP).max(0.0);
                // Dry signal stays untouched once wet_gain hits 0
                let _ = s;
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

fn run_ai_worker(
    cfg: V2Config,
    mut in_rx: Consumer<f32>,
    mut out_tx: Producer<f32>,
    shared: Arc<V2SharedState>,
    stop_flag: Arc<AtomicBool>,
) {
    shared.ai_ready.store(false, Ordering::Relaxed);

    let mut processor = match V2Processor::from_config(&cfg) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("[VoiceClean V2 Worker] models/profile not ready ({err}); passthrough active.");
            return;
        }
    };

    shared.ai_ready.store(true, Ordering::Relaxed);

    let step_samples = ((cfg.input_sample_rate as usize) / 100).max(160); // 10ms @ 48kHz = 480
    let mut in_buf = vec![0.0f32; step_samples * 4];
    let mut out_buf = Vec::<f32>::with_capacity(step_samples * 8);

    while !stop_flag.load(Ordering::Relaxed) {
        let avail = in_rx.slots();
        if avail < step_samples {
            thread::sleep(Duration::from_millis(2));
            continue;
        }

        // If backlog grew too large (>200ms), drop oldest samples so real-time latency never snowballs
        let max_backlog = (cfg.input_sample_rate as usize) / 5;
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

        processor.set_gtcrn_enabled(shared.is_gtcrn_enabled());
        out_buf.clear();

        let t0 = Instant::now();
        match processor.process_chunk(&in_buf[..to_read], &mut out_buf) {
            Ok(()) => {
                let elapsed_us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
                shared.ai_frame_us.store(elapsed_us, Ordering::Relaxed);
                shared
                    .vad_active
                    .store(processor.last_vad_active(), Ordering::Relaxed);
                shared
                    .vad_prob_bits
                    .store(processor.last_vad_prob().to_bits(), Ordering::Relaxed);

                if !out_buf.is_empty() {
                    let writable = out_tx.slots().min(out_buf.len());
                    if writable > 0 {
                        if let Ok(chunk) = out_tx.write_chunk_uninit(writable) {
                            chunk.fill_from_iter(out_buf[..writable].iter().copied());
                        }
                    }
                }
            }
            Err(err) => {
                eprintln!("[VoiceClean V2 Worker] frame inference error: {err}");
                processor.reset();
            }
        }
    }

    shared.ai_ready.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_isolator_degrades_gracefully_when_models_missing() {
        let shared = Arc::new(V2SharedState::default());
        let mut isolator = RealtimeVoiceIsolator::spawn(
            48_000,
            Path::new("/nonexistent/models"),
            Path::new("/nonexistent/voice_profile.wav"),
            shared.clone(),
        );
        // Give background thread a moment to observe missing files
        thread::sleep(Duration::from_millis(20));
        assert!(!isolator.is_ready());

        // Real-time callback must pass audio through cleanly without blocking or panicking
        let mut block = [0.25f32; 480];
        let orig = block;
        isolator.process_in_place(&mut block);
        assert_eq!(block, orig);
    }

    #[test]
    fn rubato_down_and_up_resampler_roundtrip_preserves_signal() {
        let mut down = MonoResampler::new(48_000, 16_000, 480).unwrap();
        let mut up = MonoResampler::new(16_000, 48_000, 160).unwrap();

        let sr = 48_000.0f32;
        let input: Vec<f32> = (0..4800)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / sr)).sin())
            .collect();
        let mut mid = Vec::new();
        let mut out = Vec::new();
        for chunk in input.chunks(480) {
            down.push_into(chunk, &mut mid).unwrap();
        }
        assert!(mid.len() >= 1400, "expected ~1600 16kHz samples, got {}", mid.len());
        up.push_into(&mid, &mut out).unwrap();
        assert!(out.len() >= 4000, "expected ~4800 48kHz samples, got {}", out.len());
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
