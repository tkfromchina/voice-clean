use super::{AtomicTelemetry, AudioDeviceInfo, AudioDevicesSnapshot, RoutingConfig, SharedControls};
use audio_core::ai::{RealtimeRvcConverter, RealtimeVoiceIsolator};
use audio_core::drift::create_drift_channel;
use audio_core::dsp::DspConfig;
use audio_core::AudioPipeline;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use rtrb::Producer;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

pub struct CpalBackend {
    controls: Arc<SharedControls>,
    telemetry: Arc<AtomicTelemetry>,
    _input_stream: Option<Stream>,
    _monitor_stream: Option<Stream>,
}

// Streams are only mutated under the AudioEngineManager Mutex on the control thread.
unsafe impl Send for CpalBackend {}

impl CpalBackend {
    pub fn new(controls: Arc<SharedControls>, telemetry: Arc<AtomicTelemetry>) -> Self {
        Self {
            controls,
            telemetry,
            _input_stream: None,
            _monitor_stream: None,
        }
    }

    pub fn start(&mut self, routing: &RoutingConfig, mut rec_tx: Producer<f32>) -> Result<String, String> {
        self._input_stream = None;
        self._monitor_stream = None;

        let host = cpal::default_host();
        let input_device = find_input_device(&host, routing.input_device_id.as_deref())
            .ok_or_else(|| "未检测到可用麦克风设备".to_string())?;
        let input_name = input_device.name().unwrap_or_else(|_| "默认麦克风".into());

        let supported_in = input_device
            .default_input_config()
            .map_err(|e| format!("无法读取输入设备格式: {e}"))?;
        let sample_rate = supported_in.sample_rate().0 as f32;
        self.controls
            .capture_sample_rate
            .store(sample_rate as u32, Ordering::Relaxed);
        let in_channels = supported_in.channels() as usize;
        let in_config: StreamConfig = supported_in.config();

        let (mut drift_tx, mut drift_rx) = create_drift_channel(4096, 960);

        let controls_in = self.controls.clone();
        let telemetry_in = self.telemetry.clone();
        let initial_dsp: DspConfig = controls_in.dsp.lock().unwrap().clone();
        let mut pipeline = AudioPipeline::new(sample_rate, initial_dsp);
        pipeline.set_mode(*controls_in.mode.lock().unwrap());
        let models_dir = controls_in.models_dir();
        let profile_path = controls_in.profile_path();
        let isolator = RealtimeVoiceIsolator::spawn(
            sample_rate as u32,
            &models_dir,
            &profile_path,
            controls_in.v2_shared.clone(),
        );
        pipeline.set_isolation_engine(Box::new(isolator));

        let (voice_path, voice_sr) = controls_in.resolved_voice_selection();
        let converter = RealtimeRvcConverter::spawn(
            sample_rate as u32,
            &models_dir,
            voice_path,
            voice_sr,
            controls_in.v3_shared.clone(),
        );
        pipeline.set_voice_converter(Box::new(converter));
        pipeline.set_vc_with_isolation(controls_in.v3_shared.with_isolation());

        let mut last_dsp_ver = controls_in.dsp_version.load(Ordering::Relaxed);
        let mut mono_buf = vec![0.0f32; 4096];

        let err_fn = |err| {
            eprintln!("[VoiceClean cpal] audio stream error: {err}");
        };

        let input_stream = match supported_in.sample_format() {
            SampleFormat::F32 => input_device
                .build_input_stream(
                    &in_config,
                    move |data: &[f32], _| {
                        process_capture_callback(
                            data,
                            in_channels,
                            sample_rate,
                            &controls_in,
                            &telemetry_in,
                            &mut pipeline,
                            &mut last_dsp_ver,
                            &mut mono_buf,
                            &mut drift_tx,
                            &mut rec_tx,
                        );
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("启动输入流失败: {e}"))?,
            SampleFormat::I16 => input_device
                .build_input_stream(
                    &in_config,
                    move |data: &[i16], _| {
                        let frames = (data.len() / in_channels.max(1)).min(mono_buf.len());
                        for f in 0..frames {
                            let mut sum = 0.0f32;
                            for c in 0..in_channels {
                                sum += data[f * in_channels + c] as f32 / 32768.0;
                            }
                            mono_buf[f] = sum / in_channels.max(1) as f32;
                        }
                        run_pipeline_block(
                            &mut mono_buf[..frames],
                            sample_rate,
                            &controls_in,
                            &telemetry_in,
                            &mut pipeline,
                            &mut last_dsp_ver,
                            &mut drift_tx,
                            &mut rec_tx,
                        );
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("启动 I16 输入流失败: {e}"))?,
            other => return Err(format!("暂不支持的采样格式: {other:?}")),
        };

        input_stream
            .play()
            .map_err(|e| format!("播放输入流失败: {e}"))?;
        self._input_stream = Some(input_stream);

        // Optional local monitor stream (gated by atomic `monitor_enabled`, silent when off)
        if let Some(out_dev) = find_output_device(&host, routing.monitor_device_id.as_deref()) {
            if let Ok(supported_out) = out_dev.default_output_config() {
                let out_channels = supported_out.channels() as usize;
                let out_cfg: StreamConfig = supported_out.config();
                let controls_out = self.controls.clone();
                let mut pull_buf = vec![0.0f32; 4096];

                if let Ok(out_stream) = out_dev.build_output_stream(
                    &out_cfg,
                    move |data: &mut [f32], _| {
                        let frames = (data.len() / out_channels.max(1)).min(pull_buf.len());
                        drift_rx.pull_slice(&mut pull_buf[..frames]);
                        let monitor_on = controls_out.monitor_enabled.load(Ordering::Relaxed);
                        for f in 0..frames {
                            let s = if monitor_on { pull_buf[f] } else { 0.0 };
                            for c in 0..out_channels {
                                data[f * out_channels + c] = s;
                            }
                        }
                    },
                    err_fn,
                    None,
                ) {
                    if out_stream.play().is_ok() {
                        self._monitor_stream = Some(out_stream);
                    }
                }
            }
        }

        Ok(format!("运行中 · {input_name} ({} Hz)", sample_rate as u32))
    }
}

#[allow(clippy::too_many_arguments)]
fn process_capture_callback(
    data: &[f32],
    in_channels: usize,
    sample_rate: f32,
    controls: &SharedControls,
    telemetry: &AtomicTelemetry,
    pipeline: &mut AudioPipeline,
    last_dsp_ver: &mut u32,
    mono_buf: &mut [f32],
    drift_tx: &mut audio_core::drift::DriftProducer,
    rec_tx: &mut Producer<f32>,
) {
    let ch = in_channels.max(1);
    let frames = (data.len() / ch).min(mono_buf.len());
    for f in 0..frames {
        let mut sum = 0.0f32;
        for c in 0..ch {
            sum += data[f * ch + c];
        }
        mono_buf[f] = sum / ch as f32;
    }
    run_pipeline_block(
        &mut mono_buf[..frames],
        sample_rate,
        controls,
        telemetry,
        pipeline,
        last_dsp_ver,
        drift_tx,
        rec_tx,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_pipeline_block(
    samples: &mut [f32],
    sample_rate: f32,
    controls: &SharedControls,
    telemetry: &AtomicTelemetry,
    pipeline: &mut AudioPipeline,
    last_dsp_ver: &mut u32,
    drift_tx: &mut audio_core::drift::DriftProducer,
    rec_tx: &mut Producer<f32>,
) {
    let t0 = Instant::now();
    // Lock-free enrollment recording tap (zero allocation, zero blocking)
    if controls.recording_active.load(Ordering::Relaxed) {
        if let Ok(chunk) = rec_tx.write_chunk_uninit(samples.len()) {
            chunk.fill_from_iter(samples.iter().copied());
        }
    }
    let ver = controls.dsp_version.load(Ordering::Relaxed);
    if ver != *last_dsp_ver {
        if let Ok(cfg) = controls.dsp.try_lock() {
            pipeline.update_dsp_config(&cfg);
            if let Ok(mode) = controls.mode.try_lock() {
                pipeline.set_mode(*mode);
            }
            *last_dsp_ver = ver;
        }
    }

    pipeline.set_enabled(controls.enabled.load(Ordering::Relaxed));
    pipeline.set_vc_with_isolation(controls.v3_shared.with_isolation());
    if controls.muted.load(Ordering::Relaxed) {
        samples.fill(0.0);
    }

    let meter = pipeline.process_block(samples);
    drift_tx.push_slice(samples);

    let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;
    let block_ms = (samples.len() as f32 / sample_rate) * 1000.0;
    let cpu_pct = if block_ms > 0.0 {
        (elapsed_ms / block_ms * 100.0).clamp(0.1, 99.9)
    } else {
        0.1
    };

    telemetry.store_levels(
        meter.input.rms_db,
        meter.input.peak_db,
        meter.output.rms_db,
        meter.output.peak_db,
    );
    telemetry.store_perf(elapsed_ms.max(0.2), cpu_pct);
}

fn find_input_device(host: &cpal::Host, id: Option<&str>) -> Option<cpal::Device> {
    if let Some(target) = id {
        if let Ok(mut devs) = host.input_devices() {
            if let Some(found) = devs.find(|d| d.name().ok().as_deref() == Some(target)) {
                return Some(found);
            }
        }
    }
    host.default_input_device()
}

fn find_output_device(host: &cpal::Host, id: Option<&str>) -> Option<cpal::Device> {
    if let Some(target) = id {
        if let Ok(mut devs) = host.output_devices() {
            if let Some(found) = devs.find(|d| d.name().ok().as_deref() == Some(target)) {
                return Some(found);
            }
        }
    }
    host.default_output_device()
}

pub fn enumerate_devices() -> AudioDevicesSnapshot {
    let host = cpal::default_host();
    let default_in = host.default_input_device().and_then(|d| d.name().ok());
    let default_out = host.default_output_device().and_then(|d| d.name().ok());

    let inputs = host
        .input_devices()
        .map(|devs| {
            devs.filter_map(|d| {
                let name = d.name().ok()?;
                Some(AudioDeviceInfo {
                    is_default: default_in.as_deref() == Some(name.as_str()),
                    is_vb_cable: name.to_lowercase().contains("cable")
                        || name.to_lowercase().contains("blackhole"),
                    id: name.clone(),
                    name,
                })
            })
            .collect()
        })
        .unwrap_or_default();

    let outputs = host
        .output_devices()
        .map(|devs| {
            devs.filter_map(|d| {
                let name = d.name().ok()?;
                let lower = name.to_lowercase();
                Some(AudioDeviceInfo {
                    is_default: default_out.as_deref() == Some(name.as_str()),
                    is_vb_cable: lower.contains("cable input")
                        || lower.contains("vb-audio")
                        || lower.contains("blackhole"),
                    id: name.clone(),
                    name,
                })
            })
            .collect()
        })
        .unwrap_or_default();

    AudioDevicesSnapshot { inputs, outputs }
}
