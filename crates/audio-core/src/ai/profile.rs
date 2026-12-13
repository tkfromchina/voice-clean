use rubato::{FftFixedIn, Resampler};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const PROFILE_SAMPLE_RATE: u32 = 16_000;
pub const PROFILE_DURATION_SECS: usize = 3;
pub const PROFILE_SAMPLES: usize = (PROFILE_SAMPLE_RATE as usize) * PROFILE_DURATION_SECS; // 48,000
pub const RECORDING_DURATION_SECS: usize = 6;
pub const VOICE_PROFILE_FILENAME: &str = "voice_profile.wav";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceProfileInfo {
    pub exists: bool,
    pub path: String,
    pub duration_secs: f32,
    pub rms_db: f32,
    pub waveform_peaks: Vec<f32>,
}

/// Resample arbitrary mono audio to 16kHz using `rubato` FFT resampler.
pub fn resample_to_16k(samples: &[f32], input_rate: u32) -> Result<Vec<f32>, String> {
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    if input_rate == PROFILE_SAMPLE_RATE {
        return Ok(samples.to_vec());
    }

    let chunk_size = 1024usize;
    let mut resampler = FftFixedIn::<f32>::new(
        input_rate as usize,
        PROFILE_SAMPLE_RATE as usize,
        chunk_size,
        2,
        1,
    )
    .map_err(|e| format!("初始化重采样器失败: {e}"))?;

    let expected_len =
        ((samples.len() as f64) * (PROFILE_SAMPLE_RATE as f64) / (input_rate as f64)).ceil()
            as usize;
    let mut out = Vec::with_capacity(expected_len + 1024);
    let mut pos = 0usize;
    let mut in_buf = vec![vec![0.0f32; chunk_size]];
    let mut out_buf = resampler.output_buffer_allocate(true);

    while pos + chunk_size <= samples.len() {
        in_buf[0].copy_from_slice(&samples[pos..pos + chunk_size]);
        let (_, n_out) = resampler
            .process_into_buffer(&in_buf, &mut out_buf, None)
            .map_err(|e| format!("重采样处理失败: {e}"))?;
        out.extend_from_slice(&out_buf[0][..n_out]);
        pos += chunk_size;
    }

    if pos < samples.len() {
        let rem = samples.len() - pos;
        in_buf[0][..rem].copy_from_slice(&samples[pos..]);
        in_buf[0][rem..].fill(0.0);
        let (_, n_out) = resampler
            .process_into_buffer(&in_buf, &mut out_buf, None)
            .map_err(|e| format!("重采样尾帧处理失败: {e}"))?;
        let keep = ((rem as f64) * (PROFILE_SAMPLE_RATE as f64) / (input_rate as f64)).round()
            as usize;
        out.extend_from_slice(&out_buf[0][..n_out.min(keep)]);
    }

    Ok(out)
}

