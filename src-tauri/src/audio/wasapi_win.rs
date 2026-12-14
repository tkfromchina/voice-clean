#![cfg(target_os = "windows")]

use super::{AtomicTelemetry, AudioDeviceInfo, AudioDevicesSnapshot, RoutingConfig, SharedControls};
use audio_core::ai::{RealtimeRvcConverter, RealtimeVoiceIsolator};
use audio_core::drift::create_drift_channel;
use audio_core::AudioPipeline;
use rtrb::Producer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::PWSTR;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;

pub struct WasapiBackend {
    controls: Arc<SharedControls>,
    telemetry: Arc<AtomicTelemetry>,
    stop_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

impl WasapiBackend {
    pub fn new(controls: Arc<SharedControls>, telemetry: Arc<AtomicTelemetry>) -> Self {
        Self {
            controls,
            telemetry,
            stop_flag: None,
            worker: None,
        }
    }

    pub fn stop(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }

    pub fn start(&mut self, routing: &RoutingConfig, rec_tx: Producer<f32>) -> Result<String, String> {
        self.stop();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag_clone = stop_flag.clone();
        let controls = self.controls.clone();
        let telemetry = self.telemetry.clone();
        let routing_clone = routing.clone();

        let handle = thread::Builder::new()
            .name("voiceclean-wasapi".into())
            .spawn(move || {
                run_wasapi_supervisor(flag_clone, controls, telemetry, routing_clone, rec_tx);
            })
            .map_err(|e| format!("无法启动 WASAPI 音频线程: {e}"))?;

        self.stop_flag = Some(stop_flag);
        self.worker = Some(handle);
        Ok("WASAPI 低延迟引擎已启动（支持热插拔与休眠自动恢复）".into())
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Supervisor loop: automatically recovers from USB mic hot-plug or Windows sleep/wake invalidation.
fn run_wasapi_supervisor(
    stop_flag: Arc<AtomicBool>,
    controls: Arc<SharedControls>,
    telemetry: Arc<AtomicTelemetry>,
    routing: RoutingConfig,
    mut rec_tx: Producer<f32>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    while !stop_flag.load(Ordering::Relaxed) {
        if let Err(err) = run_wasapi_session(&stop_flag, &controls, &telemetry, &routing, &mut rec_tx) {
            eprintln!("[VoiceClean WASAPI] session interrupted ({err}), reconnecting in 1s...");
            for _ in 0..10 {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    unsafe {
        CoUninitialize();
    }
}

struct RenderEndpoint {
    client: IAudioClient,
    svc: IAudioRenderClient,
    buf_frames: u32,
    channels: usize,
    is_float: bool,
}

unsafe fn open_render_endpoint(
    enumerator: &IMMDeviceEnumerator,
    device_id: Option<&str>,
    buffer_duration_hns: i64,
) -> Result<RenderEndpoint, String> {
    let dev = resolve_device(enumerator, eRender, device_id)?;
    let client: IAudioClient = dev
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| format!("Render Activate failed: {e}"))?;
    let fmt_ptr = client
        .GetMixFormat()
        .map_err(|e| format!("Render GetMixFormat failed: {e}"))?;
    let fmt = *fmt_ptr;
    let channels = fmt.nChannels as usize;
    let is_float = is_ieee_float(fmt_ptr);
    client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            buffer_duration_hns,
            0,
            fmt_ptr,
            None,
        )
        .map_err(|e| format!("Render Initialize failed: {e}"))?;
    CoTaskMemFree(Some(fmt_ptr as *const _));

    let svc: IAudioRenderClient = client
        .GetService()
        .map_err(|e| format!("IAudioRenderClient failed: {e}"))?;
    let buf_frames = client
        .GetBufferSize()
        .map_err(|e| format!("Render GetBufferSize failed: {e}"))?;
    client
        .Start()
        .map_err(|e| format!("Render Start failed: {e}"))?;

    Ok(RenderEndpoint {
        client,
        svc,
        buf_frames,
        channels,
        is_float,
    })
}

unsafe fn write_render_endpoint(
    ep: &RenderEndpoint,
    drift_rx: &mut audio_core::drift::DriftConsumer,
    mono_out: &mut [f32],
    allow_audio: bool,
) -> Result<(), String> {
    let padding = ep
        .client
        .GetCurrentPadding()
        .map_err(|e| format!("Render GetCurrentPadding failed: {e}"))?;
    let avail = ep.buf_frames.saturating_sub(padding) as usize;
    if avail == 0 {
        return Ok(());
    }
    let frames = avail.min(mono_out.len());
    drift_rx.pull_slice(&mut mono_out[..frames]);
    if !allow_audio {
        mono_out[..frames].fill(0.0);
    }
    let out_ptr = ep
        .svc
        .GetBuffer(frames as u32)
        .map_err(|e| format!("Render GetBuffer failed: {e}"))?;
    if ep.is_float {
        let out_slice =
            std::slice::from_raw_parts_mut(out_ptr as *mut f32, frames * ep.channels);
        for f in 0..frames {
            let s = mono_out[f];
            for c in 0..ep.channels {
                out_slice[f * ep.channels + c] = s;
            }
        }
    } else {
        let out_slice =
            std::slice::from_raw_parts_mut(out_ptr as *mut i16, frames * ep.channels);
        for f in 0..frames {
            let s = (mono_out[f].clamp(-1.0, 1.0) * 32767.0) as i16;
            for c in 0..ep.channels {
                out_slice[f * ep.channels + c] = s;
            }
        }
    }
    ep.svc
        .ReleaseBuffer(frames as u32, 0)
        .map_err(|e| format!("Render ReleaseBuffer failed: {e}"))?;
    Ok(())
}

fn is_virtual_cable_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("cable input")
        || lower.contains("vb-audio")
        || lower.contains("voicemeeter")
        || lower.contains("virtual")
}

fn run_wasapi_session(
    stop_flag: &AtomicBool,
    controls: &SharedControls,
    telemetry: &AtomicTelemetry,
    routing: &RoutingConfig,
    rec_tx: &mut Producer<f32>,
) -> Result<(), String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;

        let capture_dev = resolve_device(&enumerator, eCapture, routing.input_device_id.as_deref())?;
        let cap_client: IAudioClient = capture_dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Capture Activate failed: {e}"))?;

        let cap_fmt_ptr = cap_client
            .GetMixFormat()
            .map_err(|e| format!("Capture GetMixFormat failed: {e}"))?;
        let cap_fmt = *cap_fmt_ptr;
        let sample_rate = cap_fmt.nSamplesPerSec as f32;
        let cap_channels = cap_fmt.nChannels as usize;
        let cap_is_float = is_ieee_float(cap_fmt_ptr);

        // 20ms shared-mode buffer (200_000 * 100ns)
        let buffer_duration_hns = 200_000i64;
        cap_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                buffer_duration_hns,
                0,
                cap_fmt_ptr,
                None,
            )
            .map_err(|e| format!("Capture Initialize failed: {e}"))?;
        CoTaskMemFree(Some(cap_fmt_ptr as *const _));

