import type { FormEvent, RefObject } from "react";
import {
  Download,
  Loader2,
  Moon,
  Pause,
  Play,
  Search,
  Settings,
  Sparkles,
  Sun,
  X,
} from "lucide-react";
import type { StreamKind } from "../types/download";

function streamKindLabel(kind: StreamKind): string {
  switch (kind) {
    case "youTube":
      return "YouTube";
    case "hls":
      return "HLS";
    case "dash":
      return "DASH";
    case "videoSite":
      return "Stream";
  }
}

interface TopBarProps {
  url: string;
  onUrlChange: (val: string) => void;
  urlInputRef: RefObject<HTMLInputElement | null>;
  detectedStream: StreamKind | null;
  inspecting: boolean;
  onSubmit: (e: FormEvent) => void;
  onForceInspect: () => void;
  searchQuery: string;
  onSearchChange: (val: string) => void;
  canPauseAll: boolean;
  canResumeAll: boolean;
  onPauseAll: () => void;
  onResumeAll: () => void;
  theme: "dark" | "light";
  onToggleTheme: () => void;
  onOpenSettings: () => void;
}

export function TopBar({
  url,
  onUrlChange,
  urlInputRef,
  detectedStream,
  inspecting,
  onSubmit,
  onForceInspect,
  searchQuery,
  onSearchChange,
  canPauseAll,
  canResumeAll,
  onPauseAll,
  onResumeAll,
  theme,
  onToggleTheme,
  onOpenSettings,
}: TopBarProps) {
  return (
    <header className="topbar">
      <form className="url-bar" onSubmit={onSubmit}>
        <div className="url-input-wrap">
          <input
            ref={urlInputRef}
            type="url"
            className="url-input"
            placeholder="Paste a file URL, YouTube link, HLS (.m3u8), or DASH (.mpd)..."
            value={url}
            onChange={(e) => onUrlChange(e.target.value)}
            required
          />
          {detectedStream && (
            <span className="url-stream-chip">
              <Sparkles size={11} />
              {streamKindLabel(detectedStream)}
            </span>
          )}
          {url && (
            <button
              type="button"
              className="url-clear-btn"
              onClick={() => onUrlChange("")}
              aria-label="Clear URL"
            >
              <X size={14} />
            </button>
          )}
        </div>

        <button
          type="submit"
          className="btn-primary btn-download"
          disabled={!url.trim() || inspecting}
        >
          {inspecting ? (
            <>
              <Loader2 size={15} className="spin" />
              <span>Inspecting</span>
            </>
          ) : detectedStream ? (
            <>
              <Sparkles size={15} />
              <span>Inspect Formats</span>
            </>
          ) : (
            <>
              <Download size={15} />
              <span>Download</span>
            </>
          )}
        </button>

        {!detectedStream && url.trim() && (
          <button
            type="button"
            className="icon-btn"
            onClick={onForceInspect}
            disabled={inspecting}
            title="Inspect URL as media stream via yt-dlp"
          >
            <Sparkles size={15} />
          </button>
        )}
      </form>

      <div className="topbar-controls">
        <div className="search-wrap">
          <Search size={14} className="search-icon" />
          <input
            type="text"
            className="search-input"
            placeholder="Filter..."
            value={searchQuery}
            onChange={(e) => onSearchChange(e.target.value)}
          />
          {searchQuery && (
            <button
              type="button"
              className="search-clear"
              onClick={() => onSearchChange("")}
              aria-label="Clear filter"
            >
              <X size={12} />
            </button>
          )}
        </div>

        <button
          type="button"
          className="icon-btn"
          onClick={onPauseAll}
          disabled={!canPauseAll}
          title="Pause all resumable downloads"
        >
          <Pause size={15} />
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onResumeAll}
          disabled={!canResumeAll}
          title="Resume all paused downloads"
        >
          <Play size={15} />
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onToggleTheme}
          title={theme === "dark" ? "Switch to Light theme" : "Switch to Dark theme"}
        >
          {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onOpenSettings}
          title="Download Settings"
        >
          <Settings size={15} />
        </button>
      </div>
    </header>
  );
}
