use audio_core::ai::{
    check_models_status, extract_best_3s_profile, inspect_rvc_voice_model, inspect_voice_profile,
    save_voice_profile_wav, scan_voice_models, ModelsStatusSnapshot, ProcessingMode, V2SharedState,
    V3SharedState, VcRuntimeParams, VoiceModelInfo, VoiceProfileInfo, RECORDING_DURATION_SECS,
    VOICE_PROFILE_FILENAME,
};
use audio_core::dsp::DspConfig;
use rtrb::{Consumer, Producer, RingBuffer};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "windows"))]
mod cpal_mac;
pub mod virtual_mic;
#[cfg(target_os = "windows")]
mod wasapi_win;

pub use virtual_mic::VirtualMicStatus;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub is_vb_cable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevicesSnapshot {
    pub inputs: Vec<AudioDeviceInfo>,
    pub outputs: Vec<AudioDeviceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingConfig {
    pub input_device_id: Option<String>,
    pub output_device_id: Option<String>,
    pub monitor_device_id: Option<String>,
    pub monitor_enabled: bool,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            input_device_id: None,
            output_device_id: None,
            monitor_device_id: None,
            monitor_enabled: false, // Default off to prevent acoustic feedback
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSnapshot {
    pub enabled: bool,
    pub muted: bool,
    pub mode: ProcessingMode,
    pub dsp: DspConfig,
    pub routing: RoutingConfig,
    pub gtcrn_enabled: bool,
    pub models_ready: bool,
    pub v3_models_ready: bool,
    pub profile_ready: bool,
    pub ai_ready: bool,
    pub vad_active: bool,
    pub vc_params: VcRuntimeParams,
    pub vc_ready: bool,
    pub vc_backend: String,
    pub vc_error: Option<String>,
    pub backend_name: String,
    pub status_message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub input_rms_db: f32,
    pub input_peak_db: f32,
    pub output_rms_db: f32,
    pub output_peak_db: f32,
    pub latency_ms: f32,
    pub cpu_percent: f32,
    pub vad_active: bool,
    pub vad_speech_prob: f32,
    pub ai_frame_ms: f32,
    pub vc_frame_ms: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatusSnapshot {
    /// "idle" | "recording" | "processing" | "done" | "error"
    pub state: String,
    pub elapsed_secs: f32,
    pub total_secs: f32,
    pub waveform_bars: Vec<f32>,
    pub message: String,
}

impl Default for RecordingStatusSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            elapsed_secs: 0.0,
            total_secs: RECORDING_DURATION_SECS as f32,
            waveform_bars: vec![0.08; 24],
            message: String::new(),
        }
    }
}

/// Lock-free atomic telemetry updated directly by real-time audio callbacks.
pub struct AtomicTelemetry {
    input_rms_bits: AtomicU32,
    input_peak_bits: AtomicU32,
    output_rms_bits: AtomicU32,
    output_peak_bits: AtomicU32,
    latency_ms_bits: AtomicU32,
    cpu_percent_bits: AtomicU32,
}

impl Default for AtomicTelemetry {
    fn default() -> Self {
        let floor = (-60.0f32).to_bits();
        Self {
            input_rms_bits: AtomicU32::new(floor),
            input_peak_bits: AtomicU32::new(floor),
            output_rms_bits: AtomicU32::new(floor),
            output_peak_bits: AtomicU32::new(floor),
            latency_ms_bits: AtomicU32::new(0.8f32.to_bits()),
            cpu_percent_bits: AtomicU32::new(0.4f32.to_bits()),
        }
    }
}

impl AtomicTelemetry {
    pub fn store_levels(&self, in_rms: f32, in_peak: f32, out_rms: f32, out_peak: f32) {
        self.input_rms_bits.store(in_rms.to_bits(), Ordering::Relaxed);
        self.input_peak_bits.store(in_peak.to_bits(), Ordering::Relaxed);
        self.output_rms_bits.store(out_rms.to_bits(), Ordering::Relaxed);
        self.output_peak_bits.store(out_peak.to_bits(), Ordering::Relaxed);
    }

