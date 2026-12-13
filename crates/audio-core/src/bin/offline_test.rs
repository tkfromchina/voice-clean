use audio_core::ai::{
    save_voice_profile_wav, ProcessingMode, RvcConfig, RvcStreamProcessor, V2Config, V2Processor,
    VcQualityPreset, PROFILE_SAMPLES, PROFILE_SAMPLE_RATE,
};
use audio_core::dsp::{DspChain, DspConfig, EqPreset, HardLimiter};
use audio_core::AudioPipeline;
use clap::{Parser, ValueEnum};
use std::f32::consts::PI;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    Dsp,
    Full,
    Vc,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QualityArg {
    LowLatency,
    Balanced,
    HighFidelity,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PresetArg {
    Natural,
    Broadcast,
    Esports,
}

#[derive(Parser, Debug)]
#[command(
    name = "offline_test",
    about = "VoiceClean offline WAV DSP/AI verification tool (macOS & headless Linux)"
)]
struct Cli {
    /// Processing mode: dsp (V1) or full (V2: DSP + Silero VAD + GTCRN + VoxLock)
    #[arg(long, value_enum, default_value = "dsp")]
    mode: ModeArg,

    /// Input WAV path (16-bit PCM or 32-bit float)
    #[arg(long)]
    input: Option<PathBuf>,

    /// Output WAV path
    #[arg(long)]
    output: Option<PathBuf>,

    /// 3-second voice profile WAV for V2 full / all mode
    #[arg(long)]
    profile: Option<PathBuf>,

    /// RVC v2 voice generator `.onnx` path for V3 vc / all mode
    #[arg(long)]
    voice: Option<PathBuf>,

    /// Voice model output sample rate (32000 / 40000 / 48000)
    #[arg(long, default_value_t = 40000)]
    voice_sr: u32,

    /// Pitch shift in semitones (-12..=16, default +12 for male->female)
    #[arg(long, default_value_t = 12.0)]
    pitch: f32,

    /// RMS loudness envelope mix (0.0..=1.0, default 0.25)
    #[arg(long, default_value_t = 0.25)]
    rms_mix: f32,

    /// V3 latency/quality preset
    #[arg(long, value_enum, default_value = "balanced")]
    quality: QualityArg,

    /// Directory containing ONNX models (silero_vad.onnx, gtcrn_simple.onnx, enroll.onnx, chunk_int8.onnx, contentvec_768.onnx, rmvpe.onnx)
    #[arg(long, default_value = "models")]
    models_dir: PathBuf,

    /// Disable GTCRN denoiser in V2 full mode
    #[arg(long, default_value_t = false)]
    no_gtcrn: bool,

    /// CPU threads for VoxLock ONNX inference (1 or 2)
    #[arg(long, default_value_t = 2)]
    threads: usize,

    /// EQ preset
    #[arg(long, value_enum, default_value = "natural")]
    preset: PresetArg,

    /// Generate a synthetic 48kHz test WAV with 50Hz hum + speech tone + clipping spikes
    #[arg(long)]
    generate_test: Option<PathBuf>,

    /// Generate a synthetic 3-second 16kHz voice profile WAV for offline testing
    #[arg(long)]
    generate_profile: Option<PathBuf>,
}

fn calc_rms_peak_db(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (-120.0, -120.0);
    }
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    for &s in samples {
        let a = s.abs();
        sum_sq += (s as f64) * (s as f64);
        if a > peak {
            peak = a;
        }
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    let rms_db = if rms <= 1e-6 { -120.0 } else { 20.0 * rms.log10() };
    let peak_db = if peak <= 1e-6 { -120.0 } else { 20.0 * peak.log10() };
    (rms_db, peak_db)
}

