import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import {
  AlertCircle,
  CheckCircle2,
  Download,
  ExternalLink,
  Film,
  FolderOpen,
  Headphones,
  Loader2,
  Maximize2,
  Pause,
  Pin,
  PinOff,
  Play,
  Subtitles,
  Video,
  X,
  Zap,
} from "lucide-react";
import { CategoryIcon } from "./CategoryIcon";
import type {
  DownloadItemState,
  MediaFormat,
  MiniWindowAction,
  MiniWindowSnapshot,
} from "../types/download";
import {
  formatBytes,
  formatDurationSecs,
  formatEta,
  formatSpeed,
} from "../utils/format";
import "../App.css";

const COMPLETED_AUTO_DISMISS_MS = 4000;
const AUTO_HIDE_DELAY_MS = 280;

const INITIAL_SNAPSHOT: MiniWindowSnapshot = {
  theme: "dark",
  activeItems: [],
  pausedItems: [],
  recentCompleted: [],
  inspecting: false,
  inspectingUrl: null,
  mediaInfo: null,
  selectedFormatId: "",
  embedSubtitles: false,
  aggregateSpeedBps: 0,
  autoCloseMini: true,
  formError: null,
};

function sendAction(action: MiniWindowAction) {
  void emitTo("main", "mini-action", action).catch(() => {});
}

function formatStreamLabel(kind: string): string {
  switch (kind) {
    case "youTube":
      return "YouTube";
    case "hls":
      return "HLS";
    case "dash":
      return "DASH";
    default:
      return "Video";
  }
}