    pub fn store_perf(&self, latency_ms: f32, cpu_percent: f32) {
        self.latency_ms_bits.store(latency_ms.to_bits(), Ordering::Relaxed);
        self.cpu_percent_bits.store(cpu_percent.to_bits(), Ordering::Relaxed);
    }

    pub fn load(&self, v2: &V2SharedState, v3: &V3SharedState) -> TelemetrySnapshot {
        TelemetrySnapshot {
            input_rms_db: f32::from_bits(self.input_rms_bits.load(Ordering::Relaxed)),
            input_peak_db: f32::from_bits(self.input_peak_bits.load(Ordering::Relaxed)),
            output_rms_db: f32::from_bits(self.output_rms_bits.load(Ordering::Relaxed)),
            output_peak_db: f32::from_bits(self.output_peak_bits.load(Ordering::Relaxed)),
            latency_ms: f32::from_bits(self.latency_ms_bits.load(Ordering::Relaxed)),
            cpu_percent: f32::from_bits(self.cpu_percent_bits.load(Ordering::Relaxed)),
            vad_active: v2.is_vad_active(),
            vad_speech_prob: v2.vad_probability(),
            ai_frame_ms: v2.ai_frame_ms(),
            vc_frame_ms: v3.vc_frame_ms(),
        }
    }
}

pub struct SharedControls {
    pub enabled: AtomicBool,
    pub muted: AtomicBool,
    pub monitor_enabled: AtomicBool,
    pub mode: Mutex<ProcessingMode>,
    pub dsp: Mutex<DspConfig>,
    pub dsp_version: AtomicU32,
    pub capture_sample_rate: AtomicU32,
    pub recording_active: AtomicBool,
    pub v2_shared: Arc<V2SharedState>,
    pub v3_shared: Arc<V3SharedState>,
    pub vc_params: Mutex<VcRuntimeParams>,
    pub data_dir: Mutex<PathBuf>,
}

impl SharedControls {
    pub fn new(data_dir: PathBuf) -> Self {
        let profile_path = data_dir.join(VOICE_PROFILE_FILENAME);
        let voices_dir = data_dir.join("models").join("voices");
        let mut vc_params = VcRuntimeParams::default();
        vc_params.with_isolation = profile_path.is_file();
        if let Some(first) = scan_voice_models(&voices_dir)
            .into_iter()
            .find(|v| v.compatible)
        {
            vc_params.selected_voice = Some(first.filename);
            vc_params.pitch_semitones = first.default_pitch;
        }
        let v3_shared = Arc::new(V3SharedState::default());
        v3_shared.apply_params(&vc_params);

        Self {
            enabled: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            monitor_enabled: AtomicBool::new(false),
            mode: Mutex::new(ProcessingMode::OriginalDsp),
            dsp: Mutex::new(DspConfig::default()),
            dsp_version: AtomicU32::new(1),
            capture_sample_rate: AtomicU32::new(48_000),
            recording_active: AtomicBool::new(false),
            v2_shared: Arc::new(V2SharedState::default()),
            v3_shared,
            vc_params: Mutex::new(vc_params),
            data_dir: Mutex::new(data_dir),
        }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.lock().unwrap().clone()
    }

    pub fn models_dir(&self) -> PathBuf {
        self.data_dir().join("models")
    }

    pub fn voices_dir(&self) -> PathBuf {
        self.models_dir().join("voices")
    }

    pub fn profile_path(&self) -> PathBuf {
        self.data_dir().join(VOICE_PROFILE_FILENAME)
    }

    pub fn resolved_voice_selection(&self) -> (Option<PathBuf>, u32) {
        let voices_dir = self.voices_dir();
        let params = self.vc_params.lock().unwrap();
        let Some(ref filename) = params.selected_voice else {
            return (None, 40_000);
        };
        let path = voices_dir.join(filename);
        if !path.is_file() {
            return (None, 40_000);
        }
        let sr = scan_voice_models(&voices_dir)
            .into_iter()
            .find(|v| &v.filename == filename)
            .map(|v| v.sample_rate)
            .unwrap_or(40_000);
        (Some(path), sr)
    }
}

