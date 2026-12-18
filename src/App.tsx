import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type FormEvent,
} from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import {
  ArrowDownToLine,
  CheckCircle2,
  ClipboardCheck,
  FolderCheck,
  Globe,
  Power,
  Search,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { AboutModal } from "./components/AboutModal";
import { BatchImportModal, extractUrlsFromText } from "./components/BatchImportModal";
import { CATEGORY_LABELS } from "./components/CategoryIcon";
import { ContextMenu } from "./components/ContextMenu";
import { DownloadRow } from "./components/DownloadRow";
import { MediaFormatModal } from "./components/MediaFormatModal";
import { PlaylistModal } from "./components/PlaylistModal";
import { SchedulerModal } from "./components/SchedulerModal";
import { SettingsModal } from "./components/SettingsModal";
import { Sidebar, type NavFilter } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import { UpdateUrlModal } from "./components/UpdateUrlModal";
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
  MiniWindowAction,
  MiniWindowSnapshot,
  PlaylistEntry,
  PlaylistInfo,
  PlaylistQualityPreset,
  PostQueueAction,
  RequestHeaders,
  ScheduleConfig,
  StreamKind,
} from "./types/download";
import { playCompletionChime, sendDesktopNotification } from "./utils/notify";
import { checkForAppUpdate, type AppUpdateStatus } from "./utils/updater";
import "./App.css";

const ORGANIZE_STORAGE_KEY = "splicedm.organizeByCategory";
const SEGMENTS_STORAGE_KEY = "splicedm.segmentCount";
const THEME_STORAGE_KEY = "splicedm.theme";
const SPEED_LIMIT_STORAGE_KEY = "splicedm.speedLimitBps";
const MAX_CONCURRENT_STORAGE_KEY = "splicedm.maxConcurrent";
const EMBED_SUBTITLES_STORAGE_KEY = "splicedm.embedSubtitles";
const SCHEDULE_STORAGE_KEY = "splicedm.schedule";
const NOTIFY_STORAGE_KEY = "splicedm.notify";
const PROXY_STORAGE_KEY = "splicedm.proxyUrl";
const CLIPBOARD_MONITOR_STORAGE_KEY = "splicedm.clipboardMonitor";
const COMPACT_HANDOFF_STORAGE_KEY = "splicedm.compactHandoff";
const AUTO_CLOSE_MINI_STORAGE_KEY = "splicedm.autoCloseMini";
const LAST_UPDATE_CHECK_STORAGE_KEY = "splicedm.lastUpdateCheck";
const UPDATE_CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;

const DOWNLOADABLE_URL_EXT =
  /\.(zip|rar|7z|tar|gz|tgz|bz2|xz|iso|img|exe|msi|dmg|pkg|deb|rpm|appimage|apk|bin|pdf|mp4|mkv|webm|mov|avi|mp3|flac|wav|m4a|m3u8|mpd)(\?|$)/i;

