import { useEffect, useRef, useState } from "react";
import {
  Activity,
  Check,
  CheckCircle2,
  Gauge,
  Globe,
  Layers,
  PauseCircle,
} from "lucide-react";
import type { BridgeStatus, FileCategory } from "../types/download";
import { formatSpeed } from "../utils/format";
import { ALL_CATEGORIES, CATEGORY_LABELS, CategoryIcon } from "./CategoryIcon";

const MIB = 1024 * 1024;
const QUICK_SPEED_PRESETS = [
  { label: "Unlimited", bps: 0 },
  { label: "1 MB/s", bps: 1 * MIB },
  { label: "5 MB/s", bps: 5 * MIB },
  { label: "10 MB/s", bps: 10 * MIB },
  { label: "25 MB/s", bps: 25 * MIB },
];

export type NavFilter =
  | { kind: "status"; value: "all" | "active" | "paused" | "completed" }
  | { kind: "category"; value: FileCategory };

interface SidebarProps {
  nav: NavFilter;
  onSelectNav: (next: NavFilter) => void;
  totalCount: number;
  activeCount: number;
  pausedCount: number;
  completedCount: number;
  categoryCounts: Record<FileCategory, number>;
  aggregateSpeedBps: number;
  speedHistory: number[];
  speedLimitBps: number;
  onSpeedLimitChange: (bps: number) => void;
  bridgeStatus: BridgeStatus | null;
  onOpenAbout: () => void;
}

