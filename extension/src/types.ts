export interface RequestHeaders {
  cookie?: string;
  userAgent?: string;
  referer?: string;
}

export interface BrowserHandoff {
  url: string;
  filename?: string;
  headers: RequestHeaders;
  tabUrl?: string;
  tabTitle?: string;
  isMediaStream: boolean;
}

export type NativeRequest =
  | { type: "ping" }
  | { type: "subscribe" }
  | ({ type: "handoffDownload" } & BrowserHandoff)
  | {
      type: "credentialRefreshResponse";
      requestId: string;
      url?: string;
      headers: RequestHeaders;
      error?: string;
    };

export type NativeResponse =
  | {
      type: "pong";
      desktopConnected: boolean;
      extensionSubscribed?: boolean;
      version: string;
    }
  | {
      type: "subscribed";
      version: string;
    }
  | {
      type: "accepted";
      handoffId: string;
      isMediaStream: boolean;
    }
  | {
      type: "refreshCredentials";
      requestId: string;
      downloadId: string;
      url: string;
      tabUrl?: string;
      reason: string;
    }
  | {
      type: "error";
      code: string;
      message: string;
    };

export interface SniffedStream {
  url: string;
  kind: "hls" | "dash";
  contentType?: string;
  headers: RequestHeaders;
  tabUrl?: string;
  tabTitle?: string;
  detectedAt: number;
}

export type PopupRequest =
  | { type: "getPopupState" }
  | { type: "setInterceptEnabled"; enabled: boolean }
  | { type: "setVideoOverlayEnabled"; enabled: boolean }
  | {
      type: "setIgnoreRules";
      ignoredDomains: string[];
      ignoredExtensions: string[];
    }
  | {
      type: "contentHandoffVideo";
      pageUrl: string;
      pageTitle?: string;
      videoSrc?: string;
    }
  | {
      type: "handoffUrl";
      url: string;
      isMediaStream: boolean;
      headers?: RequestHeaders;
      tabUrl?: string;
      tabTitle?: string;
    }
  | { type: "clearStreams"; tabId: number };

export interface PopupStateResponse {
  interceptEnabled: boolean;
  videoOverlayEnabled: boolean;
  ignoredDomains: string[];
  ignoredExtensions: string[];
  desktopConnected: boolean;
  recoveryActive: boolean;
  desktopVersion?: string;
  nativeError?: string;
  activeTabId: number | null;
  activeTabUrl: string | null;
  activeTabTitle: string | null;
  streams: SniffedStream[];
}
