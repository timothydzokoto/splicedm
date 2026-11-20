import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  BridgeStatus,
  BrowserHandoffEvent,
  DownloadErrorPayload,
  DownloadEvent,
  DownloadItemState,
  DownloadRecord,
  DownloadResult,
  MediaDownloadEvent,
  MediaDownloadResult,
  MediaFormat,
  MediaInfo,
  RequestHeaders,
  SegmentRecord,
  StreamKind,
} from "./types/download";
import { formatBytes, formatDuration, formatSpeed } from "./utils/format";
import "./App.css";

const SEGMENT_OPTIONS = [1, 4, 8, 16] as const;

function extractErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err) {
    const payload = err as Partial<DownloadErrorPayload>;
    if (typeof payload.message === "string") {
      return payload.code ? `[${payload.code}] ${payload.message}` : payload.message;
    }
  }
  return "Unexpected download error";
}

function recordToUiItem(rec: DownloadRecord): DownloadItemState {
  return {
    id: rec.id,
    kind: "http",
    url: rec.url,
    fileName: rec.fileName,
    outputPath: rec.outputPath,
    totalBytes: rec.totalBytes,
    bytesDownloaded: rec.bytesDownloaded,
    speedBps: 0,
    elapsedMs: null,
    supportsRanges: rec.supportsRanges,
    segmentCount: rec.segmentCount,
    segments: rec.segments,
    stageLabel: null,
    status: rec.status,
    errorMessage: rec.errorMessage,
  };
}

function segmentPercent(seg: SegmentRecord): number {
  const total = seg.endByte - seg.startByte + 1;
  if (total <= 0) return seg.completed ? 100 : 0;
  return Math.min(100, (seg.downloadedBytes / total) * 100);
}

function streamKindLabel(kind: StreamKind): string {
  switch (kind) {
    case "youTube":
      return "YouTube";
    case "hls":
      return "HLS (.m3u8)";
    case "dash":
      return "DASH (.mpd)";
    case "videoSite":
      return "Streaming Video";
  }
}

