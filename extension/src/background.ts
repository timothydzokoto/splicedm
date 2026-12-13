import type {
  BrowserHandoff,
  NativeRequest,
  NativeResponse,
  PopupRequest,
  PopupStateResponse,
  RequestHeaders,
  SniffedStream,
} from "./types";

const NATIVE_HOST_NAME = "com.splicedm.host";
const STORAGE_INTERCEPT_KEY = "interceptEnabled";
const STORAGE_OVERLAY_KEY = "videoOverlayEnabled";
const STORAGE_IGNORED_DOMAINS_KEY = "ignoredDomains";
const STORAGE_IGNORED_EXTENSIONS_KEY = "ignoredExtensions";
const CONTEXT_MENU_TARGET_ID = "splicedm-download-target";
const CONTEXT_MENU_PAGE_ID = "splicedm-download-page";
const RECONNECT_ALARM = "splicedm-reconnect";
const MAX_STREAMS_PER_TAB = 25;
const MAX_DOWNLOAD_AGE_MS = 30_000;

// Ephemeral cache of outgoing request headers keyed by Chrome webRequest `requestId`.
const pendingRequestHeaders = new Map<string, RequestHeaders>();
const handledDownloadIds = new Set<number>();

// Persistent bidirectional Native Messaging port for Milestone 5 CDN Auto-Recovery
// and zero-spawn fast download handoffs (~2-5ms vs ~200-500ms oneshot process spawn).
let recoveryPort: chrome.runtime.Port | null = null;
let recoverySubscribed = false;

interface PendingPortReply {
  resolve: (resp: NativeResponse) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}
const pendingPortReplies: PendingPortReply[] = [];

// In-memory cache of extension preferences & skip filters to eliminate storage
// round-trip latency on the `chrome.downloads.onCreated` hot path.
interface CachedSettings {
  interceptEnabled: boolean;
  videoOverlayEnabled: boolean;
  ignoredDomains: string[];
  ignoredExtensions: string[];
}
let settingsCache: CachedSettings | null = null;

function rejectAllPendingPortReplies(reason: string): void {
  while (pendingPortReplies.length > 0) {
    const waiter = pendingPortReplies.shift();
    if (waiter) {
      clearTimeout(waiter.timer);
      waiter.reject(new Error(reason));
    }
  }
}

function ensureRecoverySubscription(): void {
  if (recoveryPort) return;

  try {
    const port = chrome.runtime.connectNative(NATIVE_HOST_NAME);
    recoveryPort = port;
    recoverySubscribed = false;

    port.onMessage.addListener((raw: unknown) => {
      const msg = raw as NativeResponse;
      if (msg.type === "subscribed") {
        recoverySubscribed = true;
      } else if (msg.type === "refreshCredentials") {
        void handleCredentialRefreshRequest(
          port,
          msg.requestId,
          msg.url,
          msg.tabUrl,
        );
      } else if (msg.type === "error" && msg.code === "APP_NOT_RUNNING") {
        recoverySubscribed = false;
        rejectAllPendingPortReplies(msg.message);
        try {
          port.disconnect();
        } catch {
          // Already closed.
        }
        if (recoveryPort === port) {
          recoveryPort = null;
        }
      } else if (msg.type === "accepted" || msg.type === "pong" || msg.type === "error") {
        const waiter = pendingPortReplies.shift();
        if (waiter) {
          clearTimeout(waiter.timer);
          waiter.resolve(msg);
        }
      }
    });

    port.onDisconnect.addListener(() => {
      // Read chrome.runtime.lastError to silence unchecked disconnect warnings when desktop is closed.
      void chrome.runtime.lastError;
      if (recoveryPort === port) {
        recoveryPort = null;
        recoverySubscribed = false;
        rejectAllPendingPortReplies("Persistent native host port disconnected");
      }
    });

    const subReq: NativeRequest = { type: "subscribe" };
    port.postMessage(subReq);
  } catch {
    recoveryPort = null;
    recoverySubscribed = false;
  }
}

