import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import type {
  AudioDevicesSnapshot,
  DspConfig,
  EngineSnapshot,
  ModelDownloadProgress,
  ModelsStatusSnapshot,
  ProcessingMode,
  RecordingStatusSnapshot,
  RoutingConfig,
  StorageConfig,
  TelemetrySnapshot,
  VcRuntimeParams,
  VirtualMicStatus,
  VoiceModelInfo,
  VoiceProfileInfo,
} from "./types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

const DEFAULT_DSP: DspConfig = {
  hpfEnabled: true,
  hpfCutoffHz: 80,
  gateEnabled: true,
  gateThresholdDb: -42,
  eqPreset: "natural",
  eqLowDb: 0,
  eqMidDb: 0,
  eqHighDb: 0,
  limiterEnabled: true,
};

let mockState: EngineSnapshot = {
  enabled: true,
  muted: false,
  mode: "original_dsp",
  dsp: { ...DEFAULT_DSP },
  routing: {
    inputDeviceId: "mock-mic",
    outputDeviceId: "mock-vbcable",
    monitorDeviceId: "mock-hp",
    monitorEnabled: false,
  },
  gtcrnEnabled: true,
  modelsReady: false,
  v3ModelsReady: false,
  profileReady: false,
  aiReady: false,
  vadActive: false,
  vcParams: {
    pitchSemitones: 12,
    rmsMix: 0.25, protect: 0.33,
    qualityPreset: "balanced",
    withIsolation: true,
    selectedVoice: "natural_female_gentle.onnx",
  },
  vcReady: false,
  vcBackend: "CPU",
  vcError: null,
  backendName: "Browser Preview",
  statusMessage: "预览模式（未连接桌面音频后端）",
};

export async function fetchAppVersion(): Promise<string> {
  if (!isTauriRuntime()) {
    return "dev";
  }
  return getVersion();
}

export async function fetchDevices(): Promise<AudioDevicesSnapshot> {
  if (!isTauriRuntime()) {
    return {
      inputs: [
        { id: "mock-mic", name: "BOYA CastMic G30 (预览)", isDefault: true, isVbCable: false },
      ],
      outputs: [
        { id: "mock-vbcable", name: "CABLE Input (VB-Audio Virtual Cable)", isDefault: false, isVbCable: true },
        { id: "mock-hp", name: "物理耳机 (预览)", isDefault: true, isVbCable: false },
      ],
    };
  }
  return invoke<AudioDevicesSnapshot>("get_devices");
}

export async function fetchVirtualMicStatus(): Promise<VirtualMicStatus> {
  if (!isTauriRuntime()) {
    return {
      installed: false,
      isSystemDefaultMic: false,
      virtualOutputId: null,
      virtualOutputName: null,
      virtualInputId: null,
      virtualInputName: null,
    };
  }
  return invoke<VirtualMicStatus>("get_virtual_mic_status");
}

export async function installVirtualMicDriver(): Promise<[string, EngineSnapshot]> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在 Windows 桌面端点击一键安装虚拟麦克风");
  }
  return invoke<[string, EngineSnapshot]>("install_virtual_mic");
}

export async function setVirtualMicAsDefault(): Promise<VirtualMicStatus> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在 Windows 桌面端切换系统默认麦克风");
  }
  return invoke<VirtualMicStatus>("set_virtual_mic_default");
}

export async function restorePhysicalMicAsDefault(): Promise<VirtualMicStatus> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在 Windows 桌面端恢复默认麦克风");
  }
  return invoke<VirtualMicStatus>("restore_physical_mic_default");
}

export async function fetchEngineState(): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) return { ...mockState };
  return invoke<EngineSnapshot>("get_engine_state");
}

export async function fetchTelemetry(): Promise<TelemetrySnapshot> {
  if (!isTauriRuntime()) {
    return {
      inputRmsDb: -34,
      inputPeakDb: -26,
      outputRmsDb: -36,
      outputPeakDb: -28,
      latencyMs: 0.6,
      cpuPercent: 0.4,
      vadActive: false,
      vadSpeechProb: 0.0,
      aiFrameMs: 0.0,
      vcFrameMs: 0.0,
    };
  }
  return invoke<TelemetrySnapshot>("get_telemetry");
}

