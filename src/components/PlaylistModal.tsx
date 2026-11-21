import { useState } from "react";
import { CheckSquare, Download, ListVideo, Square, Subtitles, X } from "lucide-react";
import type {
  PlaylistEntry,
  PlaylistInfo,
  PlaylistQualityPreset,
} from "../types/download";
import { formatDurationSecs } from "../utils/format";

const QUALITY_PRESETS: Array<{ value: PlaylistQualityPreset; label: string }> = [
  { value: "best", label: "Best Video" },
  { value: "1080p", label: "1080p MP4" },
  { value: "720p", label: "720p MP4" },
  { value: "audio", label: "Audio Only" },
];

interface PlaylistModalProps {
  playlist: PlaylistInfo;
  embedSubtitles: boolean;
  onToggleEmbedSubtitles: (checked: boolean) => void;
  onConfirm: (entries: PlaylistEntry[], quality: PlaylistQualityPreset) => void;
  onClose: () => void;
}

export function PlaylistModal({
  playlist,
  embedSubtitles,
  onToggleEmbedSubtitles,
  onConfirm,
  onClose,
}: PlaylistModalProps) {
  const [selectedIds, setSelectedIds] = useState<Set<string>>(
    () => new Set(playlist.entries.map((e) => e.id)),
  );
  const [quality, setQuality] = useState<PlaylistQualityPreset>("1080p");

  const allSelected =
    playlist.entries.length > 0 && selectedIds.size === playlist.entries.length;

  function toggleOne(id: string) {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function toggleAll() {
    if (allSelected) {
      setSelectedIds(new Set());
    } else {
      setSelectedIds(new Set(playlist.entries.map((e) => e.id)));
    }
  }

  const chosenEntries = playlist.entries.filter((e) => selectedIds.has(e.id));

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel playlist-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Select playlist items"
      >
        <div className="modal-top">
          <div>
            <div className="media-chips">
              <span className="stream-pill">
                <ListVideo size={11} />
                Playlist · {playlist.entries.length} videos
              </span>
            </div>
            <h2 className="modal-title" style={{ marginTop: 6 }}>
              {playlist.title}
            </h2>
            {playlist.uploader && <p className="modal-subtitle">{playlist.uploader}</p>}
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close playlist modal"
          >
            <X size={16} />
          </button>
        </div>

        <div className="setting-group">
          <div className="setting-label">Quality Preset</div>
          <div className="pill-selector">
            {QUALITY_PRESETS.map((opt) => (
              <button
                key={opt.value}
                type="button"
                className={`pill-opt ${quality === opt.value ? "pill-opt-active" : ""}`}
                onClick={() => setQuality(opt.value)}
              >
                {opt.label}
              </button>
            ))}
          </div>
        </div>

        {quality !== "audio" && (
          <label className="sub-toggle-row">
            <div className="sub-toggle-info">
              <Subtitles size={15} />
              <div>
                <div className="setting-label">Embed English subtitles</div>
                <div className="setting-hint">
                  Attaches English captions to each queued video via ffmpeg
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

        <div className="playlist-toolbar">
          <button type="button" className="btn-subtle" onClick={toggleAll}>
            {allSelected ? <CheckSquare size={13} /> : <Square size={13} />}
            <span>{allSelected ? "Deselect All" : "Select All"}</span>
          </button>
          <span className="setting-hint">
            {chosenEntries.length} of {playlist.entries.length} selected
          </span>
        </div>

        <div className="playlist-list">
          {playlist.entries.map((entry) => {
            const checked = selectedIds.has(entry.id);
            const dur = formatDurationSecs(entry.durationSecs);
            return (
              <label
                key={entry.id}
                className={`playlist-row ${checked ? "playlist-row-selected" : ""}`}
              >
                <input
                  type="checkbox"
                  className="toggle-input"
                  checked={checked}
                  onChange={() => toggleOne(entry.id)}
                />
                <span className="playlist-idx">#{entry.index}</span>
                <span className="playlist-entry-title" title={entry.title}>
                  {entry.title}
                </span>
                {dur && <span className="playlist-dur">{dur}</span>}
              </label>
            );
          })}
        </div>

        <div className="modal-footer">
          <button type="button" className="btn-ghost" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={chosenEntries.length === 0}
            onClick={() => onConfirm(chosenEntries, quality)}
          >
            <Download size={15} />
            <span>Queue {chosenEntries.length} Videos</span>
          </button>
        </div>
      </section>
    </div>
  );
}
