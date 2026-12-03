import { useState, type FormEvent } from "react";
import { Link2, Play, RefreshCw, X } from "lucide-react";
import type { DownloadItemState } from "../types/download";

interface UpdateUrlModalProps {
  item: DownloadItemState;
  onSave: (newUrl: string, resumeImmediately: boolean) => Promise<void>;
  onClose: () => void;
}

export function UpdateUrlModal({ item, onSave, onClose }: UpdateUrlModalProps) {
  const [nextUrl, setNextUrl] = useState(item.url);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(resumeImmediately: boolean) {
    const trimmed = nextUrl.trim();
    if (!trimmed) {
      setError("Please enter a valid http:// or https:// download URL.");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave(trimmed, resumeImmediately);
      onClose();
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to update download URL";
      setError(msg);
    } finally {
      setSaving(false);
    }
  }

  function handleFormSubmit(e: FormEvent) {
    e.preventDefault();
    void submit(true);
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel settings-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Update download link"
      >
        <div className="modal-top">
          <div>
            <h2 className="modal-title">Update Download Link</h2>
            <p className="modal-subtitle">
              Replace an expired link for <strong>{item.fileName}</strong> while keeping your
              downloaded progress intact.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close dialog"
          >
            <X size={16} />
          </button>
        </div>

        <form className="settings-body" onSubmit={handleFormSubmit}>
          <div className="setting-group">
            <label className="setting-label" htmlFor="update-url-input">
              New Source URL
            </label>
            <div className="dir-input-wrap">
              <Link2 size={14} className="dir-icon" />
              <input
                id="update-url-input"
                type="url"
                className="text-input"
                value={nextUrl}
                onChange={(e) => setNextUrl(e.target.value)}
                placeholder="https://..."
                autoFocus
                required
              />
            </div>
            <div className="setting-hint">
              Your existing partial file and segment offsets will be preserved so SpliceDM resumes
              from where it stopped.
            </div>
          </div>

          {error && (
            <div className="ytdlp-status-err" role="alert">
              {error}
            </div>
          )}

          <div className="modal-footer">
            <button type="button" className="btn-ghost" onClick={onClose} disabled={saving}>
              Cancel
            </button>
            <button
              type="button"
              className="btn-ghost"
              disabled={saving || !nextUrl.trim()}
              onClick={() => void submit(false)}
            >
              <RefreshCw size={13} />
              <span>Save Only</span>
            </button>
            <button
              type="submit"
              className="btn-primary"
              disabled={saving || !nextUrl.trim()}
            >
              <Play size={13} />
              <span>{saving ? "Updating..." : "Save & Resume"}</span>
            </button>
          </div>
        </form>
      </section>
    </div>
  );
}