export async function updateEngineEnabled(enabled: boolean): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, enabled };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_engine_enabled", { enabled });
}

export async function updateEngineMuted(muted: boolean): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, muted };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_engine_muted", { muted });
}

export async function updateProcessingMode(mode: ProcessingMode): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, mode };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_processing_mode", { mode });
}

export async function updateGtcrnEnabled(enabled: boolean): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, gtcrnEnabled: enabled };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_gtcrn_enabled", { enabled });
}

export async function updateDspConfig(config: DspConfig): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, dsp: config };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_dsp_config", { config });
}

export async function updateRouting(routing: RoutingConfig): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, routing };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_routing", { routing });
}

export async function fetchModelsStatus(): Promise<ModelsStatusSnapshot> {
  if (!isTauriRuntime()) {
    return {
      allReady: false,
      v3Ready: false,
      totalBytes: 81_822_893,
      installedBytes: 0,
      v3TotalBytes: 739_431_565,
      v3InstalledBytes: 0,
      modelsDir: "~/AppData/VoiceClean/models",
      models: [
        { id: "silero_vad", name: "Silero VAD v5", filename: "silero_vad.onnx", role: "vad", group: "v2", required: true, expectedBytes: 2204103, actualBytes: 0, installed: false },
        { id: "gtcrn_simple", name: "GTCRN Streaming Denoiser", filename: "gtcrn_simple.onnx", role: "denoise", group: "v2", required: true, expectedBytes: 535190, actualBytes: 0, installed: false },
        { id: "voxlock_enroll", name: "VoxLock Speaker Encoder", filename: "enroll.onnx", role: "enroll", group: "v2", required: true, expectedBytes: 12475387, actualBytes: 0, installed: false },
        { id: "voxlock_chunk_int8", name: "VoxLock Streaming Extractor (INT8)", filename: "chunk_int8.onnx", role: "extract", group: "v2", required: true, expectedBytes: 66608213, actualBytes: 0, installed: false },
        { id: "rvc_contentvec", name: "ContentVec 768 Feature Extractor", filename: "contentvec_768.onnx", role: "vc_feature", group: "v3", required: false, expectedBytes: 377743122, actualBytes: 0, installed: false },
        { id: "rvc_rmvpe", name: "RMVPE Pitch Extractor", filename: "rmvpe.onnx", role: "vc_pitch", group: "v3", required: false, expectedBytes: 361688443, actualBytes: 0, installed: false },
      ],
    };
  }
  return invoke<ModelsStatusSnapshot>("get_models_status");
}

export async function startModelsDownload(): Promise<ModelsStatusSnapshot> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端下载 V2 AI 模型");
  }
  return invoke<ModelsStatusSnapshot>("download_models");
}

export async function startV3ModelsDownload(): Promise<ModelsStatusSnapshot> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端下载 V3 RVC 基础引擎");
  }
  return invoke<ModelsStatusSnapshot>("download_v3_models");
}

export async function startAllModelsDownload(): Promise<ModelsStatusSnapshot> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端自动部署全部 AI 引擎");
  }
  return invoke<ModelsStatusSnapshot>("download_all_models");
}

export async function fetchStorageConfig(): Promise<StorageConfig> {
  if (!isTauriRuntime()) {
    return {
      dataDir: "D:\\VoiceCleanData",
      confirmedByUser: false,
    };
  }
  return invoke<StorageConfig>("get_storage_config");
}

export async function pickStorageDirectory(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return "D:\\VoiceCleanData";
  }
  return invoke<string | null>("pick_storage_dir");
}

export async function confirmStorageDirectory(dir: string): Promise<StorageConfig> {
  if (!isTauriRuntime()) {
    return { dataDir: dir, confirmedByUser: true };
  }
  return invoke<StorageConfig>("confirm_storage_dir", { dir });
}

