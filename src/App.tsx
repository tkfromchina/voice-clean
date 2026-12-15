import React, { useCallback, useEffect, useRef, useState } from "react";
import { HeaderStatusBar } from "./components/HeaderStatusBar";
import { InfoTip } from "./components/InfoTip";
import {
  ArrowDownCircleIcon,
  ChevronIcon,
  FolderIcon,
  HeadphonesIcon,
  PlayIcon,
  PlusIcon,
  RecordDotIcon,
  RefreshIcon,
  SlidersIcon,
  StopIcon,
} from "./components/Icons";
import {
  cancelProfileRecording,
  checkForAppUpdate,
  confirmStorageDirectory,
  fetchAppVersion,
  fetchAutostart,
  fetchDevices,
  fetchEngineState,
  fetchModelsStatus,
  fetchRecordingStatus,
  fetchStorageConfig,
  fetchVirtualMicStatus,
  fetchVoiceModels,
  fetchVoiceProfileAudio,
  fetchVoiceProfileInfo,
  installVirtualMicDriver,
  isTauriRuntime,
  openVoicesDirectory,
  pickAndImportVoiceModel,
  pickStorageDirectory,
  relaunchApp,
  restorePhysicalMicAsDefault,
  setVirtualMicAsDefault,
  startAllModelsDownload,
  startModelsDownload,
  startProfileRecording,
  startV3ModelsDownload,
  subscribeModelDownload,
  subscribeTrayEvents,
  updateAutostart,
  updateDspConfig,
  updateEngineEnabled,
  updateEngineMuted,
  updateGtcrnEnabled,
  updateProcessingMode,
  updateRouting,
  updateVcParams,
} from "./tauriBridge";
import type {
  AudioDevicesSnapshot,
  DspConfig,
  EngineSnapshot,
  EqPreset,
  ModelDownloadProgress,
  ModelsStatusSnapshot,
  ProcessingMode,
  RecordingStatusSnapshot,
  StorageConfig,
  TelemetrySnapshot,
  UpdateState,
  VcQualityPreset,
  VcRuntimeParams,
  VirtualMicStatus,
  VoiceModelInfo,
  VoiceProfileInfo,
} from "./types";

const EQ_PRESET_GAINS: Record<Exclude<EqPreset, "custom">, [number, number, number]> = {
  natural: [0, 0, 0],
  broadcast: [2.0, 1.5, 2.5],
  esports: [-2.5, 3.5, 2.0],
};

