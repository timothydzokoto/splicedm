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
  | ({ type: "handoffDownload" } & BrowserHandoff);

export type NativeResponse =
  | {
      type: "pong";
      desktopConnected: boolean;
      version: string;
    }
  | {
      type: "accepted";
      handoffId: string;
      isMediaStream: boolean;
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
  desktopConnected: boolean;
  desktopVersion?: string;
  nativeError?: string;
  activeTabId: number | null;
  activeTabUrl: string | null;
  activeTabTitle: string | null;
  streams: SniffedStream[];
}
