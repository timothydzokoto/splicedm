import { useState, type MouseEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  ChevronDown,
  ChevronUp,
  Clock,
  Copy,
  ExternalLink,
  FolderOpen,
  Loader2,
  Pause,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import type { DownloadItemState, SegmentRecord } from "../types/download";
import { formatBytes, formatDuration, formatEta, formatSpeed } from "../utils/format";
import { CATEGORY_LABELS, CategoryIcon } from "./CategoryIcon";

function segmentPercent(seg: SegmentRecord): number {
  const total = seg.endByte - seg.startByte + 1;
  if (total <= 0) return seg.completed ? 100 : 0;
  return Math.min(100, (seg.downloadedBytes / total) * 100);
}

interface DownloadRowProps {
  item: DownloadItemState;
  expanded: boolean;
  onToggleExpand: () => void;
  onPause: () => void;
  onResume: () => void;
  onForceStart: () => void;
  onCancel: () => void;
  onOpenFile: (path: string) => void;
  onReveal: (path: string) => void;
  onEditUrl: () => void;
  onDelete: () => void;
  onContextMenu: (e: MouseEvent<HTMLElement>) => void;
}

export function DownloadRow({
  item,
  expanded,
  onToggleExpand,
  onPause,
  onResume,
  onForceStart,
  onCancel,
  onOpenFile,
  onReveal,
  onEditUrl,
  onDelete,
  onContextMenu,
}: DownloadRowProps) {
  const [sha256, setSha256] = useState<string | null>(null);
  const [hashing, setHashing] = useState(false);
  const [hashError, setHashError] = useState<string | null>(null);
  const [expectedHash, setExpectedHash] = useState("");
  const [copied, setCopied] = useState(false);

  const isActive =
    item.status === "queued" ||
    item.status === "connecting" ||
    item.status === "downloading" ||
    item.status === "recovering" ||
    item.status === "merging";

  const canPause =
    (item.status === "downloading" || item.status === "recovering") &&
    (item.kind === "media" || item.supportsRanges);

  const canResume =
    (item.status === "paused" || item.status === "failed") &&
    ((item.kind === "http" && item.supportsRanges && item.segments.length > 0) ||
      (item.kind === "media" && item.supportsRanges));

  const progressPercent =
    item.status === "merging"
      ? null
      : item.totalBytes && item.totalBytes > 0
        ? Math.min(100, (item.bytesDownloaded / item.totalBytes) * 100)
        : null;

  const eta =
    item.status === "downloading"
      ? formatEta(item.bytesDownloaded, item.totalBytes, item.speedBps)
      : null;

  async function handleComputeHash() {
    if (!item.outputPath || hashing) return;
    setHashing(true);
    setHashError(null);
    try {
      const digest = await invoke<string>("compute_file_sha256", {
        path: item.outputPath,
      });
      setSha256(digest);
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to compute SHA-256";
      setHashError(msg);
    } finally {
      setHashing(false);
    }
  }

  async function handleCopyHash() {
    if (!sha256) return;
    try {
      await navigator.clipboard.writeText(sha256);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard denied.
    }
  }

  const normalizedExpected = expectedHash.trim().toLowerCase();
  const hashVerdict =
    sha256 && normalizedExpected
      ? sha256 === normalizedExpected
        ? "match"
        : "mismatch"
      : null;

  return (
    <article
      className={`dl-row ${expanded ? "dl-row-expanded" : ""} ${
        item.status === "downloading" ? "dl-row-active" : ""
      }`}
      onContextMenu={onContextMenu}
    >
      <div className="dl-row-main" onClick={onToggleExpand}>
        <div className={`dl-icon-tile tile-${item.category}`}>
          <CategoryIcon category={item.category} size={18} />
        </div>

        <div className="dl-body">
          <div className="dl-top-line">
            <span className="dl-filename" title={item.fileName}>
              {item.fileName}
            </span>
            <div className="dl-tags">
              <span className="dl-mode-chip">
                {item.status === "recovering" && item.stageLabel
                  ? item.stageLabel
                  : item.kind === "media"
                    ? item.stageLabel ?? "yt-dlp"
                    : item.supportsRanges
                      ? `${item.segmentCount}x`
                      : "1x"}
              </span>
              <span className={`status-pill status-${item.status}`}>
                {item.status === "queued" && <Clock size={10} />}
                {item.status === "recovering" && <RefreshCw size={10} className="spin" />}
                {item.status}
              </span>
            </div>
          </div>

          <div
            className="dl-progress-track"
            role="progressbar"
            aria-valuenow={progressPercent ?? undefined}
            aria-valuemin={0}
            aria-valuemax={100}
          >
            <div
              className={`dl-progress-fill fill-${item.status} ${
                progressPercent === null && isActive && item.status !== "queued"
                  ? "indeterminate"
                  : ""
              }`}
              style={{
                width:
                  progressPercent !== null
                    ? `${progressPercent}%`
                    : item.status === "completed"
                      ? "100%"
                      : item.status === "queued"
                        ? "0%"
                        : "35%",
              }}
            />
          </div>

          <div className="dl-meta-line">
            <span className="dl-size-text">
              {item.status === "queued"
                ? "Waiting in queue for an available download slot..."
                : item.status === "merging"
                  ? "Merging streams losslessly with ffmpeg..."
                  : item.status === "recovering"
                    ? "Refreshing expired CDN token via Chrome..."
                    : `${formatBytes(item.bytesDownloaded)}${
                        item.totalBytes !== null
                          ? ` / ${formatBytes(item.totalBytes)}${
                              progressPercent !== null
                                ? ` (${progressPercent.toFixed(1)}%)`
                                : ""
                            }`
                          : ""
                      }`}
            </span>

            <span className="dl-speed-text">
              {item.status === "downloading" ? (
                <>
                  <strong>{formatSpeed(item.speedBps)}</strong>
                  {eta && <span className="dl-eta"> · {eta}</span>}
                </>
              ) : item.elapsedMs !== null ? (
                `Finished in ${formatDuration(item.elapsedMs)}`
              ) : (
                CATEGORY_LABELS[item.category]
              )}
            </span>
          </div>
        </div>

        <div className="dl-actions" onClick={(e) => e.stopPropagation()}>
          {item.status === "queued" && (
            <button
              type="button"
              className="row-btn row-btn-primary"
              onClick={onForceStart}
              title="Force start now (bypass queue limit)"
            >
              <Zap size={14} />
            </button>
          )}
          {canPause && (
            <button
              type="button"
              className="row-btn"
              onClick={onPause}
              title="Pause download"
            >
              <Pause size={14} />
            </button>
          )}
          {canResume && (
            <button
              type="button"
              className="row-btn row-btn-primary"
              onClick={onResume}
              title="Resume download"
            >
              <Play size={14} />
            </button>
          )}
          {!isActive && item.status === "completed" && item.outputPath && (
            <>
              <button
                type="button"
                className="row-btn"
                onClick={() => onOpenFile(item.outputPath as string)}
                title="Open file"
              >
                <ExternalLink size={14} />
              </button>
              <button
                type="button"
                className="row-btn"
                onClick={() => onReveal(item.outputPath as string)}
                title="Show in folder"
              >
                <FolderOpen size={14} />
              </button>
            </>
          )}
          {isActive ? (
            <button
              type="button"
              className="row-btn row-btn-danger"
              onClick={onCancel}
              title="Cancel download"
            >
              <X size={14} />
            </button>
          ) : (
            <button
              type="button"
              className="row-btn"
              onClick={onDelete}
              title="Remove from list"
            >
              <Trash2 size={14} />
            </button>
          )}
          <button
            type="button"
            className="row-btn row-btn-chevron"
            onClick={onToggleExpand}
            title={expanded ? "Hide details" : "Inspect segments & details"}
          >
            {expanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
          </button>
        </div>
      </div>

      {item.errorMessage && item.status === "failed" && !expanded && (
        <div className="dl-inline-error" role="alert">
          {item.errorMessage}
        </div>
      )}

      {expanded && (
        <div className="dl-inspector">
          {item.kind === "http" && item.segments.length > 1 && (
            <div className="inspector-block">
              <div className="inspector-label">
                Parallel Segments ({item.segments.length})
              </div>
              <div className="segment-grid" aria-label="Per-segment progress">
                {item.segments.map((seg) => {
                  const pct = segmentPercent(seg);
                  return (
                    <div
                      key={seg.segmentIndex}
                      className="segment-cell"
                      title={`Segment #${seg.segmentIndex + 1}: ${formatBytes(seg.downloadedBytes)} / ${formatBytes(seg.endByte - seg.startByte + 1)} (${pct.toFixed(1)}%)`}
                    >
                      <div
                        className={`segment-fill ${seg.completed ? "segment-done" : ""}`}
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div className="inspector-kv">
            <span className="inspector-key">Category</span>
            <span className="inspector-val">{CATEGORY_LABELS[item.category]}</span>

            {item.outputPath && (
              <>
                <span className="inspector-key">Location</span>
                <span className="inspector-val inspector-mono" title={item.outputPath}>
                  {item.outputPath}
                </span>
              </>
            )}

            <span className="inspector-key">Source</span>
            <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <span className="inspector-val inspector-mono" title={item.url} style={{ flex: 1 }}>
                {item.url}
              </span>
              {canResume && (
                <button
                  type="button"
                  className="btn-subtle"
                  onClick={onEditUrl}
                  title="Replace an expired URL while keeping partial progress"
                >
                  <RefreshCw size={11} />
                  Update Link
                </button>
              )}
            </div>
          </div>

          {item.status === "completed" && item.outputPath && (
            <div className="checksum-box">
              <div className="checksum-top">
                <span className="inspector-label">SHA-256 Checksum</span>
                <div className="checksum-actions">
                  {sha256 && (
                    <button
                      type="button"
                      className="btn-subtle"
                      onClick={() => void handleCopyHash()}
                    >
                      {copied ? <Check size={12} /> : <Copy size={12} />}
                      {copied ? "Copied" : "Copy"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn-subtle"
                    onClick={() => void handleComputeHash()}
                    disabled={hashing}
                  >
                    {hashing ? <Loader2 size={12} className="spin" /> : <ShieldCheck size={12} />}
                    {hashing ? "Hashing..." : sha256 ? "Recompute" : "Verify SHA-256"}
                  </button>
                </div>
              </div>

              {sha256 && (
                <>
                  <code className="checksum-digest">{sha256}</code>
                  <div className="checksum-compare">
                    <input
                      type="text"
                      className="checksum-input"
                      placeholder="Paste expected SHA-256 hash to compare..."
                      value={expectedHash}
                      onChange={(e) => setExpectedHash(e.target.value)}
                    />
                    {hashVerdict === "match" && (
                      <span className="verdict-pill verdict-match">
                        <ShieldCheck size={12} /> Match
                      </span>
                    )}
                    {hashVerdict === "mismatch" && (
                      <span className="verdict-pill verdict-mismatch">
                        <ShieldAlert size={12} /> Mismatch
                      </span>
                    )}
                  </div>
                </>
              )}

              {hashError && <div className="dl-inline-error">{hashError}</div>}
            </div>
          )}

          {item.errorMessage && item.status === "failed" && (
            <div className="dl-inline-error" role="alert">
              {item.errorMessage}
            </div>
          )}
        </div>
      )}
    </article>
  );
}