const MODE_OPTIONS: Array<{ id: ProcessingMode; label: string }> = [
  { id: "original_dsp", label: "原声调音" },
  { id: "voice_isolate", label: "仅留我声" },
  { id: "natural_female", label: "自然女声" },
];

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function errMsg(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export const App: React.FC = () => {
  const [appVersion, setAppVersion] = useState<string>("…");
  const appVersionRef = useRef<string>("…");
  const [engine, setEngine] = useState<EngineSnapshot | null>(null);
  const [devices, setDevices] = useState<AudioDevicesSnapshot>({ inputs: [], outputs: [] });
  const [storageCfg, setStorageCfg] = useState<StorageConfig | null>(null);
  const [storageDraftDir, setStorageDraftDir] = useState<string>("D:\\VoiceCleanData");
  const [storageBusy, setStorageBusy] = useState<boolean>(false);
  const autoSyncedRef = useRef<boolean>(false);
  const [virtualMic, setVirtualMic] = useState<VirtualMicStatus | null>(null);
  const [vmicBusy, setVmicBusy] = useState<boolean>(false);
  const [vmicMessage, setVmicMessage] = useState<string | null>(null);
  const [slowStats, setSlowStats] = useState<{
    vadActive: boolean;
    aiFrameMs: number;
    vcFrameMs: number;
  }>({ vadActive: false, aiFrameMs: 0, vcFrameMs: 0 });
  const [actionError, setActionError] = useState<string | null>(null);
  const dspSeqRef = useRef(0);
  const vcSeqRef = useRef(0);
  const [modelsStatus, setModelsStatus] = useState<ModelsStatusSnapshot | null>(null);
  const [downloadProgress, setDownloadProgress] = useState<ModelDownloadProgress | null>(null);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const [voiceModels, setVoiceModels] = useState<VoiceModelInfo[]>([]);
  const [vcActionError, setVcActionError] = useState<string | null>(null);
  const [profileInfo, setProfileInfo] = useState<VoiceProfileInfo | null>(null);
  const [recording, setRecording] = useState<RecordingStatusSnapshot>({
    state: "idle",
    elapsedSecs: 0,
    totalSecs: 6,
    waveformBars: new Array(24).fill(0.08),
    message: "",
  });
  const [profileError, setProfileError] = useState<string | null>(null);
  const [isAuditioning, setIsAuditioning] = useState<boolean>(false);
  const audioPlayerRef = useRef<HTMLAudioElement | null>(null);

  const [autostart, setAutostart] = useState<boolean>(false);
  const [drawerOpen, setDrawerOpen] = useState<boolean>(false);
  const [updateState, setUpdateState] = useState<UpdateState>({ status: "idle" });
  const silentCheckedRef = useRef(false);

  const runUpdateCheck = useCallback(async (silent: boolean) => {
    if (!silent) {
      setUpdateState({ status: "checking" });
    }
    try {
      const update = await checkForAppUpdate();
      if (!update) {
        if (!silent) {
          setUpdateState({ status: "up_to_date", version: appVersionRef.current });
        }
        return;
      }

      let downloaded = 0;
      let total = 0;
      setUpdateState({ status: "downloading", version: update.version, progress: 0 });

      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          const pct = total > 0 ? Math.min(99, Math.round((downloaded / total) * 100)) : 50;
          setUpdateState({ status: "downloading", version: update.version, progress: pct });
        } else if (event.event === "Finished") {
          setUpdateState({ status: "ready", version: update.version });
        }
      });

      setUpdateState({ status: "ready", version: update.version });
    } catch (err) {
      if (!silent) {
        setUpdateState({ status: "error", reason: errMsg(err) });
      }
    }
  }, []);

  const refreshDevices = useCallback(async () => {
    try {
      setActionError(null);
      const [snap, vmic] = await Promise.all([fetchDevices(), fetchVirtualMicStatus()]);
      setDevices(snap);
      setVirtualMic(vmic);
    } catch (err) {
      setActionError(`刷新音频设备失败：${errMsg(err)}`);
    }
  }, []);

  const refreshV2Status = useCallback(async () => {
    try {
      const [mStatus, pInfo, eng, voices] = await Promise.all([
        fetchModelsStatus(),
        fetchVoiceProfileInfo(),
        fetchEngineState(),
        fetchVoiceModels(),
      ]);
      setModelsStatus(mStatus);
      setProfileInfo(pInfo);
      setEngine(eng);
      setVoiceModels(voices);
    } catch (err) {
      setActionError(`同步引擎状态失败：${errMsg(err)}`);
    }
  }, []);

  // Initial load: dynamic version via getVersion(), engine state, devices, V2/V3 models, voices, profile, autostart
  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const [ver, eng, devs, auto, mStatus, pInfo, voices, vmic, sCfg] = await Promise.all([
          fetchAppVersion(),
          fetchEngineState(),
          fetchDevices(),
          fetchAutostart(),
          fetchModelsStatus(),
          fetchVoiceProfileInfo(),
          fetchVoiceModels(),
          fetchVirtualMicStatus(),
          fetchStorageConfig(),
        ]);
        if (!active) return;
        appVersionRef.current = ver;
        setAppVersion(ver);
        setEngine(eng);
        setDevices(devs);
        setAutostart(auto);
        setModelsStatus(mStatus);
        setProfileInfo(pInfo);
        setVoiceModels(voices);
        setVirtualMic(vmic);
        setStorageCfg(sCfg);
        setStorageDraftDir(sCfg.dataDir);

        // If user already confirmed their D-drive storage dir and any V2/V3 engines are missing,
        // automatically unpack bundled assets & download remaining engines in background
        if (
          isTauriRuntime() &&
          sCfg.confirmedByUser &&
          (!mStatus.allReady || !mStatus.v3Ready) &&
          !autoSyncedRef.current
        ) {
          autoSyncedRef.current = true;
          void startAllModelsDownload().catch((err) => {
            setDownloadError(errMsg(err));
          });
        }
      } catch (err) {
        if (!active) return;
        setActionError(`初始化音频引擎失败：${errMsg(err)}`);
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  // Subscribe to system tray actions & model download progress (runs once on mount)
  useEffect(() => {
    let active = true;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      subscribeTrayEvents(
        (snap) => {
          if (active) setEngine(snap);
        },
        () => {
          if (active) void runUpdateCheck(false);
        },
      ),
      subscribeModelDownload((prog) => {
        if (!active) return;
        setDownloadProgress(prog);
        if (prog.phase === "error") {
          setDownloadError(prog.message);
        } else {
          setDownloadError(null);
        }
        if (prog.phase === "done") {
          void refreshV2Status();
        }
      }),
    ]).then(([trayFns, dlUnlisten]) => {
      if (!active) {
        trayFns.forEach((fn) => fn());
        dlUnlisten?.();
        return;
      }
      unlisteners = [...trayFns, ...(dlUnlisten ? [dlUnlisten] : [])];
    });
    return () => {
      active = false;
      unlisteners.forEach((fn) => fn());
    };
  }, [runUpdateCheck, refreshV2Status]);

  const handleSlowTelemetry = useCallback((snap: TelemetrySnapshot) => {
    setSlowStats((prev) =>
      prev.vadActive === snap.vadActive &&
      Math.abs(prev.aiFrameMs - snap.aiFrameMs) < 0.05 &&
      Math.abs(prev.vcFrameMs - snap.vcFrameMs) < 0.05
        ? prev
        : { vadActive: snap.vadActive, aiFrameMs: snap.aiFrameMs, vcFrameMs: snap.vcFrameMs },
    );
  }, []);

  // Poll 6-second voiceprint recording progress while active
  useEffect(() => {
    if (recording.state !== "recording" && recording.state !== "processing") return;
    const timer = window.setInterval(() => {
      fetchRecordingStatus()
        .then((st) => {
          setRecording(st);
          if (st.state === "done") {
            setProfileError(null);
            void refreshV2Status();
          } else if (st.state === "error") {
            setProfileError(st.message);
          }
        })
        .catch((err) => {
          setProfileError(err instanceof Error ? err.message : String(err));
        });
    }, 60);
    return () => window.clearInterval(timer);
  }, [recording.state, refreshV2Status]);

  // Silent update check 3 seconds after launch (SPEC.md §0.5)
  useEffect(() => {
    if (silentCheckedRef.current || !isTauriRuntime()) return;
    const timer = window.setTimeout(() => {
      silentCheckedRef.current = true;
      void runUpdateCheck(true);
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [runUpdateCheck]);

  // Cleanup audition audio player on unmount
  useEffect(() => {
    return () => {
      if (audioPlayerRef.current) {
        audioPlayerRef.current.pause();
        audioPlayerRef.current = null;
      }
    };
  }, []);

  const handleToggleMaster = async () => {
    if (!engine) return;
    try {
      setActionError(null);
      const next = await updateEngineEnabled(!engine.enabled);
      setEngine(next);
    } catch (err) {
      setActionError(`切换处理总开关失败：${errMsg(err)}`);
    }
  };

  const handleToggleMute = async () => {
    if (!engine) return;
    try {
      setActionError(null);
      const next = await updateEngineMuted(!engine.muted);
      setEngine(next);
    } catch (err) {
      setActionError(`切换静音状态失败：${errMsg(err)}`);
    }
  };

  const handleModeChange = async (mode: ProcessingMode) => {
    try {
      setActionError(null);
      const next = await updateProcessingMode(mode);
      setEngine(next);
    } catch (err) {
      setActionError(`切换处理模式失败：${errMsg(err)}`);
    }
  };

  const handleModeKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const idx = MODE_OPTIONS.findIndex((m) => m.id === engine?.mode);
    if (idx === -1) return;
    if (e.key === "ArrowRight") {
      e.preventDefault();
      void handleModeChange(MODE_OPTIONS[(idx + 1) % MODE_OPTIONS.length].id);
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      void handleModeChange(
        MODE_OPTIONS[(idx - 1 + MODE_OPTIONS.length) % MODE_OPTIONS.length].id,
      );
    }
  };

  const handleToggleGtcrn = async () => {
    if (!engine) return;
    try {
      setActionError(null);
      const next = await updateGtcrnEnabled(!engine.gtcrnEnabled);
      setEngine(next);
    } catch (err) {
      setActionError(`切换 GTCRN 去底噪失败：${errMsg(err)}`);
    }
  };

  const handleDownloadModels = async () => {
    setDownloadError(null);
    setDownloadProgress({
      group: "v2",
      phase: "starting",
      currentModel: "",
      completedFiles: 0,
      totalFiles: 4,
      downloadedBytes: modelsStatus?.installedBytes ?? 0,
      totalBytes: modelsStatus?.totalBytes ?? 81_822_893,
      percent: 0,
      message: "正在连接模型源并准备下载 V2 隔离模型...",
    });
    try {
      await startModelsDownload();
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      setDownloadError(reason);
      setDownloadProgress(null);
    }
  };

  const handleDownloadV3Models = async () => {
    setDownloadError(null);
    setVcActionError(null);
    setDownloadProgress({
      group: "v3",
      phase: "starting",
      currentModel: "",
      completedFiles: 0,
      totalFiles: 2,
      downloadedBytes: modelsStatus?.v3InstalledBytes ?? 0,
      totalBytes: modelsStatus?.v3TotalBytes ?? 739_431_565,
      percent: 0,
      message: "正在连接模型源并准备下载 RVC 基础引擎（ContentVec + RMVPE）...",
    });
    try {
      await startV3ModelsDownload();
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      setDownloadError(reason);
      setDownloadProgress(null);
    }
  };

  const handleVcPatch = async (patch: Partial<VcRuntimeParams>) => {
    if (!engine) return;
    setVcActionError(null);
    const seq = ++vcSeqRef.current;
    const merged: VcRuntimeParams = { ...engine.vcParams, ...patch };
    setEngine({ ...engine, vcParams: merged });
    try {
      const next = await updateVcParams(merged);
      if (seq === vcSeqRef.current) {
        setEngine(next);
      }
    } catch (err) {
      setVcActionError(`更新变声参数失败：${errMsg(err)}`);
    }
  };

  const handleSelectVoice = async (filename: string) => {
    const selected = filename || null;
    const matched = voiceModels.find((v) => v.filename === selected);
    if (matched && !matched.compatible) {
      setVcActionError(matched.error ?? "该 .onnx 模型与 RVC v2 接口不兼容");
      return;
    }
    await handleVcPatch({
      selectedVoice: selected,
      ...(matched ? { pitchSemitones: matched.defaultPitch } : {}),
    });
  };

  const compatibleVoices = voiceModels.filter((v) => v.compatible);

  const handleCycleVoice = () => {
    if (compatibleVoices.length < 2) return;
    const currentIdx = compatibleVoices.findIndex(
      (v) => v.filename === engine?.vcParams.selectedVoice,
    );
    const nextVoice = compatibleVoices[(currentIdx + 1) % compatibleVoices.length];
    if (nextVoice) {
      void handleSelectVoice(nextVoice.filename);
    }
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "SELECT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable)
      ) {
        return;
      }
      const key = e.key.toLowerCase();
      if (key === "m") {
        e.preventDefault();
        void handleToggleMute();
      } else if (key === "1") {
        e.preventDefault();
        void handleModeChange("original_dsp");
      } else if (key === "2") {
        e.preventDefault();
        void handleModeChange("voice_isolate");
      } else if (key === "3") {
        e.preventDefault();
        void handleModeChange("natural_female");
      } else if (key === "v") {
        e.preventDefault();
        handleCycleVoice();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const handleImportVoice = async () => {
    setVcActionError(null);
    try {
      const imported = await pickAndImportVoiceModel();
      if (imported) {
        await refreshV2Status();
      }
    } catch (err) {
      setVcActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleOpenVoicesDir = async () => {
    setVcActionError(null);
    try {
      await openVoicesDirectory();
    } catch (err) {
      setVcActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleStartRecording = async () => {
    setProfileError(null);
    if (audioPlayerRef.current) {
      audioPlayerRef.current.pause();
      setIsAuditioning(false);
    }
    try {
      const st = await startProfileRecording();
      setRecording(st);
    } catch (err) {
      setProfileError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCancelRecording = async () => {
    try {
      const st = await cancelProfileRecording();
      setRecording(st);
    } catch (err) {
      setProfileError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleToggleAudition = async () => {
    setProfileError(null);
    if (isAuditioning && audioPlayerRef.current) {
      audioPlayerRef.current.pause();
      audioPlayerRef.current.currentTime = 0;
      setIsAuditioning(false);
      return;
    }
    try {
      const dataUrl = await fetchVoiceProfileAudio();
      const player = new Audio(dataUrl);
      audioPlayerRef.current = player;
      player.onended = () => setIsAuditioning(false);
      player.onerror = () => {
        setIsAuditioning(false);
        setProfileError("声纹样本播放失败，请尝试重新录制。");
      };
      setIsAuditioning(true);
      await player.play();
    } catch (err) {
      setIsAuditioning(false);
      setProfileError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleDspPatch = async (patch: Partial<DspConfig>) => {
    if (!engine) return;
    const seq = ++dspSeqRef.current;
    const merged: DspConfig = { ...engine.dsp, ...patch };
    setEngine({ ...engine, dsp: merged });
    try {
      const next = await updateDspConfig(merged);
      if (seq === dspSeqRef.current) {
        setEngine(next);
      }
    } catch (err) {
      setActionError(`更新 DSP 参数失败：${errMsg(err)}`);
    }
  };

  const handleSelectPreset = async (preset: EqPreset) => {
    if (preset === "custom") {
      await handleDspPatch({ eqPreset: "custom" });
      return;
    }
    const [low, mid, high] = EQ_PRESET_GAINS[preset];
    await handleDspPatch({
      eqPreset: preset,
      eqLowDb: low,
      eqMidDb: mid,
      eqHighDb: high,
    });
  };

  const handleRoutingPatch = async (patch: Partial<EngineSnapshot["routing"]>) => {
    if (!engine) return;
    const merged = { ...engine.routing, ...patch };
    setEngine({ ...engine, routing: merged });
    try {
      setActionError(null);
      const next = await updateRouting(merged);
      setEngine(next);
    } catch (err) {
      setActionError(`切换音频路由失败：${errMsg(err)}`);
    }
  };

  const handleToggleAutostart = async () => {
    try {
      setActionError(null);
      const next = await updateAutostart(!autostart);
      setAutostart(next);
    } catch (err) {
      setActionError(`设置开机自启失败：${errMsg(err)}`);
    }
  };

  const handlePickStorageDir = async () => {
    try {
      setActionError(null);
      const picked = await pickStorageDirectory();
      if (picked) {
        setStorageDraftDir(picked);
        if (storageCfg?.confirmedByUser) {
          // If already confirmed before, apply immediately and sync engines
          setStorageBusy(true);
          const next = await confirmStorageDirectory(picked);
          setStorageCfg(next);
          await refreshV2Status();
        }
      }
    } catch (err) {
      setActionError(`选择存储目录失败：${errMsg(err)}`);
    } finally {
      setStorageBusy(false);
    }
  };

  const handleConfirmStorageDir = async () => {
    setStorageBusy(true);
    setActionError(null);
    setDownloadError(null);
    try {
      const next = await confirmStorageDirectory(storageDraftDir);
      setStorageCfg(next);
      autoSyncedRef.current = true;
      setDownloadProgress({
        group: "all",
        phase: "starting",
        currentModel: "",
        completedFiles: 0,
        totalFiles: 6,
        downloadedBytes: 0,
        totalBytes: (modelsStatus?.totalBytes ?? 81_822_893) + (modelsStatus?.v3TotalBytes ?? 739_431_565),
        percent: 2,
        message: "正在释放内置引擎并自动下载其余全部 AI 引擎至所选目录...",
      });
      await refreshV2Status();
    } catch (err) {
      setActionError(`保存存储目录失败：${errMsg(err)}`);
    } finally {
      setStorageBusy(false);
    }
  };

  const handleInstallVirtualMic = async () => {
    setVmicBusy(true);
    setVmicMessage(null);
    setActionError(null);
    try {
      const [msg, nextEng] = await installVirtualMicDriver();
      setEngine(nextEng);
      setVmicMessage(msg);
      await refreshDevices();
    } catch (err) {
      setActionError(errMsg(err));
    } finally {
      setVmicBusy(false);
    }
  };

  const handleToggleDefaultVirtualMic = async () => {
    setVmicBusy(true);
    setVmicMessage(null);
    setActionError(null);
    try {
      const next = virtualMic?.isSystemDefaultMic
        ? await restorePhysicalMicAsDefault()
        : await setVirtualMicAsDefault();
      setVirtualMic(next);
      setVmicMessage(
        next.isSystemDefaultMic
          ? "已将虚拟麦克风设为系统默认输入，所有语音软件立即生效"
          : "已恢复实体麦克风为系统默认输入",
      );
      await refreshDevices();
    } catch (err) {
      setActionError(errMsg(err));
    } finally {
      setVmicBusy(false);
    }
  };

  const dsp = engine?.dsp;
  const routing = engine?.routing;
  const vbCableDetected = devices.outputs.some((d) => d.isVbCable);
  const isDownloadingModels =
    downloadProgress !== null &&
    (downloadProgress.phase === "starting" ||
      downloadProgress.phase === "downloading" ||
      downloadProgress.phase === "verifying");
  const isRecording = recording.state === "recording" || recording.state === "processing";
  const remainingSecs = Math.max(0, recording.totalSecs - recording.elapsedSecs);

  const displayWaveform: number[] = isRecording
    ? recording.waveformBars
    : profileInfo?.exists && profileInfo.waveformPeaks.length > 0
      ? profileInfo.waveformPeaks
      : new Array(24).fill(0.1);

  return (
    <div className="vc-shell">
      {/* 1. Sticky Top Status Bar (isolated 30Hz polling + Liquid Glass functional layer) */}
      <HeaderStatusBar
        appVersion={appVersion}
        engine={engine}
        onToggleMute={() => void handleToggleMute()}
        onToggleMaster={() => void handleToggleMaster()}
        onTelemetryTick={handleSlowTelemetry}
      />

      <main className="vc-main">
 
        {/* First-run / post-update Storage Folder Prompt (defaults to D:\VoiceCleanData, zero C-drive bloat) */}
        {storageCfg && !storageCfg.confirmedByUser && (
          <section className="vc-card" aria-label="选择引擎与数据存储位置">
            <div className="vc-vp-body">
              <div className="vc-vp-header">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    选择引擎与数据存储位置
                    <span className="vc-pill-ok">默认 D 盘</span>
                    <InfoTip text="所有 AI 引擎模型、声纹样本与女声音色都将保存在此目录，不占用 C 盘空间" />
                  </span>
                </div>
              </div>
              <div className="vc-path-chip" title={storageDraftDir}>
                {storageDraftDir}
              </div>
              <div className="vc-vp-actions">
                <button
                  type="button"
                  className="vc-btn vc-btn--tinted"
                  disabled={storageBusy}
                  onClick={() => void handlePickStorageDir()}
                >
                  <FolderIcon size={13} />
                  更改文件夹
                </button>
                <button
                  type="button"
                  className="vc-btn vc-btn--prominent"
                  disabled={storageBusy}
                  onClick={() => void handleConfirmStorageDir()}
                >
                  <ArrowDownCircleIcon size={14} />
                  {storageBusy ? "初始化中..." : "确认并自动部署全部引擎"}
                </button>
              </div>
            </div>
          </section>
        )}

        {/* Global Auto-Sync Progress Banner when deploying all engines (group === "all") */}
        {isDownloadingModels && downloadProgress?.group === "all" && (
          <section className="vc-card" aria-label="全部引擎自动部署进度">
            <div className="vc-vp-body">
              <div className="vc-vp-header">
                <span className="vc-row-title">
                  正在自动部署全部 AI 引擎
                  <span className="vc-pill-vad">{Math.round(downloadProgress.percent)}%</span>
                </span>
              </div>
              <div
                className="vc-progress-track"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(downloadProgress.percent)}
                aria-label="全部引擎部署进度"
              >
                <div
                  className="vc-progress-fill"
                  style={{ width: `${Math.min(100, Math.max(2, downloadProgress.percent))}%` }}
                />
              </div>
              <span className="vc-inline-note">{downloadProgress.message}</span>
            </div>
          </section>
        )}

        {/* 2. Three-Segment Mode Switcher (Apple HIG RadioGroup + Arrow Key Navigation) */}
        <section aria-label="处理模式">
          <div
            className="vc-segmented"
            role="radiogroup"
            aria-label="音频处理模式切换"
            onKeyDown={handleModeKeyDown}
          >
            {MODE_OPTIONS.map((opt) => {
              const selected = engine?.mode === opt.id;
              const modeTip =
                opt.id === "original_dsp"
                  ? "48kHz 纯净 DSP 调音（高通 / 噪声门 / EQ / -1.5 dBFS 限幅），零重采样、超低延迟"
                  : opt.id === "voice_isolate"
                    ? engine?.aiReady
                      ? slowStats.vadActive
                        ? `仅留我声运行中 · Silero VAD 语音活跃 · AI 耗时 ${slowStats.aiFrameMs.toFixed(1)} ms`
                        : "仅留我声运行中 · Silero VAD 静音休眠省电（下游推理已暂停）"
                      : !modelsStatus?.allReady
                        ? "AI 模型尚未下载，当前已平滑降级为 48kHz 纯净 DSP 直通，下载后自动生效"
                        : !profileInfo?.exists
                          ? "尚未完成个人声纹建档，当前已平滑降级为 DSP 直通，录制 6 秒声纹后即可过滤他人人声"
                          : "正在后台加载 V2 AI 模型（Silero VAD + GTCRN + VoxLock），加载完成前保持平滑直通"
                    : engine?.vcReady
                      ? `自然女声运行中 · ${engine.vcBackend} · 单帧 ${slowStats.vcFrameMs.toFixed(1)} ms${engine.vcParams.withIsolation && engine.aiReady ? " · 已先滤室友" : ""}`
                      : !modelsStatus?.v3Ready
                        ? "RVC 基础引擎（ContentVec + RMVPE）尚未下载，当前保持平滑直通"
                        : !engine?.vcParams.selectedVoice
                          ? "请导入或选择一个 RVC v2 女声 .onnx 音色模型以开启实时变声"
                          : engine?.vcError
                            ? `变声引擎待机：${engine.vcError}`
                            : "正在后台加载 RVC v2 变声引擎，加载完成前保持平滑直通";
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  tabIndex={selected ? 0 : -1}
                  title={modeTip}
                  onClick={() => void handleModeChange(opt.id)}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </section>

        {/* 2a. V3 Natural Female Voice Conversion Card (shown when natural_female is active) */}
        {engine?.mode === "natural_female" && (
          <>
            <div className="vc-section-header">
              <span className="vc-section-title">自然女声</span>
              <div className="vc-badges">
                <span className="vc-pill-vad">
                  {engine.vcBackend === "DirectML GPU" ? "显卡加速" : engine.vcBackend}
                </span>
                {engine.vcReady && (
                  <span className="vc-badge">{slowStats.vcFrameMs.toFixed(1)} ms</span>
                )}
              </div>
            </div>

            <section className="vc-card" aria-label="自然女声控制面板">
              {/* Base Engine + Built-in Female Voices Status */}
              {modelsStatus && !modelsStatus.v3Ready && (
                <div className="vc-vp-body vc-vp-body--divided">
                  <div className="vc-vp-header">
                    <div className="vc-row-label">
                      <span className="vc-row-title">
                        自然女声引擎包（含 2 款内置女声）
                        <span className="vc-pill-warn">待部署</span>
                        <InfoTip
                          text={`包含女声变声引擎与 2 款开箱即用的内置自然女声音色（共 ${formatMb(modelsStatus.v3TotalBytes)}），自动保存至你选择的 D 盘目录`}
                        />
                      </span>
                    </div>
                    <button
                      type="button"
                      className="vc-btn vc-btn--prominent"
                      disabled={isDownloadingModels}
                      onClick={() => void handleDownloadV3Models()}
                    >
                      <ArrowDownCircleIcon size={14} />
                      {isDownloadingModels && downloadProgress?.group === "v3"
                        ? `${Math.round(downloadProgress.percent)}%`
                        : "一键下载"}
                    </button>
                  </div>

                  {isDownloadingModels && downloadProgress?.group === "v3" && (
                    <>
                      <div
                        className="vc-progress-track"
                        role="progressbar"
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={Math.round(downloadProgress.percent)}
                        aria-label="自然女声引擎下载进度"
                      >
                        <div
                          className="vc-progress-fill"
                          style={{ width: `${Math.min(100, Math.max(2, downloadProgress.percent))}%` }}
                        />
                      </div>
                      <span className="vc-inline-note">{downloadProgress.message}</span>
                    </>
                  )}

                  {downloadError && downloadProgress?.group === "v3" && (
                    <span className="vc-inline-error" role="alert">
                      下载失败：{downloadError}
                    </span>
                  )}
                </div>
              )}

              {/* Voice Model Selector + Optional External Voice Import */}
              <div className="vc-vp-body">
                <div className="vc-row-label">
                  <label htmlFor="vc-voice-select" className="vc-row-title">
                    选择女声音色
                    {modelsStatus?.v3Ready && <span className="vc-pill-ok">已就绪</span>}
                    <InfoTip text="已内置 2 款自然女声音色，部署完成后直接选中即用；也可导入你喜欢的外部音色文件" />
                  </label>
                </div>

                <div className="vc-voice-toolbar">
                  <select
                    id="vc-voice-select"
                    className="vc-select vc-voice-select"
                    value={engine.vcParams.selectedVoice ?? ""}
                    onChange={(e) => void handleSelectVoice(e.target.value)}
                  >
                    <option value="">
                      {voiceModels.length === 0 ? "部署完成后自动载入内置女声" : "暂不启用（原声）"}
                    </option>
                    {voiceModels.map((v) => (
                      <option key={v.filename} value={v.filename}>
                        {v.displayName}
                        {v.compatible ? "" : "（不兼容）"}
                      </option>
                    ))}
                  </select>

                  {compatibleVoices.length >= 2 && (
                    <button
                      type="button"
                      className="vc-btn vc-btn--tinted"
                      onClick={handleCycleVoice}
                      title="在已安装的女声音色之间快速切换（Alt+V）"
                    >
                      换一款
                    </button>
                  )}

                  <button
                    type="button"
                    className="vc-btn vc-btn--tinted"
                    onClick={() => void handleImportVoice()}
                    title="可选：导入更多自定义音色文件"
                  >
                    <PlusIcon size={13} />
                    添加音色
                  </button>

                  <button
                    type="button"
                    className="vc-icon-btn"
                    onClick={() => void handleOpenVoicesDir()}
                    aria-label="打开音色文件夹"
                    title="打开音色文件夹"
                  >
                    <FolderIcon size={14} />
                  </button>
                </div>

                {(vcActionError || engine.vcError) && (
                  <span className="vc-inline-error" role="alert">
                    {vcActionError ?? engine.vcError}
                  </span>
                )}

                {/* Female Voice Style Presets */}
                <div className="vc-slider-group">
                  <span className="vc-row-title" style={{ marginBottom: 4 }}>
                    一键女声风格
                  </span>
                  <div className="vc-quality-grid" role="group" aria-label="一键女声风格">
                    {(
                      [
                        {
                          label: "温柔御姐",
                          desc: "+10 · 柔和",
                          pitchSemitones: 10,
                          rmsMix: 0.3,
                          protect: 0.3,
                        },
                        {
                          label: "自然女声",
                          desc: "+12 · 推荐",
                          pitchSemitones: 12,
                          rmsMix: 0.25,
                          protect: 0.33,
                        },
                        {
                          label: "甜美少女",
                          desc: "+13 · 清亮",
                          pitchSemitones: 13,
                          rmsMix: 0.22,
                          protect: 0.35,
                        },
                      ] as const
                    ).map((preset) => {
                      const active =
                        engine.vcParams.pitchSemitones === preset.pitchSemitones &&
                        Math.abs(engine.vcParams.rmsMix - preset.rmsMix) < 0.01 &&
                        Math.abs((engine.vcParams.protect ?? 0.33) - preset.protect) < 0.01;
                      return (
                        <button
                          key={preset.label}
                          type="button"
                          className="vc-quality-chip"
                          aria-pressed={active}
                          onClick={() =>
                            void handleVcPatch({
                              pitchSemitones: preset.pitchSemitones,
                              rmsMix: preset.rmsMix,
                              protect: preset.protect,
                            })
                          }
                        >
                          <span>{preset.label}</span>
                          <small>{preset.desc}</small>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* 3 Core Tuning Controls */}
                <div className="vc-slider-group">
                  <div className="vc-slider-head">
                    <span>
                      声音高低
                      <InfoTip text="男声变女声推荐 +12，声音偏低沉可调至 +13~+14，女生微调选 0" />
                    </span>
                    <span className="vc-slider-val">
                      {engine.vcParams.pitchSemitones > 0
                        ? `+${engine.vcParams.pitchSemitones}`
                        : engine.vcParams.pitchSemitones}{" "}
                      半音
                    </span>
                  </div>
                  <input
                    type="range"
                    className="vc-range"
                    min={-12}
                    max={16}
                    step={1}
                    value={engine.vcParams.pitchSemitones}
                    aria-label="声音高低"
                    onChange={(e) => void handleVcPatch({ pitchSemitones: Number(e.target.value) })}
                  />
                </div>

                <div className="vc-slider-group">
                  <div className="vc-slider-head">
                    <span>
                      自然气声还原
                      <InfoTip text="数值越小越贴近本人说话轻重与气声，默认 0.25 最自然" />
                    </span>
                    <span className="vc-slider-val">{engine.vcParams.rmsMix.toFixed(2)}</span>
                  </div>
                  <input
                    type="range"
                    className="vc-range"
                    min={0}
                    max={1}
                    step={0.05}
                    value={engine.vcParams.rmsMix}
                    aria-label="自然气声还原"
                    onChange={(e) => void handleVcPatch({ rmsMix: Number(e.target.value) })}
                  />
                </div>

                <div className="vc-slider-group">
                  <div className="vc-slider-head">
                    <span>
                      高音保护（防破音）
                      <InfoTip text="保护高音与清辅音不过度拉扯，减少尖锐或电音感，默认 0.33" />
                    </span>
                    <span className="vc-slider-val">
                      {(engine.vcParams.protect ?? 0.33).toFixed(2)}
                    </span>
                  </div>
                  <input
                    type="range"
                    className="vc-range"
                    min={0}
                    max={0.5}
                    step={0.01}
                    value={engine.vcParams.protect ?? 0.33}
                    aria-label="高音保护（防破音）"
                    onChange={(e) => void handleVcPatch({ protect: Number(e.target.value) })}
                  />
                </div>

                <div className="vc-slider-group">
                  <span className="vc-row-title" style={{ marginBottom: 4 }}>
                    延迟与音质档位
                  </span>
                  <div className="vc-quality-grid" role="group" aria-label="延迟与音质档位">
                    {(
                      [
                        ["low_latency", "竞技低延迟", "~100ms"],
                        ["balanced", "均衡自然", "~160ms"],
                        ["high_fidelity", "对话高保真", "~240ms"],
                      ] as Array<[VcQualityPreset, string, string]>
                    ).map(([key, label, ms]) => (
                      <button
                        key={key}
                        type="button"
                        className="vc-quality-chip"
                        aria-pressed={engine.vcParams.qualityPreset === key}
                        onClick={() => void handleVcPatch({ qualityPreset: key })}
                      >
                        <span>{label}</span>
                        <small>{ms}</small>
                      </button>
                    ))}
                  </div>
                </div>
              </div>

              {/* Roommate Isolation Chaining Switch (Hard ordering: always isolate BEFORE VC) */}
              <div className="vc-row">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    同时开启滤室友声纹隔离
                    <InfoTip
                      text={
                        profileInfo?.exists
                          ? "先过滤室友与底噪，再执行女声变声，避免杂音变电音"
                          : "需先在下方完成 6 秒个人声纹建档后生效"
                      }
                    />
                  </span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={engine.vcParams.withIsolation}
                  aria-label="同时开启滤室友声纹隔离"
                  className="vc-switch"
                  onClick={() =>
                    void handleVcPatch({ withIsolation: !engine.vcParams.withIsolation })
                  }
                />
              </div>
            </section>
          </>
        )}

        {/* 2b. V2 Model Download Banner (shown when models are missing & user uses V2 or started download) */}
        {modelsStatus && !modelsStatus.allReady && (engine?.mode === "voice_isolate" || isDownloadingModels || downloadError) && (
          <section className="vc-card" aria-label="AI 模型下载">
            <div className="vc-vp-body">
              <div className="vc-vp-header">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    V2 人声隔离模型包
                    <span className="vc-pill-warn">未下载</span>
                    <InfoTip
                      text={`Silero VAD + GTCRN + VoxLock INT8（共 ${formatMb(modelsStatus.totalBytes)}，纯本地 CPU 推理）`}
                    />
                  </span>
                </div>
                <button
                  type="button"
                  className="vc-btn vc-btn--prominent"
                  disabled={isDownloadingModels}
                  onClick={() => void handleDownloadModels()}
                >
                  <ArrowDownCircleIcon size={14} />
                  {isDownloadingModels
                    ? `${Math.round(downloadProgress?.percent ?? 0)}%`
                    : "一键下载"}
                </button>
              </div>

              {(isDownloadingModels || downloadProgress?.phase === "done") && (
                <>
                  <div
                    className="vc-progress-track"
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={Math.round(downloadProgress?.percent ?? 0)}
                    aria-label="模型下载进度"
                  >
                    <div
                      className="vc-progress-fill"
                      style={{ width: `${Math.min(100, Math.max(2, downloadProgress?.percent ?? 0))}%` }}
                    />
                  </div>
                  <span className="vc-inline-note">{downloadProgress?.message}</span>
                </>
              )}

              {downloadError && (
                <span className="vc-inline-error" role="alert">
                  下载失败：{downloadError}
                </span>
              )}
            </div>
          </section>
        )}

        {/* 3. Voiceprint 6-Second Enrollment & GTCRN Card */}
        <div className="vc-section-header">
          <span className="vc-section-title">个人声纹与 AI 隔离</span>
          {modelsStatus?.allReady ? (
            <span className="vc-pill-ok">模型已就绪</span>
          ) : (
            <button
              type="button"
              className="vc-btn vc-btn--tinted vc-btn--compact"
              disabled={isDownloadingModels}
              onClick={() => void handleDownloadModels()}
            >
              {isDownloadingModels
                ? `下载中 ${Math.round(downloadProgress?.percent ?? 0)}%`
                : "下载 AI 模型"}
            </button>
          )}
        </div>

        <section className="vc-card" aria-label="声纹建档与去底噪">
          <div className="vc-vp-body">
            <div className="vc-vp-header">
              <div className="vc-row-label">
                <span className="vc-row-title">
                  个人声纹建档
                  {profileInfo?.exists ? (
                    <span className="vc-pill-ok">
                      已建档 · {profileInfo.durationSecs.toFixed(1)}s
                    </span>
                  ) : (
                    <span className="vc-pill-vad">未建档</span>
                  )}
                  <InfoTip
                    text={
                      profileInfo?.exists
                        ? `已保存最清晰 3 秒声纹（${profileInfo.rmsDb.toFixed(1)} dBFS），用于锁住本人人声并过滤室友`
                        : "自然朗读 6 秒，自动截取能量最稳定的 3 秒样本用于过滤房间他人声音"
                    }
                  />
                </span>
                {isRecording && <span className="vc-row-sub">{recording.message}</span>}
              </div>
            </div>

            {/* Real-time recording / enrolled waveform visualization */}
            <div className="vc-waveform" aria-hidden="true">
              {displayWaveform.map((amp, idx) => (
                <span
                  key={idx}
                  className={`vc-waveform-bar ${
                    isRecording
                      ? "vc-waveform-bar--recording"
                      : profileInfo?.exists
                        ? "vc-waveform-bar--enrolled"
                        : ""
                  }`}
                  style={{ height: `${Math.round(Math.max(0.12, Math.min(1, amp)) * 28)}px` }}
                />
              ))}
            </div>

            {isRecording && (
              <div
                className="vc-progress-track"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round((recording.elapsedSecs / recording.totalSecs) * 100)}
                aria-label="声纹录制进度"
              >
                <div
                  className="vc-progress-fill"
                  style={{
                    width: `${Math.min(100, (recording.elapsedSecs / recording.totalSecs) * 100)}%`,
                    background: "var(--red)",
                  }}
                />
              </div>
            )}

            <div className="vc-vp-actions">
              {!isRecording ? (
                <button
                  type="button"
                  className={`vc-btn ${profileInfo?.exists ? "vc-btn--tinted" : "vc-btn--prominent"}`}
                  onClick={() => void handleStartRecording()}
                >
                  <RecordDotIcon size={14} />
                  {profileInfo?.exists ? "重新录制 6 秒" : "录制 6 秒声纹"}
                </button>
              ) : (
                <>
                  <button type="button" className="vc-btn vc-btn--danger" disabled>
                    <RecordDotIcon size={14} />
                    {recording.state === "processing"
                      ? "截取声纹中..."
                      : `录制中 ${remainingSecs.toFixed(1)}s`}
                  </button>
                  <button
                    type="button"
                    className="vc-btn vc-btn--tinted"
                    onClick={() => void handleCancelRecording()}
                  >
                    取消
                  </button>
                </>
              )}

              {profileInfo?.exists && !isRecording && (
                <button
                  type="button"
                  className="vc-btn vc-btn--tinted"
                  onClick={() => void handleToggleAudition()}
                >
                  {isAuditioning ? <StopIcon size={13} /> : <PlayIcon size={13} />}
                  {isAuditioning ? "停止试听" : "试听样本"}
                </button>
              )}
            </div>

            {profileError && (
              <span className="vc-inline-error" role="alert">
                {profileError}
              </span>
            )}
          </div>

          <div className="vc-row">
            <div className="vc-row-label">
              <span className="vc-row-title">
                AI 强力去底噪
                <InfoTip text="超轻量 AI 去风扇/键盘/环境底噪，仅在「仅留我声」模式下生效" />
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={engine?.gtcrnEnabled ?? true}
              aria-label="开启 GTCRN 流式去底噪"
              className="vc-switch"
              onClick={() => void handleToggleGtcrn()}
            />
          </div>
        </section>

        {/* 4. Device Routing & Anti-Feedback Monitor Card */}
        <div className="vc-section-header">
          <span className="vc-section-title">设备路由与耳返</span>
          <button
            type="button"
            className="vc-icon-btn"
            onClick={refreshDevices}
            aria-label="刷新音频设备列表"
            title="刷新音频设备"
          >
            <RefreshIcon size={13} />
          </button>
        </div>

        <section className="vc-card" aria-label="音频路由配置">
          {/* Built-in 1-click Virtual Microphone Setup & Default Mic Switcher */}
          <div className="vc-vp-body vc-vp-body--divided">
            <div className="vc-vp-header">
              <div className="vc-row-label">
                <span className="vc-row-title">
                  虚拟麦克风驱动
                  {virtualMic?.installed ? (
                    virtualMic.isSystemDefaultMic ? (
                      <span className="vc-pill-ok">已设为系统默认麦</span>
                    ) : (
                      <span className="vc-pill-ok">已安装</span>
                    )
                  ) : (
                    <span className="vc-pill-warn">未安装</span>
                  )}
                  <InfoTip
                    text={
                      virtualMic?.installed
                        ? virtualMic.isSystemDefaultMic
                          ? "微信 / Discord / 游戏已自动接入 VoiceClean 净化通道（<0.1% CPU）"
                          : "点右侧按钮一键设为系统默认麦，所有软件自动走 VoiceClean 通道"
                        : "微软 WHQL 认证内核虚拟声卡（<0.1% CPU / <2ms），点一下自动装好"
                    }
                  />
                </span>
              </div>

              {!virtualMic?.installed ? (
                <button
                  type="button"
                  className="vc-btn vc-btn--prominent"
                  disabled={vmicBusy}
                  onClick={() => void handleInstallVirtualMic()}
                >
                  <ArrowDownCircleIcon size={14} />
                  {vmicBusy ? "安装中..." : "一键安装"}
                </button>
              ) : (
                <button
                  type="button"
                  className={`vc-btn ${
                    virtualMic.isSystemDefaultMic ? "vc-btn--tinted" : "vc-btn--prominent"
                  }`}
                  disabled={vmicBusy}
                  onClick={() => void handleToggleDefaultVirtualMic()}
                >
                  {vmicBusy
                    ? "切换中..."
                    : virtualMic.isSystemDefaultMic
                      ? "恢复实体麦"
                      : "设为系统默认麦"}
                </button>
              )}
            </div>
            {vmicMessage && <span className="vc-inline-note">{vmicMessage}</span>}
          </div>

          <div className="vc-row">
            <div className="vc-row-label">
              <label htmlFor="vc-input-select" className="vc-row-title">
                输入麦克风
                <InfoTip text="48kHz 低延迟采集（选择你的实体麦克风，如 BOYA CastMic G30）" />
              </label>
            </div>
            <select
              id="vc-input-select"
              className="vc-select"
              value={routing?.inputDeviceId ?? ""}
              onChange={(e) => handleRoutingPatch({ inputDeviceId: e.target.value || null })}
            >
              {devices.inputs.length === 0 && <option value="">未检测到输入设备</option>}
              {devices.inputs.map((dev) => (
                <option key={dev.id} value={dev.id}>
                  {dev.name}
                </option>
              ))}
            </select>
          </div>

          <div className="vc-row">
            <div className="vc-row-label">
              <label htmlFor="vc-output-select" className="vc-row-title">
                主输出路由
                {vbCableDetected && <span className="vc-pill-ok">VB-CABLE</span>}
                <InfoTip
                  text={
                    vbCableDetected
                      ? "输出至虚拟声卡供语音软件使用（不会播放到耳机）"
                      : "未检测到虚拟声卡，已静默输出防回声；如需听自己请手动开启下方耳返"
                  }
                />
              </label>
            </div>
            <select
              id="vc-output-select"
              className="vc-select"
              value={routing?.outputDeviceId ?? ""}
              onChange={(e) => handleRoutingPatch({ outputDeviceId: e.target.value || null })}
            >
              <option value="">未路由（仅采集，不播放）</option>
              {devices.outputs.map((dev) => (
                <option key={dev.id} value={dev.id}>
                  {dev.name}
                </option>
              ))}
            </select>
          </div>

          <div className="vc-row">
            <div className="vc-row-label">
              <span className="vc-row-title">
                <HeadphonesIcon size={15} />
                实时耳返试听
                <InfoTip text="默认关闭防啸叫，开启前请佩戴耳机" />
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={routing?.monitorEnabled ?? false}
              aria-label="开启实时耳返试听"
              className="vc-switch"
              onClick={() =>
                handleRoutingPatch({ monitorEnabled: !(routing?.monitorEnabled ?? false) })
              }
            />
          </div>

          {routing?.monitorEnabled && (
            <div className="vc-row">
              <div className="vc-row-label">
                <label htmlFor="vc-monitor-select" className="vc-row-title">
                  耳返监听耳机
                </label>
              </div>
              <select
                id="vc-monitor-select"
                className="vc-select"
                value={routing.monitorDeviceId ?? ""}
                onChange={(e) => handleRoutingPatch({ monitorDeviceId: e.target.value || null })}
              >
                {devices.outputs.map((dev) => (
                  <option key={dev.id} value={dev.id}>
                    {dev.name}
                  </option>
                ))}
              </select>
            </div>
          )}
        </section>

        {/* 5. Collapsible DSP Tuning Drawer */}
        <section className="vc-card" aria-label="调音抽屉">
          <button
            type="button"
            className="vc-drawer-trigger"
            aria-expanded={drawerOpen}
            onClick={() => setDrawerOpen((v) => !v)}
          >
            <span className="vc-drawer-trigger-left">
              <SlidersIcon size={15} />
              精调 DSP 参数（高通 / 噪声门 / EQ / 限幅）
            </span>
            <ChevronIcon open={drawerOpen} />
          </button>

          {drawerOpen && dsp && (
            <div className="vc-drawer-body">
              <div className="vc-row vc-row--flush">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    80Hz 高通滤波
                    <InfoTip text="切除电源嗡嗡声与桌面震动" />
                  </span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={dsp.hpfEnabled}
                  aria-label="80Hz 高通滤波"
                  className="vc-switch"
                  onClick={() => handleDspPatch({ hpfEnabled: !dsp.hpfEnabled })}
                />
              </div>

              <div className="vc-row vc-row--flush">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    平滑噪声门
                    <InfoTip text="带 6dB 迟滞，避免吞字与底噪闪烁" />
                  </span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={dsp.gateEnabled}
                  aria-label="平滑噪声门"
                  className="vc-switch"
                  onClick={() => handleDspPatch({ gateEnabled: !dsp.gateEnabled })}
                />
              </div>

              {dsp.gateEnabled && (
                <div className="vc-slider-group">
                  <div className="vc-slider-head">
                    <span>噪声门阈值</span>
                    <span className="vc-slider-val">{dsp.gateThresholdDb.toFixed(0)} dBFS</span>
                  </div>
                  <input
                    type="range"
                    className="vc-range"
                    min={-65}
                    max={-15}
                    step={1}
                    value={dsp.gateThresholdDb}
                    aria-label="噪声门阈值"
                    onChange={(e) => handleDspPatch({ gateThresholdDb: Number(e.target.value) })}
                  />
                </div>
              )}

              <div className="vc-slider-group">
                <span className="vc-row-title" style={{ marginBottom: 4 }}>
                  3 段参数 EQ 预设
                </span>
                <div className="vc-eq-presets" role="group" aria-label="EQ 预设">
                  {(
                    [
                      ["natural", "自然原声"],
                      ["broadcast", "通透播音"],
                      ["esports", "竞技清晰"],
                      ["custom", "自定义"],
                    ] as const
                  ).map(([key, label]) => (
                    <button
                      key={key}
                      type="button"
                      className="vc-eq-chip"
                      aria-pressed={dsp.eqPreset === key}
                      onClick={() => handleSelectPreset(key)}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              </div>

              {(
                [
                  ["eqLowDb", "低频 (120Hz)", dsp.eqLowDb],
                  ["eqMidDb", "中频 (2.5kHz)", dsp.eqMidDb],
                  ["eqHighDb", "高频 (8kHz)", dsp.eqHighDb],
                ] as const
              ).map(([field, label, val]) => (
                <div className="vc-slider-group" key={field}>
                  <div className="vc-slider-head">
                    <span>{label}</span>
                    <span className="vc-slider-val">
                      {val > 0 ? `+${val.toFixed(1)}` : val.toFixed(1)} dB
                    </span>
                  </div>
                  <input
                    type="range"
                    className="vc-range"
                    min={-12}
                    max={12}
                    step={0.5}
                    value={val}
                    aria-label={label}
                    onChange={(e) =>
                      handleDspPatch({
                        eqPreset: "custom",
                        [field]: Number(e.target.value),
                      })
                    }
                  />
                </div>
              ))}

              <div className="vc-row vc-row--flush">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    防炸麦硬限幅（-1.5 dBFS）
                    <InfoTip text="软削波过渡 + 严格峰值封顶，防止大喊爆音" />
                  </span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={dsp.limiterEnabled}
                  aria-label="防炸麦硬限幅"
                  className="vc-switch"
                  onClick={() => handleDspPatch({ limiterEnabled: !dsp.limiterEnabled })}
                />
              </div>

              <div className="vc-row vc-row--flush">
                <div className="vc-row-label">
                  <span className="vc-row-title">
                    开机静默自启
                    <InfoTip text="启动后最小化至系统托盘运行" />
                  </span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={autostart}
                  aria-label="开机静默自启"
                  className="vc-switch"
                  onClick={handleToggleAutostart}
                />
              </div>

              {storageCfg && (
                <div className="vc-row vc-row--flush">
                  <div className="vc-row-label">
                    <span className="vc-row-title">
                      引擎与数据目录
                      <InfoTip text={`当前存储位置：${storageCfg.dataDir}（所有模型与声纹均放于此，避免占用 C 盘）`} />
                    </span>
                  </div>
                  <button
                    type="button"
                    className="vc-btn vc-btn--tinted vc-btn--compact"
                    disabled={storageBusy}
                    onClick={() => void handlePickStorageDir()}
                  >
                    <FolderIcon size={13} />
                    更改目录
                  </button>
                </div>
              )}
            </div>
          )}
        </section>
      </main>

      {/* 6. Bottom Update Toast & Full State-Machine Check Button */}
      <footer className="vc-footer">
        {updateState.status === "ready" && (
          <div className="vc-update-toast" role="status" aria-live="polite">
            <span className="vc-row-title">
              新版本 v{updateState.version} 已就绪，重启即可生效
            </span>
            <button
              type="button"
              className="vc-btn vc-btn--prominent"
              onClick={() => void relaunchApp()}
            >
              立即重启
            </button>
          </div>
        )}

        <div className="vc-update-row">
          <span
            className={`vc-update-status ${
              updateState.status === "error" ? "vc-update-status--error" : ""
            }`}
            role="status"
            aria-live="polite"
          >
            {updateState.status === "idle" && `当前版本 v${appVersion} · 自动更新已就绪`}
            {updateState.status === "checking" && "检查中..."}
            {updateState.status === "up_to_date" && `已是最新版本 v${updateState.version}`}
            {updateState.status === "downloading" &&
              `发现新版 v${updateState.version}，下载进度 ${updateState.progress}%`}
            {updateState.status === "ready" && `v${updateState.version} 下载完成，待重启`}
            {updateState.status === "error" && `检查失败：${updateState.reason}`}
          </span>

          <button
            type="button"
            className="vc-btn vc-btn--tinted"
            disabled={updateState.status === "checking" || updateState.status === "downloading"}
            onClick={() =>
              updateState.status === "ready"
                ? void relaunchApp()
                : void runUpdateCheck(false)
            }
          >
            <ArrowDownCircleIcon size={14} />
            {updateState.status === "checking"
              ? "检查中..."
              : updateState.status === "downloading"
                ? `${updateState.progress}%`
                : updateState.status === "ready"
                  ? "重启更新"
                  : "检查更新"}
          </button>
        </div>
        <span className="vc-inline-note">快捷键：Alt+M 静音 · Alt+1/2/3 切模式 · Alt+V 换音色</span>
      </footer>

      {actionError && (
        <div className="vc-toast-error" role="alert">
          <span className="vc-toast-error-text" title={actionError}>{actionError}</span>
          <button
            type="button"
            className="vc-btn vc-btn--tinted vc-btn--compact"
            onClick={() => setActionError(null)}
          >
            关闭
          </button>
        </div>
      )}
    </div>
  );
};

export default App;
