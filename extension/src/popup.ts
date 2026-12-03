import type { NativeResponse, PopupRequest, PopupStateResponse, SniffedStream } from "./types";

const statusBadge = document.getElementById("status-badge") as HTMLSpanElement;
const nativeErrorEl = document.getElementById("native-error") as HTMLDivElement;
const interceptToggle = document.getElementById("intercept-toggle") as HTMLInputElement;
const overlayToggle = document.getElementById("overlay-toggle") as HTMLInputElement;
const filtersCountEl = document.getElementById("filters-count") as HTMLSpanElement;
const ignoredDomainsInput = document.getElementById("ignored-domains-input") as HTMLInputElement;
const ignoredExtsInput = document.getElementById("ignored-exts-input") as HTMLInputElement;
const saveFiltersBtn = document.getElementById("save-filters-btn") as HTMLButtonElement;
const sendTabBtn = document.getElementById("send-tab-btn") as HTMLButtonElement;
const clearStreamsBtn = document.getElementById("clear-streams-btn") as HTMLButtonElement;
const streamsList = document.getElementById("streams-list") as HTMLDivElement;
const feedbackEl = document.getElementById("feedback") as HTMLDivElement;

let currentState: PopupStateResponse | null = null;

function sendToBackground<T>(msg: PopupRequest): Promise<T> {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(msg, (resp: T) => resolve(resp));
  });
}

function showFeedback(text: string, isError = false): void {
  feedbackEl.textContent = text;
  feedbackEl.classList.remove("hidden");
  feedbackEl.style.background = isError
    ? "rgba(248, 81, 73, 0.12)"
    : "rgba(46, 160, 67, 0.14)";
  feedbackEl.style.borderColor = isError
    ? "rgba(248, 81, 73, 0.35)"
    : "rgba(46, 160, 67, 0.35)";
  feedbackEl.style.color = isError ? "#ff7b72" : "#3fb950";
}

function renderStreams(streams: SniffedStream[]): void {
  streamsList.innerHTML = "";
  if (streams.length === 0) {
    clearStreamsBtn.classList.add("hidden");
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = "No HLS (.m3u8) or DASH (.mpd) streams detected on this tab yet.";
    streamsList.appendChild(empty);
    return;
  }

  clearStreamsBtn.classList.remove("hidden");
  for (const stream of streams) {
    const row = document.createElement("div");
    row.className = "stream-item";

    const info = document.createElement("div");
    info.className = "stream-info";

    const badge = document.createElement("span");
    badge.className = "stream-kind";
    badge.textContent = stream.kind.toUpperCase();
    info.appendChild(badge);

    const urlLine = document.createElement("div");
    urlLine.className = "stream-url";
    urlLine.textContent = stream.url;
    urlLine.title = stream.url;
    info.appendChild(urlLine);

    const btn = document.createElement("button");
    btn.className = "btn-send";
    btn.type = "button";
    btn.textContent = "Send";
    btn.addEventListener("click", async () => {
      btn.disabled = true;
      const resp = await sendToBackground<NativeResponse>({
        type: "handoffUrl",
        url: stream.url,
        isMediaStream: true,
        headers: stream.headers,
        tabUrl: stream.tabUrl,
        tabTitle: stream.tabTitle,
      });
      btn.disabled = false;
      if (resp.type === "accepted") {
        showFeedback("Stream sent to SpliceDM!");
      } else if (resp.type === "error") {
        showFeedback(resp.message, true);
      }
    });

    row.appendChild(info);
    row.appendChild(btn);
    streamsList.appendChild(row);
  }
}

function updateFilterBadge(domains: string[], exts: string[]): void {
  const total = domains.length + exts.length;
  if (total > 0) {
    filtersCountEl.textContent = `${total} active`;
    filtersCountEl.classList.add("active");
  } else {
    filtersCountEl.textContent = "Off";
    filtersCountEl.classList.remove("active");
  }
}