export function MiniWindow() {
  const [snapshot, setSnapshot] = useState<MiniWindowSnapshot>(() => {
    let savedTheme: "dark" | "light" = "dark";
    try {
      if (localStorage.getItem("splicedm.theme") === "light") {
        savedTheme = "light";
      }
    } catch {
      // Ignore storage errors.
    }
    return { ...INITIAL_SNAPSHOT, theme: savedTheme };
  });
  const [pinned, setPinned] = useState(true);
  const [isHovered, setIsHovered] = useState(false);
  const [mediaTab, setMediaTab] = useState<"video" | "audio">("video");
  const [completedProgress, setCompletedProgress] = useState<Record<string, number>>({});

  const shellRef = useRef<HTMLDivElement | null>(null);
  const lastHeightRef = useRef<number>(0);
  const hasSeenWorkRef = useRef<boolean>(false);
  const isHoveredRef = useRef<boolean>(false);
  const completedElapsedRef = useRef<Map<string, number>>(new Map());
  const dismissedIdsRef = useRef<Set<string>>(new Set());

  isHoveredRef.current = isHovered;

  useEffect(() => {
    document.documentElement.dataset.theme = snapshot.theme;
    document.body.classList.add("mini-body-root");
    return () => {
      document.body.classList.remove("mini-body-root");
    };
  }, [snapshot.theme]);

  // Listen for state snapshots from the hidden/main SpliceDM window.
  useEffect(() => {
    const unlistenPromise = listen<MiniWindowSnapshot>("mini-state", (event) => {
      const next = event.payload;
      setSnapshot(next);
      if (
        next.activeItems.length > 0 ||
        next.pausedItems.length > 0 ||
        next.recentCompleted.length > 0 ||
        next.inspecting ||
        next.mediaInfo !== null
      ) {
        hasSeenWorkRef.current = true;
      }
    });

    const requestSync = () => sendAction({ type: "requestSync" });
    requestSync();

    const onFocus = () => requestSync();
    const onVisibility = () => {
      if (document.visibilityState === "visible") requestSync();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
      void unlistenPromise.then((u) => u());
    };
  }, []);

  // Reset video/audio tab whenever a new media stream is inspected.
  useEffect(() => {
    if (!snapshot.mediaInfo) return;
    const hasVideo = snapshot.mediaInfo.formats.some((f) => f.hasVideo);
    setMediaTab(hasVideo ? "video" : "audio");
  }, [snapshot.mediaInfo?.url]);

  // Measure rendered content height and keep the floating window tightly sized.
  useEffect(() => {
    const el = shellRef.current;
    if (!el) return;

    const pushHeight = () => {
      const measured = Math.ceil(el.scrollHeight);
      if (measured > 0 && Math.abs(measured - lastHeightRef.current) >= 2) {
        lastHeightRef.current = measured;
        void invoke("resize_mini_window", { height: measured }).catch(() => {});
      }
    };

    pushHeight();
    const ro = new ResizeObserver(pushHeight);
    ro.observe(el);
    return () => ro.disconnect();
  }, [snapshot, mediaTab]);

  // Auto-dismiss completed cards after 4 seconds (pauses while hovered).
  useEffect(() => {
    const activeDoneIds = new Set(snapshot.recentCompleted.map((item) => item.id));
    for (const id of Array.from(completedElapsedRef.current.keys())) {
      if (!activeDoneIds.has(id)) {
        completedElapsedRef.current.delete(id);
        dismissedIdsRef.current.delete(id);
      }
    }

    if (snapshot.recentCompleted.length === 0) {
      setCompletedProgress({});
      return;
    }

    const tickMs = 150;
    const timer = window.setInterval(() => {
      if (isHoveredRef.current) return;

      const nextProgress: Record<string, number> = {};
      for (const item of snapshot.recentCompleted) {
        const prev = completedElapsedRef.current.get(item.id) ?? 0;
        const next = prev + tickMs;
        completedElapsedRef.current.set(item.id, next);
        nextProgress[item.id] = Math.min(100, (next / COMPLETED_AUTO_DISMISS_MS) * 100);

        if (next >= COMPLETED_AUTO_DISMISS_MS && !dismissedIdsRef.current.has(item.id)) {
          dismissedIdsRef.current.add(item.id);
          sendAction({ type: "dismissRecent", downloadId: item.id });
        }
      }
      setCompletedProgress(nextProgress);
    }, tickMs);

    return () => window.clearInterval(timer);
  }, [snapshot.recentCompleted]);

  // Auto-hide the floating mini-window once the last active transfer & completion banner clear.
  useEffect(() => {
    const isEmpty =
      snapshot.activeItems.length === 0 &&
      snapshot.pausedItems.length === 0 &&
      snapshot.recentCompleted.length === 0 &&
      !snapshot.inspecting &&
      snapshot.mediaInfo === null &&
      !snapshot.formError;

    if (!isEmpty || !snapshot.autoCloseMini || !hasSeenWorkRef.current || isHovered) {
      return;
    }

    const timer = window.setTimeout(() => {
      if (isHoveredRef.current) return;
      hasSeenWorkRef.current = false;
      void invoke("hide_mini_window").catch(() => {});
    }, AUTO_HIDE_DELAY_MS);

    return () => window.clearTimeout(timer);
  }, [snapshot, isHovered]);

  const { videoFormats, audioFormats, visibleFormats, chosenFormat } = useMemo(() => {
    const formats = snapshot.mediaInfo?.formats ?? [];
    const video = formats.filter((f) => f.hasVideo);
    const audio = formats.filter((f) => !f.hasVideo && f.hasAudio);
    const list: MediaFormat[] =
      mediaTab === "audio" && audio.length > 0
        ? audio
        : video.length > 0
          ? video
          : formats;
    const chosen = formats.find((f) => f.formatId === snapshot.selectedFormatId) ?? list[0] ?? null;
    return {
      videoFormats: video,
      audioFormats: audio,
      visibleFormats: list.slice(0, 8),
      chosenFormat: chosen,
    };
  }, [snapshot.mediaInfo, snapshot.selectedFormatId, mediaTab]);

  async function handleTogglePin() {
    const next = !pinned;
    setPinned(next);
    await invoke("set_mini_always_on_top", { pinned: next }).catch(() => {});
  }

  function handleCloseMini() {
    hasSeenWorkRef.current = false;
    void invoke("hide_mini_window").catch(() => {});
  }

  function handleOpenMain() {
    hasSeenWorkRef.current = false;
    void invoke("open_main_from_mini").catch(() => {});
  }

  function renderActiveCard(item: DownloadItemState) {
    const pct =
      item.totalBytes && item.totalBytes > 0
        ? Math.min(100, (item.bytesDownloaded / item.totalBytes) * 100)
        : null;
    const isIndeterminate =
      item.status === "connecting" ||
      item.status === "merging" ||
      item.status === "recovering" ||
      (item.status === "downloading" && pct === null);
    const eta =
      item.status === "downloading"
        ? formatEta(item.bytesDownloaded, item.totalBytes, item.speedBps)
        : null;
    const canPause =
      item.kind === "http" &&
      item.supportsRanges &&
      (item.status === "downloading" || item.status === "recovering");

    let leftMeta = "";
    if (item.status === "queued") {
      leftMeta = "Queued · waiting for slot";
    } else if (item.status === "connecting") {
      leftMeta = item.stageLabel || "Connecting...";
    } else if (item.status === "recovering") {
      leftMeta = item.stageLabel || "Refreshing browser token...";
    } else if (item.status === "merging") {
      leftMeta = "Merging audio & video (ffmpeg)...";
    } else if (item.totalBytes) {
      leftMeta = `${formatBytes(item.bytesDownloaded)} / ${formatBytes(item.totalBytes)}${
        pct !== null ? ` · ${pct.toFixed(0)}%` : ""
      }`;
    } else {
      leftMeta =
        item.bytesDownloaded > 0
          ? `${formatBytes(item.bytesDownloaded)} downloaded`
          : item.stageLabel || "Starting transfer...";
    }

    const rightMeta =
      item.status === "downloading" && item.speedBps > 0
        ? `${formatSpeed(item.speedBps)}${eta ? ` · ${eta}` : ""}`
        : item.stageLabel && item.status === "downloading"
          ? item.stageLabel
          : "";

    return (
      <article key={item.id} className="mini-card">
        <div className="mini-card-top">
          <div className="mini-card-title-wrap">
            <span className={`mini-cat-badge cat-${item.category}`}>
              <CategoryIcon category={item.category} size={13} />
            </span>
            <span className="mini-card-name" title={item.fileName}>
              {item.fileName}
            </span>
          </div>

          <div className="mini-card-actions">
            {item.status === "queued" && (
              <button
                type="button"
                className="mini-act-btn mini-act-accent"
                title="Force start immediately"
                onClick={() =>
                  void invoke("force_start_download", { downloadId: item.id }).catch(() => {})
                }
              >
                <Zap size={12} />
              </button>
            )}
            {canPause && (
              <button
                type="button"
                className="mini-act-btn"
                title="Pause transfer"
                onClick={() => sendAction({ type: "pauseFromMini", downloadId: item.id })}
              >
                <Pause size={12} />
              </button>
            )}
            <button
              type="button"
              className="mini-act-btn mini-act-danger"
              title="Cancel transfer"
              onClick={() =>
                void invoke("cancel_download", { downloadId: item.id }).catch(() => {})
              }
            >
              <X size={12} />
            </button>
          </div>
        </div>

        <div className="mini-progress-track">
          <div
            className={`mini-progress-fill ${
              isIndeterminate ? "mini-progress-indeterminate" : ""
            } ${item.status === "merging" ? "mini-progress-purple" : ""}`}
            style={
              isIndeterminate
                ? undefined
                : { width: `${Math.max(pct ?? 0, item.status === "queued" ? 0 : 2)}%` }
            }
          />
        </div>

        {item.segments.length > 1 && (
          <div className="mini-segments" aria-label={`${item.segments.length} parallel segments`}>
            {item.segments.map((seg) => {
              const span = Math.max(1, seg.endByte - seg.startByte + 1);
              const segPct = seg.completed
                ? 100
                : Math.min(100, (seg.downloadedBytes / span) * 100);
              return (
                <div key={seg.segmentIndex} className="mini-seg-cell">
                  <div
                    className={`mini-seg-fill ${seg.completed ? "mini-seg-done" : ""}`}
                    style={{ width: `${segPct}%` }}
                  />
                </div>
              );
            })}
          </div>
        )}

        <div className="mini-card-meta">
          <span className="mini-meta-left">{leftMeta}</span>
          {rightMeta && <span className="mini-meta-right">{rightMeta}</span>}
        </div>
      </article>
    );
  }

  const totalCount = snapshot.activeItems.length;
  const hasAnything =
    snapshot.activeItems.length > 0 ||
    snapshot.pausedItems.length > 0 ||
    snapshot.recentCompleted.length > 0 ||
    snapshot.inspecting ||
    snapshot.mediaInfo !== null ||
    Boolean(snapshot.formError);

  return (
    <div
      ref={shellRef}
      className="mini-shell"
      onMouseEnter={() => setIsHovered(true)}
      onMouseLeave={() => setIsHovered(false)}
    >
      <header className="mini-header" data-tauri-drag-region>
        <div className="mini-header-left" data-tauri-drag-region>
          <img src="/logo.png" alt="SpliceDM" className="mini-logo" data-tauri-drag-region />
          <span className="mini-brand" data-tauri-drag-region>
            SpliceDM
          </span>
          {snapshot.aggregateSpeedBps > 0 ? (
            <span className="mini-speed-pill" data-tauri-drag-region>
              {formatSpeed(snapshot.aggregateSpeedBps)}
            </span>
          ) : snapshot.inspecting ? (
            <span className="mini-status-pill" data-tauri-drag-region>
              Inspecting...
            </span>
          ) : totalCount > 0 ? (
            <span className="mini-status-pill" data-tauri-drag-region>
              {totalCount} active
            </span>
          ) : null}
        </div>

        <div className="mini-header-actions">
          <button
            type="button"
            className={`mini-hdr-btn ${pinned ? "mini-hdr-btn-active" : ""}`}
            onClick={() => void handleTogglePin()}
            title={pinned ? "Pinned on top (click to unpin)" : "Pin window on top"}
            aria-label="Toggle always on top"
          >
            {pinned ? <Pin size={13} /> : <PinOff size={13} />}
          </button>
          <button
            type="button"
            className="mini-hdr-btn"
            onClick={handleOpenMain}
            title="Open full SpliceDM library"
            aria-label="Open full library"
          >
            <Maximize2 size={13} />
          </button>
          <button
            type="button"
            className="mini-hdr-btn mini-hdr-btn-close"
            onClick={handleCloseMini}
            title="Hide to system tray"
            aria-label="Hide window"
          >
            <X size={14} />
          </button>
        </div>
      </header>

      <div className="mini-body">
        {snapshot.formError && (
          <div className="mini-error-card" role="alert">
            <AlertCircle size={14} className="mini-error-icon" />
            <span className="mini-error-text">{snapshot.formError}</span>
            <button
              type="button"
              className="mini-act-btn"
              onClick={() => sendAction({ type: "clearFormError" })}
              title="Dismiss error"
            >
              <X size={12} />
            </button>
          </div>
        )}

        {snapshot.inspecting && (
          <div className="mini-inspect-card">
            <Loader2 size={16} className="spin mini-inspect-spinner" />
            <div className="mini-inspect-text">
              <div className="mini-inspect-title">Inspecting media stream...</div>
              {snapshot.inspectingUrl && (
                <div className="mini-inspect-url" title={snapshot.inspectingUrl}>
                  {snapshot.inspectingUrl}
                </div>
              )}
            </div>
          </div>
        )}

        {snapshot.mediaInfo && (
          <div className="mini-format-box">
            <div className="mini-media-hero">
              <div className="mini-thumb-wrap">
                {snapshot.mediaInfo.thumbnail ? (
                  <img
                    src={snapshot.mediaInfo.thumbnail}
                    alt=""
                    className="mini-thumb"
                    referrerPolicy="no-referrer"
                  />
                ) : (
                  <div className="mini-thumb-fallback">
                    <Film size={16} />
                  </div>
                )}
                {formatDurationSecs(snapshot.mediaInfo.durationSecs) && (
                  <span className="mini-thumb-dur">
                    {formatDurationSecs(snapshot.mediaInfo.durationSecs)}
                  </span>
                )}
              </div>

              <div className="mini-media-info">
                <div className="mini-media-title" title={snapshot.mediaInfo.title}>
                  {snapshot.mediaInfo.title}
                </div>
                <div className="mini-media-sub">
                  <span className="mini-stream-badge">
                    {formatStreamLabel(snapshot.mediaInfo.streamKind)}
                  </span>
                  {snapshot.mediaInfo.uploader && (
                    <span className="mini-uploader">{snapshot.mediaInfo.uploader}</span>
                  )}
                </div>
              </div>
            </div>

            {videoFormats.length > 0 && audioFormats.length > 0 && (
              <div className="mini-tab-row">
                <button
                  type="button"
                  className={`mini-tab-btn ${mediaTab === "video" ? "mini-tab-active" : ""}`}
                  onClick={() => {
                    setMediaTab("video");
                    if (videoFormats[0]) {
                      sendAction({ type: "selectFormat", formatId: videoFormats[0].formatId });
                    }
                  }}
                >
                  <Video size={12} /> Video ({videoFormats.length})
                </button>
                <button
                  type="button"
                  className={`mini-tab-btn ${mediaTab === "audio" ? "mini-tab-active" : ""}`}
                  onClick={() => {
                    setMediaTab("audio");
                    if (audioFormats[0]) {
                      sendAction({ type: "selectFormat", formatId: audioFormats[0].formatId });
                    }
                  }}
                >
                  <Headphones size={12} /> Audio ({audioFormats.length})
                </button>
              </div>
            )}

            <div className="mini-format-grid">
              {visibleFormats.map((fmt) => {
                const selected = fmt.formatId === (chosenFormat?.formatId ?? snapshot.selectedFormatId);
                return (
                  <button
                    key={fmt.formatId}
                    type="button"
                    className={`mini-fmt-chip ${selected ? "mini-fmt-selected" : ""}`}
                    onClick={() => sendAction({ type: "selectFormat", formatId: fmt.formatId })}
                  >
                    <span className="mini-fmt-res">
                      {fmt.hasVideo ? fmt.resolution : fmt.tbrKbps ? `${fmt.tbrKbps} kbps` : "Audio"}
                    </span>
                    <span className="mini-fmt-meta">
                      {fmt.ext.toUpperCase()}
                      {fmt.filesizeApprox ? ` · ${formatBytes(fmt.filesizeApprox)}` : ""}
                    </span>
                  </button>
                );
              })}
            </div>

            <div className="mini-format-footer">
              {chosenFormat?.hasVideo ? (
                <label className="mini-sub-toggle">
                  <input
                    type="checkbox"
                    checked={snapshot.embedSubtitles}
                    onChange={(e) =>
                      sendAction({ type: "toggleEmbedSubtitles", checked: e.target.checked })
                    }
                  />
                  <Subtitles size={12} />
                  <span>Subtitles (EN)</span>
                </label>
              ) : (
                <span />
              )}

              <div className="mini-format-btns">
                <button
                  type="button"
                  className="mini-btn-ghost"
                  onClick={() => sendAction({ type: "cancelMediaFormat" })}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="mini-btn-primary"
                  onClick={() => sendAction({ type: "confirmMediaFormat" })}
                >
                  <Download size={12} />
                  <span>Download</span>
                </button>
              </div>
            </div>
          </div>
        )}

        {snapshot.activeItems.map(renderActiveCard)}

        {snapshot.pausedItems.map((item) => {
          const pct =
            item.totalBytes && item.totalBytes > 0
              ? Math.min(100, (item.bytesDownloaded / item.totalBytes) * 100)
              : null;
          return (
            <article key={item.id} className="mini-card mini-card-paused">
              <div className="mini-card-top">
                <div className="mini-card-title-wrap">
                  <span className={`mini-cat-badge cat-${item.category}`}>
                    <CategoryIcon category={item.category} size={13} />
                  </span>
                  <span className="mini-card-name" title={item.fileName}>
                    {item.fileName}
                  </span>
                </div>
                <div className="mini-card-actions">
                  <button
                    type="button"
                    className="mini-act-btn mini-act-accent"
                    title="Resume download"
                    onClick={() => sendAction({ type: "resumeFromMini", downloadId: item.id })}
                  >
                    <Play size={12} />
                  </button>
                  <button
                    type="button"
                    className="mini-act-btn"
                    title="Dismiss from mini window (stays in library)"
                    onClick={() => sendAction({ type: "dismissPaused", downloadId: item.id })}
                  >
                    <X size={12} />
                  </button>
                </div>
              </div>
              <div className="mini-card-meta">
                <span className="mini-meta-left">
                  Paused{pct !== null ? ` · ${pct.toFixed(0)}%` : ""} ·{" "}
                  {formatBytes(item.bytesDownloaded)}
                </span>
                <span className="mini-meta-right">Saved in library</span>
              </div>
            </article>
          );
        })}

        {snapshot.recentCompleted.map((item) => {
          const elapsedPct = completedProgress[item.id] ?? 0;
          return (
            <article key={item.id} className="mini-card mini-card-done">
              <div className="mini-card-top">
                <div className="mini-card-title-wrap">
                  <CheckCircle2 size={15} className="mini-done-icon" />
                  <div className="mini-done-text">
                    <span className="mini-card-name" title={item.fileName}>
                      {item.fileName}
                    </span>
                    <span className="mini-done-sub">
                      Completed · {formatBytes(item.bytesDownloaded)}
                    </span>
                  </div>
                </div>

                <div className="mini-card-actions">
                  {item.outputPath && (
                    <>
                      <button
                        type="button"
                        className="mini-done-pill-btn"
                        onClick={() =>
                          void invoke("open_file", { path: item.outputPath }).catch(() => {})
                        }
                        title="Open file"
                      >
                        <ExternalLink size={11} />
                        <span>Open</span>
                      </button>
                      <button
                        type="button"
                        className="mini-act-btn"
                        onClick={() =>
                          void invoke("reveal_in_folder", { path: item.outputPath }).catch(() => {})
                        }
                        title="Show in folder"
                      >
                        <FolderOpen size={12} />
                      </button>
                    </>
                  )}
                  <button
                    type="button"
                    className="mini-act-btn"
                    onClick={() => sendAction({ type: "dismissRecent", downloadId: item.id })}
                    title="Dismiss"
                  >
                    <X size={12} />
                  </button>
                </div>
              </div>
              <div className="mini-done-timer-track">
                <div
                  className="mini-done-timer-fill"
                  style={{ width: `${Math.max(0, 100 - elapsedPct)}%` }}
                />
              </div>
            </article>
          );
        })}

        {!hasAnything && (
          <div className="mini-empty-card">
            <span className="mini-empty-text">No active transfers right now</span>
            <button type="button" className="mini-btn-ghost" onClick={handleOpenMain}>
              Open Library
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