/// Extract the cleanest, most energy-stable 3-second 16kHz mono segment from a 6-second recording.
///
/// Scoring combines:
/// - High mean speech energy (favors active speech over silence)
/// - Energy stability across 100ms sub-frames (penalizes brief spikes/silences)
/// - Rejects too-quiet recordings (RMS < 0.003) and clipped recordings (>1% samples >= 0.99)
pub fn extract_best_3s_profile(samples: &[f32], input_sample_rate: u32) -> Result<Vec<f32>, String> {
    if samples.iter().any(|v| !v.is_finite()) {
        return Err("麦克风采样数据包含无效值（NaN/Inf）。".into());
    }

    let pcm_16k = resample_to_16k(samples, input_sample_rate)?;
    if pcm_16k.len() < PROFILE_SAMPLES {
        return Err(format!(
            "录音时长不足 3 秒（当前 {:.2} 秒），请连续清晰朗读 6 秒。",
            pcm_16k.len() as f32 / PROFILE_SAMPLE_RATE as f32
        ));
    }

    // Analyze in 100ms frames (1600 samples @ 16kHz) so 3 seconds = 30 frames.
    let frame_len = 1600usize;
    let window_frames = PROFILE_SAMPLES / frame_len; // 30
    let max_samples = pcm_16k.len().min(30 * PROFILE_SAMPLE_RATE as usize);
    let num_frames = max_samples / frame_len;

    let mut frame_rms = Vec::with_capacity(num_frames);
    let mut frame_clip = Vec::with_capacity(num_frames);
    for f in 0..num_frames {
        let slice = &pcm_16k[f * frame_len..(f + 1) * frame_len];
        let sq: f64 = slice.iter().map(|&v| (v as f64) * (v as f64)).sum();
        frame_rms.push((sq / frame_len as f64).sqrt());
        let clips = slice.iter().filter(|&&v| v.abs() >= 0.99).count();
        frame_clip.push(clips);
    }

    let mut best_start = 0usize;
    let mut best_score = f64::NEG_INFINITY;

    if num_frames >= window_frames {
        for start_f in 0..=(num_frames - window_frames) {
            let win_rms = &frame_rms[start_f..start_f + window_frames];
            let mean: f64 = win_rms.iter().sum::<f64>() / window_frames as f64;
            if mean < 1e-6 {
                continue;
            }
            let var: f64 = win_rms
                .iter()
                .map(|&r| {
                    let d = r - mean;
                    d * d
                })
                .sum::<f64>()
                / window_frames as f64;
            let cv = var.sqrt() / mean.max(1e-6); // coefficient of variation (lower = more stable)
            let active_ratio = win_rms.iter().filter(|&&r| r > 0.005).count() as f64
                / window_frames as f64;
            let clip_count: usize = frame_clip[start_f..start_f + window_frames].iter().sum();
            let clip_penalty = if clip_count > PROFILE_SAMPLES / 100 {
                0.25
            } else {
                1.0
            };

            // Reward high energy + high active speech ratio + low variance (stable voice)
            let score = mean * (0.4 + 0.6 * active_ratio) / (1.0 + 0.5 * cv) * clip_penalty;
            if score > best_score {
                best_score = score;
                best_start = start_f * frame_len;
            }
        }
    }

    let end = (best_start + PROFILE_SAMPLES).min(pcm_16k.len());
    let start = end.saturating_sub(PROFILE_SAMPLES);
    let segment = pcm_16k[start..end].to_vec();

    let rms = calc_rms(&segment);
    if rms <= 0.003 {
        return Err("录音音量过小，请靠近麦克风清晰朗读后重试。".into());
    }
    let clipped = segment.iter().filter(|&&v| v.abs() >= 0.99).count();
    if clipped >= PROFILE_SAMPLES / 100 {
        return Err("录音存在明显削波爆音，请适当调低麦克风增益后重试。".into());
    }

    Ok(segment)
}

