export type ProcessingMode = "original_dsp" | "voice_isolate" | "natural_female";

export type EqPreset = "natural" | "broadcast" | "esports" | "custom";

export interface DspConfig {
  hpfEnabled: boolean;
  hpfCutoffHz: number;
  gateEnabled: boolean;
  gateThresholdDb: number;
  eqPreset: EqPreset;
  eqLowDb: number;
  eqMidDb: number;
  eqHighDb: number;
  limiterEnabled: boolean;
}

export interface AudioDeviceInfo {
  id: string;
  name: string;
  isDefault: boolean;
  isVbCable: boolean;
}

export interface AudioDevicesSnapshot {
  inputs: AudioDeviceInfo[];
  outputs: AudioDeviceInfo[];
}

export interface RoutingConfig {
  inputDeviceId: string | null;
  outputDeviceId: string | null;
  monitorDeviceId: string | null;
  monitorEnabled: boolean;
}

export interface EngineSnapshot {
  enabled: boolean;
  muted: boolean;
  mode: ProcessingMode;
  dsp: DspConfig;
  routing: RoutingConfig;
  backendName: string;
  statusMessage: string;
}

export interface TelemetrySnapshot {
  inputRmsDb: number;
  inputPeakDb: number;
  outputRmsDb: number;
  outputPeakDb: number;
  latencyMs: number;
  cpuPercent: number;
}

export type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "up_to_date"; version: string }
  | { status: "downloading"; version: string; progress: number }
  | { status: "ready"; version: string }
  | { status: "error"; reason: string };