fn generate_synthetic_test_wav(path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let sample_rate = 48_000u32;
    let duration_secs = 4;
    let total_samples = (sample_rate * duration_secs) as usize;

    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;

    for i in 0..total_samples {
        let t = i as f32 / sample_rate as f32;
        // 50Hz electrical hum (-22 dBFS) throughout
        let hum = 0.08 * (2.0 * PI * 50.0 * t).sin();
        // Segment 1..3s: speech-like harmonic burst + clipping spikes
        let voice = if (1.0..3.0).contains(&t) {
            let env = ((t - 1.0) * PI).sin().abs();
            env * (0.28 * (2.0 * PI * 220.0 * t).sin()
                + 0.16 * (2.0 * PI * 660.0 * t).sin()
                + 0.08 * (2.0 * PI * 1800.0 * t).sin())
        } else {
            0.0
        };
        let spike = if i == 60_000 || i == 96_000 || i == 120_000 {
            1.85
        } else if i == 78_000 || i == 110_000 {
            -1.95
        } else {
            0.0
        };
        writer.write_sample(hum + voice + spike)?;
    }
    writer.finalize()?;
    Ok(())
}

fn generate_synthetic_profile_wav(path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut samples = vec![0.0f32; PROFILE_SAMPLES];
    for (i, s) in samples.iter_mut().enumerate() {
        let t = i as f32 / PROFILE_SAMPLE_RATE as f32;
        *s = 0.25 * (2.0 * PI * 220.0 * t).sin()
            + 0.14 * (2.0 * PI * 660.0 * t).sin()
            + 0.07 * (2.0 * PI * 1800.0 * t).sin();
    }
    save_voice_profile_wav(path, &samples).map_err(|e| e.into())
}

fn read_mono_wav(path: &PathBuf) -> Result<(u32, Vec<f32>), Box<dyn std::error::Error>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        hound::SampleFormat::Int => {
            let max_val = ((1i64 << (spec.bits_per_sample - 1)) - 1) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / max_val))
                .collect::<Result<Vec<_>, _>>()?
        }
    };

    if channels <= 1 {
        Ok((spec.sample_rate, raw))
    } else {
        let mut mono = Vec::with_capacity(raw.len() / channels);
        for frame in raw.chunks(channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum / frame.len() as f32);
        }
        Ok((spec.sample_rate, mono))
    }
}

