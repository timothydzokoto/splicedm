import { open } from "@tauri-apps/plugin-dialog";
import { Folder, FolderSearch, RotateCcw, X } from "lucide-react";
import { ALL_CATEGORIES, CATEGORY_LABELS } from "./CategoryIcon";

const SEGMENT_OPTIONS = [1, 4, 8, 16] as const;

interface SettingsModalProps {
  outputDir: string;
  defaultDownloadDir: string;
  onOutputDirChange: (dir: string) => void;
  segmentCount: number;
  onSegmentCountChange: (count: number) => void;
  organizeByCategory: boolean;
  onToggleOrganize: (checked: boolean) => void;
  theme: "dark" | "light";
  onThemeChange: (theme: "dark" | "light") => void;
  onClose: () => void;
}

export function SettingsModal({
  outputDir,
  defaultDownloadDir,
  onOutputDirChange,
  segmentCount,
  onSegmentCountChange,
  organizeByCategory,
  onToggleOrganize,
  theme,
  onThemeChange,
  onClose,
}: SettingsModalProps) {
  async function handleBrowseFolder() {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        defaultPath: outputDir.trim() || defaultDownloadDir || undefined,
        title: "Select Base Download Folder",
      });
      if (typeof selected === "string" && selected.trim()) {
        onOutputDirChange(selected);
      }
    } catch {
      // Dialog cancelled or unavailable.
    }
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel settings-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Download settings"
      >
        <div className="modal-top">
          <div>
            <h2 className="modal-title">Download Settings</h2>
            <p className="modal-subtitle">
              Applies to direct downloads, media streams, and Chrome handoffs.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close settings"
          >
            <X size={16} />
          </button>
        </div>

        <div className="settings-body">
          <div className="setting-group">
            <label className="setting-label" htmlFor="save-dir-input">
              Base Save Directory
            </label>
            <div className="dir-input-row">
              <div className="dir-input-wrap">
                <Folder size={14} className="dir-icon" />
                <input
                  id="save-dir-input"
                  type="text"
                  className="text-input"
                  value={outputDir}
                  placeholder="Default system Downloads folder"
                  onChange={(e) => onOutputDirChange(e.target.value)}
                />
              </div>
              <button
                type="button"
                className="btn-ghost"
                onClick={() => void handleBrowseFolder()}
                title="Browse for download folder"
              >
                <FolderSearch size={14} />
                <span>Browse</span>
              </button>
              {defaultDownloadDir && outputDir !== defaultDownloadDir && (
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => onOutputDirChange(defaultDownloadDir)}
                  title="Reset to default system Downloads folder"
                >
                  <RotateCcw size={13} />
                </button>
              )}
            </div>
          </div>

          <div className="setting-group">
            <div className="setting-label">Parallel HTTP Segments</div>
            <div className="pill-selector">
              {SEGMENT_OPTIONS.map((n) => (
                <button
                  key={n}
                  type="button"
                  className={`pill-opt ${segmentCount === n ? "pill-opt-active" : ""}`}
                  onClick={() => onSegmentCountChange(n)}
                >
                  {n} {n === 1 ? "stream" : "segments"}
                </button>
              ))}
            </div>
          </div>

          <div className="setting-group">
            <label className="switch-row">
              <div>
                <div className="setting-label">Sort into folders by file type</div>
                <div className="setting-hint">
                  Places files into{" "}
                  {ALL_CATEGORIES.map((c) => CATEGORY_LABELS[c]).join(", ")} subfolders
                </div>
              </div>
              <input
                type="checkbox"
                className="toggle-input"
                checked={organizeByCategory}
                onChange={(e) => onToggleOrganize(e.target.checked)}
              />
            </label>
          </div>

          <div className="setting-group">
            <div className="setting-label">Appearance</div>
            <div className="pill-selector">
              <button
                type="button"
                className={`pill-opt ${theme === "dark" ? "pill-opt-active" : ""}`}
                onClick={() => onThemeChange("dark")}
              >
                Dark
              </button>
              <button
                type="button"
                className={`pill-opt ${theme === "light" ? "pill-opt-active" : ""}`}
                onClick={() => onThemeChange("light")}
              >
                Light
              </button>
            </div>
          </div>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn-primary" onClick={onClose}>
            Done
          </button>
        </div>
      </section>
    </div>
  );
}
