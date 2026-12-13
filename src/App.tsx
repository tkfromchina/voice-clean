import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowDownCircleIcon,
  ChevronIcon,
  HeadphonesIcon,
  MicIcon,
  MicOffIcon,
  RefreshIcon,
  SlidersIcon,
  WaveformIcon,
} from "./components/Icons";
import {
  checkForAppUpdate,
  fetchAppVersion,
  fetchAutostart,
  fetchDevices,
  fetchEngineState,
  fetchTelemetry,
  isTauriRuntime,
  relaunchApp,
  subscribeTrayEvents,
  updateAutostart,
  updateDspConfig,
  updateEngineEnabled,
  updateEngineMuted,
  updateProcessingMode,
  updateRouting,
} from "./tauriBridge";
import type {
  AudioDevicesSnapshot,
  DspConfig,
  EngineSnapshot,
  EqPreset,
  ProcessingMode,
  TelemetrySnapshot,
  UpdateState,
} from "./types";

const EQ_PRESET_GAINS: Record<Exclude<EqPreset, "custom">, [number, number, number]> = {
  natural: [0, 0, 0],
  broadcast: [2.0, 1.5, 2.5],
  esports: [-2.5, 3.5, 2.0],
};

function dbToPercent(db: number): number {
  const clamped = Math.max(-60, Math.min(0, db));
  return ((clamped + 60) / 60) * 100;
}

function formatDb(db: number): string {
  if (db <= -59.5) return "-∞";
  return `${db.toFixed(1)}`;
}