pub struct AudioEngineManager {
    controls: Arc<SharedControls>,
    telemetry: Arc<AtomicTelemetry>,
    routing: Mutex<RoutingConfig>,
    status_message: Mutex<String>,
    rec_consumer: Arc<Mutex<Option<Consumer<f32>>>>,
    rec_status: Arc<Mutex<RecordingStatusSnapshot>>,
    rec_cancel: Arc<AtomicBool>,
    #[cfg(not(target_os = "windows"))]
    backend: Mutex<cpal_mac::CpalBackend>,
    #[cfg(target_os = "windows")]
    backend: Mutex<wasapi_win::WasapiBackend>,
}

impl AudioEngineManager {
    pub fn new(app_data_dir: PathBuf) -> Self {
        let voices_dir = app_data_dir.join("models").join("voices");
        let _ = std::fs::create_dir_all(&voices_dir);

        let controls = Arc::new(SharedControls::new(app_data_dir));
        let telemetry = Arc::new(AtomicTelemetry::default());
        let devices = Self::list_devices_internal();

        // Auto-select default PHYSICAL input (never auto-capture a virtual cable to prevent feedback loop!)
        // and ONLY auto-select a virtual cable (VB-CABLE) for primary output.
        let default_input = devices
            .inputs
            .iter()
            .find(|d| !d.is_vb_cable && d.is_default)
            .or_else(|| devices.inputs.iter().find(|d| !d.is_vb_cable))
            .or_else(|| devices.inputs.first())
            .map(|d| d.id.clone());
        let default_output = devices
            .outputs
            .iter()
            .find(|d| d.is_vb_cable)
            .map(|d| d.id.clone());
        let default_monitor = devices
            .outputs
            .iter()
            .find(|d| !d.is_vb_cable && d.is_default)
            .or_else(|| devices.outputs.iter().find(|d| !d.is_vb_cable))
            .map(|d| d.id.clone());

        let routing = RoutingConfig {
            input_device_id: default_input,
            output_device_id: default_output,
            monitor_device_id: default_monitor,
            monitor_enabled: false,
        };

        let (rec_tx, rec_rx) = create_recording_tap();

        #[cfg(not(target_os = "windows"))]
        let mut backend = cpal_mac::CpalBackend::new(controls.clone(), telemetry.clone());
        #[cfg(target_os = "windows")]
        let mut backend = wasapi_win::WasapiBackend::new(controls.clone(), telemetry.clone());

        let status = match backend.start(&routing, rec_tx) {
            Ok(msg) => msg,
            Err(err) => format!("待机（{err}）"),
        };

        Self {
            controls,
            telemetry,
            routing: Mutex::new(routing),
            status_message: Mutex::new(status),
            rec_consumer: Arc::new(Mutex::new(Some(rec_rx))),
            rec_status: Arc::new(Mutex::new(RecordingStatusSnapshot::default())),
            rec_cancel: Arc::new(AtomicBool::new(false)),
            backend: Mutex::new(backend),
        }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.controls.data_dir()
    }

    pub fn set_data_dir(&self, new_dir: PathBuf) -> Result<EngineSnapshot, String> {
        std::fs::create_dir_all(new_dir.join("models").join("voices"))
            .map_err(|e| format!("无法初始化目录 {}: {e}", new_dir.display()))?;
        *self.controls.data_dir.lock().unwrap() = new_dir;
        Ok(self.reload_ai_engine())
    }

    pub fn models_dir(&self) -> PathBuf {
        self.controls.models_dir()
    }

    pub fn voices_dir(&self) -> PathBuf {
        self.controls.voices_dir()
    }

    pub fn profile_path(&self) -> PathBuf {
        self.controls.profile_path()
    }

    pub fn list_voice_models(&self) -> Vec<VoiceModelInfo> {
        scan_voice_models(&self.voices_dir())
    }

