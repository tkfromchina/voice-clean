use audio_core::ai::ProcessingMode;
use audio_core::dsp::{DspConfig, EqPreset};
use audio_core::AudioPipeline;
use clap::{Parser, ValueEnum};
use std::f32::consts::PI;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    Dsp,
    Full,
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
    /// Processing mode: dsp (V1) or full (V2)
    #[arg(long, value_enum, default_value = "dsp")]
    mode: ModeArg,

    /// Input WAV path (16-bit PCM or 32-bit float)
    #[arg(long)]
    input: Option<PathBuf>,

    /// Output WAV path
    #[arg(long)]
    output: Option<PathBuf>,

    /// Optional 3-second voice profile WAV for V2 full mode
    #[arg(long)]
    profile: Option<PathBuf>,

    /// EQ preset
    #[arg(long, value_enum, default_value = "natural")]
    preset: PresetArg,

    /// Generate a synthetic 48kHz test WAV with 50Hz hum + speech tone + clipping spikes
    #[arg(long)]
    generate_test: Option<PathBuf>,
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
        // Segment 0..1s: silence + hum only (tests HPF + Noise Gate)
        // Segment 1..3s: speech-like harmonic burst + clipping spikes (tests EQ + -1.5 dBFS Limiter)
        // Segment 3..4s: hum tail (tests smooth gate release)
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
        if cli.input.is_none() {
            return Ok(());
        }
    }

    let input_path = cli
        .input
        .ok_or("Missing --input <path.wav> (or pass --generate-test <path.wav>)")?;
    let output_path = cli
        .output
        .unwrap_or_else(|| input_path.with_file_name("output_processed.wav"));

    let (sample_rate, mut samples) = read_mono_wav(&input_path)?;
    let (in_rms_db, in_peak_db) = calc_rms_peak_db(&samples);

    let mut cfg = DspConfig::default();
    cfg.eq_preset = match cli.preset {
        PresetArg::Natural => EqPreset::Natural,
        PresetArg::Broadcast => EqPreset::Broadcast,
        PresetArg::Esports => EqPreset::Esports,
    };

    let mut pipeline = AudioPipeline::new(sample_rate as f32, cfg);
    match cli.mode {
        ModeArg::Dsp => pipeline.set_mode(ProcessingMode::OriginalDsp),
        ModeArg::Full => {
            if let Some(ref profile) = cli.profile {
                println!(
                    "[V2 Placeholder] Loaded voice profile path: {} (bypass active in V1)",
                    profile.display()
                );
            }
            pipeline.set_mode(ProcessingMode::VoiceIsolate);
        }
    }

    let frame_size = ((sample_rate as usize) / 100).max(160); // 10ms frames (480 @ 48kHz)
    let mut frame_count = 0usize;
    let start = Instant::now();
    for chunk in samples.chunks_mut(frame_size) {
        pipeline.process_block(chunk);
        frame_count += 1;
    }
    let elapsed = start.elapsed();

    write_mono_wav(&output_path, sample_rate, &samples)?;

    let (out_rms_db, out_peak_db) = calc_rms_peak_db(&samples);
    let audio_duration_secs = samples.len() as f64 / sample_rate as f64;
    let rtf = elapsed.as_secs_f64() / audio_duration_secs.max(1e-6);
    let avg_frame_us = elapsed.as_secs_f64() * 1e6 / frame_count.max(1) as f64;
    let peak_pass = out_peak_db <= -1.49;
    let rtf_pass = rtf < 0.5;

    println!("================ VoiceClean Offline Test Report ================");
    println!("Mode          : {:?}", cli.mode);
    println!("Input WAV     : {} ({} Hz, {:.2}s)", input_path.display(), sample_rate, audio_duration_secs);
    println!("Output WAV    : {}", output_path.display());
    println!("Before DSP    : RMS = {:6.2} dBFS | Peak = {:6.2} dBFS", in_rms_db, in_peak_db);
    println!("After  DSP    : RMS = {:6.2} dBFS | Peak = {:6.2} dBFS", out_rms_db, out_peak_db);
    println!("Avg Frame Time: {:6.2} us (frame = {} samples / 10ms)", avg_frame_us, frame_size);
    println!("Real-Time RTF : {:.5} (target < 0.50000) -> {}", rtf, if rtf_pass { "PASS" } else { "FAIL" });
    println!("Limiter Check : Peak <= -1.5 dBFS -> {}", if peak_pass { "PASS" } else { "FAIL" });
    println!("================================================================");

    if !peak_pass || !rtf_pass {
        std::process::exit(1);
    }
    Ok(())
}