        let cap_svc: IAudioCaptureClient = cap_client
            .GetService()
            .map_err(|e| format!("IAudioCaptureClient failed: {e}"))?;
        cap_client
            .Start()
            .map_err(|e| format!("Capture Start failed: {e}"))?;

        // Primary output: ONLY open if a specific output device (e.g. VB-CABLE) is selected.
        // If the selected output is a physical speaker/headphone, gate it by `monitor_enabled`
        // so the user NEVER hears themselves unless they explicitly enable monitoring.
        let mut primary_is_virtual = false;
        let primary_out = if let Some(ref out_id) = routing.output_device_id {
            if let Ok(dev) = resolve_device(&enumerator, eRender, Some(out_id.as_str())) {
                primary_is_virtual = device_friendly_name(&dev)
                    .map(|n| is_virtual_cable_name(&n))
                    .unwrap_or(false);
            }
            if primary_is_virtual || routing.monitor_enabled {
                open_render_endpoint(&enumerator, Some(out_id.as_str()), buffer_duration_hns).ok()
            } else {
                None
            }
        } else {
            None
        };

        // Optional headphone monitor output: ONLY opened when the user explicitly turns ON monitor_enabled.
        let monitor_out = if routing.monitor_enabled
            && routing.monitor_device_id != routing.output_device_id
        {
            open_render_endpoint(
                &enumerator,
                routing.monitor_device_id.as_deref(),
                buffer_duration_hns,
            )
            .ok()
        } else {
            None
        };

