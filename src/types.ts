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
  gtcrnEnabled: boolean;
  modelsReady: boolean;
  profileReady: boolean;
  aiReady: boolean;
  vadActive: boolean;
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
  vadActive: boolean;
  vadSpeechProb: number;
  aiFrameMs: number;
}

export interface ModelFileStatus {
  id: string;
  name: string;
  filename: string;
  role: string;
  required: boolean;
  expectedBytes: number;
  actualBytes: number;
  installed: boolean;
}

export interface ModelsStatusSnapshot {
  allReady: boolean;
  totalBytes: number;
  installedBytes: number;
  modelsDir: string;
  models: ModelFileStatus[];
}

export interface ModelDownloadProgress {
  phase: "starting" | "downloading" | "verifying" | "done" | "error";
  currentModel: string;
  completedFiles: number;
  totalFiles: number;
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
  message: string;
}

export interface VoiceProfileInfo {
  exists: boolean;
  path: string;
  durationSecs: number;
  rmsDb: number;
  waveformPeaks: number[];
}

export interface RecordingStatusSnapshot {
  state: "idle" | "recording" | "processing" | "done" | "error";
  elapsedSecs: number;
  totalSecs: number;
  waveformBars: number[];
  message: string;
}

export type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "up_to_date"; version: string }
  | { status: "downloading"; version: string; progress: number }
  | { status: "ready"; version: string }
  | { status: "error"; reason: string };