async function handleCredentialRefreshRequest(
  port: chrome.runtime.Port,
  requestId: string,
  url: string,
  tabUrl?: string,
): Promise<void> {
  try {
    const urlCookies = await collectCookiesForUrl(url);
    let mergedCookie = urlCookies;

    // If the originating page URL is provided and has additional cookies on the same site,
    // fall back to it when the CDN URL itself carries no cookies.
    if (!mergedCookie && tabUrl) {
      mergedCookie = await collectCookiesForUrl(tabUrl);
    }

    let referer = tabUrl;
    if (!referer) {
      try {
        referer = new URL(url).origin + "/";
      } catch {
        referer = undefined;
      }
    }

    const reply: NativeRequest = {
      type: "credentialRefreshResponse",
      requestId,
      headers: {
        cookie: mergedCookie,
        userAgent: navigator.userAgent,
        referer,
      },
    };
    port.postMessage(reply);
  } catch (err) {
    const reply: NativeRequest = {
      type: "credentialRefreshResponse",
      requestId,
      headers: {},
      error: err instanceof Error ? err.message : String(err),
    };
    try {
      port.postMessage(reply);
    } catch {
      // Port disconnected.
    }
  }
}

function registerContextMenus(): void {
  if (!chrome.contextMenus) return;
  chrome.contextMenus.removeAll(() => {
    void chrome.runtime.lastError;
    chrome.contextMenus.create(
      {
        id: CONTEXT_MENU_TARGET_ID,
        title: "Download with SpliceDM",
        contexts: ["link", "video", "audio", "image"],
      },
      () => void chrome.runtime.lastError,
    );
    chrome.contextMenus.create(
      {
        id: CONTEXT_MENU_PAGE_ID,
        title: "Send Page Video to SpliceDM",
        contexts: ["page"],
      },
      () => void chrome.runtime.lastError,
    );
  });
}

// Keepalive alarm ensures the MV3 service worker re-attaches when SpliceDM desktop starts.
chrome.runtime.onInstalled.addListener(() => {
  void chrome.alarms.create(RECONNECT_ALARM, { periodInMinutes: 1 });
  registerContextMenus();
  ensureRecoverySubscription();
});

chrome.runtime.onStartup.addListener(() => {
  void chrome.alarms.create(RECONNECT_ALARM, { periodInMinutes: 1 });
  registerContextMenus();
  ensureRecoverySubscription();
});

if (chrome.contextMenus) {
  chrome.contextMenus.onClicked.addListener((info, tab) => {
    void handleContextMenuClick(info, tab);
  });
}

async function handleContextMenuClick(
  info: chrome.contextMenus.OnClickData,
  tab?: chrome.tabs.Tab,
): Promise<void> {
  ensureRecoverySubscription();
  const tabId = tab?.id;
  const tabUrl = info.pageUrl || tab?.url;
  const tabTitle = tab?.title;

  if (info.menuItemId === CONTEXT_MENU_PAGE_ID) {
    if (!tabUrl || !/^https?:\/\//i.test(tabUrl)) return;
    if (tabId !== undefined && !isKnownVideoSite(tabUrl)) {
      const streams = await getTabStreams(tabId);
      const preferred =
        streams.find((s) => /master|playlist|index/i.test(s.url)) ?? streams[0];
      if (preferred) {
        try {
          await sendNative({
            type: "handoffDownload",
            url: preferred.url,
            headers: preferred.headers,
            tabUrl: preferred.tabUrl ?? tabUrl,
            tabTitle: preferred.tabTitle ?? tabTitle,
            isMediaStream: true,
          });
          return;
        } catch {
          return;
        }
      }
    }

    const cookie = await collectCookiesForUrl(tabUrl);
    try {
      await sendNative({
        type: "handoffDownload",
        url: tabUrl,
        headers: {
          cookie,
          userAgent: navigator.userAgent,
          referer: tabUrl,
        },
        tabUrl,
        tabTitle,
        isMediaStream: true,
      });
    } catch {
      // Desktop host unavailable.
    }
    return;
  }

  if (info.menuItemId === CONTEXT_MENU_TARGET_ID) {
    const rawTarget = info.linkUrl || info.srcUrl;
    if (!rawTarget || !/^https?:\/\//i.test(rawTarget)) return;

    const isMediaStream =
      isKnownVideoSite(rawTarget) ||
      Boolean(classifyMediaStream(rawTarget)) ||
      (info.mediaType === "video" && /\.(m3u8|mpd)(\?|$)/i.test(rawTarget));

    const cookie = await collectCookiesForUrl(rawTarget);
    try {
      await sendNative({
        type: "handoffDownload",
        url: rawTarget,
        headers: {
          cookie,
          userAgent: navigator.userAgent,
          referer: info.frameUrl || tabUrl,
        },
        tabUrl,
        tabTitle,
        isMediaStream,
      });
    } catch {
      // Desktop host unavailable.
    }
  }
}

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === RECONNECT_ALARM) {
    ensureRecoverySubscription();
  }
});

