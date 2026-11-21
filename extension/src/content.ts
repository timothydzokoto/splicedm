import type { NativeResponse, PopupRequest } from "./types";

const STORAGE_OVERLAY_KEY = "videoOverlayEnabled";
const MIN_VIDEO_WIDTH = 220;
const MIN_VIDEO_HEIGHT = 120;

let overlayEnabled = true;
let activeVideo: HTMLVideoElement | null = null;
let dismissedVideos = new WeakSet<HTMLVideoElement>();
let overlayHost: HTMLDivElement | null = null;
let pillBtn: HTMLButtonElement | null = null;
let pillLabel: HTMLSpanElement | null = null;
let hideTimer: number | null = null;
let sending = false;

function ensureOverlay(): HTMLDivElement {
  if (overlayHost && overlayHost.isConnected) {
    return overlayHost;
  }

  const host = document.createElement("div");
  host.id = "splicedm-video-overlay-host";
  host.style.position = "fixed";
  host.style.zIndex = "2147483647";
  host.style.pointerEvents = "none";
  host.style.display = "none";
  host.style.transition = "opacity 140ms ease";
  host.style.opacity = "0";

  const shadow = host.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = `
    .wrap {
      display: inline-flex;
      align-items: center;
      gap: 2px;
      background: rgba(15, 19, 27, 0.9);
      backdrop-filter: blur(8px);
      -webkit-backdrop-filter: blur(8px);
      border: 1px solid rgba(59, 130, 246, 0.55);
      border-radius: 999px;
      box-shadow: 0 6px 20px rgba(0, 0, 0, 0.42);
      padding: 3px 4px 3px 3px;
      pointer-events: auto;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    }
    .btn {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      border: none;
      border-radius: 999px;
      background: linear-gradient(135deg, #2563eb, #3b82f6);
      color: #ffffff;
      font-size: 12px;
      font-weight: 600;
      padding: 5px 11px;
      cursor: pointer;
      white-space: nowrap;
      transition: filter 120ms ease, transform 120ms ease;
    }
    .btn:hover:not(:disabled) {
      filter: brightness(1.1);
    }
    .btn:active:not(:disabled) {
      transform: scale(0.98);
    }
    .btn:disabled {
      opacity: 0.78;
      cursor: default;
    }
    .btn.ok {
      background: linear-gradient(135deg, #16a34a, #22c55e);
    }
    .btn.err {
      background: linear-gradient(135deg, #dc2626, #ef4444);
    }
    .close {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      width: 22px;
      height: 22px;
      border: none;
      border-radius: 999px;
      background: transparent;
      color: #94a3b8;
      font-size: 14px;
      line-height: 1;
      cursor: pointer;
    }
    .close:hover {
      background: rgba(255, 255, 255, 0.12);
      color: #ffffff;
    }
  `;

  const wrap = document.createElement("div");
  wrap.className = "wrap";

  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "btn";
  btn.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/></svg>`;

  const label = document.createElement("span");
  label.textContent = "Download with SpliceDM";
  btn.appendChild(label);

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "close";
  closeBtn.title = "Hide for this video";
  closeBtn.textContent = "×";

  wrap.addEventListener("mouseenter", () => {
    if (hideTimer !== null) {
      window.clearTimeout(hideTimer);
      hideTimer = null;
    }
  });
  wrap.addEventListener("mouseleave", () => {
    scheduleHide();
  });

  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    e.preventDefault();
    void handleDownloadClick();
  });

  closeBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    e.preventDefault();
    if (activeVideo) {
      dismissedVideos.add(activeVideo);
    }
    hideOverlayImmediate();
  });

  wrap.appendChild(btn);
  wrap.appendChild(closeBtn);
  shadow.appendChild(style);
  shadow.appendChild(wrap);
  (document.documentElement || document.body).appendChild(host);

  overlayHost = host;
  pillBtn = btn;
  pillLabel = label;
  return host;
}

function positionOverlay(video: HTMLVideoElement): void {
  if (!overlayEnabled || dismissedVideos.has(video)) {
    hideOverlayImmediate();
    return;
  }

  const rect = video.getBoundingClientRect();
  if (
    rect.width < MIN_VIDEO_WIDTH ||
    rect.height < MIN_VIDEO_HEIGHT ||
    rect.bottom < 0 ||
    rect.top > window.innerHeight ||
    rect.right < 0 ||
    rect.left > window.innerWidth
  ) {
    hideOverlayImmediate();
    return;
  }

  const host = ensureOverlay();
  const top = Math.max(8, Math.min(window.innerHeight - 44, rect.top + 10));
  const rightOffset = Math.max(8, window.innerWidth - rect.right + 10);

  host.style.top = `${Math.round(top)}px`;
  host.style.right = `${Math.round(rightOffset)}px`;
  host.style.display = "block";
  host.style.opacity = "1";
}

function hideOverlayImmediate(): void {
  if (hideTimer !== null) {
    window.clearTimeout(hideTimer);
    hideTimer = null;
  }
  if (overlayHost) {
    overlayHost.style.opacity = "0";
    overlayHost.style.display = "none";
  }
}

function scheduleHide(): void {
  if (sending) return;
  if (hideTimer !== null) {
    window.clearTimeout(hideTimer);
  }
  hideTimer = window.setTimeout(() => {
    hideOverlayImmediate();
  }, 1600);
}

function extractVideoSrc(video: HTMLVideoElement | null): string | undefined {
  if (!video) return undefined;
  const direct = video.currentSrc || video.src;
  if (direct && /^https?:\/\//i.test(direct)) {
    return direct;
  }
  const source = video.querySelector("source[src]") as HTMLSourceElement | null;
  if (source?.src && /^https?:\/\//i.test(source.src)) {
    return source.src;
  }
  return undefined;
}

async function handleDownloadClick(): Promise<void> {
  if (sending || !pillBtn || !pillLabel) return;
  sending = true;
  pillBtn.disabled = true;
  pillBtn.className = "btn";
  pillLabel.textContent = "Sending...";

  const msg: PopupRequest = {
    type: "contentHandoffVideo",
    pageUrl: window.location.href,
    pageTitle: document.title || undefined,
    videoSrc: extractVideoSrc(activeVideo),
  };

  try {
    const resp = await new Promise<NativeResponse>((resolve) => {
      chrome.runtime.sendMessage(msg, (r: NativeResponse) => {
        if (chrome.runtime.lastError) {
          resolve({
            type: "error",
            code: "EXTENSION_ERROR",
            message: chrome.runtime.lastError.message ?? "Extension error",
          });
          return;
        }
        resolve(r);
      });
    });

    if (resp && resp.type === "accepted") {
      pillBtn.className = "btn ok";
      pillLabel.textContent = "Sent to SpliceDM";
    } else {
      pillBtn.className = "btn err";
      pillLabel.textContent =
        resp && resp.type === "error" ? "SpliceDM Offline" : "Send Failed";
    }
  } catch {
    pillBtn.className = "btn err";
    pillLabel.textContent = "Send Failed";
  } finally {
    window.setTimeout(() => {
      sending = false;
      if (pillBtn && pillLabel) {
        pillBtn.disabled = false;
        pillBtn.className = "btn";
        pillLabel.textContent = "Download with SpliceDM";
      }
      scheduleHide();
    }, 2000);
  }
}

function findLargestVisibleVideoAtPoint(x: number, y: number): HTMLVideoElement | null {
  const videos = Array.from(document.querySelectorAll("video"));
  let best: HTMLVideoElement | null = null;
  let bestArea = 0;

  for (const v of videos) {
    if (dismissedVideos.has(v)) continue;
    const rect = v.getBoundingClientRect();
    if (rect.width < MIN_VIDEO_WIDTH || rect.height < MIN_VIDEO_HEIGHT) continue;
    const inside = x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
    if (inside) {
      const area = rect.width * rect.height;
      if (area > bestArea) {
        bestArea = area;
        best = v;
      }
    }
  }
  return best;
}

function attachVideoPlayListeners(root: ParentNode): void {
  const videos = root.querySelectorAll("video");
  videos.forEach((v) => {
    if ((v as HTMLVideoElement & { __splicedmBound?: boolean }).__splicedmBound) return;
    (v as HTMLVideoElement & { __splicedmBound?: boolean }).__splicedmBound = true;
    v.addEventListener("playing", () => {
      if (!overlayEnabled || dismissedVideos.has(v)) return;
      activeVideo = v;
      positionOverlay(v);
      scheduleHide();
    });
  });
}

function init(): void {
  chrome.storage.local.get(STORAGE_OVERLAY_KEY, (data) => {
    overlayEnabled = data[STORAGE_OVERLAY_KEY] !== false;
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes[STORAGE_OVERLAY_KEY]) {
      overlayEnabled = changes[STORAGE_OVERLAY_KEY].newValue !== false;
      if (!overlayEnabled) {
        hideOverlayImmediate();
      }
    }
  });

  let moveRaf = false;
  document.addEventListener(
    "mousemove",
    (e) => {
      if (!overlayEnabled || moveRaf) return;
      moveRaf = true;
      const cx = e.clientX;
      const cy = e.clientY;
      window.requestAnimationFrame(() => {
        moveRaf = false;
        const hovered = findLargestVisibleVideoAtPoint(cx, cy);
        if (hovered) {
          activeVideo = hovered;
          if (hideTimer !== null) {
            window.clearTimeout(hideTimer);
            hideTimer = null;
          }
          positionOverlay(hovered);
        } else if (overlayHost && overlayHost.style.display === "block" && !sending) {
          scheduleHide();
        }
      });
    },
    { passive: true },
  );

  window.addEventListener(
    "scroll",
    () => {
      if (activeVideo && overlayHost && overlayHost.style.display === "block") {
        positionOverlay(activeVideo);
      }
    },
    { passive: true },
  );

  window.addEventListener(
    "resize",
    () => {
      if (activeVideo && overlayHost && overlayHost.style.display === "block") {
        positionOverlay(activeVideo);
      }
    },
    { passive: true },
  );

  attachVideoPlayListeners(document);
  const observer = new MutationObserver(() => {
    attachVideoPlayListeners(document);
  });
  observer.observe(document.documentElement, { childList: true, subtree: true });
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", init, { once: true });
} else {
  init();
}
