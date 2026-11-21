import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowDownToLine, FolderCheck, Globe, Sparkles, Trash2 } from "lucide-react";
import { CATEGORY_LABELS } from "./components/CategoryIcon";
import { DownloadRow } from "./components/DownloadRow";
import { MediaFormatModal } from "./components/MediaFormatModal";
import { SettingsModal } from "./components/SettingsModal";
import { Sidebar, type NavFilter } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import type {
  BridgeStatus,
  BrowserHandoffEvent,
  DownloadErrorPayload,
  DownloadEvent,
  DownloadItemState,
  DownloadRecord,
  DownloadResult,
  FileCategory,
  MediaDownloadEvent,
  MediaDownloadResult,
  MediaInfo,
  RequestHeaders,
  StreamKind,
} from "./types/download";
import "./App.css";

const ORGANIZE_STORAGE_KEY = "splicedm.organizeByCategory";
const SEGMENTS_STORAGE_KEY = "splicedm.segmentCount";
const THEME_STORAGE_KEY = "splicedm.theme";
const SPEED_LIMIT_STORAGE_KEY = "splicedm.speedLimitBps";
const MAX_CONCURRENT_STORAGE_KEY = "splicedm.maxConcurrent";
const EMBED_SUBTITLES_STORAGE_KEY = "splicedm.embedSubtitles";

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
    kind: rec.kind ?? "http",
    category: rec.category ?? "other",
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
    stageLabel: rec.kind === "media" ? "yt-dlp" : null,
    status: rec.status,
    errorMessage: rec.errorMessage,
  };
}

function isItemActive(item: DownloadItemState): boolean {
  return (
    item.status === "queued" ||
    item.status === "connecting" ||
    item.status === "downloading" ||
    item.status === "recovering" ||
    item.status === "merging"
  );
}