fn write_mono_wav(
    path: &PathBuf,
    sample_rate: u32,
    samples: &[f32],
) -> Result<(), Box<dyn std::error::Error>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for &s in samples {
        writer.write_sample(s)?;
    }
    writer.finalize()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    if let Some(ref gen_path) = cli.generate_test {
        generate_synthetic_test_wav(gen_path)?;
        println!("Generated synthetic 48kHz test WAV: {}", gen_path.display());
    }
    if let Some(ref prof_path) = cli.generate_profile {
        generate_synthetic_profile_wav(prof_path)?;
        println!("Generated synthetic 3s 16kHz profile WAV: {}", prof_path.display());
    }
    if cli.input.is_none() {
        if cli.generate_test.is_some() || cli.generate_profile.is_some() {
            return Ok(());
        }
        return Err("Missing --input <path.wav> (or pass --generate-test / --generate-profile)".into());
    }

    let input_path = cli.input.unwrap();
    let output_path = cli
        .output
        .unwrap_or_else(|| input_path.with_file_name("output_processed.wav"));

    let (sample_rate, mut samples) = read_mono_wav(&input_path)?;
    let (in_rms_db, in_peak_db) = calc_rms_peak_db(&samples);
    let audio_duration_secs = samples.len() as f64 / sample_rate as f64;
    let frame_size = ((sample_rate as usize) / 100).max(160); // 10ms frames (480 @ 48kHz)

    let mut cfg = DspConfig::default();
    cfg.eq_preset = match cli.preset {
        PresetArg::Natural => EqPreset::Natural,
        PresetArg::Broadcast => EqPreset::Broadcast,
        PresetArg::Esports => EqPreset::Esports,
    };

    let (output_samples, frame_count, elapsed, mode_desc) = match cli.mode {
        ModeArg::Dsp => {
            let mut pipeline = AudioPipeline::new(sample_rate as f32, cfg);
            pipeline.set_mode(ProcessingMode::OriginalDsp);
            let mut frames = 0usize;
            let start = Instant::now();
            for chunk in samples.chunks_mut(frame_size) {
                pipeline.process_block(chunk);
                frames += 1;
            }
            (samples, frames, start.elapsed(), "V1 DSP (48kHz Pure Passthrough)".to_string())
        }
        ModeArg::Full => {
            let profile_path = cli
                .profile
                .ok_or("V2 full mode requires --profile <3s.wav>")?;

            let mut v2_cfg = V2Config::new(sample_rate, cli.models_dir.clone(), profile_path);
            v2_cfg.gtcrn_enabled = !cli.no_gtcrn;
            v2_cfg.voxlock_threads = cli.threads.clamp(1, 2);

            let mut dsp = DspChain::new(sample_rate as f32, cfg);
            let mut post_limiter =
                HardLimiter::new(sample_rate as f32, HardLimiter::DEFAULT_CEILING_DB);
            let mut v2 = V2Processor::from_config(&v2_cfg)
                .map_err(|e| format!("Failed to initialize V2 AI pipeline: {e}"))?;

            let mut out_samples = Vec::with_capacity(samples.len() + sample_rate as usize);
            let mut frames = 0usize;
            let start = Instant::now();

            for chunk in samples.chunks_mut(frame_size) {
                dsp.process_block(chunk);
                v2.process_chunk(chunk, &mut out_samples)
                    .map_err(|e| format!("V2 processing error: {e}"))?;
                frames += 1;
            }
            v2.flush_offline(&mut out_samples)
                .map_err(|e| format!("V2 flush error: {e}"))?;
            out_samples.truncate(samples.len());
            // Enforce -1.5 dBFS ceiling after upsampling
            for s in &mut out_samples {
                *s = post_limiter.process_sample(*s);
            }

            let desc = format!(
                "V2 Full (DSP -> 16kHz Silero VAD -> {}VoxLock -> {}Hz)",
                if v2_cfg.gtcrn_enabled { "GTCRN -> " } else { "" },
                sample_rate
            );
            (out_samples, frames, start.elapsed(), desc)
        }
        ModeArg::Vc | ModeArg::All => {
            let voice_path = cli
                .voice
                .ok_or("V3 vc/all mode requires --voice <voice.onnx>")?;
            let quality = match cli.quality {
                QualityArg::LowLatency => VcQualityPreset::LowLatency,
                QualityArg::Balanced => VcQualityPreset::Balanced,
                QualityArg::HighFidelity => VcQualityPreset::HighFidelity,
            };

            let mut v2 = if matches!(cli.mode, ModeArg::All) {
                let profile_path = cli
                    .profile
                    .ok_or("Mode `all` requires --profile <3s.wav> alongside --voice <voice.onnx>")?;
                let mut v2_cfg = V2Config::new(sample_rate, cli.models_dir.clone(), profile_path);
                v2_cfg.gtcrn_enabled = !cli.no_gtcrn;
                v2_cfg.voxlock_threads = cli.threads.clamp(1, 2);
                Some(
                    V2Processor::from_config(&v2_cfg)
                        .map_err(|e| format!("Failed to initialize V2 AI pipeline: {e}"))?,
                )
            } else {
                None
            };

            let rvc_cfg = RvcConfig {
                input_sample_rate: sample_rate,
                voice_sample_rate: cli.voice_sr,
                models_dir: cli.models_dir.clone(),
                voice_model_path: voice_path,
                pitch_semitones: cli.pitch,
                rms_mix: cli.rms_mix,
                quality_preset: quality,
                vad_threshold: 0.45,
            };
            let mut rvc = RvcStreamProcessor::from_config(&rvc_cfg)
                .map_err(|e| format!("Failed to initialize V3 RVC pipeline: {e}"))?;
            let backend_label = rvc.backend().display_label();

            let mut dsp = DspChain::new(sample_rate as f32, cfg);
            let mut post_limiter =
                HardLimiter::new(sample_rate as f32, HardLimiter::DEFAULT_CEILING_DB);

            let mut mid_v2 = Vec::with_capacity(frame_size * 4);
            let mut out_samples = Vec::with_capacity(samples.len() + sample_rate as usize);
            let mut frames = 0usize;
            let start = Instant::now();

            for chunk in samples.chunks_mut(frame_size) {
                dsp.process_block(chunk);
                if let Some(ref mut v2_proc) = v2 {
                    mid_v2.clear();
                    v2_proc
                        .process_chunk(chunk, &mut mid_v2)
                        .map_err(|e| format!("V2 processing error: {e}"))?;
                    if !mid_v2.is_empty() {
                        rvc.process_chunk(&mid_v2, &mut out_samples)
                            .map_err(|e| format!("V3 VC processing error: {e}"))?;
                    }
                } else {
                    rvc.process_chunk(chunk, &mut out_samples)
                        .map_err(|e| format!("V3 VC processing error: {e}"))?;
                }
                frames += 1;
            }
            if let Some(ref mut v2_proc) = v2 {
                mid_v2.clear();
                v2_proc
                    .flush_offline(&mut mid_v2)
                    .map_err(|e| format!("V2 flush error: {e}"))?;
                if !mid_v2.is_empty() {
                    rvc.process_chunk(&mid_v2, &mut out_samples)
                        .map_err(|e| format!("V3 VC flush error: {e}"))?;
                }
            }
            rvc.flush_offline(&mut out_samples)
                .map_err(|e| format!("V3 VC tail flush error: {e}"))?;
            out_samples.truncate(samples.len());
            for s in &mut out_samples {
                *s = post_limiter.process_sample(*s);
            }

            let desc = format!(
                "{} (Backend: {}, Pitch: {:+.1}, RMS Mix: {:.2}, VAD Skipped: {})",
                if matches!(cli.mode, ModeArg::All) {
                    "V3 All (DSP -> VoxLock -> RVC + SOLA)"
                } else {
                    "V3 VC (DSP -> VAD -> RVC + SOLA)"
                },
                backend_label,
                cli.pitch,
                cli.rms_mix,
                rvc.skipped_silent_blocks
            );
            (out_samples, frames, start.elapsed(), desc)
        }
    };

    write_mono_wav(&output_path, sample_rate, &output_samples)?;

    let (out_rms_db, out_peak_db) = calc_rms_peak_db(&output_samples);
    let rtf = elapsed.as_secs_f64() / audio_duration_secs.max(1e-6);
    let avg_frame_us = elapsed.as_secs_f64() * 1e6 / frame_count.max(1) as f64;
    let peak_pass = out_peak_db <= -1.49;
    let rtf_pass = rtf < 0.5;

    println!("================ VoiceClean Offline Test Report ================");
    println!("Mode          : {}", mode_desc);
    println!("Input WAV     : {} ({} Hz, {:.2}s)", input_path.display(), sample_rate, audio_duration_secs);
    println!("Output WAV    : {}", output_path.display());
    println!("Before        : RMS = {:6.2} dBFS | Peak = {:6.2} dBFS", in_rms_db, in_peak_db);
    println!("After         : RMS = {:6.2} dBFS | Peak = {:6.2} dBFS", out_rms_db, out_peak_db);
    println!("Avg Frame Time: {:6.2} us (frame = {} samples / 10ms)", avg_frame_us, frame_size);
    println!("Real-Time RTF : {:.5} (target < 0.50000) -> {}", rtf, if rtf_pass { "PASS" } else { "FAIL" });
    println!("Limiter Check : Peak <= -1.5 dBFS -> {}", if peak_pass { "PASS" } else { "FAIL" });
    println!("================================================================");

    if !peak_pass || !rtf_pass {
        std::process::exit(1);
    }
    Ok(())
}