// Attempt immediate subscription on service worker wake.
ensureRecoverySubscription();

function sendNativeOneshot(request: NativeRequest): Promise<NativeResponse> {
  return new Promise((resolve, reject) => {
    chrome.runtime.sendNativeMessage(NATIVE_HOST_NAME, request, (response: unknown) => {
      const err = chrome.runtime.lastError;
      if (err) {
        reject(new Error(err.message ?? "Native messaging host error"));
        return;
      }
      resolve(response as NativeResponse);
    });
  });
}

function sendViaPersistentPort(request: NativeRequest): Promise<NativeResponse> {
  return new Promise((resolve, reject) => {
    if (!recoveryPort || !recoverySubscribed) {
      reject(new Error("Persistent native port not ready"));
      return;
    }
    const timer = setTimeout(() => {
      const idx = pendingPortReplies.findIndex((w) => w.timer === timer);
      if (idx !== -1) pendingPortReplies.splice(idx, 1);
      reject(new Error("Persistent native port reply timeout"));
    }, 2500);

    pendingPortReplies.push({ resolve, reject, timer });
    try {
      recoveryPort.postMessage(request);
    } catch (err) {
      const idx = pendingPortReplies.findIndex((w) => w.timer === timer);
      if (idx !== -1) pendingPortReplies.splice(idx, 1);
      clearTimeout(timer);
      reject(err instanceof Error ? err : new Error(String(err)));
    }
  });
}

/// Sends a Native Messaging request over the already-open persistent port when connected
/// (~2-5ms, zero process spawn), falling back to oneshot `sendNativeMessage` when SpliceDM
/// desktop is closed and needs to be auto-launched.
async function sendNative(request: NativeRequest): Promise<NativeResponse> {
  if (recoveryPort && recoverySubscribed) {
    try {
      return await sendViaPersistentPort(request);
    } catch {
      // Port dropped mid-flight; fall back cleanly to oneshot (which can also auto-launch).
    }
  }
  const resp = await sendNativeOneshot(request);
  if (resp.type === "accepted") {
    ensureRecoverySubscription();
  }
  return resp;
}

async function loadSettingsCache(): Promise<CachedSettings> {
  if (settingsCache) return settingsCache;
  const data = await chrome.storage.local.get([
    STORAGE_INTERCEPT_KEY,
    STORAGE_OVERLAY_KEY,
    STORAGE_IGNORED_DOMAINS_KEY,
    STORAGE_IGNORED_EXTENSIONS_KEY,
  ]);
  settingsCache = {
    interceptEnabled: data[STORAGE_INTERCEPT_KEY] !== false,
    videoOverlayEnabled: data[STORAGE_OVERLAY_KEY] !== false,
    ignoredDomains: normalizeDomainList(data[STORAGE_IGNORED_DOMAINS_KEY]),
    ignoredExtensions: normalizeExtensionList(data[STORAGE_IGNORED_EXTENSIONS_KEY]),
  };
  return settingsCache;
}

chrome.storage.onChanged.addListener((changes, areaName) => {
  if (areaName !== "local" || !settingsCache) return;
  if (STORAGE_INTERCEPT_KEY in changes) {
    settingsCache.interceptEnabled = changes[STORAGE_INTERCEPT_KEY].newValue !== false;
  }
  if (STORAGE_OVERLAY_KEY in changes) {
    settingsCache.videoOverlayEnabled = changes[STORAGE_OVERLAY_KEY].newValue !== false;
  }
  if (STORAGE_IGNORED_DOMAINS_KEY in changes) {
    settingsCache.ignoredDomains = normalizeDomainList(
      changes[STORAGE_IGNORED_DOMAINS_KEY].newValue,
    );
  }
  if (STORAGE_IGNORED_EXTENSIONS_KEY in changes) {
    settingsCache.ignoredExtensions = normalizeExtensionList(
      changes[STORAGE_IGNORED_EXTENSIONS_KEY].newValue,
    );
  }
});