    pub fn import_voice_model(&self, source_path: PathBuf) -> Result<VoiceModelInfo, String> {
        if !source_path.is_file() {
            return Err("所选音色文件不存在。".into());
        }
        let is_onnx = source_path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("onnx"));
        if !is_onnx {
            return Err("仅支持导入 .onnx 格式的 RVC 音色模型。".into());
        }
        // Dynamically validate ONNX tensor contract BEFORE copying into voices/
        inspect_rvc_voice_model(&source_path)?;

        let filename = source_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("无法读取文件名")?
            .to_string();
        let voices_dir = self.voices_dir();
        std::fs::create_dir_all(&voices_dir)
            .map_err(|e| format!("无法创建音色目录: {e}"))?;
        let dst = voices_dir.join(&filename);
        if source_path != dst {
            std::fs::copy(&source_path, &dst)
                .map_err(|e| format!("复制音色模型失败: {e}"))?;
        }
        // Copy optional sidecar `.json` if present next to source `.onnx`
        let src_json = source_path.with_extension("json");
        if src_json.is_file() {
            let _ = std::fs::copy(&src_json, dst.with_extension("json"));
        }

        let info = scan_voice_models(&voices_dir)
            .into_iter()
            .find(|v| v.filename == filename)
            .ok_or("导入后未能扫描到音色模型")?;