        let initial_dsp = controls.dsp.lock().unwrap().clone();
        controls
            .capture_sample_rate
            .store(sample_rate as u32, Ordering::Relaxed);
        let mut pipeline = AudioPipeline::new(sample_rate, initial_dsp);
        pipeline.set_mode(*controls.mode.lock().unwrap());
        let models_dir = controls.models_dir();
        let profile_path = controls.profile_path();
        let isolator = RealtimeVoiceIsolator::spawn(
            sample_rate as u32,
            &models_dir,
            &profile_path,
            controls.v2_shared.clone(),
        );
        pipeline.set_isolation_engine(Box::new(isolator));

        let (voice_path, voice_sr) = controls.resolved_voice_selection();
        let converter = RealtimeRvcConverter::spawn(
            sample_rate as u32,
            &models_dir,
            voice_path,
            voice_sr,
            controls.v3_shared.clone(),
        );
        pipeline.set_voice_converter(Box::new(converter));
        pipeline.set_vc_with_isolation(controls.v3_shared.with_isolation());
        let mut last_dsp_ver = controls.dsp_version.load(Ordering::Relaxed);
        let (mut drift_tx, mut drift_rx) = create_drift_channel(8192, (sample_rate * 0.02) as usize);
        let (mut mon_tx, mut mon_rx) = create_drift_channel(8192, (sample_rate * 0.02) as usize);
        let mut mono_in = vec![0.0f32; 4096];
        let mut mono_out = vec![0.0f32; 4096];

        while !stop_flag.load(Ordering::Relaxed) {
            // Drain all available capture packets
            loop {
                let packet_frames = cap_svc
                    .GetNextPacketSize()
                    .map_err(|e| format!("GetNextPacketSize failed: {e}"))?;
                if packet_frames == 0 {
                    break;
                }

                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                cap_svc
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .map_err(|e| format!("Capture GetBuffer failed: {e}"))?;

                let frames = (num_frames as usize).min(mono_in.len());
                let t0 = Instant::now();
                if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null() {
                    mono_in[..frames].fill(0.0);
                } else if cap_is_float {
                    let slice = std::slice::from_raw_parts(data_ptr as *const f32, frames * cap_channels);
                    for f in 0..frames {
                        let mut sum = 0.0f32;
                        for c in 0..cap_channels {
                            sum += slice[f * cap_channels + c];
                        }
                        mono_in[f] = sum / cap_channels.max(1) as f32;
                    }
                } else {
                    let slice = std::slice::from_raw_parts(data_ptr as *const i16, frames * cap_channels);
                    for f in 0..frames {
                        let mut sum = 0.0f32;
                        for c in 0..cap_channels {
                            sum += slice[f * cap_channels + c] as f32 / 32768.0;
                        }
                        mono_in[f] = sum / cap_channels.max(1) as f32;
                    }
                }

                cap_svc
                    .ReleaseBuffer(num_frames)
                    .map_err(|e| format!("Capture ReleaseBuffer failed: {e}"))?;

                let ver = controls.dsp_version.load(Ordering::Relaxed);
                if ver != last_dsp_ver {
                    if let Ok(cfg) = controls.dsp.try_lock() {
                        pipeline.update_dsp_config(&cfg);
                        if let Ok(mode) = controls.mode.try_lock() {
                            pipeline.set_mode(*mode);
                        }
                        last_dsp_ver = ver;
                    }
                }
                pipeline.set_enabled(controls.enabled.load(Ordering::Relaxed));
                pipeline.set_vc_with_isolation(controls.v3_shared.with_isolation());
                if controls.muted.load(Ordering::Relaxed) {
                    mono_in[..frames].fill(0.0);
                }

                if controls.recording_active.load(Ordering::Relaxed) {
                    if let Ok(chunk) = rec_tx.write_chunk_uninit(frames) {
                        chunk.fill_from_iter(mono_in[..frames].iter().copied());
                    }
                }

                let meter = pipeline.process_block(&mut mono_in[..frames]);
                if primary_out.is_some() {
                    drift_tx.push_slice(&mono_in[..frames]);
                }
                if monitor_out.is_some() {
                    mon_tx.push_slice(&mono_in[..frames]);
                }

                let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;
                let block_ms = (frames as f32 / sample_rate) * 1000.0;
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
                telemetry.store_perf(elapsed_ms.max(0.4), cpu_pct);
            }

            let monitor_on = controls.monitor_enabled.load(Ordering::Relaxed);
            if let Some(ref ep) = primary_out {
                write_render_endpoint(
                    ep,
                    &mut drift_rx,
                    &mut mono_out,
                    primary_is_virtual || monitor_on,
                )?;
            }
            if let Some(ref ep) = monitor_out {
                write_render_endpoint(ep, &mut mon_rx, &mut mono_out, monitor_on)?;
            }

            thread::sleep(Duration::from_millis(2));
        }