// Warm settings cache immediately on service worker wake.
void loadSettingsCache();

async function isInterceptEnabled(): Promise<boolean> {
  return (await loadSettingsCache()).interceptEnabled;
}

async function isVideoOverlayEnabled(): Promise<boolean> {
  return (await loadSettingsCache()).videoOverlayEnabled;
}

function normalizeDomainList(list: unknown): string[] {
  if (!Array.isArray(list)) return [];
  const seen = new Set<string>();
  for (const raw of list) {
    if (typeof raw !== "string") continue;
    const cleaned = raw
      .trim()
      .toLowerCase()
      .replace(/^https?:\/\//, "")
      .replace(/\/.*$/, "")
      .replace(/^\*\./, "")
      .replace(/^\./, "");
    if (cleaned) seen.add(cleaned);
  }
  return Array.from(seen);
}

function normalizeExtensionList(list: unknown): string[] {
  if (!Array.isArray(list)) return [];
  const seen = new Set<string>();
  for (const raw of list) {
    if (typeof raw !== "string") continue;
    const cleaned = raw.trim().toLowerCase().replace(/^\.+/, "");
    if (cleaned && /^[a-z0-9]{1,12}$/.test(cleaned)) {
      seen.add(cleaned);
    }
  }
  return Array.from(seen);
}

async function getIgnoreRules(): Promise<{
  ignoredDomains: string[];
  ignoredExtensions: string[];
}> {
  const cached = await loadSettingsCache();
  return {
    ignoredDomains: cached.ignoredDomains,
    ignoredExtensions: cached.ignoredExtensions,
  };
}

function shouldIgnoreDownload(
  targetUrl: string,
  filename: string | undefined,
  referrer: string | undefined,
  ignoredDomains: string[],
  ignoredExtensions: string[],
): boolean {
  if (ignoredDomains.length > 0) {
    const hosts: string[] = [];
    for (const candidate of [targetUrl, referrer]) {
      if (!candidate) continue;
      try {
        hosts.push(new URL(candidate).hostname.toLowerCase());
      } catch {
        // Ignore malformed URL.
      }
    }
    for (const host of hosts) {
      if (ignoredDomains.some((d) => host === d || host.endsWith(`.${d}`))) {
        return true;
      }
    }
  }

  if (ignoredExtensions.length > 0) {
    const candidates: string[] = [];
    if (filename) candidates.push(filename);
    try {
      candidates.push(new URL(targetUrl).pathname);
    } catch {
      candidates.push(targetUrl);
    }
    for (const pathLike of candidates) {
      const base = pathLike.split(/[\\/]/).pop() ?? "";
      const dotIdx = base.lastIndexOf(".");
      if (dotIdx > 0 && dotIdx < base.length - 1) {
        const ext = base.slice(dotIdx + 1).toLowerCase();
        if (ignoredExtensions.includes(ext)) {
          return true;
        }
      }
    }
  }

  return false;
}

function isKnownVideoSite(url: string): boolean {
  try {
    const host = new URL(url).hostname.toLowerCase();
    return [
      "youtube.com",
      "youtu.be",
      "vimeo.com",
      "twitch.tv",
      "dailymotion.com",
      "tiktok.com",
      "soundcloud.com",
      "bilibili.com",
      "rumble.com",
    ].some((d) => host === d || host.endsWith(`.${d}`));
  } catch {
    return false;
  }
}

async function collectCookiesForUrl(url: string): Promise<string | undefined> {
  try {
    const cookies = await chrome.cookies.getAll({ url });
    if (!cookies.length) return undefined;
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return undefined;
  }
}

function classifyMediaStream(
  url: string,
  contentType?: string,
): "hls" | "dash" | null {
  const lowerUrl = url.toLowerCase();
  const lowerCt = (contentType ?? "").toLowerCase();

  if (
    lowerCt.includes("mpegurl") ||
    /\.m3u8/i.test(lowerUrl)
  ) {
    return "hls";
  }

  if (
    lowerCt.includes("application/dash+xml") ||
    /\.mpd(\?|$|\/)/i.test(lowerUrl)
  ) {
    return "dash";
  }

  return null;
}

function tabStreamsKey(tabId: number): string {
  return `streams:${tabId}`;
}

async function getTabStreams(tabId: number): Promise<SniffedStream[]> {
  const key = tabStreamsKey(tabId);
  const data = await chrome.storage.session.get(key);
  return (data[key] as SniffedStream[] | undefined) ?? [];
}

async function setTabStreams(tabId: number, streams: SniffedStream[]): Promise<void> {
  const key = tabStreamsKey(tabId);
  await chrome.storage.session.set({ [key]: streams });
  await updateTabBadge(tabId, streams.length);
}

async function updateTabBadge(tabId: number, count: number): Promise<void> {
  try {
    await chrome.action.setBadgeText({
      tabId,
      text: count > 0 ? String(count) : "",
    });
    if (count > 0) {
      await chrome.action.setBadgeBackgroundColor({
        tabId,
        color: "#2f81f7",
      });
    }
  } catch {
    // Tab may have closed between detection and badge update.
  }
}

// 1. Intercept browser file downloads and hand off URL + cookies + User-Agent to SpliceDM.
// NOTE: Chrome replays `downloads.onCreated` at browser startup for every historical
// entry in the Downloads database. We strictly filter for brand-new, active transfers.
chrome.downloads.onCreated.addListener((item) => {
  void handleCreatedDownload(item);
});

function isFreshActiveDownload(item: chrome.downloads.DownloadItem): boolean {
  if (item.state !== "in_progress") return false;
  if (item.endTime || item.paused) return false;
  if (item.byExtensionId === chrome.runtime.id) return false;
  if (handledDownloadIds.has(item.id)) return false;

  if (item.startTime) {
    const startedMs = Date.parse(item.startTime);
    if (Number.isFinite(startedMs) && Date.now() - startedMs > MAX_DOWNLOAD_AGE_MS) {
      return false;
    }
  }

  return true;
}

async function handleCreatedDownload(item: chrome.downloads.DownloadItem): Promise<void> {
  if (!isFreshActiveDownload(item)) {
    return;
  }

  const targetUrl = item.finalUrl || item.url;
  if (!targetUrl || !/^https?:\/\//i.test(targetUrl)) {
    return;
  }

  const { interceptEnabled, ignoredDomains, ignoredExtensions } = await loadSettingsCache();
  if (!interceptEnabled) {
    return;
  }

  if (
    shouldIgnoreDownload(
      targetUrl,
      item.filename,
      item.referrer,
      ignoredDomains,
      ignoredExtensions,
    )
  ) {
    return;
  }

  handledDownloadIds.add(item.id);
  if (handledDownloadIds.size > 500) {
    const firstId = handledDownloadIds.values().next().value;
    if (firstId !== undefined) handledDownloadIds.delete(firstId);
  }

  // Ensure the reverse recovery channel is live for this download too.
  ensureRecoverySubscription();

  const cookie = await collectCookiesForUrl(targetUrl);
  const handoff: BrowserHandoff = {
    url: targetUrl,
    filename: item.filename || undefined,
    headers: {
      cookie,
      userAgent: navigator.userAgent,
      referer: item.referrer || undefined,
    },
    tabUrl: item.referrer || undefined,
    isMediaStream: false,
  };

  try {
    const response = await sendNative({
      type: "handoffDownload",
      ...handoff,
    });

    if (response.type === "accepted") {
      try {
        await chrome.downloads.cancel(item.id);
        await chrome.downloads.erase({ id: item.id });
      } catch {
        // Ignore if download completed before cancel arrived.
      }
    }
  } catch {
    // Native host not installed or unreachable: never block Chrome's fallback download.
  }
}

// 2. Capture outgoing request headers so sniffed HLS/DASH streams carry real Referer/UA/Cookie.
const onBeforeSendHeadersListener = (details: chrome.webRequest.WebRequestHeadersDetails) => {
  if (details.tabId < 0 || !details.requestHeaders) return;
  const captured: RequestHeaders = {};
  for (const h of details.requestHeaders) {
    const name = h.name.toLowerCase();
    if (name === "referer" && h.value) captured.referer = h.value;
    if (name === "user-agent" && h.value) captured.userAgent = h.value;
    if (name === "cookie" && h.value) captured.cookie = h.value;
  }
  if (captured.referer || captured.userAgent || captured.cookie) {
    pendingRequestHeaders.set(details.requestId, captured);
    if (pendingRequestHeaders.size > 400) {
      const firstKey = pendingRequestHeaders.keys().next().value;
      if (firstKey) pendingRequestHeaders.delete(firstKey);
    }
  }
};

try {
  // Chrome requires "extraHeaders" to expose Referer and Cookie on iframe media requests.
  chrome.webRequest.onBeforeSendHeaders.addListener(
    onBeforeSendHeadersListener,
    { urls: ["<all_urls>"] },
    ["requestHeaders", "extraHeaders"],
  );
} catch {
  // Firefox does not support "extraHeaders".
  chrome.webRequest.onBeforeSendHeaders.addListener(
    onBeforeSendHeadersListener,
    { urls: ["<all_urls>"] },
    ["requestHeaders"],
  );
}

// 3. Sniff HLS (.m3u8) and DASH (.mpd) manifests from network responses.
chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    const capturedHeaders = pendingRequestHeaders.get(details.requestId) ?? {};
    pendingRequestHeaders.delete(details.requestId);

    if (details.tabId < 0 || details.statusCode < 200 || details.statusCode >= 400) {
      return;
    }

    const contentType = details.responseHeaders?.find(
      (h) => h.name.toLowerCase() === "content-type",
    )?.value;

    const kind = classifyMediaStream(details.url, contentType);
    if (!kind) return;

    void recordSniffedStream(details.tabId, details.url, kind, contentType, capturedHeaders);
  },
  { urls: ["<all_urls>"] },
  ["responseHeaders"],
);

