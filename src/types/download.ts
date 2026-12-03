export interface RequestHeaders {
  cookie?: string | null;
  userAgent?: string | null;
  referer?: string | null;
}

export interface BrowserHandoffEvent {
  handoffId: string;
  url: string;
  filename: string | null;
  headers: RequestHeaders;
  tabUrl: string | null;
  tabTitle: string | null;
  isMediaStream: boolean;
}

export interface BridgeStatus {
  running: boolean;
  port: number;
  configPath: string;
  extensionConnected: boolean;
}

export interface EngineSettings {
  speedLimitBps: number;
  maxConcurrent: number;
}

export type FileCategory =
  | "video"
  | "audio"
  | "programs"
  | "compressed"
  | "documents"
  | "images"
  | "other";

export interface SegmentRecord {
  segmentIndex: number;
  startByte: number;
  endByte: number;
  downloadedBytes: number;
  completed: boolean;
}

export type PersistedStatus =
  | "downloading"
  | "paused"
  | "completed"
  | "cancelled"
  | "failed";

export interface DownloadRecord {
  id: string;
  url: string;
  fileName: string;
  outputPath: string;
  partPath: string;
  totalBytes: number | null;
  bytesDownloaded: number;
  supportsRanges: boolean;
  segmentCount: number;
  etag: string | null;
  lastModified: string | null;
  category: FileCategory;
  kind: "http" | "media";
  status: PersistedStatus;
  errorMessage: string | null;
  createdAt: number;
  updatedAt: number;
  segments: SegmentRecord[];
}

export type StreamKind = "hls" | "dash" | "youTube" | "videoSite";

export interface MediaFormat {
  formatId: string;
  ext: string;
  resolution: string;
  width: number | null;
  height: number | null;
  fps: number | null;
  vcodec: string | null;
  acodec: string | null;
  filesizeApprox: number | null;
  tbrKbps: number | null;
  hasVideo: boolean;
  hasAudio: boolean;
  needsAudioMerge: boolean;
  note: string | null;
}

export interface MediaInfo {
  url: string;
  streamKind: StreamKind;
  title: string;
  uploader: string | null;
  durationSecs: number | null;
  thumbnail: string | null;
  formats: MediaFormat[];
}

export interface PlaylistEntry {
  index: number;
  id: string;
  title: string;
  url: string;
  durationSecs: number | null;
  uploader: string | null;
  thumbnail: string | null;
}

export interface PlaylistInfo {
  url: string;
  title: string;
  uploader: string | null;
  entries: PlaylistEntry[];
}

export type PlaylistQualityPreset = "best" | "1080p" | "720p" | "audio";

export type PostQueueAction = "none" | "quit" | "sleep" | "shutdown";

export interface ScheduleConfig {
  enabled: boolean;
  startTime: string; // "HH:MM"
  stopEnabled: boolean;
  stopTime: string; // "HH:MM"
  deferredUrls: string[];
  postQueueAction?: PostQueueAction;
}

export type DownloadEvent =
  | {
      event: "queued";
      data: {
        downloadId: string;
        url: string;
      };
    }
  | {
      event: "started";
      data: {
        downloadId: string;
        url: string;
        fileName: string;
        outputPath: string;
        category: FileCategory;
        totalBytes: number | null;
        bytesDownloaded: number;
        supportsRanges: boolean;
        segmentCount: number;
        segments: SegmentRecord[];
      };
    }
  | {
      event: "progress";
      data: {
        downloadId: string;
        bytesDownloaded: number;
        totalBytes: number | null;
        speedBytesPerSec: number;
        segments: SegmentRecord[];
      };
    }
  | {
      event: "paused";
      data: {
        downloadId: string;
        bytesDownloaded: number;
        totalBytes: number | null;
        segments: SegmentRecord[];
      };
    }
  | {
      event: "recovering";
      data: {
        downloadId: string;
        attempt: number;
        maxAttempts: number;
        reason: string;
      };
    }
  | {
      event: "finished";
      data: {
        downloadId: string;
        outputPath: string;
        bytesDownloaded: number;
        elapsedMs: number;
      };
    }
  | {
      event: "cancelled";
      data: {
        downloadId: string;
      };
    }
  | {
      event: "failed";
      data: {
        downloadId: string;
        message: string;
      };
    };

export type MediaDownloadEvent =
  | {
      event: "queued";
      data: {
        downloadId: string;
        url: string;
        title: string;
      };
    }
  | {
      event: "started";
      data: {
        downloadId: string;
        url: string;
        title: string;
        formatId: string;
        needsAudioMerge: boolean;
        category: FileCategory;
      };
    }
  | {
      event: "progress";
      data: {
        downloadId: string;
        stage: string;
        bytesDownloaded: number;
        totalBytes: number | null;
        speedBytesPerSec: number;
      };
    }
  | {
      event: "paused";
      data: {
        downloadId: string;
        bytesDownloaded: number;
        totalBytes: number | null;
      };
    }
  | {
      event: "merging";
      data: {
        downloadId: string;
        outputFileName: string;
      };
    }
  | {
      event: "finished";
      data: {
        downloadId: string;
        fileName: string;
        outputPath: string;
        category: FileCategory;
        bytesDownloaded: number;
        elapsedMs: number;
      };
    }
  | {
      event: "cancelled";
      data: {
        downloadId: string;
      };
    }
  | {
      event: "failed";
      data: {
        downloadId: string;
        message: string;
      };
    };

export interface DownloadResult {
  downloadId: string;
  fileName: string;
  outputPath: string;
  category: FileCategory;
  bytesDownloaded: number;
  elapsedMs: number;
  segmentCount: number;
  supportsRanges: boolean;
}

export interface MediaDownloadResult {
  downloadId: string;
  fileName: string;
  outputPath: string;
  category: FileCategory;
  bytesDownloaded: number;
  elapsedMs: number;
  mergedWithFfmpeg: boolean;
}

export interface DownloadErrorPayload {
  code: string;
  message: string;
}

export type UiDownloadStatus =
  | "queued"
  | "connecting"
  | "recovering"
  | "merging"
  | PersistedStatus;

export interface DownloadItemState {
  id: string;
  kind: "http" | "media";
  category: FileCategory;
  url: string;
  fileName: string;
  outputPath: string | null;
  totalBytes: number | null;
  bytesDownloaded: number;
  speedBps: number;
  elapsedMs: number | null;
  supportsRanges: boolean;
  segmentCount: number;
  segments: SegmentRecord[];
  stageLabel: string | null;
  status: UiDownloadStatus;
  errorMessage: string | null;
}

export interface MiniWindowSnapshot {
  theme: "dark" | "light";
  activeItems: DownloadItemState[];
  pausedItems: DownloadItemState[];
  recentCompleted: DownloadItemState[];
  inspecting: boolean;
  inspectingUrl: string | null;
  mediaInfo: MediaInfo | null;
  selectedFormatId: string;
  embedSubtitles: boolean;
  aggregateSpeedBps: number;
  autoCloseMini: boolean;
  formError: string | null;
}

export type MiniWindowAction =
  | { type: "requestSync" }
  | { type: "selectFormat"; formatId: string }
  | { type: "toggleEmbedSubtitles"; checked: boolean }
  | { type: "confirmMediaFormat" }
  | { type: "cancelMediaFormat" }
  | { type: "pauseFromMini"; downloadId: string }
  | { type: "resumeFromMini"; downloadId: string }
  | { type: "dismissPaused"; downloadId: string }
  | { type: "dismissRecent"; downloadId: string }
  | { type: "clearFormError" };