        // Auto-select newly imported voice and apply its default pitch
        {
            let mut params = self.controls.vc_params.lock().unwrap();
            params.selected_voice = Some(info.filename.clone());
            params.pitch_semitones = info.default_pitch;
            self.controls.v3_shared.apply_params(&params);
        }
        self.reload_ai_engine();
        Ok(info)
    }

    pub fn set_vc_params(&self, next: VcRuntimeParams) -> EngineSnapshot {
        let needs_reload = {
            let current = self.controls.vc_params.lock().unwrap();
            current.selected_voice != next.selected_voice
                || current.quality_preset != next.quality_preset
        };
        *self.controls.vc_params.lock().unwrap() = next.clone();
        self.controls.v3_shared.apply_params(&next);
        self.controls.dsp_version.fetch_add(1, Ordering::Relaxed);
        if needs_reload {
            self.reload_ai_engine()
        } else {
            self.snapshot()
        }
    }

    pub fn models_status(&self) -> ModelsStatusSnapshot {
        check_models_status(&self.models_dir())
    }

    pub fn profile_info(&self) -> VoiceProfileInfo {
        inspect_voice_profile(&self.profile_path())
    }

    /// Restart the audio backend so `RealtimeVoiceIsolator` and `RealtimeRvcConverter` pick up newly downloaded models or profile.
    pub fn reload_ai_engine(&self) -> EngineSnapshot {
        // Auto-select the first compatible built-in female voice if none is selected yet
        {
            let mut params = self.controls.vc_params.lock().unwrap();
            if params.selected_voice.is_none() {
                let voices = scan_voice_models(&self.voices_dir());
                if let Some(first) = voices.into_iter().find(|v| v.compatible) {
                    params.selected_voice = Some(first.filename);
                    params.pitch_semitones = first.default_pitch;
                    self.controls.v3_shared.apply_params(&params);
                }
            }
        }

        let routing = self.routing.lock().unwrap().clone();
        let (rec_tx, rec_rx) = create_recording_tap();
        *self.rec_consumer.lock().unwrap() = Some(rec_rx);

        let mut backend = self.backend.lock().unwrap();
        let status = match backend.start(&routing, rec_tx) {
            Ok(msg) => msg,
            Err(err) => format!("重载引擎失败：{err}"),
        };
        *self.status_message.lock().unwrap() = status;
        self.snapshot()
    }

    fn list_devices_internal() -> AudioDevicesSnapshot {
        #[cfg(not(target_os = "windows"))]
        {
            cpal_mac::enumerate_devices()
        }
        #[cfg(target_os = "windows")]
        {
            wasapi_win::enumerate_devices()
        }
    }

    pub fn list_devices(&self) -> AudioDevicesSnapshot {
        Self::list_devices_internal()
    }

    pub fn virtual_mic_status(&self) -> VirtualMicStatus {
        let devs = Self::list_devices_internal();
        let v_out = devs.outputs.iter().find(|d| d.is_vb_cable);
        let v_in = devs.inputs.iter().find(|d| d.is_vb_cable);
        VirtualMicStatus {
            installed: v_out.is_some(),
            is_system_default_mic: v_in.map(|d| d.is_default).unwrap_or(false),
            virtual_output_id: v_out.map(|d| d.id.clone()),
            virtual_output_name: v_out.map(|d| d.name.clone()),
            virtual_input_id: v_in.map(|d| d.id.clone()),
            virtual_input_name: v_in.map(|d| d.name.clone()),
        }
    }

    /// Install official WHQL-signed VB-CABLE silently, wait for device enumeration,
    /// and automatically bind `output_device_id` to `CABLE Input`.
    pub fn install_and_bind_virtual_mic(
        &self,
        bundled_res_dir: Option<&std::path::Path>,
    ) -> Result<(String, EngineSnapshot), String> {
        let data_dir = self.data_dir();
        let msg = virtual_mic::install_virtual_mic_driver(bundled_res_dir, &data_dir)?;

        // Poll up to 5 seconds for Windows Audio Service to register the new virtual cable
        let mut found_out: Option<String> = None;
        for _ in 0..10 {
            let devs = Self::list_devices_internal();
            if let Some(v_out) = devs.outputs.iter().find(|d| d.is_vb_cable) {
                found_out = Some(v_out.id.clone());
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        if let Some(out_id) = found_out {
            let mut next_routing = self.routing.lock().unwrap().clone();
            next_routing.output_device_id = Some(out_id);
            let snap = self.set_routing(next_routing);
            Ok((msg, snap))
        } else {
            Ok((
                "驱动已安装完成，若未立即出现虚拟麦克风，请重启电脑一次即可生效。".into(),
                self.snapshot(),
            ))
        }
    }

    pub fn set_virtual_mic_as_default(&self) -> Result<VirtualMicStatus, String> {
        let status = self.virtual_mic_status();
        let Some(ref v_in_id) = status.virtual_input_id else {
            return Err("未检测到虚拟麦克风输入端（CABLE Output），请先点击一键安装。".into());
        };
        virtual_mic::set_system_default_endpoint(v_in_id)?;
        Ok(self.virtual_mic_status())
    }

    pub fn restore_physical_mic_as_default(&self) -> Result<VirtualMicStatus, String> {
        let devs = Self::list_devices_internal();
        let current_input = self.routing.lock().unwrap().input_device_id.clone();
        let physical = current_input
            .as_deref()
            .and_then(|id| devs.inputs.iter().find(|d| d.id == id && !d.is_vb_cable))
            .or_else(|| devs.inputs.iter().find(|d| !d.is_vb_cable))
            .ok_or("未找到可用的物理麦克风设备。")?;
        virtual_mic::set_system_default_endpoint(&physical.id)?;
        Ok(self.virtual_mic_status())
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let models_snap = check_models_status(&self.models_dir());
        let profile_ready = self.profile_path().is_file();
        EngineSnapshot {
            enabled: self.controls.enabled.load(Ordering::Relaxed),
            muted: self.controls.muted.load(Ordering::Relaxed),
            mode: *self.controls.mode.lock().unwrap(),
            dsp: self.controls.dsp.lock().unwrap().clone(),
            routing: self.routing.lock().unwrap().clone(),
            gtcrn_enabled: self.controls.v2_shared.is_gtcrn_enabled(),
            models_ready: models_snap.all_ready,
            v3_models_ready: models_snap.v3_ready,
            profile_ready,
            ai_ready: self.controls.v2_shared.is_ready(),
            vad_active: self.controls.v2_shared.is_vad_active(),
            vc_params: self.controls.vc_params.lock().unwrap().clone(),
            vc_ready: self.controls.v3_shared.is_ready(),
            vc_backend: self.controls.v3_shared.backend().display_label().to_string(),
            vc_error: self.controls.v3_shared.last_error(),
            backend_name: if cfg!(target_os = "windows") {
                "WASAPI (Windows 11)".to_string()
            } else {
                "CoreAudio / cpal (macOS)".to_string()
            },
            status_message: self.status_message.lock().unwrap().clone(),
        }
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        self.telemetry
            .load(&self.controls.v2_shared, &self.controls.v3_shared)
    }

    pub fn set_enabled(&self, enabled: bool) -> EngineSnapshot {
        self.controls.enabled.store(enabled, Ordering::Relaxed);
        self.snapshot()
    }

    pub fn set_muted(&self, muted: bool) -> EngineSnapshot {
        self.controls.muted.store(muted, Ordering::Relaxed);
        self.snapshot()
    }

    pub fn toggle_muted(&self) -> EngineSnapshot {
        let prev = self.controls.muted.load(Ordering::Relaxed);
        self.controls.muted.store(!prev, Ordering::Relaxed);
        self.snapshot()
    }

    pub fn set_mode(&self, mode: ProcessingMode) -> EngineSnapshot {
        *self.controls.mode.lock().unwrap() = mode;
        self.controls.dsp_version.fetch_add(1, Ordering::Relaxed);
        self.snapshot()
    }

    pub fn set_gtcrn_enabled(&self, enabled: bool) -> EngineSnapshot {
        self.controls.v2_shared.set_gtcrn_enabled(enabled);
        self.snapshot()
    }

    pub fn set_dsp_config(&self, config: DspConfig) -> EngineSnapshot {
        *self.controls.dsp.lock().unwrap() = config;
        self.controls.dsp_version.fetch_add(1, Ordering::Relaxed);
        self.snapshot()
    }

    pub fn set_routing(&self, next: RoutingConfig) -> EngineSnapshot {
        self.controls
            .monitor_enabled
            .store(next.monitor_enabled, Ordering::Relaxed);

        let needs_restart = {
            let current = self.routing.lock().unwrap();
            current.input_device_id != next.input_device_id
                || current.output_device_id != next.output_device_id
                || current.monitor_device_id != next.monitor_device_id
                || current.monitor_enabled != next.monitor_enabled
        };

        *self.routing.lock().unwrap() = next.clone();

        if needs_restart {
            let (rec_tx, rec_rx) = create_recording_tap();
            *self.rec_consumer.lock().unwrap() = Some(rec_rx);
            let mut backend = self.backend.lock().unwrap();
            let status = match backend.start(&next, rec_tx) {
                Ok(msg) => msg,
                Err(err) => format!("路由切换失败：{err}"),
            };
            *self.status_message.lock().unwrap() = status;
        }
        self.snapshot()
    }

    pub fn recording_status(&self) -> RecordingStatusSnapshot {
        self.rec_status.lock().unwrap().clone()
    }

    pub fn cancel_profile_recording(&self) -> RecordingStatusSnapshot {
        self.rec_cancel.store(true, Ordering::SeqCst);
        self.controls.recording_active.store(false, Ordering::SeqCst);
        let mut st = self.rec_status.lock().unwrap();
        st.state = "idle".into();
        st.elapsed_secs = 0.0;
        st.message = "已取消声纹录制".into();
        st.clone()
    }

    /// Start a 6-second live microphone capture via the lock-free SPSC tap, then automatically
    /// extract the cleanest 3-second 16kHz segment and save to `voice_profile.wav`.
    pub fn start_profile_recording(
        &self,
        on_profile_saved: impl FnOnce() + Send + 'static,
    ) -> Result<RecordingStatusSnapshot, String> {
        if self.controls.recording_active.load(Ordering::SeqCst) {
            return Err("正在录制声纹中，请稍候。".into());
        }

        let sample_rate = self
            .controls
            .capture_sample_rate
            .load(Ordering::Relaxed)
            .max(16_000);
        let target_samples = (sample_rate as usize) * RECORDING_DURATION_SECS;

        // Drain stale audio from SPSC tap before starting
        if let Some(ref mut rx) = *self.rec_consumer.lock().unwrap() {
            let avail = rx.slots();
            if avail > 0 {
                if let Ok(chunk) = rx.read_chunk(avail) {
                    chunk.commit_all();
                }
            }
        }

        self.rec_cancel.store(false, Ordering::SeqCst);
        self.controls.recording_active.store(true, Ordering::SeqCst);

        let initial = RecordingStatusSnapshot {
            state: "recording".into(),
            elapsed_secs: 0.0,
            total_secs: RECORDING_DURATION_SECS as f32,
            waveform_bars: vec![0.08; 24],
            message: "请用自然音量连续朗读 6 秒...".into(),
        };
        *self.rec_status.lock().unwrap() = initial.clone();

        let controls = self.controls.clone();
        let consumer_arc = self.rec_consumer.clone();
        let status_arc = self.rec_status.clone();
        let cancel_flag = self.rec_cancel.clone();
        let profile_path = self.profile_path();

        std::thread::Builder::new()
            .name("voiceclean-profile-rec".into())
            .spawn(move || {
                let mut collected = Vec::<f32>::with_capacity(target_samples + sample_rate as usize);
                let mut bars = vec![0.08f32; 24];
                let start = Instant::now();
                let max_wall = Duration::from_secs((RECORDING_DURATION_SECS + 3) as u64);

                while !cancel_flag.load(Ordering::Relaxed)
                    && collected.len() < target_samples
                    && start.elapsed() < max_wall
                {
                    let mut recent_sq = 0.0f64;
                    let mut recent_n = 0usize;
                    if let Ok(mut guard) = consumer_arc.lock() {
                        if let Some(ref mut rx) = *guard {
                            let avail = rx.slots();
                            if avail > 0 {
                                if let Ok(chunk) = rx.read_chunk(avail) {
                                    let (s1, s2) = chunk.as_slices();
                                    for &v in s1.iter().chain(s2.iter()) {
                                        collected.push(v);
                                        recent_sq += (v as f64) * (v as f64);
                                        recent_n += 1;
                                    }
                                    chunk.commit_all();
                                }
                            }
                        }
                    }

                    let rms = if recent_n > 0 {
                        (recent_sq / recent_n as f64).sqrt() as f32
                    } else {
                        0.0
                    };
                    let bar_val = (rms * 5.5).clamp(0.08, 1.0);
                    bars.remove(0);
                    bars.push(bar_val);

                    let elapsed = (collected.len() as f32 / sample_rate as f32)
                        .max(start.elapsed().as_secs_f32())
                        .min(RECORDING_DURATION_SECS as f32);

                    if let Ok(mut st) = status_arc.lock() {
                        st.state = "recording".into();
                        st.elapsed_secs = elapsed;
                        st.waveform_bars = bars.clone();
                        st.message = format!(
                            "正在录制声纹，还剩 {:.1} 秒...",
                            (RECORDING_DURATION_SECS as f32 - elapsed).max(0.0)
                        );
                    }

                    std::thread::sleep(Duration::from_millis(35));
                }

                controls.recording_active.store(false, Ordering::SeqCst);

                if cancel_flag.load(Ordering::Relaxed) {
                    return;
                }

                if let Ok(mut st) = status_arc.lock() {
                    st.state = "processing".into();
                    st.elapsed_secs = RECORDING_DURATION_SECS as f32;
                    st.message = "正在截取最清晰 3 秒声纹特征...".into();
                }

                let result = extract_best_3s_profile(&collected, sample_rate)
                    .and_then(|best_3s| save_voice_profile_wav(&profile_path, &best_3s));

                match result {
                    Ok(()) => {
                        on_profile_saved();
                        if let Ok(mut st) = status_arc.lock() {
                            st.state = "done".into();
                            st.elapsed_secs = RECORDING_DURATION_SECS as f32;
                            st.message = "个人声纹建档完成（已保存最清晰 3 秒样本）".into();
                        }
                    }
                    Err(err) => {
                        if let Ok(mut st) = status_arc.lock() {
                            st.state = "error".into();
                            st.message = err;
                        }
                    }
                }
            })
            .map_err(|e| {
                self.controls.recording_active.store(false, Ordering::SeqCst);
                format!("无法启动声纹录制线程: {e}")
            })?;

        Ok(initial)
    }
}

pub fn create_recording_tap() -> (Producer<f32>, Consumer<f32>) {
    RingBuffer::<f32>::new(48_000 * 2)
}