const DEFAULT_SCHEDULE: ScheduleConfig = {
  enabled: false,
  startTime: "01:00",
  stopEnabled: false,
  stopTime: "07:00",
  deferredUrls: [],
  postQueueAction: "none",
};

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
  const [notifyEnabled, setNotifyEnabled] = useState<boolean>(() => {
    try {
      return localStorage.getItem(NOTIFY_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [proxyUrl, setProxyUrl] = useState<string>(() => {
    try {
      return localStorage.getItem(PROXY_STORAGE_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const [clipboardMonitor, setClipboardMonitor] = useState<boolean>(() => {
    try {
      return localStorage.getItem(CLIPBOARD_MONITOR_STORAGE_KEY) === "true";
    } catch {
      return false;
    }
  });
  const [compactHandoff, setCompactHandoff] = useState<boolean>(() => {
    try {
      return localStorage.getItem(COMPACT_HANDOFF_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [autoCloseMini, setAutoCloseMini] = useState<boolean>(() => {
    try {
      return localStorage.getItem(AUTO_CLOSE_MINI_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [miniCompletedIds, setMiniCompletedIds] = useState<string[]>([]);
  const [miniPausedIds, setMiniPausedIds] = useState<string[]>([]);
  const [inspectingUrl, setInspectingUrl] = useState<string | null>(null);
  const [clipboardCandidate, setClipboardCandidate] = useState<string | null>(null);
  const [schedule, setSchedule] = useState<ScheduleConfig>(() => {
    try {
      const raw = localStorage.getItem(SCHEDULE_STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<ScheduleConfig>;
        return {
          enabled: Boolean(parsed.enabled),
          startTime: typeof parsed.startTime === "string" ? parsed.startTime : "01:00",
          stopEnabled: Boolean(parsed.stopEnabled),
          stopTime: typeof parsed.stopTime === "string" ? parsed.stopTime : "07:00",
          deferredUrls: Array.isArray(parsed.deferredUrls)
            ? parsed.deferredUrls.filter((u): u is string => typeof u === "string")
            : [],
          postQueueAction:
            parsed.postQueueAction === "quit" ||
            parsed.postQueueAction === "sleep" ||
            parsed.postQueueAction === "shutdown"
              ? parsed.postQueueAction
              : "none",
        };
      }
    } catch {
      // Ignore malformed saved schedule.
    }
    return DEFAULT_SCHEDULE;
  });

  const [nav, setNav] = useState<NavFilter>({ kind: "status", value: "all" });
  const [searchQuery, setSearchQuery] = useState("");
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [batchModalOpen, setBatchModalOpen] = useState(false);
  const [schedulerOpen, setSchedulerOpen] = useState(false);
  const [editingUrlItemId, setEditingUrlItemId] = useState<string | null>(null);
  const [powerCountdown, setPowerCountdown] = useState<{
    action: Exclude<PostQueueAction, "none">;
    secsLeft: number;
  } | null>(null);
  const [availableUpdate, setAvailableUpdate] = useState<
    Exclude<AppUpdateStatus, { kind: "upToDate" }> | null
  >(null);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateInstallPct, setUpdateInstallPct] = useState<number | null>(null);

  const [downloads, setDownloads] = useState<DownloadItemState[]>([]);
  const [speedHistory, setSpeedHistory] = useState<number[]>(() => Array(28).fill(0));
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    itemId: string;
  } | null>(null);
  const [isDragOver, setIsDragOver] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [toastMessage, setToastMessage] = useState<string | null>(null);
  const [bridgeStatus, setBridgeStatus] = useState<BridgeStatus | null>(null);

  const [detectedStream, setDetectedStream] = useState<StreamKind | null>(null);
  const [isPlaylist, setIsPlaylist] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [mediaInfo, setMediaInfo] = useState<MediaInfo | null>(null);
  const [playlistInfo, setPlaylistInfo] = useState<PlaylistInfo | null>(null);
  const [mediaHeaders, setMediaHeaders] = useState<RequestHeaders | null>(null);
  const [selectedFormatId, setSelectedFormatId] = useState<string>("");

  const urlInputRef = useRef<HTMLInputElement | null>(null);
  const urlRef = useRef(url);
  const outputDirRef = useRef(outputDir);
  const segmentCountRef = useRef(segmentCount);
  const organizeRef = useRef(organizeByCategory);
  const notifyRef = useRef(notifyEnabled);
  const toastTimerRef = useRef<number | null>(null);
  const dragDepthRef = useRef(0);
  const aggregateSpeedRef = useRef(0);
  const lastClipboardSeenRef = useRef<string>("");
  const handledHandoffIdsRef = useRef<Set<string>>(new Set());
  const lastStartFiredRef = useRef<string>("");
  const lastStopFiredRef = useRef<string>("");
  const hadActiveForPowerActionRef = useRef<boolean>(false);
  urlRef.current = url;
  outputDirRef.current = outputDir;
  segmentCountRef.current = segmentCount;
  organizeRef.current = organizeByCategory;
  notifyRef.current = notifyEnabled;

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

  function handleToggleNotify(checked: boolean) {
    setNotifyEnabled(checked);
    try {
      localStorage.setItem(NOTIFY_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
  }

  function handleToggleClipboardMonitor(checked: boolean) {
    setClipboardMonitor(checked);
    if (!checked) setClipboardCandidate(null);
    try {
      localStorage.setItem(CLIPBOARD_MONITOR_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
  }

  function handleToggleCompactHandoff(checked: boolean) {
    setCompactHandoff(checked);
    try {
      localStorage.setItem(COMPACT_HANDOFF_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
    void invoke("set_compact_handoff_mode", { enabled: checked }).catch(() => {});
  }

  function handleToggleAutoCloseMini(checked: boolean) {
    setAutoCloseMini(checked);
    try {
      localStorage.setItem(AUTO_CLOSE_MINI_STORAGE_KEY, String(checked));
    } catch {
      // Ignore storage errors.
    }
  }

  const markMiniCompleted = useCallback((downloadId: string) => {
    setMiniPausedIds((prev) => prev.filter((id) => id !== downloadId));
    setMiniCompletedIds((prev) =>
      prev.includes(downloadId) ? prev : [downloadId, ...prev.slice(0, 9)],
    );
  }, []);

  async function handleProxyUrlApply(rawProxy: string) {
    const trimmed = rawProxy.trim();
    const applied = await invoke<string | null>("set_proxy_url", {
      proxyUrl: trimmed || null,
    });
    const nextVal = applied ?? "";
    setProxyUrl(nextVal);
    try {
      if (nextVal) localStorage.setItem(PROXY_STORAGE_KEY, nextVal);
      else localStorage.removeItem(PROXY_STORAGE_KEY);
    } catch {
      // Ignore storage errors.
    }
  }

  const updateSchedule = useCallback((next: ScheduleConfig) => {
    setSchedule(next);
    try {
      localStorage.setItem(SCHEDULE_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Ignore storage errors.
    }
  }, []);

  const showToast = useCallback((message: string) => {
    setToastMessage(message);
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToastMessage(null);
    }, 4000);
  }, []);

  const notifyDownloadCompleted = useCallback(
    (fileName: string) => {
      if (!notifyRef.current) return;
      playCompletionChime();
      sendDesktopNotification("Download Complete — SpliceDM", fileName);
      showToast(`Completed: ${fileName}`);
    },
    [showToast],
  );

  const copyTextWithToast = useCallback(
    async (text: string, label: string) => {
      try {
        await navigator.clipboard.writeText(text);
        showToast(`${label} copied to clipboard`);
      } catch {
        setFormError("Clipboard access denied.");
      }
    },
    [showToast],
  );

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
              totalBytes: prev?.totalBytes ?? null,
              bytesDownloaded: prev?.bytesDownloaded ?? 0,
              speedBps: 0,
              elapsedMs: null,
              supportsRanges: true,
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
              supportsRanges: true,
              stageLabel:
                message.data.stage === "video"
                  ? "yt-dlp · video"
                  : message.data.stage === "audio"
                    ? "yt-dlp · audio"
                    : "yt-dlp · stream",
              status: "downloading",
            }));
            break;
          case "paused":
            upsertDownload(downloadId, (prev) => ({
              ...(prev as DownloadItemState),
              bytesDownloaded: message.data.bytesDownloaded,
              totalBytes: message.data.totalBytes ?? prev?.totalBytes ?? null,
              supportsRanges: true,
              speedBps: 0,
              stageLabel: "yt-dlp · paused",
              status: "paused",
              errorMessage: null,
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
        notifyDownloadCompleted(result.fileName);
        markMiniCompleted(downloadId);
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
    [attachHttpEventChannel, notifyDownloadCompleted, upsertDownload],
  );

  const handleInspectPlaylist = useCallback(
    async (targetUrl?: string, headers?: RequestHeaders | null) => {
      const trimmed = (targetUrl ?? urlRef.current).trim();
      if (!trimmed) return;

      setFormError(null);
      setInspecting(true);
      setPlaylistInfo(null);
      setMediaInfo(null);
      setMediaHeaders(headers ?? null);

      try {
        const info = await invoke<PlaylistInfo>("inspect_playlist", {
          url: trimmed,
          headers: headers ?? null,
        });
        if (info.entries.length === 0) {
          setFormError("No downloadable entries found in that playlist.");
        } else {
          setPlaylistInfo(info);
        }
      } catch (err) {
        setFormError(extractErrorMessage(err));
      } finally {
        setInspecting(false);
      }
    },
    [],
  );

  const handleInspectMedia = useCallback(
    async (targetUrl?: string, headers?: RequestHeaders | null) => {
      const trimmed = (targetUrl ?? urlRef.current).trim();
      if (!trimmed) return;

      setFormError(null);
      setInspecting(true);
      setInspectingUrl(trimmed);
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
        setInspectingUrl(null);
      }
    },
    [],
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

    // Sync persisted engine limits, proxy, and compact handoff pref to Rust on startup.
    void invoke("set_speed_limit", { bytesPerSec: speedLimitBps }).catch(() => {});
    void invoke("set_max_concurrent_downloads", { maxConcurrent }).catch(() => {});
    void invoke("set_compact_handoff_mode", { enabled: compactHandoff }).catch(() => {});
    if (proxyUrl.trim()) {
      void invoke("set_proxy_url", { proxyUrl: proxyUrl.trim() }).catch(() => {});
    }

    // Silent background update check (throttled to at most once every 24 hours).
    let lastChecked = 0;
    try {
      lastChecked = Number(localStorage.getItem(LAST_UPDATE_CHECK_STORAGE_KEY) ?? "0");
    } catch {
      lastChecked = 0;
    }
    if (!Number.isFinite(lastChecked) || Date.now() - lastChecked >= UPDATE_CHECK_INTERVAL_MS) {
      try {
        localStorage.setItem(LAST_UPDATE_CHECK_STORAGE_KEY, String(Date.now()));
      } catch {
        // Ignore storage errors.
      }
      void checkForAppUpdate()
        .then((status) => {
          if (status.kind !== "upToDate") {
            setAvailableUpdate(status);
          }
        })
        .catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    let disposed = false;

    const processHandoff = (handoff: BrowserHandoffEvent) => {
      if (handledHandoffIdsRef.current.has(handoff.handoffId)) {
        return;
      }
      handledHandoffIdsRef.current.add(handoff.handoffId);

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
    };

    const unlistenHandoff = listen<BrowserHandoffEvent>("browser-handoff", (event) => {
      processHandoff(event.payload);
    });

    // After attaching the live listener, atomically mark the frontend ready and drain
    // any cold-start handoffs buffered while SpliceDM was auto-launching.
    void unlistenHandoff.then(async () => {
      if (disposed) return;
      try {
        const buffered = await invoke<BrowserHandoffEvent[]>("take_pending_handoffs");
        if (!disposed) {
          for (const handoff of buffered) {
            processHandoff(handoff);
          }
        }
      } catch {
        // Ignore if unavailable outside Tauri runtime.
      }
    });

    const unlistenStatus = listen<boolean>("bridge-extension-status", (event) => {
      setBridgeStatus((prev) =>
        prev ? { ...prev, extensionConnected: event.payload } : prev,
      );
    });

    return () => {
      disposed = true;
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
        setAboutOpen(false);
        setBatchModalOpen(false);
        setSchedulerOpen(false);
        setEditingUrlItemId(null);
        setContextMenu(null);
        setMediaInfo(null);
        setPlaylistInfo(null);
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
      setIsPlaylist(false);
      return;
    }

    let cancelled = false;
    Promise.all([
      invoke<StreamKind | null>("detect_stream_url", { url: trimmed }).catch(() => null),
      invoke<boolean>("is_playlist_url", { url: trimmed }).catch(() => false),
    ]).then(([kind, playlist]) => {
      if (!cancelled) {
        setDetectedStream(kind);
        setIsPlaylist(playlist);
      }
    });

    return () => {
      cancelled = true;
    };
  }, [url]);

  const dispatchMediaStream = useCallback(
    async (params: {
      url: string;
      title: string;
      formatId: string;
      needsAudioMerge: boolean;
      preferredExt: string | null;
      headers: RequestHeaders | null;
      isAudioOnly: boolean;
      embedSubs: boolean;
      estimatedBytes?: number | null;
    }) => {
      const initialCategory: FileCategory = params.isAudioOnly ? "audio" : "video";
      const downloadId = crypto.randomUUID();
      const onEvent = attachMediaEventChannel(downloadId);

      upsertDownload(downloadId, () => ({
        id: downloadId,
        kind: "media",
        category: initialCategory,
        url: params.url,
        fileName: params.title,
        outputPath: null,
        totalBytes: params.estimatedBytes ?? null,
        bytesDownloaded: 0,
        speedBps: 0,
        elapsedMs: null,
        supportsRanges: true,
        segmentCount: 1,
        segments: [],
        stageLabel: "Starting yt-dlp...",
        status: "connecting",
        errorMessage: null,
      }));

      try {
        const result = await invoke<MediaDownloadResult>("download_media_stream", {
          url: params.url,
          outputDir: outputDirRef.current.trim() || null,
          downloadId,
          formatId: params.formatId,
          audioFormatId: null,
          needsAudioMerge: params.needsAudioMerge,
          title: params.title,
          preferredExt: params.preferredExt,
          headers: params.headers,
          isAudioOnly: params.isAudioOnly,
          organizeByCategory: organizeRef.current,
          embedSubtitles: !params.isAudioOnly && params.embedSubs,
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
        notifyDownloadCompleted(result.fileName);
        markMiniCompleted(downloadId);
      } catch (err) {
        const payload = err as Partial<DownloadErrorPayload>;
        if (payload?.code === "PAUSED") {
          upsertDownload(downloadId, (prev) => ({
            ...(prev as DownloadItemState),
            supportsRanges: true,
            speedBps: 0,
            stageLabel: "yt-dlp · paused",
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
    },
    [attachMediaEventChannel, notifyDownloadCompleted, upsertDownload],
  );

  async function handleStartMediaDownload() {
    if (!mediaInfo) return;

    const chosen = mediaInfo.formats.find((f) => f.formatId === selectedFormatId);
    const isAudioOnly = Boolean(chosen && !chosen.hasVideo && chosen.hasAudio);
    const targetInfo = mediaInfo;
    const targetHeaders = mediaHeaders;
    setMediaInfo(null);
    setMediaHeaders(null);
    setUrl("");

    await dispatchMediaStream({
      url: targetInfo.url,
      title: targetInfo.title,
      formatId: chosen?.formatId ?? "best",
      needsAudioMerge: chosen?.needsAudioMerge ?? false,
      preferredExt: chosen?.ext ?? null,
      headers: targetHeaders,
      isAudioOnly,
      embedSubs: embedSubtitles,
      estimatedBytes: chosen?.filesizeApprox ?? null,
    });
  }

  function handleQueuePlaylistEntries(
    entries: PlaylistEntry[],
    quality: PlaylistQualityPreset,
  ) {
    const targetHeaders = mediaHeaders;
    setPlaylistInfo(null);
    setMediaHeaders(null);
    setUrl("");

    const formatId =
      quality === "audio"
        ? "bestaudio[ext=m4a]/bestaudio"
        : quality === "1080p"
          ? "bestvideo[height<=1080][ext=mp4]/bestvideo[height<=1080]/bestvideo"
          : quality === "720p"
            ? "bestvideo[height<=720][ext=mp4]/bestvideo[height<=720]/bestvideo"
            : "bestvideo";
    const isAudioOnly = quality === "audio";
    const needsAudioMerge = !isAudioOnly;
    const preferredExt = isAudioOnly ? "m4a" : "mp4";

    for (const entry of entries) {
      void dispatchMediaStream({
        url: entry.url,
        title: `${String(entry.index).padStart(2, "0")} - ${entry.title}`,
        formatId,
        needsAudioMerge,
        preferredExt,
        headers: targetHeaders,
        isAudioOnly,
        embedSubs: embedSubtitles,
      });
    }
  }

  const dispatchBatchUrls = useCallback(
    async (urls: string[]) => {
      for (const targetUrl of urls) {
        const streamKind = await invoke<StreamKind | null>("detect_stream_url", {
          url: targetUrl,
        }).catch(() => null);
        if (streamKind) {
          void dispatchMediaStream({
            url: targetUrl,
            title: targetUrl,
            formatId: "best",
            needsAudioMerge: false,
            preferredExt: "mp4",
            headers: null,
            isAudioOnly: false,
            embedSubs: embedSubtitles,
          });
        } else {
          void triggerHttpDownload(targetUrl);
        }
      }
    },
    [dispatchMediaStream, embedSubtitles, triggerHttpDownload],
  );

  async function handleFormSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedUrl = url.trim();
    if (!trimmedUrl) return;

    if (isPlaylist) {
      await handleInspectPlaylist(trimmedUrl);
      return;
    }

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
    const targetItem = downloads.find((d) => d.id === downloadId);

    if (targetItem?.kind === "media") {
      const onEvent = attachMediaEventChannel(downloadId);
      upsertDownload(downloadId, (prev) => ({
        ...(prev as DownloadItemState),
        stageLabel: "Resuming yt-dlp...",
        status: "connecting",
        errorMessage: null,
      }));

      try {
        const result = await invoke<MediaDownloadResult>("resume_media_download", {
          downloadId,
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
        notifyDownloadCompleted(result.fileName);
        markMiniCompleted(downloadId);
      } catch (err) {
        const payload = err as Partial<DownloadErrorPayload>;
        if (payload?.code === "PAUSED") {
          upsertDownload(downloadId, (prev) => ({
            ...(prev as DownloadItemState),
            supportsRanges: true,
            speedBps: 0,
            stageLabel: "yt-dlp · paused",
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
      return;
    }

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
      notifyDownloadCompleted(result.fileName);
      markMiniCompleted(downloadId);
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

  async function handleForceStart(downloadId: string) {
    try {
      await invoke("force_start_download", { downloadId });
    } catch (err) {
      setFormError(extractErrorMessage(err));
    }
  }

  async function handleUpdateDownloadUrl(
    downloadId: string,
    newUrl: string,
    resumeImmediately: boolean,
  ) {
    const savedUrl = await invoke<string>("update_download_url", {
      downloadId,
      newUrl,
    });
    upsertDownload(downloadId, (prev) => ({
      ...(prev as DownloadItemState),
      url: savedUrl,
      status: prev?.status === "failed" ? "paused" : (prev?.status ?? "paused"),
      errorMessage: null,
    }));
    showToast("Download URL updated — partial progress preserved");
    if (resumeImmediately) {
      void handleResume(downloadId);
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

  const handlePauseAll = useCallback(() => {
    downloads
      .filter(
        (d) =>
          (d.status === "downloading" || d.status === "recovering") &&
          (d.kind === "media" || d.supportsRanges),
      )
      .forEach((d) => {
        void handlePause(d.id);
      });
  }, [downloads]);

  const handleResumeAll = useCallback(() => {
    downloads
      .filter(
        (d) =>
          d.status === "paused" &&
          ((d.kind === "http" && d.supportsRanges && d.segments.length > 0) ||
            (d.kind === "media" && d.supportsRanges)),
      )
      .forEach((d) => {
        void handleResume(d.id);
      });
  }, [downloads]);

  const runDeferredScheduleQueue = useCallback(() => {
    const urls = schedule.deferredUrls;
    if (urls.length > 0) {
      updateSchedule({ ...schedule, deferredUrls: [] });
      void dispatchBatchUrls(urls);
    }
  }, [dispatchBatchUrls, schedule, updateSchedule]);

  // Scheduler clock: checks every 10 seconds for start/stop window triggers.
  useEffect(() => {
    if (!schedule.enabled) return;

    const tick = () => {
      const now = new Date();
      const hh = String(now.getHours()).padStart(2, "0");
      const mm = String(now.getMinutes()).padStart(2, "0");
      const currentHm = `${hh}:${mm}`;
      const dayMinuteKey = `${now.toDateString()}-${currentHm}`;

      if (currentHm === schedule.startTime && lastStartFiredRef.current !== dayMinuteKey) {
        lastStartFiredRef.current = dayMinuteKey;
        runDeferredScheduleQueue();
        handleResumeAll();
      }

      if (
        schedule.stopEnabled &&
        currentHm === schedule.stopTime &&
        lastStopFiredRef.current !== dayMinuteKey
      ) {
        lastStopFiredRef.current = dayMinuteKey;
        handlePauseAll();
      }
    };

    const interval = window.setInterval(tick, 10_000);
    return () => window.clearInterval(interval);
  }, [handlePauseAll, handleResumeAll, runDeferredScheduleQueue, schedule]);

  // Rolling 1-second speed sampler for the sidebar throughput sparkline.
  useEffect(() => {
    const id = window.setInterval(() => {
      const currentSpeed = aggregateSpeedRef.current;
      setSpeedHistory((prev) => {
        if (currentSpeed === 0 && prev[prev.length - 1] === 0 && prev.every((v) => v === 0)) {
          return prev;
        }
        return [...prev.slice(1), currentSpeed];
      });
    }, 1000);
    return () => window.clearInterval(id);
  }, []);

  // Optional smart clipboard URL monitor: checks on focus + gentle poll while focused.
  useEffect(() => {
    if (!clipboardMonitor) return;

    const inspectClipboard = async () => {
      if (!document.hasFocus()) return;
      try {
        const text = (await navigator.clipboard.readText()).trim();
        if (!text || text === lastClipboardSeenRef.current) return;
        if (!/^https?:\/\/\S+$/i.test(text)) return;

        lastClipboardSeenRef.current = text;
        const alreadyKnown = downloads.some((d) => d.url === text);
        if (alreadyKnown) return;

        const isDirectFile = DOWNLOADABLE_URL_EXT.test(text);
        if (isDirectFile) {
          setClipboardCandidate(text);
          return;
        }

        const [playlist, stream] = await Promise.all([
          invoke<boolean>("is_playlist_url", { url: text }).catch(() => false),
          invoke<StreamKind | null>("detect_stream_url", { url: text }).catch(() => null),
        ]);
        if (playlist || stream) {
          setClipboardCandidate(text);
        }
      } catch {
        // Clipboard permission denied or unavailable.
      }
    };

    const onFocus = () => {
      void inspectClipboard();
    };
    window.addEventListener("focus", onFocus);
    const timer = window.setInterval(() => {
      void inspectClipboard();
    }, 3000);
    return () => {
      window.removeEventListener("focus", onFocus);
      window.clearInterval(timer);
    };
  }, [clipboardMonitor, downloads]);

  async function handleAcceptClipboardUrl() {
    if (!clipboardCandidate) return;
    const target = clipboardCandidate;
    setClipboardCandidate(null);

    const [playlist, streamKind] = await Promise.all([
      invoke<boolean>("is_playlist_url", { url: target }).catch(() => false),
      invoke<StreamKind | null>("detect_stream_url", { url: target }).catch(() => null),
    ]);
    if (playlist) {
      await handleInspectPlaylist(target);
    } else if (streamKind) {
      await handleInspectMedia(target);
    } else {
      await triggerHttpDownload(target);
    }
  }

  function handleWindowDragEnter(e: DragEvent<HTMLDivElement>) {
    if (!e.dataTransfer.types.includes("text/uri-list") && !e.dataTransfer.types.includes("text/plain")) {
      return;
    }
    e.preventDefault();
    dragDepthRef.current += 1;
    setIsDragOver(true);
  }

  function handleWindowDragOver(e: DragEvent<HTMLDivElement>) {
    if (!isDragOver) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  }

  function handleWindowDragLeave(e: DragEvent<HTMLDivElement>) {
    if (!isDragOver) return;
    e.preventDefault();
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) {
      setIsDragOver(false);
    }
  }

  async function handleWindowDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    dragDepthRef.current = 0;
    setIsDragOver(false);

    const raw =
      e.dataTransfer.getData("text/uri-list") || e.dataTransfer.getData("text/plain") || "";
    const droppedUrls = extractUrlsFromText(raw);
    if (droppedUrls.length === 0) return;

    if (droppedUrls.length === 1) {
      const single = droppedUrls[0];
      const [playlist, streamKind] = await Promise.all([
        invoke<boolean>("is_playlist_url", { url: single }).catch(() => false),
        invoke<StreamKind | null>("detect_stream_url", { url: single }).catch(() => null),
      ]);
      if (playlist) {
        await handleInspectPlaylist(single);
      } else if (streamKind) {
        await handleInspectMedia(single);
      } else {
        await triggerHttpDownload(single);
      }
      return;
    }

    await dispatchBatchUrls(droppedUrls);
    showToast(`Queued ${droppedUrls.length} dropped links`);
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
          (item.status === "downloading" || item.status === "recovering") &&
          (item.kind === "media" || item.supportsRanges)
        ) {
          canPauseAll = true;
        }
      } else if (item.status === "paused") {
        pausedCount += 1;
        if (
          (item.kind === "http" && item.supportsRanges && item.segments.length > 0) ||
          (item.kind === "media" && item.supportsRanges)
        ) {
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

  aggregateSpeedRef.current = stats.aggregateSpeedBps;

  // Trigger a 15-second cancelable countdown when the last active download finishes
  // and a Post-Queue Power Action (Quit / Sleep / Shut Down) is armed.
  useEffect(() => {
    const action = schedule.postQueueAction ?? "none";
    if (stats.activeCount > 0) {
      hadActiveForPowerActionRef.current = true;
      if (powerCountdown) {
        setPowerCountdown(null);
      }
      return;
    }

    if (hadActiveForPowerActionRef.current && action !== "none") {
      hadActiveForPowerActionRef.current = false;
      setPowerCountdown({ action, secsLeft: 15 });
      void invoke("open_main_from_mini").catch(() => {});
    }
  }, [stats.activeCount, schedule.postQueueAction, powerCountdown]);

  useEffect(() => {
    if (!powerCountdown) return;
    if (powerCountdown.secsLeft <= 0) {
      const actionToRun = powerCountdown.action;
      setPowerCountdown(null);
      updateSchedule({ ...schedule, postQueueAction: "none" });
      void invoke("execute_post_queue_action", { action: actionToRun }).catch((err) => {
        setFormError(extractErrorMessage(err));
      });
      return;
    }

    const timer = window.setTimeout(() => {
      setPowerCountdown((prev) =>
        prev ? { ...prev, secsLeft: prev.secsLeft - 1 } : null,
      );
    }, 1000);
    return () => window.clearTimeout(timer);
  }, [powerCountdown, schedule, updateSchedule]);

  // Build snapshot for the compact floating mini-window and sync it reactively.
  const miniSnapshot: MiniWindowSnapshot = useMemo(() => {
    const activeItems = downloads.filter(isItemActive);
    const pausedItems = miniPausedIds
      .map((id) => downloads.find((d) => d.id === id && d.status === "paused"))
      .filter((d): d is DownloadItemState => Boolean(d));
    const recentCompleted = miniCompletedIds
      .map((id) => downloads.find((d) => d.id === id && d.status === "completed"))
      .filter((d): d is DownloadItemState => Boolean(d));
    return {
      theme,
      activeItems,
      pausedItems,
      recentCompleted,
      inspecting,
      inspectingUrl,
      mediaInfo,
      selectedFormatId,
      embedSubtitles,
      aggregateSpeedBps: stats.aggregateSpeedBps,
      autoCloseMini,
      formError,
    };
  }, [
    autoCloseMini,
    downloads,
    embedSubtitles,
    formError,
    inspecting,
    inspectingUrl,
    mediaInfo,
    miniCompletedIds,
    miniPausedIds,
    selectedFormatId,
    stats.aggregateSpeedBps,
    theme,
  ]);

  const miniSnapshotRef = useRef<MiniWindowSnapshot>(miniSnapshot);
  miniSnapshotRef.current = miniSnapshot;

  const miniHandlersRef = useRef({
    confirmMediaFormat: () => void handleStartMediaDownload(),
    cancelMediaFormat: () => {
      setMediaInfo(null);
      setMediaHeaders(null);
    },
    pauseFromMini: (downloadId: string) => {
      setMiniPausedIds((prev) => (prev.includes(downloadId) ? prev : [downloadId, ...prev]));
      void handlePause(downloadId);
    },
    resumeFromMini: (downloadId: string) => {
      setMiniPausedIds((prev) => prev.filter((id) => id !== downloadId));
      void handleResume(downloadId);
    },
    toggleEmbedSubtitles: handleToggleEmbedSubtitles,
  });
  miniHandlersRef.current = {
    confirmMediaFormat: () => void handleStartMediaDownload(),
    cancelMediaFormat: () => {
      setMediaInfo(null);
      setMediaHeaders(null);
    },
    pauseFromMini: (downloadId: string) => {
      setMiniPausedIds((prev) => (prev.includes(downloadId) ? prev : [downloadId, ...prev]));
      void handlePause(downloadId);
    },
    resumeFromMini: (downloadId: string) => {
      setMiniPausedIds((prev) => prev.filter((id) => id !== downloadId));
      void handleResume(downloadId);
    },
    toggleEmbedSubtitles: handleToggleEmbedSubtitles,
  };

  // Throttled broadcast of mini-window snapshots (immediate when structure/modals change).
  const lastMiniEmitRef = useRef<number>(0);
  const pendingMiniTimerRef = useRef<number | null>(null);
  const lastMiniStructuralKeyRef = useRef<string>("");

  useEffect(() => {
    const structuralKey = [
      miniSnapshot.theme,
      miniSnapshot.inspecting ? "1" : "0",
      miniSnapshot.mediaInfo?.url ?? "",
      miniSnapshot.selectedFormatId,
      miniSnapshot.embedSubtitles ? "1" : "0",
      miniSnapshot.autoCloseMini ? "1" : "0",
      miniSnapshot.formError ?? "",
      miniSnapshot.activeItems.map((i) => `${i.id}:${i.status}`).join(","),
      miniSnapshot.pausedItems.map((i) => i.id).join(","),
      miniSnapshot.recentCompleted.map((i) => i.id).join(","),
    ].join("|");

    const isStructuralChange = structuralKey !== lastMiniStructuralKeyRef.current;
    lastMiniStructuralKeyRef.current = structuralKey;

    const emitNow = () => {
      lastMiniEmitRef.current = Date.now();
      void emitTo("mini", "mini-state", miniSnapshotRef.current).catch(() => {});
    };

    const elapsed = Date.now() - lastMiniEmitRef.current;
    if (isStructuralChange || elapsed >= 120) {
      if (pendingMiniTimerRef.current !== null) {
        window.clearTimeout(pendingMiniTimerRef.current);
        pendingMiniTimerRef.current = null;
      }
      emitNow();
    } else if (pendingMiniTimerRef.current === null) {
      pendingMiniTimerRef.current = window.setTimeout(() => {
        pendingMiniTimerRef.current = null;
        emitNow();
      }, 120 - elapsed);
    }
  }, [miniSnapshot]);

  useEffect(() => {
    return () => {
      if (pendingMiniTimerRef.current !== null) {
        window.clearTimeout(pendingMiniTimerRef.current);
      }
    };
  }, []);

  // Listen for actions dispatched from the compact floating mini-window.
  useEffect(() => {
    const unlistenPromise = listen<MiniWindowAction>("mini-action", (event) => {
      const action = event.payload;
      switch (action.type) {
        case "requestSync":
          void emitTo("mini", "mini-state", miniSnapshotRef.current).catch(() => {});
          break;
        case "selectFormat":
          setSelectedFormatId(action.formatId);
          break;
        case "toggleEmbedSubtitles":
          miniHandlersRef.current.toggleEmbedSubtitles(action.checked);
          break;
        case "confirmMediaFormat":
          miniHandlersRef.current.confirmMediaFormat();
          break;
        case "cancelMediaFormat":
          miniHandlersRef.current.cancelMediaFormat();
          break;
        case "pauseFromMini":
          miniHandlersRef.current.pauseFromMini(action.downloadId);
          break;
        case "resumeFromMini":
          miniHandlersRef.current.resumeFromMini(action.downloadId);
          break;
        case "dismissPaused":
          setMiniPausedIds((prev) => prev.filter((id) => id !== action.downloadId));
          break;
        case "dismissRecent":
          setMiniCompletedIds((prev) => prev.filter((id) => id !== action.downloadId));
          break;
        case "clearFormError":
          setFormError(null);
          break;
      }
    });

    return () => {
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  const contextMenuItem = contextMenu
    ? downloads.find((d) => d.id === contextMenu.itemId) ?? null
    : null;
  const editingUrlItem = editingUrlItemId
    ? downloads.find((d) => d.id === editingUrlItemId) ?? null
    : null;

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
    <div
      className="app-shell"
      onDragEnter={handleWindowDragEnter}
      onDragOver={handleWindowDragOver}
      onDragLeave={handleWindowDragLeave}
      onDrop={(e) => void handleWindowDrop(e)}
    >
      <Sidebar
        nav={nav}
        onSelectNav={setNav}
        totalCount={downloads.length}
        activeCount={stats.activeCount}
        pausedCount={stats.pausedCount}
        completedCount={stats.completedCount}
        categoryCounts={stats.categoryCounts}
        aggregateSpeedBps={stats.aggregateSpeedBps}
        speedHistory={speedHistory}
        speedLimitBps={speedLimitBps}
        onSpeedLimitChange={handleSpeedLimitChange}
        bridgeStatus={bridgeStatus}
        onOpenAbout={() => setAboutOpen(true)}
      />

      <div className="workspace">
        <TopBar
          url={url}
          onUrlChange={setUrl}
          urlInputRef={urlInputRef}
          detectedStream={detectedStream}
          isPlaylist={isPlaylist}
          inspecting={inspecting}
          onSubmit={handleFormSubmit}
          onForceInspect={() => void handleInspectMedia()}
          onInspectPlaylist={() => void handleInspectPlaylist()}
          onOpenBatchImport={() => setBatchModalOpen(true)}
          onOpenScheduler={() => setSchedulerOpen(true)}
          scheduleActive={schedule.enabled || (schedule.postQueueAction ?? "none") !== "none"}
          scheduledCount={schedule.deferredUrls.length}
          canPauseAll={stats.canPauseAll}
          canResumeAll={stats.canResumeAll}
          onPauseAll={handlePauseAll}
          onResumeAll={handleResumeAll}
          theme={theme}
          onToggleTheme={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
          onOpenSettings={() => setSettingsOpen(true)}
        />

        <main className="workspace-content">
          {availableUpdate && (
            <div className="banner-clipboard" role="status">
              <div className="banner-clipboard-info">
                <Sparkles size={15} />
                <span>
                  <strong>SpliceDM v{availableUpdate.version}</strong> is available
                  {availableUpdate.kind === "signed"
                    ? " (signed in-app update ready)"
                    : " on GitHub Releases"}
                </span>
              </div>
              <div className="banner-clipboard-actions">
                {availableUpdate.kind === "signed" ? (
                  <button
                    type="button"
                    className="btn-primary btn-xs"
                    disabled={installingUpdate}
                    onClick={() => {
                      if (stats.activeCount > 0) {
                        setFormError(
                          `Pause or finish ${stats.activeCount} active transfer(s) before installing update.`,
                        );
                        return;
                      }
                      setInstallingUpdate(true);
                      void availableUpdate
                        .install((pct) => setUpdateInstallPct(pct))
                        .catch((err) => {
                          setFormError(extractErrorMessage(err));
                          setInstallingUpdate(false);
                        });
                    }}
                  >
                    {installingUpdate
                      ? updateInstallPct !== null
                        ? `Installing (${updateInstallPct}%)...`
                        : "Installing..."
                      : "Install & Restart"}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn-primary btn-xs"
                    onClick={() =>
                      void invoke("open_external_url", {
                        url: availableUpdate.releaseUrl,
                      }).catch(() => {})
                    }
                  >
                    Download Release
                  </button>
                )}
                <button
                  type="button"
                  className="btn-subtle"
                  disabled={installingUpdate}
                  onClick={() => setAvailableUpdate(null)}
                >
                  Later
                </button>
              </div>
            </div>
          )}
          {powerCountdown && (
            <div className="banner-clipboard" role="alert">
              <div className="banner-clipboard-info">
                <Power size={15} />
                <span>
                  All transfers finished —{" "}
                  <strong>
                    {powerCountdown.action === "quit"
                      ? "quitting SpliceDM"
                      : powerCountdown.action === "sleep"
                        ? "putting computer to sleep"
                        : "shutting down computer"}
                  </strong>{" "}
                  in <strong>{powerCountdown.secsLeft}s</strong>
                </span>
              </div>
              <div className="banner-clipboard-actions">
                <button
                  type="button"
                  className="btn-primary btn-xs"
                  onClick={() => {
                    setPowerCountdown(null);
                    updateSchedule({ ...schedule, postQueueAction: "none" });
                  }}
                >
                  Cancel Action
                </button>
              </div>
            </div>
          )}
          {clipboardCandidate && (
            <div className="banner-clipboard" role="status">
              <div className="banner-clipboard-info">
                <ClipboardCheck size={15} />
                <span className="banner-clipboard-url" title={clipboardCandidate}>
                  Clipboard link: <strong>{clipboardCandidate}</strong>
                </span>
              </div>
              <div className="banner-clipboard-actions">
                <button
                  type="button"
                  className="btn-primary btn-xs"
                  onClick={() => void handleAcceptClipboardUrl()}
                >
                  Download
                </button>
                <button
                  type="button"
                  className="btn-subtle"
                  onClick={() => setClipboardCandidate(null)}
                >
                  Dismiss
                </button>
              </div>
            </div>
          )}
          {toastMessage && (
            <div className="banner-toast" role="status">
              <CheckCircle2 size={14} />
              <span>{toastMessage}</span>
            </div>
          )}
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
              <div className="search-wrap">
                <Search size={13} className="search-icon" />
                <input
                  type="text"
                  className="search-input"
                  placeholder="Filter downloads..."
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                />
                {searchQuery && (
                  <button
                    type="button"
                    className="search-clear"
                    onClick={() => setSearchQuery("")}
                    aria-label="Clear filter"
                  >
                    <X size={12} />
                  </button>
                )}
              </div>

              <span className="section-hint" title={outputDir}>
                {organizeByCategory ? "Auto-sorted" : "Flat"} · {segmentCount}x · max{" "}
                {maxConcurrent}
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
                  onForceStart={() => void handleForceStart(item.id)}
                  onCancel={() => void handleCancel(item.id)}
                  onOpenFile={(path) => void handleOpenFile(path)}
                  onReveal={(path) => void handleRevealInFolder(path)}
                  onEditUrl={() => setEditingUrlItemId(item.id)}
                  onDelete={() => void handleDelete(item)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setContextMenu({ x: e.clientX, y: e.clientY, itemId: item.id });
                  }}
                />
              ))}
            </div>
          )}
        </main>
      </div>

      {isDragOver && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-overlay-card">
            <div className="drop-overlay-icon">
              <ArrowDownToLine size={28} />
            </div>
            <h3>Drop link to download with SpliceDM</h3>
            <p>Supports direct files, YouTube videos &amp; playlists, HLS, DASH, or multiple links</p>
          </div>
        </div>
      )}

      {contextMenu && contextMenuItem && (
        <ContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          item={contextMenuItem}
          expanded={expandedIds.has(contextMenuItem.id)}
          onClose={() => setContextMenu(null)}
          onPause={() => void handlePause(contextMenuItem.id)}
          onResume={() => void handleResume(contextMenuItem.id)}
          onForceStart={() => void handleForceStart(contextMenuItem.id)}
          onCancel={() => void handleCancel(contextMenuItem.id)}
          onOpenFile={(path) => void handleOpenFile(path)}
          onReveal={(path) => void handleRevealInFolder(path)}
          onToggleExpand={() => toggleExpand(contextMenuItem.id)}
          onCopyUrl={(u) => void copyTextWithToast(u, "Source URL")}
          onCopyPath={(p) => void copyTextWithToast(p, "File path")}
          onEditUrl={() => setEditingUrlItemId(contextMenuItem.id)}
          onDelete={() => void handleDelete(contextMenuItem)}
        />
      )}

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

      {playlistInfo && (
        <PlaylistModal
          playlist={playlistInfo}
          embedSubtitles={embedSubtitles}
          onToggleEmbedSubtitles={handleToggleEmbedSubtitles}
          onConfirm={handleQueuePlaylistEntries}
          onClose={() => {
            setPlaylistInfo(null);
            setMediaHeaders(null);
          }}
        />
      )}

      {batchModalOpen && (
        <BatchImportModal
          scheduleEnabled={schedule.enabled}
          scheduleStartTime={schedule.startTime}
          onQueueNow={(urls) => {
            setBatchModalOpen(false);
            void dispatchBatchUrls(urls);
          }}
          onQueueScheduled={(urls) => {
            const merged = Array.from(new Set([...schedule.deferredUrls, ...urls]));
            updateSchedule({ ...schedule, deferredUrls: merged });
            setBatchModalOpen(false);
            setSchedulerOpen(true);
          }}
          onClose={() => setBatchModalOpen(false)}
        />
      )}

      {schedulerOpen && (
        <SchedulerModal
          schedule={schedule}
          onChangeSchedule={updateSchedule}
          notifyEnabled={notifyEnabled}
          onToggleNotify={handleToggleNotify}
          onRunDeferredNow={() => {
            runDeferredScheduleQueue();
            setSchedulerOpen(false);
          }}
          onClose={() => setSchedulerOpen(false)}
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
          compactHandoff={compactHandoff}
          onToggleCompactHandoff={handleToggleCompactHandoff}
          autoCloseMini={autoCloseMini}
          onToggleAutoCloseMini={handleToggleAutoCloseMini}
          clipboardMonitor={clipboardMonitor}
          onToggleClipboardMonitor={handleToggleClipboardMonitor}
          proxyUrl={proxyUrl}
          onProxyUrlApply={handleProxyUrlApply}
          theme={theme}
          onThemeChange={setTheme}
          onOpenAbout={() => setAboutOpen(true)}
          onClose={() => setSettingsOpen(false)}
        />
      )}

      {editingUrlItem && (
        <UpdateUrlModal
          item={editingUrlItem}
          onSave={(newUrl, resumeNow) =>
            handleUpdateDownloadUrl(editingUrlItem.id, newUrl, resumeNow)
          }
          onClose={() => setEditingUrlItemId(null)}
        />
      )}

      {aboutOpen && (
        <AboutModal
          activeDownloadsCount={stats.activeCount}
          onClose={() => setAboutOpen(false)}
        />
      )}
    </div>
  );
}