async function refresh(): Promise<void> {
  const state = await sendToBackground<PopupStateResponse>({ type: "getPopupState" });
  currentState = state;

  interceptToggle.checked = state.interceptEnabled;
  overlayToggle.checked = state.videoOverlayEnabled;
  ignoredDomainsInput.value = (state.ignoredDomains ?? []).join(", ");
  ignoredExtsInput.value = (state.ignoredExtensions ?? []).join(", ");
  updateFilterBadge(state.ignoredDomains ?? [], state.ignoredExtensions ?? []);

  if (state.desktopConnected) {
    statusBadge.textContent = state.recoveryActive
      ? "Connected · Recovery"
      : `Connected${state.desktopVersion ? ` v${state.desktopVersion}` : ""}`;
    statusBadge.className = "badge badge-online";
    nativeErrorEl.classList.add("hidden");
  } else {
    statusBadge.textContent = state.nativeError ? "Host Error" : "Desktop Offline";
    statusBadge.className = "badge badge-offline";
    if (state.nativeError) {
      nativeErrorEl.textContent = `${state.nativeError}. Run scripts/install-native-host.ps1 with this extension's ID.`;
      nativeErrorEl.classList.remove("hidden");
    } else {
      nativeErrorEl.textContent = "Launch SpliceDM desktop app to receive intercepted downloads.";
      nativeErrorEl.classList.remove("hidden");
    }
  }

  const canSendTab = Boolean(state.activeTabUrl && /^https?:\/\//i.test(state.activeTabUrl));
  sendTabBtn.disabled = !canSendTab || !state.desktopConnected;

  renderStreams(state.streams);
}

interceptToggle.addEventListener("change", async () => {
  await sendToBackground({
    type: "setInterceptEnabled",
    enabled: interceptToggle.checked,
  });
  showFeedback(
    interceptToggle.checked
      ? "Browser download interception enabled."
      : "Browser download interception paused.",
  );
});

overlayToggle.addEventListener("change", async () => {
  await sendToBackground({
    type: "setVideoOverlayEnabled",
    enabled: overlayToggle.checked,
  });
  showFeedback(
    overlayToggle.checked
      ? "Floating video download button enabled."
      : "Floating video download button hidden.",
  );
});

saveFiltersBtn.addEventListener("click", async () => {
  const ignoredDomains = ignoredDomainsInput.value
    .split(/[,\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const ignoredExtensions = ignoredExtsInput.value
    .split(/[,\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);

  const resp = await sendToBackground<{
    ok?: boolean;
    ignoredDomains?: string[];
    ignoredExtensions?: string[];
  }>({
    type: "setIgnoreRules",
    ignoredDomains,
    ignoredExtensions,
  });

  const savedDomains = resp.ignoredDomains ?? ignoredDomains;
  const savedExts = resp.ignoredExtensions ?? ignoredExtensions;
  ignoredDomainsInput.value = savedDomains.join(", ");
  ignoredExtsInput.value = savedExts.join(", ");
  updateFilterBadge(savedDomains, savedExts);
  showFeedback("Skip filters saved.");
});

sendTabBtn.addEventListener("click", async () => {
  if (!currentState?.activeTabUrl) return;
  sendTabBtn.disabled = true;
  const resp = await sendToBackground<NativeResponse>({
    type: "handoffUrl",
    url: currentState.activeTabUrl,
    isMediaStream: true,
    tabUrl: currentState.activeTabUrl,
    tabTitle: currentState.activeTabTitle ?? undefined,
  });
  sendTabBtn.disabled = false;
  if (resp.type === "accepted") {
    showFeedback("Page sent to SpliceDM!");
  } else if (resp.type === "error") {
    showFeedback(resp.message, true);
  }
});

clearStreamsBtn.addEventListener("click", async () => {
  if (currentState?.activeTabId === null || currentState?.activeTabId === undefined) return;
  await sendToBackground({ type: "clearStreams", tabId: currentState.activeTabId });
  renderStreams([]);
});

void refresh();