        let _ = cap_client.Stop();
        if let Some(ref ep) = primary_out {
            let _ = ep.client.Stop();
        }
        if let Some(ref ep) = monitor_out {
            let _ = ep.client.Stop();
        }
        Ok(())
    }
}

unsafe fn is_ieee_float(fmt_ptr: *const WAVEFORMATEX) -> bool {
    let fmt = *fmt_ptr;
    if fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG {
        return true;
    }
    if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG && fmt.wBitsPerSample == 32 {
        let ext = *(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
        // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT first dword is 0x00000003
        return ext.SubFormat.data1 == 0x00000003;
    }
    false
}

unsafe fn resolve_device(
    enumerator: &IMMDeviceEnumerator,
    data_flow: windows::Win32::Media::Audio::EDataFlow,
    target_id: Option<&str>,
) -> Result<IMMDevice, String> {
    if let Some(id) = target_id {
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        if let Ok(dev) = enumerator.GetDevice(PWSTR(wide.as_ptr() as *mut u16)) {
            return Ok(dev);
        }
    }
    enumerator
        .GetDefaultAudioEndpoint(data_flow, eConsole)
        .map_err(|e| format!("GetDefaultAudioEndpoint failed: {e}"))
}

pub fn enumerate_devices() -> AudioDevicesSnapshot {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = (|| -> Result<AudioDevicesSnapshot, String> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            let inputs = collect_endpoints(&enumerator, eCapture);
            let outputs = collect_endpoints(&enumerator, eRender);
            Ok(AudioDevicesSnapshot { inputs, outputs })
        })()
        .unwrap_or(AudioDevicesSnapshot {
            inputs: vec![],
            outputs: vec![],
        });
        CoUninitialize();
        result
    }
}

unsafe fn collect_endpoints(
    enumerator: &IMMDeviceEnumerator,
    data_flow: windows::Win32::Media::Audio::EDataFlow,
) -> Vec<AudioDeviceInfo> {
    let default_id = enumerator
        .GetDefaultAudioEndpoint(data_flow, eConsole)
        .ok()
        .and_then(|d| device_id(&d));

    let Ok(collection) = enumerator.EnumAudioEndpoints(data_flow, DEVICE_STATE_ACTIVE) else {
        return vec![];
    };
    let count = collection.GetCount().unwrap_or(0);
    let mut list = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Ok(dev) = collection.Item(i) else {
            continue;
        };
        let Some(id) = device_id(&dev) else {
            continue;
        };
        let name = device_friendly_name(&dev).unwrap_or_else(|| id.clone());
        list.push(AudioDeviceInfo {
            is_default: default_id.as_deref() == Some(id.as_str()),
            is_vb_cable: is_virtual_cable_name(&name),
            id,
            name,
        });
    }
    list
}

unsafe fn device_id(dev: &IMMDevice) -> Option<String> {
    let pwstr = dev.GetId().ok()?;
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const _));
    s
}

unsafe fn device_friendly_name(dev: &IMMDevice) -> Option<String> {
    let store = dev.OpenPropertyStore(STGM_READ).ok()?;
    let prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
    let s = prop.to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
