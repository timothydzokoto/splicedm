import {
  Activity,
  ArrowDownToLine,
  CheckCircle2,
  Gauge,
  Globe,
  Layers,
  PauseCircle,
} from "lucide-react";
import type { BridgeStatus, FileCategory } from "../types/download";
import { formatSpeed } from "../utils/format";
import { ALL_CATEGORIES, CATEGORY_LABELS, CategoryIcon } from "./CategoryIcon";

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
  speedLimitBps: number;
  bridgeStatus: BridgeStatus | null;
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
  speedLimitBps,
  bridgeStatus,
}: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-mark">
          <ArrowDownToLine size={17} strokeWidth={2.5} />
        </div>
        <div className="brand-text">
          <span className="brand-name">SpliceDM</span>
          <span className="brand-version">v0.4</span>
        </div>
      </div>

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
        <div className="speed-card">
          <div className="speed-card-top">
            <span className="speed-card-label">Total Speed</span>
            {speedLimitBps > 0 && (
              <span className="speed-cap-badge" title="Active global speed limit">
                <Gauge size={10} />
                {formatSpeed(speedLimitBps)}
              </span>
            )}
          </div>
          <span className="speed-card-value">
            {aggregateSpeedBps > 0 ? formatSpeed(aggregateSpeedBps) : "Idle"}
          </span>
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