pub fn calc_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&v| (v as f64) * (v as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

pub fn rms_to_db(rms: f32) -> f32 {
    if rms <= 1e-6 {
        -120.0
    } else {
        20.0 * rms.log10()
    }
}

pub fn compute_waveform_peaks(samples: &[f32], bars: usize) -> Vec<f32> {
    if samples.is_empty() || bars == 0 {
        return vec![0.0; bars];
    }
    let step = (samples.len() / bars).max(1);
    let mut peaks = Vec::with_capacity(bars);
    let mut max_peak = 0.001f32;
    for i in 0..bars {
        let start = i * step;
        let end = ((i + 1) * step).min(samples.len());
        if start >= samples.len() {
            peaks.push(0.0);
            continue;
        }
        let rms = calc_rms(&samples[start..end]);
        max_peak = max_peak.max(rms);
        peaks.push(rms);
    }
    for p in &mut peaks {
        *p = (*p / max_peak).clamp(0.06, 1.0);
    }
    peaks
}

/// Atomically save a 16kHz mono 16-bit PCM WAV file (`voice_profile.wav`).
pub fn save_voice_profile_wav(path: &Path, samples_16k: &[f32]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建声纹目录 {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("wav.tmp");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: PROFILE_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer =
        hound::WavWriter::create(&tmp, spec).map_err(|e| format!("创建声纹文件失败: {e}"))?;
    for &s in samples_16k {
        let pcm = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        writer
            .write_sample(pcm)
            .map_err(|e| format!("写入声纹样本失败: {e}"))?;
    }
    writer
        .finalize()
        .map_err(|e| format!("完成声纹文件写入失败: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("保存声纹文件失败: {e}"))?;
    Ok(())
}

/// Load a voice profile WAV from disk, downmix to mono, resample to 16kHz, and ensure 3s length.
pub fn load_voice_profile_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| format!("无法读取声纹文件 {}: {e}", path.display()))?;
    let spec = reader.spec();
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解码浮点 WAV 失败: {e}"))?,
        hound::SampleFormat::Int => {
            let max_val = ((1i64 << (spec.bits_per_sample.saturating_sub(1))) - 1).max(1) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / max_val))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("解码整型 WAV 失败: {e}"))?
        }
    };

    let mono = if ch == 1 {
        raw
    } else {
        raw.chunks(ch)
            .map(|frame| frame.iter().copied().sum::<f32>() / frame.len() as f32)
            .collect()
    };

    let mut pcm_16k = resample_to_16k(&mono, spec.sample_rate)?;
    if pcm_16k.len() > PROFILE_SAMPLES {
        pcm_16k = extract_best_3s_profile(&pcm_16k, PROFILE_SAMPLE_RATE)?;
    } else if pcm_16k.len() < PROFILE_SAMPLES {
        if pcm_16k.len() < PROFILE_SAMPLE_RATE as usize {
            return Err("声纹样本过短（不足 1 秒）。".into());
        }
        pcm_16k.resize(PROFILE_SAMPLES, 0.0);
    }
    Ok(pcm_16k)
}

pub fn inspect_voice_profile(path: &Path) -> VoiceProfileInfo {
    if !path.is_file() {
        return VoiceProfileInfo {
            exists: false,
            path: path.to_string_lossy().into_owned(),
            duration_secs: 0.0,
            rms_db: -120.0,
            waveform_peaks: Vec::new(),
        };
    }

    match load_voice_profile_wav(path) {
        Ok(samples) => {
            let rms = calc_rms(&samples);
            VoiceProfileInfo {
                exists: true,
                path: path.to_string_lossy().into_owned(),
                duration_secs: samples.len() as f32 / PROFILE_SAMPLE_RATE as f32,
                rms_db: rms_to_db(rms),
                waveform_peaks: compute_waveform_peaks(&samples, 32),
            }
        }
        Err(_) => VoiceProfileInfo {
            exists: false,
            path: path.to_string_lossy().into_owned(),
            duration_secs: 0.0,
            rms_db: -120.0,
            waveform_peaks: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn extracts_most_stable_3s_from_6s_48k_recording() {
        let sr = 48_000usize;
        let mut rec = vec![0.0f32; sr * 6];
        // 0..1.5s: silence
        // 1.5..4.5s: clean, steady speech-like tone (3.0s)
        // 4.5..6.0s: silence
        for i in (sr * 3 / 2)..(sr * 9 / 2) {
            let t = i as f32 / sr as f32;
            rec[i] = 0.25 * (2.0 * PI * 220.0 * t).sin() + 0.12 * (2.0 * PI * 660.0 * t).sin();
        }
        let best = extract_best_3s_profile(&rec, sr as u32).expect("should extract 3s profile");
        assert_eq!(best.len(), PROFILE_SAMPLES);
        assert!(calc_rms(&best) > 0.15, "extracted segment should contain the active speech");
    }

    #[test]
    fn rejects_silent_recording() {
        let rec = vec![0.0001f32; 48_000 * 6];
        assert!(extract_best_3s_profile(&rec, 48_000).is_err());
    }
}
