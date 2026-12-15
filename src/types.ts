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

export interface VirtualMicStatus {
  installed: boolean;
  isSystemDefaultMic: boolean;
  virtualOutputId: string | null;
  virtualOutputName: string | null;
  virtualInputId: string | null;
  virtualInputName: string | null;
}

export interface StorageConfig {
  dataDir: string;
  confirmedByUser: boolean;
}

export interface RoutingConfig {
  inputDeviceId: string | null;
  outputDeviceId: string | null;
  monitorDeviceId: string | null;
  monitorEnabled: boolean;
}

export type VcQualityPreset = "low_latency" | "balanced" | "high_fidelity";

export interface VcRuntimeParams {
  pitchSemitones: number;
  rmsMix: number;
  qualityPreset: VcQualityPreset;
  withIsolation: boolean;
  selectedVoice: string | null;
  protect?: number;
}

export interface VoiceModelInfo {
  filename: string;
  displayName: string;
  path: string;
  bytes: number;
  defaultPitch: number;
  sampleRate: number;
  hasF0: boolean;
  featureDim: number;
  compatible: boolean;
  error: string | null;
}

export interface EngineSnapshot {
  enabled: boolean;
  muted: boolean;
  mode: ProcessingMode;
  dsp: DspConfig;
  routing: RoutingConfig;
  gtcrnEnabled: boolean;
  modelsReady: boolean;
  v3ModelsReady: boolean;
  profileReady: boolean;
  aiReady: boolean;
  vadActive: boolean;
  vcParams: VcRuntimeParams;
  vcReady: boolean;
  vcBackend: string;
  vcError: string | null;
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
  vcFrameMs: number;
}

export interface ModelFileStatus {
  id: string;
  name: string;
  filename: string;
  role: string;
  group: string;
  required: boolean;
  expectedBytes: number;
  actualBytes: number;
  installed: boolean;
}

export interface ModelsStatusSnapshot {
  allReady: boolean;
  v3Ready: boolean;
  totalBytes: number;
  installedBytes: number;
  v3TotalBytes: number;
  v3InstalledBytes: number;
  modelsDir: string;
  models: ModelFileStatus[];
}

export interface ModelDownloadProgress {
  group: string;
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