export const App: React.FC = () => {
  const [appVersion, setAppVersion] = useState<string>("…");
  const [engine, setEngine] = useState<EngineSnapshot | null>(null);
  const [devices, setDevices] = useState<AudioDevicesSnapshot>({ inputs: [], outputs: [] });
  const [telemetry, setTelemetry] = useState<TelemetrySnapshot>({
    inputRmsDb: -60,
    inputPeakDb: -60,
    outputRmsDb: -60,
    outputPeakDb: -60,
    latencyMs: 0.6,
    cpuPercent: 0.4,
  });
  const [autostart, setAutostart] = useState<boolean>(false);
  const [drawerOpen, setDrawerOpen] = useState<boolean>(false);
  const [updateState, setUpdateState] = useState<UpdateState>({ status: "idle" });
  const silentCheckedRef = useRef(false);

  const runUpdateCheck = useCallback(
    async (silent: boolean) => {
      if (!silent) {
        setUpdateState({ status: "checking" });
      }
      try {
        const update = await checkForAppUpdate();
        if (!update) {
          if (!silent) {
            setUpdateState({ status: "up_to_date", version: appVersion });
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
          const reason = err instanceof Error ? err.message : String(err);
          setUpdateState({ status: "error", reason });
        }
      }
    },
    [appVersion],
  );

  const refreshDevices = useCallback(async () => {
    const snap = await fetchDevices();
    setDevices(snap);
  }, []);

  // Initial load: dynamic version via getVersion(), engine state, devices, autostart
  useEffect(() => {
    let active = true;
    (async () => {
      const [ver, eng, devs, auto] = await Promise.all([
        fetchAppVersion(),
        fetchEngineState(),
        fetchDevices(),
        fetchAutostart(),
      ]);
      if (!active) return;
      setAppVersion(ver);
      setEngine(eng);
      setDevices(devs);
      setAutostart(auto);
    })();
    return () => {
      active = false;
    };
  }, []);

  // Subscribe to system tray actions
  useEffect(() => {
    let unlisteners: Array<() => void> = [];
    subscribeTrayEvents(
      (snap) => setEngine(snap),
      () => {
        void runUpdateCheck(false);
      },
    ).then((fns) => {
      unlisteners = fns;
    });
    return () => {
      unlisteners.forEach((fn) => fn());
    };
  }, [runUpdateCheck]);

  // Real-time 30Hz telemetry polling for smooth dual-row level meters
  useEffect(() => {
    const timer = window.setInterval(() => {
      fetchTelemetry()
        .then(setTelemetry)
        .catch(() => {});
    }, 33);
    return () => window.clearInterval(timer);
  }, []);

  // Silent update check 3 seconds after launch (SPEC.md §0.5)
  useEffect(() => {
    if (silentCheckedRef.current || !isTauriRuntime()) return;
    const timer = window.setTimeout(() => {
      silentCheckedRef.current = true;
      void runUpdateCheck(true);
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [runUpdateCheck]);

  const handleToggleMaster = async () => {
    if (!engine) return;
    const next = await updateEngineEnabled(!engine.enabled);
    setEngine(next);
  };

  const handleToggleMute = async () => {
    if (!engine) return;
    const next = await updateEngineMuted(!engine.muted);
    setEngine(next);
  };

  const handleModeChange = async (mode: ProcessingMode) => {
    const next = await updateProcessingMode(mode);
    setEngine(next);
  };

  const handleDspPatch = async (patch: Partial<DspConfig>) => {
    if (!engine) return;
    const merged: DspConfig = { ...engine.dsp, ...patch };
    setEngine({ ...engine, dsp: merged });
    const next = await updateDspConfig(merged);
    setEngine(next);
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
    const next = await updateRouting(merged);
    setEngine(next);
  };

  const handleToggleAutostart = async () => {
    try {
      const next = await updateAutostart(!autostart);
      setAutostart(next);
    } catch {
      // Ignore on unsupported dev environments
    }
  };

  const dsp = engine?.dsp;
  const routing = engine?.routing;
  const vbCableDetected = devices.outputs.some((d) => d.isVbCable);

  return (
    <div className="vc-shell">
      {/* 1. Sticky Top Status Bar (Liquid Glass functional layer) */}
      <header className="vc-header">
        <div className="vc-header-top">
          <div className="vc-brand">
            <WaveformIcon size={18} />
            <h1 className="vc-brand-title">VoiceClean</h1>
            <span className="vc-version-pill" aria-label="应用版本号">
              v{appVersion}
            </span>
          </div>

          <div className="vc-header-controls">
            <button
              type="button"
              className={`vc-icon-btn ${engine?.muted ? "vc-icon-btn--danger" : ""}`}
              onClick={handleToggleMute}
              aria-label={engine?.muted ? "取消静音" : "快速静音"}
              aria-pressed={engine?.muted ?? false}
              title={engine?.muted ? "取消静音" : "快速静音"}
            >
              {engine?.muted ? <MicOffIcon size={16} /> : <MicIcon size={16} />}
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={engine?.enabled ?? false}
              aria-label="总处理开关"
              className="vc-switch"
              onClick={handleToggleMaster}
            />
          </div>
        </div>

        <div className="vc-meta-row">
          <span>
            {engine?.muted
              ? "已静音"
              : engine?.enabled
                ? engine.statusMessage
                : "处理已旁路（原声直通）"}
          </span>
          <div className="vc-badges">
            <span className="vc-badge">{telemetry.latencyMs.toFixed(1)} ms</span>
            <span className="vc-badge">CPU {telemetry.cpuPercent.toFixed(1)}%</span>
          </div>
        </div>

        {/* Dual-row smooth acoustic level meters */}
        <div className="vc-meters" aria-label="实时输入输出电平表">
          <div className="vc-meter-row">
            <span className="vc-meter-label">输入</span>
            <div className="vc-meter-track">
              <div
                className={`vc-meter-fill ${engine?.muted ? "vc-meter-fill--muted" : "vc-meter-fill--in"}`}
                style={{ width: `${dbToPercent(telemetry.inputRmsDb)}%` }}
              />
            </div>
            <span className="vc-meter-value">{formatDb(telemetry.inputPeakDb)} dB</span>
          </div>

          <div className="vc-meter-row">
            <span className="vc-meter-label">输出</span>
            <div className="vc-meter-track">
              <div
                className={`vc-meter-fill ${engine?.muted ? "vc-meter-fill--muted" : "vc-meter-fill--out"}`}
                style={{ width: `${dbToPercent(telemetry.outputRmsDb)}%` }}
              />
              <span className="vc-meter-ceiling" title="硬限幅天花板 -1.5 dBFS" />
            </div>
            <span className="vc-meter-value">{formatDb(telemetry.outputPeakDb)} dB</span>
          </div>
        </div>
      </header>

      <main className="vc-main">
        {/* 2. Three-Segment Mode Switcher */}
        <section aria-label="处理模式">
          <div className="vc-segmented" role="group" aria-label="音频处理模式切换">
            <button
              type="button"
              aria-pressed={engine?.mode === "original_dsp"}
              onClick={() => handleModeChange("original_dsp")}
            >
              原声调音
            </button>
            <button
              type="button"
              aria-pressed={engine?.mode === "voice_isolate"}
              onClick={() => handleModeChange("voice_isolate")}
            >
              仅留我声
              <span className="vc-mode-tag">V2</span>
            </button>
            <button
              type="button"
              aria-pressed={engine?.mode === "natural_female"}
              onClick={() => handleModeChange("natural_female")}
            >
              自然女声
              <span className="vc-mode-tag">V3</span>
            </button>
          </div>
        </section>

        {engine?.mode === "voice_isolate" && (
          <p className="vc-mode-hint">
            当前为 V1 引擎：已挂载 Silero VAD / GTCRN / VoxLock 接口占位，暂以 48kHz 纯净 DSP 直通运行。
          </p>
        )}
        {engine?.mode === "natural_female" && (
          <p className="vc-mode-hint">
            当前为 V1 引擎：已预留 VoiceConverter 变声槽位，V3 阶段将接入 MeanVC / RVC 实时女声模型。
          </p>
        )}

        {/* 3. Device Routing & Anti-Feedback Monitor Card */}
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
          <div className="vc-row">
            <div className="vc-row-label">
              <label htmlFor="vc-input-select" className="vc-row-title">
                输入麦克风
              </label>
              <span className="vc-row-sub">48kHz 低延迟采集</span>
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
              </label>
              <span className="vc-row-sub">输出至虚拟声卡供语音软件使用</span>
            </div>
            <select
              id="vc-output-select"
              className="vc-select"
              value={routing?.outputDeviceId ?? ""}
              onChange={(e) => handleRoutingPatch({ outputDeviceId: e.target.value || null })}
            >
              {devices.outputs.length === 0 && <option value="">未检测到输出设备</option>}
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
              </span>
              <span className="vc-row-sub">默认关闭防啸叫，开启前请佩戴耳机</span>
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

        {/* 4. Voiceprint 6-Second Enrollment Card (V2 Placeholder) */}
        <section className="vc-card" aria-label="声纹建档">
          <div className="vc-row">
            <div className="vc-row-label">
              <span className="vc-row-title">
                个人声纹建档
                <span className="vc-mode-tag">V2 预留</span>
              </span>
              <span className="vc-row-sub">
                朗读 6 秒自动截取最清晰 3 秒样本，用于滤除房间他人声音
              </span>
              <div className="vc-vp-bar" aria-hidden="true">
                <div className="vc-vp-bar-inner" />
              </div>
            </div>
            <button type="button" className="vc-btn vc-btn--tinted" disabled>
              录制 6 秒
            </button>
          </div>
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
              <div className="vc-row" style={{ padding: 0, minHeight: 34 }}>
                <div className="vc-row-label">
                  <span className="vc-row-title">80Hz 高通滤波</span>
                  <span className="vc-row-sub">切除电源嗡嗡声与桌面震动</span>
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

              <div className="vc-row" style={{ padding: 0, minHeight: 34 }}>
                <div className="vc-row-label">
                  <span className="vc-row-title">平滑噪声门</span>
                  <span className="vc-row-sub">带 6dB 迟滞，避免吞字与底噪闪烁</span>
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

              <div className="vc-row" style={{ padding: 0, minHeight: 34 }}>
                <div className="vc-row-label">
                  <span className="vc-row-title">防炸麦硬限幅（-1.5 dBFS）</span>
                  <span className="vc-row-sub">软削波过渡 + 严格峰值封顶</span>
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

              <div className="vc-row" style={{ padding: 0, minHeight: 34 }}>
                <div className="vc-row-label">
                  <span className="vc-row-title">开机静默自启</span>
                  <span className="vc-row-sub">启动后最小化至系统托盘运行</span>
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
      </footer>
    </div>
  );
};

export default App;
