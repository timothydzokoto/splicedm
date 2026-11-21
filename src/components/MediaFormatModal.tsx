import { useMemo, useState } from "react";
import { Check, Cookie, Download, Film, Music, Sparkles, Subtitles, X } from "lucide-react";
import type { MediaFormat, MediaInfo, RequestHeaders, StreamKind } from "../types/download";
import { formatBytes, formatDurationSecs } from "../utils/format";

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

interface MediaFormatModalProps {
  mediaInfo: MediaInfo;
  headers: RequestHeaders | null;
  selectedFormatId: string;
  onSelectFormat: (formatId: string) => void;
  embedSubtitles: boolean;
  onToggleEmbedSubtitles: (checked: boolean) => void;
  onConfirm: () => void;
  onClose: () => void;
}

export function MediaFormatModal({
  mediaInfo,
  headers,
  selectedFormatId,
  onSelectFormat,
  embedSubtitles,
  onToggleEmbedSubtitles,
  onConfirm,
  onClose,
}: MediaFormatModalProps) {
  const [tab, setTab] = useState<"video" | "audio">("video");
  const [thumbFailed, setThumbFailed] = useState(false);

  const videoFormats = useMemo(
    () => mediaInfo.formats.filter((f) => f.hasVideo),
    [mediaInfo.formats],
  );
  const audioFormats = useMemo(
    () => mediaInfo.formats.filter((f) => !f.hasVideo && f.hasAudio),
    [mediaInfo.formats],
  );

  const visibleFormats: MediaFormat[] =
    tab === "audio" && audioFormats.length > 0
      ? audioFormats
      : videoFormats.length > 0
        ? videoFormats
        : mediaInfo.formats;

  const durationText = formatDurationSecs(mediaInfo.durationSecs);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel media-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Select stream quality"
      >
        <div className="modal-top">
          <div className="media-hero">
            <div className="media-thumb-box">
              {mediaInfo.thumbnail && !thumbFailed ? (
                <img
                  src={mediaInfo.thumbnail}
                  alt=""
                  className="media-thumb"
                  onError={() => setThumbFailed(true)}
                />
              ) : (
                <div className="media-thumb-fallback">
                  <Film size={28} />
                </div>
              )}
              {durationText && <span className="thumb-duration">{durationText}</span>}
            </div>

            <div className="media-hero-info">
              <div className="media-chips">
                <span className="stream-pill">
                  <Sparkles size={11} />
                  {streamKindLabel(mediaInfo.streamKind)}
                </span>
                {headers?.cookie && (
                  <span className="auth-pill">
                    <Cookie size={11} />
                    Cookies Attached
                  </span>
                )}
              </div>
              <h2 className="media-title">{mediaInfo.title}</h2>
              <p className="media-meta">
                {mediaInfo.uploader ?? mediaInfo.url}
              </p>
            </div>
          </div>

          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close"
          >
            <X size={16} />
          </button>
        </div>

        {videoFormats.length > 0 && audioFormats.length > 0 && (
          <div className="segmented-tabs">
            <button
              type="button"
              className={`seg-tab ${tab === "video" ? "seg-tab-active" : ""}`}
              onClick={() => {
                setTab("video");
                if (videoFormats[0]) onSelectFormat(videoFormats[0].formatId);
              }}
            >
              <Film size={14} />
              Video ({videoFormats.length})
            </button>
            <button
              type="button"
              className={`seg-tab ${tab === "audio" ? "seg-tab-active" : ""}`}
              onClick={() => {
                setTab("audio");
                if (audioFormats[0]) onSelectFormat(audioFormats[0].formatId);
              }}
            >
              <Music size={14} />
              Audio Only ({audioFormats.length})
            </button>
          </div>
        )}

        <div className="format-grid">
          {visibleFormats.length === 0 ? (
            <button
              type="button"
              className="format-card format-card-selected"
              onClick={() => onSelectFormat("best")}
            >
              <div className="format-card-top">
                <strong>Best Available</strong>
                <Check size={14} />
              </div>
              <span className="format-card-sub">Automatic yt-dlp stream selection</span>
            </button>
          ) : (
            visibleFormats.map((fmt) => {
              const selected = fmt.formatId === selectedFormatId;
              const sizeLabel = fmt.filesizeApprox
                ? `~${formatBytes(fmt.filesizeApprox)}`
                : fmt.tbrKbps
                  ? `${Math.round(fmt.tbrKbps)} kbps`
                  : "Stream";
              return (
                <button
                  key={fmt.formatId}
                  type="button"
                  className={`format-card ${selected ? "format-card-selected" : ""}`}
                  onClick={() => onSelectFormat(fmt.formatId)}
                >
                  <div className="format-card-top">
                    <span className="format-res">
                      {fmt.height ? `${fmt.height}p` : fmt.resolution}
                      {fmt.fps && fmt.fps >= 48 ? `${Math.round(fmt.fps)}` : ""}
                    </span>
                    <span className="format-ext">{fmt.ext.toUpperCase()}</span>
                  </div>
                  <div className="format-card-meta">
                    <span>{sizeLabel}</span>
                    {fmt.needsAudioMerge && (
                      <span className="merge-chip">+ ffmpeg audio</span>
                    )}
                  </div>
                </button>
              );
            })
          )}
        </div>

        {tab === "video" && (
          <label className="sub-toggle-row">
            <div className="sub-toggle-info">
              <Subtitles size={15} />
              <div>
                <div className="setting-label">Embed English subtitles</div>
                <div className="setting-hint">
                  Downloads English captions (manual or auto-generated) and embeds via ffmpeg
                </div>
              </div>
            </div>
            <input
              type="checkbox"
              className="toggle-input"
              checked={embedSubtitles}
              onChange={(e) => onToggleEmbedSubtitles(e.target.checked)}
            />
          </label>
        )}

        <div className="modal-footer">
          <button type="button" className="btn-ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn-primary" onClick={onConfirm}>
            <Download size={15} />
            <span>Download{tab === "video" ? " & Merge" : " Audio"}</span>
          </button>
        </div>
      </section>
    </div>
  );
}
