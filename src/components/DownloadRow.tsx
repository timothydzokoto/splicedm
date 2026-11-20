import {
  ChevronDown,
  ChevronUp,
  FolderOpen,
  Pause,
  Play,
  RefreshCw,
  Trash2,
  X,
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
  onCancel: () => void;
  onReveal: (path: string) => void;
  onDelete: () => void;
}

export function DownloadRow({
  item,
  expanded,
  onToggleExpand,
  onPause,
  onResume,
  onCancel,
  onReveal,
  onDelete,
}: DownloadRowProps) {
  const isActive =
    item.status === "connecting" ||
    item.status === "downloading" ||
    item.status === "recovering" ||
    item.status === "merging";

  const canPause =
    item.kind === "http" &&
    (item.status === "downloading" || item.status === "recovering") &&
    item.supportsRanges;

  const canResume =
    item.kind === "http" &&
    (item.status === "paused" || item.status === "failed") &&
    item.supportsRanges &&
    item.segments.length > 0;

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

  return (
    <article className={`dl-row ${expanded ? "dl-row-expanded" : ""}`}>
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
                progressPercent === null && isActive ? "indeterminate" : ""
              }`}
              style={{
                width:
                  progressPercent !== null
                    ? `${progressPercent}%`
                    : item.status === "completed"
                      ? "100%"
                      : "35%",
              }}
            />
          </div>

          <div className="dl-meta-line">
            <span className="dl-size-text">
              {item.status === "merging"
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

        <div
          className="dl-actions"
          onClick={(e) => e.stopPropagation()}
        >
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
            <button
              type="button"
              className="row-btn"
              onClick={() => onReveal(item.outputPath as string)}
              title="Show in folder"
            >
              <FolderOpen size={14} />
            </button>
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
            <span className="inspector-val inspector-mono" title={item.url}>
              {item.url}
            </span>
          </div>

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
