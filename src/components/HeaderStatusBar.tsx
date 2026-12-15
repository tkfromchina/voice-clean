import React, { useEffect, useRef, useState } from "react";
import { fetchTelemetry } from "../tauriBridge";
import type { EngineSnapshot, TelemetrySnapshot } from "../types";
import { MicIcon, MicOffIcon, WaveformIcon } from "./Icons";

interface HeaderStatusBarProps {
  appVersion: string;
  engine: EngineSnapshot | null;
  onToggleMute: () => void;
  onToggleMaster: () => void;
  onTelemetryTick?: (snap: TelemetrySnapshot) => void;
}

function dbToPercent(db: number): number {
  const clamped = Math.max(-60, Math.min(0, db));
  return ((clamped + 60) / 60) * 100;
}

function formatDb(db: number): string {
  if (db <= -59.5) return "-∞";
  return `${db.toFixed(1)}`;
}

/**
 * Sticky Liquid Glass status bar.
 * Isolates the 30Hz telemetry polling inside this component so the rest of the app
 * never re-renders at 30fps, guards against overlapping IPC calls, and pauses automatically
 * when the window is hidden/minimized to the system tray.
 */
export const HeaderStatusBar: React.FC<HeaderStatusBarProps> = React.memo(({
  appVersion,
  engine,
  onToggleMute,
  onToggleMaster,
  onTelemetryTick,
}) => {
  const [telemetry, setTelemetry] = useState<TelemetrySnapshot>({
    inputRmsDb: -60,
    inputPeakDb: -60,
    outputRmsDb: -60,
    outputPeakDb: -60,
    latencyMs: 0.6,
    cpuPercent: 0.4,
    vadActive: false,
    vadSpeechProb: 0,
    aiFrameMs: 0,
    vcFrameMs: 0,
  });

  const inFlightRef = useRef(false);
  const lastSlowEmitRef = useRef(0);
  const onTickRef = useRef(onTelemetryTick);
  onTickRef.current = onTelemetryTick;

  useEffect(() => {
    let active = true;
    const poll = () => {
      if (!active || document.hidden || inFlightRef.current) return;
      inFlightRef.current = true;
      fetchTelemetry()
        .then((snap) => {
          if (!active) return;
          setTelemetry(snap);
          // Propagate slow AI/VC stats to parent at ~4Hz (250ms) instead of 30Hz
          const now = performance.now();
          if (onTickRef.current && now - lastSlowEmitRef.current >= 250) {
            lastSlowEmitRef.current = now;
            onTickRef.current(snap);
          }
        })
        .catch(() => {})
        .finally(() => {
          inFlightRef.current = false;
        });
    };

    const timer = window.setInterval(poll, 33);
    const onVis = () => {
      if (!document.hidden) poll();
    };
    document.addEventListener("visibilitychange", onVis);

    return () => {
      active = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, []);

  const statusText = engine?.muted
    ? "已静音"
    : engine?.enabled
      ? engine.statusMessage
      : "处理已旁路（原声直通）";

  return (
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
            onClick={onToggleMute}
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
            onClick={onToggleMaster}
          />
        </div>
      </div>

      <div className="vc-meta-row">
        <span className="vc-meta-status" title={statusText}>{statusText}</span>
        <div className="vc-badges">
          <span className="vc-badge vc-badge--latency">{telemetry.latencyMs.toFixed(1)} ms</span>
          <span className="vc-badge vc-badge--cpu">CPU {telemetry.cpuPercent.toFixed(1)}%</span>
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
  );
});

HeaderStatusBar.displayName = "HeaderStatusBar";
