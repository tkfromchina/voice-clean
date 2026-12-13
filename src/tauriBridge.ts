import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import type {
  AudioDevicesSnapshot,
  DspConfig,
  EngineSnapshot,
  ProcessingMode,
  RoutingConfig,
  TelemetrySnapshot,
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