async function recordSniffedStream(
  tabId: number,
  url: string,
  kind: "hls" | "dash",
  contentType: string | undefined,
  capturedHeaders: RequestHeaders,
): Promise<void> {
  const existing = await getTabStreams(tabId);
  if (existing.some((entry) => entry.url === url)) {
    return;
  }

  let tabUrl: string | undefined;
  let tabTitle: string | undefined;
  try {
    const tab = await chrome.tabs.get(tabId);
    tabUrl = tab.url;
    tabTitle = tab.title;
  } catch {
    // Tab unavailable.
  }

  const cookie = capturedHeaders.cookie ?? (await collectCookiesForUrl(url));
  const entry: SniffedStream = {
    url,
    kind,
    contentType,
    headers: {
      cookie,
      userAgent: capturedHeaders.userAgent ?? navigator.userAgent,
      referer: capturedHeaders.referer ?? tabUrl,
    },
    tabUrl,
    tabTitle,
    detectedAt: Date.now(),
  };

  const next = [entry, ...existing].slice(0, MAX_STREAMS_PER_TAB);
  await setTabStreams(tabId, next);
}

// Clear sniffed streams when a tab navigates to a new page or closes.
chrome.tabs.onRemoved.addListener((tabId) => {
  void chrome.storage.session.remove(tabStreamsKey(tabId));
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo) => {
  if (changeInfo.status === "loading" && changeInfo.url) {
    void setTabStreams(tabId, []);
  }
});