function SpeedSparkline({ samples }: { samples: number[] }) {
  const width = 176;
  const height = 28;
  const maxVal = Math.max(1024, ...samples);
  const hasTraffic = samples.some((s) => s > 0);

  if (!hasTraffic || samples.length < 2) {
    return (
      <svg
        className="sparkline-svg"
        viewBox={`0 0 ${width} ${height}`}
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        <line
          x1="0"
          y1={height - 2}
          x2={width}
          y2={height - 2}
          stroke="currentColor"
          strokeOpacity="0.16"
          strokeWidth="1.2"
          strokeDasharray="3 3"
        />
      </svg>
    );
  }

  const step = width / (samples.length - 1);
  const points = samples.map((val, idx) => {
    const x = idx * step;
    const y = height - 3 - (Math.min(val, maxVal) / maxVal) * (height - 6);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });

  const linePath = `M ${points.join(" L ")}`;
  const areaPath = `${linePath} L ${width},${height} L 0,${height} Z`;

  return (
    <svg
      className="sparkline-svg"
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id="spliceSparkGrad" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#38bdf8" stopOpacity="0.42" />
          <stop offset="100%" stopColor="#3b82f6" stopOpacity="0.02" />
        </linearGradient>
      </defs>
      <path d={areaPath} fill="url(#spliceSparkGrad)" />
      <path
        d={linePath}
        fill="none"
        stroke="#38bdf8"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function Sidebar({
  nav,
  onSelectNav,
  totalCount,
  activeCount,
  pausedCount,
  completedCount,
  categoryCounts,
  aggregateSpeedBps,
  speedHistory,
  speedLimitBps,
  onSpeedLimitChange,
  bridgeStatus,
  onOpenAbout,
}: SidebarProps) {
  const [capMenuOpen, setCapMenuOpen] = useState(false);
  const speedWrapRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!capMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (speedWrapRef.current && !speedWrapRef.current.contains(e.target as Node)) {
        setCapMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setCapMenuOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [capMenuOpen]);
  return (
    <aside className="sidebar">
      <button
        type="button"
        className="brand brand-btn"
        onClick={onOpenAbout}
        title="About SpliceDM"
      >
        <img src="/logo.png" alt="SpliceDM" className="brand-logo" />
        <div className="brand-text">
          <span className="brand-name">SpliceDM</span>
          <span className="brand-version">v0.5</span>
        </div>
      </button>

      <nav className="sidebar-scroll" aria-label="Download filters">
        <div className="nav-group">
          <div className="nav-group-title">Transfers</div>

          <button
            type="button"
            className={`nav-item ${nav.kind === "status" && nav.value === "all" ? "nav-item-active" : ""}`}
            onClick={() => onSelectNav({ kind: "status", value: "all" })}
          >
            <Layers size={15} />
            <span className="nav-label">All Downloads</span>
            <span className="nav-count">{totalCount}</span>
          </button>

          <button
            type="button"
            className={`nav-item ${nav.kind === "status" && nav.value === "active" ? "nav-item-active" : ""}`}
            onClick={() => onSelectNav({ kind: "status", value: "active" })}
          >
            <Activity size={15} />
            <span className="nav-label">Active</span>
            {activeCount > 0 && (
              <span className="nav-count nav-count-live">{activeCount}</span>
            )}
          </button>

          <button
            type="button"
            className={`nav-item ${nav.kind === "status" && nav.value === "paused" ? "nav-item-active" : ""}`}
            onClick={() => onSelectNav({ kind: "status", value: "paused" })}
          >
            <PauseCircle size={15} />
            <span className="nav-label">Paused</span>
            {pausedCount > 0 && <span className="nav-count">{pausedCount}</span>}
          </button>

          <button
            type="button"
            className={`nav-item ${nav.kind === "status" && nav.value === "completed" ? "nav-item-active" : ""}`}
            onClick={() => onSelectNav({ kind: "status", value: "completed" })}
          >
            <CheckCircle2 size={15} />
            <span className="nav-label">Completed</span>
            {completedCount > 0 && (
              <span className="nav-count">{completedCount}</span>
            )}
          </button>
        </div>

        <div className="nav-group">
          <div className="nav-group-title">Categories</div>
          {ALL_CATEGORIES.map((cat) => {
            const count = categoryCounts[cat];
            const isSelected = nav.kind === "category" && nav.value === cat;
            return (
              <button
                key={cat}
                type="button"
                className={`nav-item ${isSelected ? "nav-item-active" : ""}`}
                onClick={() => onSelectNav({ kind: "category", value: cat })}
              >
                <span className={`nav-cat-icon cat-color-${cat}`}>
                  <CategoryIcon category={cat} size={15} />
                </span>
                <span className="nav-label">{CATEGORY_LABELS[cat]}</span>
                {count > 0 && <span className="nav-count">{count}</span>}
              </button>
            );
          })}
        </div>
      </nav>

      <div className="sidebar-footer">
        <div className="speed-card-wrap" ref={speedWrapRef}>
          {capMenuOpen && (
            <div className="speed-popover" role="menu" aria-label="Quick speed limit">
              <div className="speed-popover-title">Global Speed Cap</div>
              {QUICK_SPEED_PRESETS.map((preset) => (
                <button
                  key={preset.label}
                  type="button"
                  className={`speed-popover-item ${
                    speedLimitBps === preset.bps ? "speed-popover-active" : ""
                  }`}
                  onClick={() => {
                    onSpeedLimitChange(preset.bps);
                    setCapMenuOpen(false);
                  }}
                >
                  <span>{preset.label}</span>
                  {speedLimitBps === preset.bps && <Check size={12} />}
                </button>
              ))}
            </div>
          )}

          <div className={`speed-card ${aggregateSpeedBps > 0 ? "speed-card-live" : ""}`}>
            <div className="speed-card-header">
              <span className="speed-card-label">Throughput</span>
              <span className="speed-card-value">
                {aggregateSpeedBps > 0 ? formatSpeed(aggregateSpeedBps) : "Idle"}
              </span>
            </div>

            <SpeedSparkline samples={speedHistory} />

            <button
              type="button"
              className={`speed-cap-trigger ${speedLimitBps > 0 ? "speed-cap-trigger-active" : ""}`}
              onClick={() => setCapMenuOpen((v) => !v)}
              title="Click to adjust live global speed limit"
            >
              <Gauge size={11} />
              <span>
                {speedLimitBps > 0 ? `Cap: ${formatSpeed(speedLimitBps)}` : "Unlimited speed"}
              </span>
            </button>
          </div>
        </div>

        <div
          className="bridge-indicator"
          title={
            bridgeStatus?.running
              ? `Native Messaging bridge listening on 127.0.0.1:${bridgeStatus.port}`
              : "Bridge starting..."
          }
        >
          <span
            className={`status-dot ${
              bridgeStatus?.extensionConnected
                ? "dot-green"
                : bridgeStatus?.running
                  ? "dot-blue"
                  : "dot-muted"
            }`}
          />
          <Globe size={13} />
          <span className="bridge-label">
            {bridgeStatus?.extensionConnected
              ? "Chrome Recovery Live"
              : bridgeStatus?.running
                ? "Bridge Ready"
                : "Bridge Offline"}
          </span>
        </div>
      </div>
    </aside>
  );
}