export async function fetchVoiceModels(): Promise<VoiceModelInfo[]> {
  if (!isTauriRuntime()) {
    return [
      {
        filename: "natural_female_gentle.onnx",
        displayName: "温柔自然女声（内置）",
        path: "D:\\VoiceCleanData\\models\\voices\\natural_female_gentle.onnx",
        bytes: 110_410_740,
        defaultPitch: 12,
        sampleRate: 40000,
        hasF0: true,
        featureDim: 768,
        compatible: true,
        error: null,
      },
      {
        filename: "natural_female_sweet.onnx",
        displayName: "清甜少女声（内置）",
        path: "D:\\VoiceCleanData\\models\\voices\\natural_female_sweet.onnx",
        bytes: 110_410_739,
        defaultPitch: 12,
        sampleRate: 40000,
        hasF0: true,
        featureDim: 768,
        compatible: true,
        error: null,
      },
    ];
  }
  return invoke<VoiceModelInfo[]>("list_voice_models");
}

export async function pickAndImportVoiceModel(): Promise<VoiceModelInfo | null> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端导入本地 .onnx 音色模型");
  }
  return invoke<VoiceModelInfo | null>("pick_and_import_voice_model");
}

export async function openVoicesDirectory(): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，无法打开本地目录");
  }
  await invoke<void>("open_voices_dir");
}

export async function updateVcParams(params: VcRuntimeParams): Promise<EngineSnapshot> {
  if (!isTauriRuntime()) {
    mockState = { ...mockState, vcParams: params };
    return mockState;
  }
  return invoke<EngineSnapshot>("set_vc_params", { params });
}

export async function subscribeModelDownload(
  onProgress: (progress: ModelDownloadProgress) => void,
): Promise<UnlistenFn | null> {
  if (!isTauriRuntime()) return null;
  return listen<ModelDownloadProgress>("model-download-progress", (e) => {
    onProgress(e.payload);
  });
}

export async function fetchVoiceProfileInfo(): Promise<VoiceProfileInfo> {
  if (!isTauriRuntime()) {
    return {
      exists: false,
      path: "~/AppData/VoiceClean/voice_profile.wav",
      durationSecs: 0,
      rmsDb: -120,
      waveformPeaks: [],
    };
  }
  return invoke<VoiceProfileInfo>("get_voice_profile_info");
}

export async function startProfileRecording(): Promise<RecordingStatusSnapshot> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端录制个人声纹");
  }
  return invoke<RecordingStatusSnapshot>("start_profile_recording");
}

export async function cancelProfileRecording(): Promise<RecordingStatusSnapshot> {
  if (!isTauriRuntime()) {
    return {
      state: "idle",
      elapsedSecs: 0,
      totalSecs: 6,
      waveformBars: new Array(24).fill(0.08),
      message: "已取消",
    };
  }
  return invoke<RecordingStatusSnapshot>("cancel_profile_recording");
}

export async function fetchRecordingStatus(): Promise<RecordingStatusSnapshot> {
  if (!isTauriRuntime()) {
    return {
      state: "idle",
      elapsedSecs: 0,
      totalSecs: 6,
      waveformBars: new Array(24).fill(0.08),
      message: "",
    };
  }
  return invoke<RecordingStatusSnapshot>("get_recording_status");
}

export async function fetchVoiceProfileAudio(): Promise<string> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，无法试听本地声纹样本");
  }
  return invoke<string>("get_voice_profile_audio");
}

export async function fetchAutostart(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  try {
    return await invoke<boolean>("get_autostart");
  } catch {
    return false;
  }
}

export async function updateAutostart(enabled: boolean): Promise<boolean> {
  if (!isTauriRuntime()) return enabled;
  return invoke<boolean>("set_autostart", { enabled });
}

export async function subscribeTrayEvents(
  onStateChange: (snap: EngineSnapshot) => void,
  onCheckUpdate: () => void,
): Promise<UnlistenFn[]> {
  if (!isTauriRuntime()) return [];
  const u1 = await listen<EngineSnapshot>("engine-state-changed", (e) => {
    onStateChange(e.payload);
  });
  const u2 = await listen("tray-check-update", () => {
    onCheckUpdate();
  });
  return [u1, u2];
}

export async function checkForAppUpdate(): Promise<Update | null> {
  if (!isTauriRuntime()) {
    throw new Error("当前为浏览器预览环境，请在桌面端检查更新");
  }
  return check();
}

export async function relaunchApp(): Promise<void> {
  if (!isTauriRuntime()) return;
  await relaunch();
}