// 4. Popup & Content-Script IPC message handler.
chrome.runtime.onMessage.addListener((message: PopupRequest, sender, sendResponse) => {
  void handlePopupMessage(message, sender)
    .then(sendResponse)
    .catch((err: unknown) => {
      sendResponse({
        type: "error",
        code: "EXTENSION_ERROR",
        message: err instanceof Error ? err.message : String(err),
      });
    });
  return true;
});

async function handlePopupMessage(
  message: PopupRequest,
  sender: chrome.runtime.MessageSender,
): Promise<unknown> {
  switch (message.type) {
    case "getPopupState": {
      ensureRecoverySubscription();

      const interceptEnabled = await isInterceptEnabled();
      const videoOverlayEnabled = await isVideoOverlayEnabled();
      const { ignoredDomains, ignoredExtensions } = await getIgnoreRules();
      const [activeTab] = await chrome.tabs.query({ active: true, currentWindow: true });
      const activeTabId = activeTab?.id ?? null;
      const streams = activeTabId !== null ? await getTabStreams(activeTabId) : [];

      let desktopConnected = false;
      let recoveryActive = recoverySubscribed;
      let desktopVersion: string | undefined;
      let nativeError: string | undefined;

      try {
        const pong = await sendNative({ type: "ping" });
        if (pong.type === "pong") {
          desktopConnected = pong.desktopConnected;
          recoveryActive = recoverySubscribed || Boolean(pong.extensionSubscribed);
          desktopVersion = pong.version;
        } else if (pong.type === "error") {
          nativeError = pong.message;
        }
      } catch (err) {
        nativeError = err instanceof Error ? err.message : "Native host not registered";
      }

      const state: PopupStateResponse = {
        interceptEnabled,
        videoOverlayEnabled,
        ignoredDomains,
        ignoredExtensions,
        desktopConnected,
        recoveryActive,
        desktopVersion,
        nativeError,
        activeTabId,
        activeTabUrl: activeTab?.url ?? null,
        activeTabTitle: activeTab?.title ?? null,
        streams,
      };
      return state;
    }

    case "setInterceptEnabled": {
      await chrome.storage.local.set({ [STORAGE_INTERCEPT_KEY]: message.enabled });
      return { ok: true };
    }

    case "setVideoOverlayEnabled": {
      await chrome.storage.local.set({ [STORAGE_OVERLAY_KEY]: message.enabled });
      return { ok: true };
    }

    case "setIgnoreRules": {
      const ignoredDomains = normalizeDomainList(message.ignoredDomains);
      const ignoredExtensions = normalizeExtensionList(message.ignoredExtensions);
      await chrome.storage.local.set({
        [STORAGE_IGNORED_DOMAINS_KEY]: ignoredDomains,
        [STORAGE_IGNORED_EXTENSIONS_KEY]: ignoredExtensions,
      });
      return { ok: true, ignoredDomains, ignoredExtensions };
    }

    case "contentHandoffVideo": {
      ensureRecoverySubscription();
      const tabId = sender.tab?.id;
      const tabUrl = sender.tab?.url ?? message.pageUrl;
      const tabTitle = sender.tab?.title ?? message.pageTitle;

      // Prefer a sniffed HLS/DASH stream on this tab (essential for iframe players like hdtoday),
      // unless the top-level page is a first-class yt-dlp platform like YouTube.
      if (tabId !== undefined && !isKnownVideoSite(tabUrl)) {
        const streams = await getTabStreams(tabId);
        const preferred =
          streams.find((s) => /master|playlist|index/i.test(s.url)) ?? streams[0];
        if (preferred) {
          return sendNative({
            type: "handoffDownload",
            url: preferred.url,
            headers: preferred.headers,
            tabUrl: preferred.tabUrl ?? tabUrl,
            tabTitle: preferred.tabTitle ?? tabTitle,
            isMediaStream: true,
          });
        }
      }

      const targetUrl = isKnownVideoSite(tabUrl)
        ? tabUrl
        : message.videoSrc || tabUrl || message.pageUrl;
      const cookie = await collectCookiesForUrl(targetUrl);
      const isDirectFile =
        !isKnownVideoSite(targetUrl) &&
        Boolean(message.videoSrc && targetUrl === message.videoSrc) &&
        !/\.(m3u8|mpd)(\?|$)/i.test(targetUrl);

      return sendNative({
        type: "handoffDownload",
        url: targetUrl,
        headers: {
          cookie,
          userAgent: navigator.userAgent,
          referer: message.pageUrl || tabUrl,
        },
        tabUrl,
        tabTitle,
        isMediaStream: !isDirectFile,
      });
    }

    case "handoffUrl": {
      ensureRecoverySubscription();
      const cookie = message.headers?.cookie ?? (await collectCookiesForUrl(message.url));
      const headers: RequestHeaders = {
        cookie,
        userAgent: message.headers?.userAgent ?? navigator.userAgent,
        referer: message.headers?.referer ?? message.tabUrl,
      };

      return sendNative({
        type: "handoffDownload",
        url: message.url,
        headers,
        tabUrl: message.tabUrl,
        tabTitle: message.tabTitle,
        isMediaStream: message.isMediaStream,
      });
    }

    case "clearStreams": {
      await setTabStreams(message.tabId, []);
      return { ok: true };
    }
  }
}