export default function App() {
  const [url, setUrl] = useState("");
  const [outputDir, setOutputDir] = useState("");
  const [defaultDownloadDir, setDefaultDownloadDir] = useState("");
  const [segmentCount, setSegmentCount] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem(SEGMENTS_STORAGE_KEY));
      return [1, 4, 8, 16].includes(saved) ? saved : 8;
    } catch {
      return 8;
    }
  });
  const [organizeByCategory, setOrganizeByCategory] = useState<boolean>(() => {
    try {
      return localStorage.getItem(ORGANIZE_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [theme, setTheme] = useState<"dark" | "light">(() => {
    try {
      return localStorage.getItem(THEME_STORAGE_KEY) === "light" ? "light" : "dark";
    } catch {
      return "dark";
    }
  });
  const [speedLimitBps, setSpeedLimitBps] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem(SPEED_LIMIT_STORAGE_KEY));
      return Number.isFinite(saved) && saved >= 0 ? Math.round(saved) : 0;
    } catch {
      return 0;
    }
  });
  const [maxConcurrent, setMaxConcurrent] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem(MAX_CONCURRENT_STORAGE_KEY));
      return Number.isFinite(saved) && saved >= 1 && saved <= 8 ? Math.round(saved) : 3;
    } catch {
      return 3;
    }
  });
  const [embedSubtitles, setEmbedSubtitles] = useState<boolean>(() => {
    try {
      return localStorage.getItem(EMBED_SUBTITLES_STORAGE_KEY) === "true";
    } catch {
      return false;
    }
  });

  const [nav, setNav] = useState<NavFilter>({ kind: "status", value: "all" });
  const [searchQuery, setSearchQuery] = useState("");
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());
  const [settingsOpen, setSettingsOpen] = useState(false);

  const [downloads, setDownloads] = useState<DownloadItemState[]>([]);
  const [formError, setFormError] = useState<string | null>(null);
  const [bridgeStatus, setBridgeStatus] = useState<BridgeStatus | null>(null);

  const [detectedStream, setDetectedStream] = useState<StreamKind | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [mediaInfo, setMediaInfo] = useState<MediaInfo | null>(null);
  const [mediaHeaders, setMediaHeaders] = useState<RequestHeaders | null>(null);
  const [selectedFormatId, setSelectedFormatId] = useState<string>("");

  const urlInputRef = useRef<HTMLInputElement | null>(null);
  const outputDirRef = useRef(outputDir);
  const segmentCountRef = useRef(segmentCount);
  const organizeRef = useRef(organizeByCategory);
  outputDirRef.current = outputDir;
  segmentCountRef.current = segmentCount;
  organizeRef.current = organizeByCategory;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // Ignore storage errors.
    }
  }, [theme]);

  function handleSegmentCountChange(next: number) {
    setSegmentCount(next);
    try {
      localStorage.setItem(SEGMENTS_STORAGE_KEY, String(next));
    } catch {
      // Ignore storage errors.
    }
  }

  function handleToggleOrganize(checked: boolean) {
    setOrganizeByCategory(checked);
    try {
      localStorage.setItem(ORGANIZE_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
  }

  function handleSpeedLimitChange(nextBps: number) {
    const clamped = Math.max(0, Math.round(nextBps));
    setSpeedLimitBps(clamped);
    try {
      localStorage.setItem(SPEED_LIMIT_STORAGE_KEY, String(clamped));
    } catch {
      // Ignore storage errors.
    }
    void invoke("set_speed_limit", { bytesPerSec: clamped }).catch(() => {});
  }

  function handleMaxConcurrentChange(nextMax: number) {
    const clamped = Math.min(8, Math.max(1, Math.round(nextMax)));
    setMaxConcurrent(clamped);
    try {
      localStorage.setItem(MAX_CONCURRENT_STORAGE_KEY, String(clamped));
    } catch {
      // Ignore storage errors.
    }
    void invoke("set_max_concurrent_downloads", { maxConcurrent: clamped }).catch(() => {});
  }

  function handleToggleEmbedSubtitles(checked: boolean) {
    setEmbedSubtitles(checked);
    try {
      localStorage.setItem(EMBED_SUBTITLES_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
  }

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
          case "queued":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                category: "other",
                url: message.data.url,
                fileName: "Queued download",
                outputPath: null,
                totalBytes: null,
                bytesDownloaded: 0,
                elapsedMs: null,
                supportsRanges: false,
                segmentCount: segmentCountRef.current,
                segments: [],
                stageLabel: null,
                errorMessage: null,
              }),
              speedBps: 0,
              status: "queued",
              errorMessage: null,
            }));
            break;
          case "started":
            upsertDownload(downloadId, (prev) => ({
              id: downloadId,
              kind: "http",
              category: message.data.category,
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
                category: "other",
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
              segmentCount:
                message.data.segments.length > 0
                  ? message.data.segments.length
                  : (prev?.segmentCount ?? 1),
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
                category: "other",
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
              stageLabel: `Refreshing token (${message.data.attempt}/${message.data.maxAttempts})`,
              status: "recovering",
              errorMessage: null,
            }));
            break;
          case "finished":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "http",
                category: "other",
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
                category: "other",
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
                category: "other",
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
          case "queued":
            upsertDownload(downloadId, (prev) => ({
              ...(prev ?? {
                id: downloadId,
                kind: "media",
                category: "video",
                url: message.data.url,
                fileName: message.data.title,
                outputPath: null,
                totalBytes: null,
                bytesDownloaded: 0,
                elapsedMs: null,
                supportsRanges: false,
                segmentCount: 1,
                segments: [],
                stageLabel: "yt-dlp",
                errorMessage: null,
              }),
              speedBps: 0,
              stageLabel: "Queued",
              status: "queued",
              errorMessage: null,
            }));
            break;
          case "started":
            upsertDownload(downloadId, (prev) => ({
              id: downloadId,
              kind: "media",
              category: message.data.category,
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
              stageLabel: message.data.needsAudioMerge ? "yt-dlp · video" : "yt-dlp · stream",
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
              stageLabel: "ffmpeg · merge",
              status: "merging",
            }));
            break;
          case "finished":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              fileName: message.data.fileName,
              outputPath: message.data.outputPath,
              category: message.data.category,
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
        category: "other",
        url: targetUrl,
        fileName: options?.suggestedFilename || "Probing server...",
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
          organizeByCategory: organizeRef.current,
          onEvent,
        });
        upsertDownload(downloadId, (prev) => ({
          ...(prev ?? {
            id: downloadId,
            kind: "http",
            category: result.category,
            url: targetUrl,
            totalBytes: result.bytesDownloaded,
            segments: [],
            stageLabel: null,
          }),
          fileName: result.fileName,
          outputPath: result.outputPath,
          category: result.category,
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
      .then((dir) => {
        setDefaultDownloadDir(dir);
        setOutputDir(dir);
      })
      .catch(() => {});

    invoke<DownloadRecord[]>("list_downloads")
      .then((records) => setDownloads(records.map(recordToUiItem)))
      .catch(() => {});

    invoke<BridgeStatus>("get_bridge_status")
      .then((status) => setBridgeStatus(status))
      .catch(() => {});

    // Sync persisted Tier 2 engine limits to the Rust backend on startup.
    void invoke("set_speed_limit", { bytesPerSec: speedLimitBps }).catch(() => {});
    void invoke("set_max_concurrent_downloads", { maxConcurrent }).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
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

  // Global paste-to-URL and Escape modal dismissal.
  useEffect(() => {
    function onPaste(e: ClipboardEvent) {
      const activeTag = document.activeElement?.tagName.toLowerCase();
      if (activeTag === "input" || activeTag === "textarea") return;
      const text = e.clipboardData?.getData("text/plain")?.trim();
      if (text && /^https?:\/\//i.test(text)) {
        e.preventDefault();
        setUrl(text);
        urlInputRef.current?.focus();
      }
    }

    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") {
        setSettingsOpen(false);
        setMediaInfo(null);
      }
    }

    window.addEventListener("paste", onPaste);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("paste", onPaste);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, []);

  useEffect(() => {
    const trimmed = url.trim();
    if (!trimmed) {
      setDetectedStream(null);
      return;
    }

    let cancelled = false;
    invoke<StreamKind | null>("detect_stream_url", { url: trimmed })
      .then((kind) => {
        if (!cancelled) setDetectedStream(kind);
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
    const isAudioOnly = Boolean(chosen && !chosen.hasVideo && chosen.hasAudio);
    const initialCategory: FileCategory = isAudioOnly ? "audio" : "video";
    const downloadId = crypto.randomUUID();
    const onEvent = attachMediaEventChannel(downloadId);

    upsertDownload(downloadId, () => ({
      id: downloadId,
      kind: "media",
      category: initialCategory,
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
        isAudioOnly,
        organizeByCategory,
        embedSubtitles: !isAudioOnly && embedSubtitles,
        onEvent,
      });

      upsertDownload(downloadId, (prev) => ({
        ...(prev as DownloadItemState),
        fileName: result.fileName,
        outputPath: result.outputPath,
        category: result.category,
        bytesDownloaded: result.bytesDownloaded,
        totalBytes: result.bytesDownloaded,
        elapsedMs: result.elapsedMs,
        speedBps: 0,
        stageLabel: result.mergedWithFfmpeg ? "yt-dlp + ffmpeg" : "yt-dlp",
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
    try {
      await invoke("delete_download", { downloadId: item.id });
      setDownloads((prev) => prev.filter((d) => d.id !== item.id));
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  async function handleOpenFile(path: string) {
    try {
      await invoke("open_file", { path });
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  async function handleRevealInFolder(path: string) {
    try {
      await invoke("reveal_in_folder", { path });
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

  function handlePauseAll() {
    downloads
      .filter(
        (d) =>
          d.kind === "http" &&
          d.supportsRanges &&
          (d.status === "downloading" || d.status === "recovering"),
      )
      .forEach((d) => {
        void handlePause(d.id);
      });
  }

  function handleResumeAll() {
    downloads
      .filter(
        (d) =>
          d.kind === "http" &&
          d.supportsRanges &&
          d.segments.length > 0 &&
          d.status === "paused",
      )
      .forEach((d) => {
        void handleResume(d.id);
      });
  }

  function toggleExpand(id: string) {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  }

  const stats = useMemo(() => {
    const categoryCounts: Record<FileCategory, number> = {
      video: 0,
      audio: 0,
      programs: 0,
      compressed: 0,
      documents: 0,
      images: 0,
      other: 0,
    };
    let activeCount = 0;
    let pausedCount = 0;
    let completedCount = 0;
    let finishedCount = 0;
    let aggregateSpeedBps = 0;
    let canPauseAll = false;
    let canResumeAll = false;

    for (const item of downloads) {
      categoryCounts[item.category] = (categoryCounts[item.category] ?? 0) + 1;
      if (isItemActive(item)) {
        activeCount += 1;
        if (item.status === "downloading") {
          aggregateSpeedBps += item.speedBps;
        }
        if (
          item.kind === "http" &&
          item.supportsRanges &&
          (item.status === "downloading" || item.status === "recovering")
        ) {
          canPauseAll = true;
        }
      } else if (item.status === "paused") {
        pausedCount += 1;
        if (item.kind === "http" && item.supportsRanges && item.segments.length > 0) {
          canResumeAll = true;
        }
      } else if (item.status === "completed") {
        completedCount += 1;
        finishedCount += 1;
      } else if (item.status === "cancelled") {
        finishedCount += 1;
      }
    }

    return {
      categoryCounts,
      activeCount,
      pausedCount,
      completedCount,
      finishedCount,
      aggregateSpeedBps,
      canPauseAll,
      canResumeAll,
    };
  }, [downloads]);

  const visibleDownloads = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return downloads.filter((item) => {
      if (nav.kind === "category" && item.category !== nav.value) {
        return false;
      }
      if (nav.kind === "status") {
        if (nav.value === "active" && !isItemActive(item)) return false;
        if (nav.value === "paused" && item.status !== "paused") return false;
        if (nav.value === "completed" && item.status !== "completed") return false;
      }
      if (q) {
        return (
          item.fileName.toLowerCase().includes(q) ||
          item.url.toLowerCase().includes(q)
        );
      }
      return true;
    });
  }, [downloads, nav, searchQuery]);

  const viewTitle =
    nav.kind === "category"
      ? CATEGORY_LABELS[nav.value]
      : nav.value === "all"
        ? "All Downloads"
        : nav.value === "active"
          ? "Active Transfers"
          : nav.value === "paused"
            ? "Paused Downloads"
            : "Completed";

  return (
    <div className="app-shell">
      <Sidebar
        nav={nav}
        onSelectNav={setNav}
        totalCount={downloads.length}
        activeCount={stats.activeCount}
        pausedCount={stats.pausedCount}
        completedCount={stats.completedCount}
        categoryCounts={stats.categoryCounts}
        aggregateSpeedBps={stats.aggregateSpeedBps}
        speedLimitBps={speedLimitBps}
        bridgeStatus={bridgeStatus}
      />

      <div className="workspace">
        <TopBar
          url={url}
          onUrlChange={setUrl}
          urlInputRef={urlInputRef}
          detectedStream={detectedStream}
          inspecting={inspecting}
          onSubmit={handleFormSubmit}
          onForceInspect={() => void handleInspectMedia()}
          searchQuery={searchQuery}
          onSearchChange={setSearchQuery}
          canPauseAll={stats.canPauseAll}
          canResumeAll={stats.canResumeAll}
          onPauseAll={handlePauseAll}
          onResumeAll={handleResumeAll}
          theme={theme}
          onToggleTheme={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
          onOpenSettings={() => setSettingsOpen(true)}
        />

        <main className="workspace-content">
          {formError && (
            <div className="banner-error" role="alert">
              <span>{formError}</span>
              <button
                type="button"
                className="banner-dismiss"
                onClick={() => setFormError(null)}
              >
                Dismiss
              </button>
            </div>
          )}

          <div className="section-bar">
            <div className="section-heading">
              <h1>{viewTitle}</h1>
              <span className="section-count">{visibleDownloads.length}</span>
            </div>

            <div className="section-meta">
              <span className="section-hint" title={outputDir}>
                {organizeByCategory ? "Auto-sorted" : "Flat folder"} · {segmentCount}x · max{" "}
                {maxConcurrent} active
              </span>
              {stats.finishedCount > 0 && (
                <button
                  type="button"
                  className="btn-subtle"
                  onClick={handleClearFinished}
                >
                  <Trash2 size={12} />
                  Clear Finished
                </button>
              )}
            </div>
          </div>

          {visibleDownloads.length === 0 ? (
            <div className="empty-panel">
              <div className="empty-icon">
                <ArrowDownToLine size={24} />
              </div>
              <h2>
                {downloads.length === 0 ? "Ready for your first download" : "No matching downloads"}
              </h2>
              <p>
                {downloads.length === 0
                  ? "Paste any direct link, YouTube URL, or HLS/DASH stream above (or press Ctrl+V anywhere)."
                  : "Try switching categories or clearing your search filter."}
              </p>
              {downloads.length === 0 && (
                <div className="empty-chips">
                  <span>
                    <ArrowDownToLine size={12} /> {segmentCount}-segment parallel HTTP
                  </span>
                  <span>
                    <Sparkles size={12} /> yt-dlp + ffmpeg sidecars
                  </span>
                  <span>
                    <FolderCheck size={12} /> Auto-sorted category folders
                  </span>
                  <span>
                    <Globe size={12} /> Browser interception &amp; 403 recovery
                  </span>
                </div>
              )}
            </div>
          ) : (
            <div className="downloads-stack" aria-live="polite">
              {visibleDownloads.map((item) => (
                <DownloadRow
                  key={item.id}
                  item={item}
                  expanded={expandedIds.has(item.id)}
                  onToggleExpand={() => toggleExpand(item.id)}
                  onPause={() => void handlePause(item.id)}
                  onResume={() => void handleResume(item.id)}
                  onCancel={() => void handleCancel(item.id)}
                  onOpenFile={(path) => void handleOpenFile(path)}
                  onReveal={(path) => void handleRevealInFolder(path)}
                  onDelete={() => void handleDelete(item)}
                />
              ))}
            </div>
          )}
        </main>
      </div>

      {mediaInfo && (
        <MediaFormatModal
          mediaInfo={mediaInfo}
          headers={mediaHeaders}
          selectedFormatId={selectedFormatId}
          onSelectFormat={setSelectedFormatId}
          embedSubtitles={embedSubtitles}
          onToggleEmbedSubtitles={handleToggleEmbedSubtitles}
          onConfirm={() => void handleStartMediaDownload()}
          onClose={() => {
            setMediaInfo(null);
            setMediaHeaders(null);
          }}
        />
      )}

      {settingsOpen && (
        <SettingsModal
          outputDir={outputDir}
          defaultDownloadDir={defaultDownloadDir}
          onOutputDirChange={setOutputDir}
          segmentCount={segmentCount}
          onSegmentCountChange={handleSegmentCountChange}
          speedLimitBps={speedLimitBps}
          onSpeedLimitChange={handleSpeedLimitChange}
          maxConcurrent={maxConcurrent}
          onMaxConcurrentChange={handleMaxConcurrentChange}
          organizeByCategory={organizeByCategory}
          onToggleOrganize={handleToggleOrganize}
          theme={theme}
          onThemeChange={setTheme}
          onClose={() => setSettingsOpen(false)}
        />
      )}
    </div>
  );
}
