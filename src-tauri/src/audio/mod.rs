use audio_core::ai::ProcessingMode;
use audio_core::dsp::DspConfig;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(not(target_os = "windows"))]
mod cpal_mac;
#[cfg(target_os = "windows")]
mod wasapi_win;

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

    pub fn load(&self) -> TelemetrySnapshot {
        TelemetrySnapshot {
            input_rms_db: f32::from_bits(self.input_rms_bits.load(Ordering::Relaxed)),
            input_peak_db: f32::from_bits(self.input_peak_bits.load(Ordering::Relaxed)),
            output_rms_db: f32::from_bits(self.output_rms_bits.load(Ordering::Relaxed)),
            output_peak_db: f32::from_bits(self.output_peak_bits.load(Ordering::Relaxed)),
            latency_ms: f32::from_bits(self.latency_ms_bits.load(Ordering::Relaxed)),
            cpu_percent: f32::from_bits(self.cpu_percent_bits.load(Ordering::Relaxed)),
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
}

impl Default for SharedControls {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            monitor_enabled: AtomicBool::new(false),
            mode: Mutex::new(ProcessingMode::OriginalDsp),
            dsp: Mutex::new(DspConfig::default()),
            dsp_version: AtomicU32::new(1),
        }
    }
}

pub struct AudioEngineManager {
    controls: Arc<SharedControls>,
    telemetry: Arc<AtomicTelemetry>,
    routing: Mutex<RoutingConfig>,
    status_message: Mutex<String>,
    #[cfg(not(target_os = "windows"))]
    backend: Mutex<cpal_mac::CpalBackend>,
    #[cfg(target_os = "windows")]
    backend: Mutex<wasapi_win::WasapiBackend>,
}

impl AudioEngineManager {
    pub fn new() -> Self {
        let controls = Arc::new(SharedControls::default());
        let telemetry = Arc::new(AtomicTelemetry::default());
        let devices = Self::list_devices_internal();

        // Auto-select default input and VB-CABLE output if detected
        let default_input = devices
            .inputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| devices.inputs.first())
            .map(|d| d.id.clone());
        let default_output = devices
            .outputs
            .iter()
            .find(|d| d.is_vb_cable)
            .or_else(|| devices.outputs.iter().find(|d| d.is_default))
            .or_else(|| devices.outputs.first())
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

        #[cfg(not(target_os = "windows"))]
        let mut backend = cpal_mac::CpalBackend::new(controls.clone(), telemetry.clone());
        #[cfg(target_os = "windows")]
        let mut backend = wasapi_win::WasapiBackend::new(controls.clone(), telemetry.clone());

        let status = match backend.start(&routing) {
            Ok(msg) => msg,
            Err(err) => format!("待机（{err}）"),
        };

        Self {
            controls,
            telemetry,
            routing: Mutex::new(routing),
            status_message: Mutex::new(status),
            backend: Mutex::new(backend),
        }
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

    pub fn snapshot(&self) -> EngineSnapshot {
        EngineSnapshot {
            enabled: self.controls.enabled.load(Ordering::Relaxed),
            muted: self.controls.muted.load(Ordering::Relaxed),
            mode: *self.controls.mode.lock().unwrap(),
            dsp: self.controls.dsp.lock().unwrap().clone(),
            routing: self.routing.lock().unwrap().clone(),
            backend_name: if cfg!(target_os = "windows") {
                "WASAPI (Windows 11)".to_string()
            } else {
                "CoreAudio / cpal (macOS)".to_string()
            },
            status_message: self.status_message.lock().unwrap().clone(),
        }
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        self.telemetry.load()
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
        };

        *self.routing.lock().unwrap() = next.clone();

        if needs_restart {
            let mut backend = self.backend.lock().unwrap();
            let status = match backend.start(&next) {
                Ok(msg) => msg,
                Err(err) => format!("路由切换失败：{err}"),
            };
            *self.status_message.lock().unwrap() = status;
        }
        self.snapshot()
    }
}