function formatDurationSecs(secs: number | null): string | null {
  if (secs === null || !Number.isFinite(secs) || secs <= 0) return null;
  const total = Math.round(secs);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${m}:${String(s).padStart(2, "0")}`;
}

function describeMediaFormat(fmt: MediaFormat): string {
  const parts: string[] = [fmt.resolution];
  if (fmt.fps && fmt.fps >= 24) {
    parts.push(`${Math.round(fmt.fps)}fps`);
  }
  parts.push(fmt.ext.toUpperCase());
  if (fmt.needsAudioMerge) {
    parts.push("video + ffmpeg audio merge");
  } else if (fmt.hasVideo && fmt.hasAudio) {
    parts.push("video+audio");
  } else if (fmt.hasAudio) {
    parts.push("audio");
  }
  if (fmt.filesizeApprox) {
    parts.push(`~${formatBytes(fmt.filesizeApprox)}`);
  } else if (fmt.tbrKbps) {
    parts.push(`${Math.round(fmt.tbrKbps)} kbps`);
  }
  return `${parts.join(" · ")} [${fmt.formatId}]`;
}

export default function App() {
  const [url, setUrl] = useState("");
  const [outputDir, setOutputDir] = useState("");
  const [segmentCount, setSegmentCount] = useState<number>(8);
  const [downloads, setDownloads] = useState<DownloadItemState[]>([]);
  const [formError, setFormError] = useState<string | null>(null);
  const [bridgeStatus, setBridgeStatus] = useState<BridgeStatus | null>(null);

  const [detectedStream, setDetectedStream] = useState<StreamKind | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [mediaInfo, setMediaInfo] = useState<MediaInfo | null>(null);
  const [mediaHeaders, setMediaHeaders] = useState<RequestHeaders | null>(null);
  const [selectedFormatId, setSelectedFormatId] = useState<string>("");

  const outputDirRef = useRef(outputDir);
  const segmentCountRef = useRef(segmentCount);
  outputDirRef.current = outputDir;
  segmentCountRef.current = segmentCount;

  const upsertDownload = useCallback(
    (id: string, updater: (prev: DownloadItemState | undefined) => DownloadItemState) => {
      setDownloads((prev) => {
        const idx = prev.findIndex((item) => item.id === id);
        if (idx === -1) {
          return [updater(undefined), ...prev];
        }
        const next = [...prev];
        next[idx] = updater(next[idx]);
        return next;
      });
    },
    [],
  );

  const attachHttpEventChannel = useCallback(
    (downloadId: string) => {
      const channel = new Channel<DownloadEvent>();
      channel.onmessage = (message) => {
        switch (message.event) {
          case "started":
            upsertDownload(downloadId, (prev) => ({
              id: downloadId,
              kind: "http",
              url: message.data.url,
              fileName: message.data.fileName,
              outputPath: message.data.outputPath,
              totalBytes: message.data.totalBytes,
              bytesDownloaded: message.data.bytesDownloaded,
              speedBps: prev?.speedBps ?? 0,
              elapsedMs: null,
              supportsRanges: message.data.supportsRanges,
              segmentCount: message.data.segmentCount,
              segments: message.data.segments,
              stageLabel: null,
              status: "downloading",
              errorMessage: null,
            }));
            break;
          case "progress":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                url: "",
                fileName: "Downloading...",
                outputPath: null,
                elapsedMs: null,
                supportsRanges: message.data.segments.length > 0,
                segmentCount: Math.max(1, message.data.segments.length),
                stageLabel: null,
                errorMessage: null,
              }),
              bytesDownloaded: message.data.bytesDownloaded,
              totalBytes: message.data.totalBytes,
              speedBps: message.data.speedBytesPerSec,
              segments: message.data.segments,
              status: "downloading",
              errorMessage: null,
            }));
            break;
          case "paused":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                url: "",
                fileName: "Paused download",
                outputPath: null,
                elapsedMs: null,
                supportsRanges: true,
                segmentCount: Math.max(1, message.data.segments.length),
                stageLabel: null,
                errorMessage: null,
              }),
              bytesDownloaded: message.data.bytesDownloaded,
              totalBytes: message.data.totalBytes,
              segments: message.data.segments,
              speedBps: 0,
              status: "paused",
              errorMessage: null,
            }));
            break;
          case "recovering":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              speedBps: 0,
              stageLabel: `Refreshing CDN token (${message.data.attempt}/${message.data.maxAttempts})`,
              status: "recovering",
              errorMessage: null,
            }));
            break;
          case "finished":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                url: "",
                fileName: "Completed",
                totalBytes: message.data.bytesDownloaded,
                supportsRanges: false,
                segmentCount: 1,
                segments: [],
                stageLabel: null,
                errorMessage: null,
              }),
              outputPath: message.data.outputPath,
              bytesDownloaded: message.data.bytesDownloaded,
              elapsedMs: message.data.elapsedMs,
              speedBps: 0,
              status: "completed",
              errorMessage: null,
            }));
            break;
          case "cancelled":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                url: "",
                fileName: "Cancelled",
                outputPath: null,
                totalBytes: null,
                bytesDownloaded: 0,
                elapsedMs: null,
                supportsRanges: false,
                segmentCount: 1,
                segments: [],
                stageLabel: null,
                errorMessage: null,
              }),
              speedBps: 0,
              status: "cancelled",
            }));
            break;
          case "failed":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                url: "",
                fileName: "Failed download",
                outputPath: null,
                totalBytes: null,
                bytesDownloaded: 0,
                elapsedMs: null,
                supportsRanges: false,
                segmentCount: 1,
                segments: [],
                stageLabel: null,
              }),
              speedBps: 0,
              status: "failed",
              errorMessage: message.data.message,
            }));
            break;
        }
      };
      return channel;
    },
    [upsertDownload],
  );

  const attachMediaEventChannel = useCallback(
    (downloadId: string) => {
      const channel = new Channel<MediaDownloadEvent>();
      channel.onmessage = (message) => {
        switch (message.event) {
          case "started":
            upsertDownload(downloadId, (prev) => ({
              id: downloadId,
              kind: "media",
              url: message.data.url,
              fileName: message.data.title,
              outputPath: prev?.outputPath ?? null,
              totalBytes: null,
              bytesDownloaded: 0,
              speedBps: 0,
              elapsedMs: null,
              supportsRanges: false,
              segmentCount: 1,
              segments: [],
              stageLabel: message.data.needsAudioMerge ? "Downloading video" : "Downloading stream",
              status: "downloading",
              errorMessage: null,
            }));
            break;
          case "progress":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              bytesDownloaded: message.data.bytesDownloaded,
              totalBytes: message.data.totalBytes,
              speedBps: message.data.speedBytesPerSec,
              stageLabel:
                message.data.stage === "video"
                  ? "yt-dlp · video"
                  : message.data.stage === "audio"
                    ? "yt-dlp · audio"
                    : "yt-dlp · stream",
              status: "downloading",
            }));
            break;
          case "merging":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              fileName: message.data.outputFileName,
              speedBps: 0,
              stageLabel: "ffmpeg · merging streams",
              status: "merging",
            }));
            break;
          case "finished":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              fileName: message.data.fileName,
              outputPath: message.data.outputPath,
              bytesDownloaded: message.data.bytesDownloaded,
              totalBytes: message.data.bytesDownloaded,
              elapsedMs: message.data.elapsedMs,
              speedBps: 0,
              stageLabel: prev?.stageLabel?.includes("ffmpeg") ? "yt-dlp + ffmpeg" : "yt-dlp",
              status: "completed",
              errorMessage: null,
            }));
            break;
          case "cancelled":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              speedBps: 0,
              stageLabel: null,
              status: "cancelled",
            }));
            break;
          case "failed":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              speedBps: 0,
              status: "failed",
              errorMessage: message.data.message,
            }));
            break;
        }
      };
      return channel;
    },
    [upsertDownload],
  );

  const triggerHttpDownload = useCallback(
    async (
      targetUrl: string,
      options?: {
        downloadId?: string;
        headers?: RequestHeaders | null;
        suggestedFilename?: string | null;
        tabUrl?: string | null;
      },
    ) => {
      setFormError(null);
      const downloadId = options?.downloadId ?? crypto.randomUUID();
      const onEvent = attachHttpEventChannel(downloadId);

      upsertDownload(downloadId, () => ({
        id: downloadId,
        kind: "http",
        url: targetUrl,
        fileName: options?.suggestedFilename || "Probing server (HEAD)...",
        outputPath: null,
        totalBytes: null,
        bytesDownloaded: 0,
        speedBps: 0,
        elapsedMs: null,
        supportsRanges: false,
        segmentCount: segmentCountRef.current,
        segments: [],
        stageLabel: null,
        status: "connecting",
        errorMessage: null,
      }));

      try {
        const result = await invoke<DownloadResult>("start_download", {
          url: targetUrl,
          outputDir: outputDirRef.current.trim() || null,
          downloadId,
          segments: segmentCountRef.current,
          headers: options?.headers ?? null,
          suggestedFilename: options?.suggestedFilename ?? null,
          tabUrl: options?.tabUrl ?? null,
          onEvent,
        });
        upsertDownload(downloadId, (prev) => ({
          ...(prev ?? {
            id: downloadId,
            kind: "http",
            url: targetUrl,
            totalBytes: result.bytesDownloaded,
            segments: [],
            stageLabel: null,
          }),
          fileName: result.fileName,
          outputPath: result.outputPath,
          bytesDownloaded: result.bytesDownloaded,
          elapsedMs: result.elapsedMs,
          segmentCount: result.segmentCount,
          supportsRanges: result.supportsRanges,
          speedBps: 0,
          status: "completed",
          errorMessage: null,
        }));
      } catch (err) {
        const payload = err as Partial<DownloadErrorPayload>;
        if (payload?.code === "PAUSED") {
          upsertDownload(downloadId, (prev) => ({
            ...(prev as DownloadItemState),
            speedBps: 0,
            status: "paused",
          }));
        } else if (payload?.code === "CANCELLED") {
          upsertDownload(downloadId, (prev) => ({
            ...(prev as DownloadItemState),
            speedBps: 0,
            status: "cancelled",
          }));
        } else {
          const msg = extractErrorMessage(err);
          upsertDownload(downloadId, (prev) => ({
            ...(prev as DownloadItemState),
            speedBps: 0,
            status: "failed",
            errorMessage: msg,
          }));
        }
      }
    },
    [attachHttpEventChannel, upsertDownload],
  );

  const handleInspectMedia = useCallback(
    async (targetUrl?: string, headers?: RequestHeaders | null) => {
      const trimmed = (targetUrl ?? url).trim();
      if (!trimmed) return;

      setFormError(null);
      setInspecting(true);
      setMediaInfo(null);
      setMediaHeaders(headers ?? null);

      try {
        const info = await invoke<MediaInfo>("inspect_media_formats", {
          url: trimmed,
          headers: headers ?? null,
        });
        setMediaInfo(info);
        setSelectedFormatId(info.formats[0]?.formatId ?? "best");
      } catch (err) {
        setFormError(extractErrorMessage(err));
      } finally {
        setInspecting(false);
      }
    },
    [url],
  );

  useEffect(() => {
    invoke<string>("get_default_download_dir")
      .then((dir) => setOutputDir(dir))
      .catch(() => {});

    invoke<DownloadRecord[]>("list_downloads")
      .then((records) => setDownloads(records.map(recordToUiItem)))
      .catch(() => {});

    invoke<BridgeStatus>("get_bridge_status")
      .then((status) => setBridgeStatus(status))
      .catch(() => {});
  }, []);

  useEffect(() => {
    const unlistenHandoff = listen<BrowserHandoffEvent>("browser-handoff", (event) => {
      const handoff = event.payload;
      if (handoff.isMediaStream) {
        setUrl(handoff.url);
        void handleInspectMedia(handoff.url, handoff.headers);
      } else {
        void triggerHttpDownload(handoff.url, {
          downloadId: handoff.handoffId,
          headers: handoff.headers,
          suggestedFilename: handoff.filename,
          tabUrl: handoff.tabUrl,
        });
      }
    });

    const unlistenStatus = listen<boolean>("bridge-extension-status", (event) => {
      setBridgeStatus((prev) =>
        prev ? { ...prev, extensionConnected: event.payload } : prev,
      );
    });

    return () => {
      void unlistenHandoff.then((unlisten) => unlisten());
      void unlistenStatus.then((unlisten) => unlisten());
    };
  }, [handleInspectMedia, triggerHttpDownload]);

  useEffect(() => {
    const trimmed = url.trim();
    if (!trimmed) {
      setDetectedStream(null);
      return;
    }

    let cancelled = false;
    invoke<StreamKind | null>("detect_stream_url", { url: trimmed })
      .then((kind) => {
        if (!cancelled) {
          setDetectedStream(kind);
        }
      })
      .catch(() => {
        if (!cancelled) setDetectedStream(null);
      });

    return () => {
      cancelled = true;
    };
  }, [url]);

  async function handleStartMediaDownload() {
    if (!mediaInfo) return;

    const chosen = mediaInfo.formats.find((f) => f.formatId === selectedFormatId);
    const downloadId = crypto.randomUUID();
    const onEvent = attachMediaEventChannel(downloadId);

    upsertDownload(downloadId, () => ({
      id: downloadId,
      kind: "media",
      url: mediaInfo.url,
      fileName: mediaInfo.title,
      outputPath: null,
      totalBytes: chosen?.filesizeApprox ?? null,
      bytesDownloaded: 0,
      speedBps: 0,
      elapsedMs: null,
      supportsRanges: false,
      segmentCount: 1,
      segments: [],
      stageLabel: "Starting yt-dlp...",
      status: "connecting",
      errorMessage: null,
    }));

    const targetInfo = mediaInfo;
    const targetHeaders = mediaHeaders;
    setMediaInfo(null);
    setMediaHeaders(null);
    setUrl("");

    try {
      const result = await invoke<MediaDownloadResult>("download_media_stream", {
        url: targetInfo.url,
        outputDir: outputDir.trim() || null,
        downloadId,
        formatId: chosen?.formatId ?? "best",
        audioFormatId: null,
        needsAudioMerge: chosen?.needsAudioMerge ?? false,
        title: targetInfo.title,
        preferredExt: chosen?.ext ?? null,
        headers: targetHeaders,
        onEvent,
      });

      upsertDownload(downloadId, (prev) => ({
        ...(prev as DownloadItemState),
        fileName: result.fileName,
        outputPath: result.outputPath,
        bytesDownloaded: result.bytesDownloaded,
        totalBytes: result.bytesDownloaded,
        elapsedMs: result.elapsedMs,
        speedBps: 0,
        stageLabel: result.mergedWithFfmpeg ? "yt-dlp + ffmpeg merged" : "yt-dlp stream",
        status: "completed",
        errorMessage: null,
      }));
    } catch (err) {
      const payload = err as Partial<DownloadErrorPayload>;
      if (payload?.code === "CANCELLED") {
        upsertDownload(downloadId, (prev) => ({
          ...(prev as DownloadItemState),
          speedBps: 0,
          status: "cancelled",
        }));
      } else {
        upsertDownload(downloadId, (prev) => ({
          ...(prev as DownloadItemState),
          speedBps: 0,
          status: "failed",
          errorMessage: extractErrorMessage(err),
        }));
      }
    }
  }

  async function handleFormSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedUrl = url.trim();
    if (!trimmedUrl) return;

    if (detectedStream) {
      await handleInspectMedia(trimmedUrl);
      return;
    }

    setUrl("");
    await triggerHttpDownload(trimmedUrl);
  }

  async function handlePause(downloadId: string) {
    try {
      await invoke("pause_download", { downloadId });
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  async function handleResume(downloadId: string) {
    setFormError(null);
    const onEvent = attachHttpEventChannel(downloadId);

    upsertDownload(downloadId, (prev) => ({
      ...(prev as DownloadItemState),
      status: "connecting",
      errorMessage: null,
    }));

    try {
      const result = await invoke<DownloadResult>("resume_download", {
        downloadId,
        onEvent,
      });
      upsertDownload(downloadId, (prev) => ({
        ...(prev as DownloadItemState),
        fileName: result.fileName,
        outputPath: result.outputPath,
        bytesDownloaded: result.bytesDownloaded,
        elapsedMs: result.elapsedMs,
        speedBps: 0,
        status: "completed",
        errorMessage: null,
      }));
    } catch (err) {
      const payload = err as Partial<DownloadErrorPayload>;
      if (payload?.code === "PAUSED") {
        upsertDownload(downloadId, (prev) => ({
          ...(prev as DownloadItemState),
          speedBps: 0,
          status: "paused",
        }));
      } else if (payload?.code === "CANCELLED") {
        upsertDownload(downloadId, (prev) => ({
          ...(prev as DownloadItemState),
          speedBps: 0,
          status: "cancelled",
        }));
      } else {
        upsertDownload(downloadId, (prev) => ({
          ...(prev as DownloadItemState),
          speedBps: 0,
          status: "failed",
          errorMessage: extractErrorMessage(err),
        }));
      }
    }
  }

  async function handleCancel(downloadId: string) {
    try {
      await invoke("cancel_download", { downloadId });
    } catch {
      // May have already transitioned before IPC arrived.
    }
  }

  async function handleDelete(item: DownloadItemState) {
    if (item.kind === "media") {
      setDownloads((prev) => prev.filter((d) => d.id !== item.id));
      return;
    }

    try {
      await invoke("delete_download", { downloadId: item.id });
      setDownloads((prev) => prev.filter((d) => d.id !== item.id));
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  async function handleClearFinished() {
    try {
      await invoke<number>("clear_finished_downloads");
      setDownloads((prev) =>
        prev.filter((d) => d.status !== "completed" && d.status !== "cancelled"),
      );
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  const finishedCount = downloads.filter(
    (d) => d.status === "completed" || d.status === "cancelled",
  ).length;

  return (
    <main className="container">
      <header className="header">
        <div>
          <h1>SpliceDM</h1>
          <p className="subtitle">
            Cross-Platform Multi-Segment Download Manager · Sidecars · Smart CDN Recovery
          </p>
        </div>
        <div className="header-pills">
          {bridgeStatus?.running && (
            <span
              className={
                bridgeStatus.extensionConnected ? "pill-bridge" : "pill-bridge-idle"
              }
              title={`Native Messaging bridge listening on 127.0.0.1:${bridgeStatus.port}`}
            >
              {bridgeStatus.extensionConnected
                ? "Chrome Recovery Live"
                : "Browser Bridge Ready"}
            </span>
          )}
          <span className="pill-count">{downloads.length} items</span>
        </div>
      </header>

      <form className="card form" onSubmit={handleFormSubmit}>
        <label className="field">
          <div className="field-label-row">
            <span>Download or Stream URL</span>
            {detectedStream && (
              <span className="stream-pill">
                Detected: {streamKindLabel(detectedStream)}
              </span>
            )}
          </div>
          <input
            type="url"
            placeholder="Direct file URL, YouTube link, HLS (.m3u8), or DASH (.mpd)"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            required
          />
        </label>

        <div className="form-row">
          <label className="field field-grow">
            <span>Save Directory</span>
            <input
              type="text"
              placeholder="Default system Downloads folder"
              value={outputDir}
              onChange={(e) => setOutputDir(e.target.value)}
            />
          </label>

          <label className="field field-segments">
            <span>HTTP Segments</span>
            <select
              value={segmentCount}
              onChange={(e) => setSegmentCount(Number(e.target.value))}
              disabled={Boolean(detectedStream)}
            >
              {SEGMENT_OPTIONS.map((n) => (
                <option key={n} value={n}>
                  {n} {n === 1 ? "stream" : "parallel"}
                </option>
              ))}
            </select>
          </label>
        </div>

        <div className="actions">
          <button
            type="submit"
            className="btn-primary"
            disabled={!url.trim() || inspecting}
          >
            {inspecting
              ? "Inspecting Formats..."
              : detectedStream
                ? "Inspect Stream Formats"
                : "Start Download"}
          </button>

          {!detectedStream && url.trim() && (
            <button
              type="button"
              className="btn-secondary"
              onClick={() => handleInspectMedia()}
              disabled={inspecting}
            >
              Inspect as Media Stream
            </button>
          )}
        </div>

        {formError && (
          <p className="error-box" role="alert">
            {formError}
          </p>
        )}
      </form>

      {mediaInfo && (
        <section className="card media-picker">
          <div className="media-header">
            <div>
              <span className="stream-pill">{streamKindLabel(mediaInfo.streamKind)}</span>
              {mediaHeaders?.cookie && (
                <span className="pill-auth">Browser Cookies Attached</span>
              )}
              <h2 className="media-title">{mediaInfo.title}</h2>
              <p className="media-meta">
                {[mediaInfo.uploader, formatDurationSecs(mediaInfo.durationSecs)]
                  .filter(Boolean)
                  .join(" · ") || mediaInfo.url}
              </p>
            </div>
            <button
              type="button"
              className="btn-ghost"
              onClick={() => {
                setMediaInfo(null);
                setMediaHeaders(null);
              }}
            >
              Close
            </button>
          </div>

          <label className="field">
            <span>Select Quality Format ({mediaInfo.formats.length} available)</span>
            <select
              value={selectedFormatId}
              onChange={(e) => setSelectedFormatId(e.target.value)}
            >
              {mediaInfo.formats.length === 0 ? (
                <option value="best">Best available stream</option>
              ) : (
                mediaInfo.formats.map((fmt) => (
                  <option key={fmt.formatId} value={fmt.formatId}>
                    {describeMediaFormat(fmt)}
                  </option>
                ))
              )}
            </select>
          </label>

          <div className="actions">
            <button
              type="button"
              className="btn-primary"
              onClick={handleStartMediaDownload}
            >
              Download &amp; Merge Stream
            </button>
          </div>
        </section>
      )}

      <section className="downloads-list" aria-live="polite">
        {finishedCount > 0 && (
          <div className="list-toolbar">
            <span className="toolbar-label">Downloads</span>
            <button
              type="button"
              className="btn-ghost btn-sm"
              onClick={handleClearFinished}
            >
              Clear Finished ({finishedCount})
            </button>
          </div>
        )}
        {downloads.length === 0 ? (
          <div className="card empty-state">
            No downloads yet. Paste a URL above or trigger a download in Chrome with the SpliceDM
            extension enabled.
          </div>
        ) : (
          downloads.map((item) => {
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

            return (
              <article key={item.id} className="card download-item">
                <div className="item-header">
                  <div className="item-title-group">
                    <strong className="filename" title={item.fileName}>
                      {item.fileName}
                    </strong>
                    <span className="mode-tag">
                      {item.status === "recovering" && item.stageLabel
                        ? item.stageLabel
                        : item.kind === "media"
                          ? item.stageLabel ?? "yt-dlp"
                          : item.supportsRanges
                            ? `${item.segmentCount} segments`
                            : "Single stream"}
                    </span>
                  </div>
                  <span className={`badge badge-${item.status}`}>{item.status}</span>
                </div>

                <div
                  className="progress-track"
                  role="progressbar"
                  aria-valuenow={progressPercent ?? undefined}
                  aria-valuemin={0}
                  aria-valuemax={100}
                >
                  <div
                    className={`progress-fill ${progressPercent === null && isActive ? "indeterminate" : ""}`}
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

                {item.kind === "http" && item.segments.length > 1 && (
                  <div className="segment-grid" aria-label="Per-segment progress">
                    {item.segments.map((seg) => {
                      const pct = segmentPercent(seg);
                      return (
                        <div
                          key={seg.segmentIndex}
                          className="segment-cell"
                          title={`Segment #${seg.segmentIndex + 1}: ${pct.toFixed(1)}%`}
                        >
                          <div
                            className={`segment-fill ${seg.completed ? "segment-done" : ""}`}
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                      );
                    })}
                  </div>
                )}

                <div className="metrics">
                  <span>
                    {item.status === "merging"
                      ? "Merging video & audio with ffmpeg..."
                      : item.status === "recovering"
                        ? "Token expired (403) — requesting fresh cookies from Chrome..."
                        : `${formatBytes(item.bytesDownloaded)}${
                            item.totalBytes !== null
                              ? ` / ${formatBytes(item.totalBytes)}${
                                  progressPercent !== null
                                    ? ` (${progressPercent.toFixed(1)}%)`
                                    : ""
                                }`
                              : " downloaded"
                          }`}
                  </span>
                  <span>
                    {item.status === "downloading"
                      ? formatSpeed(item.speedBps)
                      : item.elapsedMs !== null
                        ? `Finished in ${formatDuration(item.elapsedMs)}`
                        : ""}
                  </span>
                </div>

                <div className="item-footer">
                  <div className="item-actions">
                    {canPause && (
                      <button
                        type="button"
                        className="btn-secondary"
                        onClick={() => handlePause(item.id)}
                      >
                        Pause
                      </button>
                    )}
                    {canResume && (
                      <button
                        type="button"
                        className="btn-primary"
                        onClick={() => handleResume(item.id)}
                      >
                        Resume
                      </button>
                    )}
                    {isActive && (
                      <button
                        type="button"
                        className="btn-danger"
                        onClick={() => handleCancel(item.id)}
                      >
                        Cancel
                      </button>
                    )}
                    {!isActive && (
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => handleDelete(item)}
                      >
                        Remove
                      </button>
                    )}
                  </div>

                  {item.outputPath && item.status === "completed" && (
                    <span className="saved-path" title={item.outputPath}>
                      <code>{item.outputPath}</code>
                    </span>
                  )}
                </div>

                {item.errorMessage && item.status === "failed" && (
                  <p className="error-box" role="alert">
                    {item.errorMessage}
                  </p>
                )}
              </article>
            );
          })
        )}
      </section>
    </main>
  );
}
