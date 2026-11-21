import { useMemo, useRef, useState, type ChangeEvent } from "react";
import { Clock, Download, FileUp, ListPlus, X } from "lucide-react";

const URL_REGEX = /https?:\/\/[^\s<>"'`]+/gi;

export function extractUrlsFromText(text: string): string[] {
  const matches = text.match(URL_REGEX) ?? [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of matches) {
    const cleaned = raw.replace(/[),.;]+$/, "");
    if (!seen.has(cleaned)) {
      seen.add(cleaned);
      out.push(cleaned);
    }
  }
  return out;
}

interface BatchImportModalProps {
  scheduleEnabled: boolean;
  scheduleStartTime: string;
  onQueueNow: (urls: string[]) => void;
  onQueueScheduled: (urls: string[]) => void;
  onClose: () => void;
}

export function BatchImportModal({
  scheduleEnabled,
  scheduleStartTime,
  onQueueNow,
  onQueueScheduled,
  onClose,
}: BatchImportModalProps) {
  const [rawText, setRawText] = useState("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const parsedUrls = useMemo(() => extractUrlsFromText(rawText), [rawText]);

  function handleFilePicked(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === "string") {
        setRawText((prev) => (prev.trim() ? `${prev.trim()}\n${reader.result}` : reader.result as string));
      }
    };
    reader.readAsText(file);
    e.target.value = "";
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel batch-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Batch URL import"
      >
        <div className="modal-top">
          <div>
            <h2 className="modal-title">Batch URL Import</h2>
            <p className="modal-subtitle">
              Paste multiple links (one per line) or import a `.txt` list. Excess items queue
              automatically under your concurrency limit.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close batch import"
          >
            <X size={16} />
          </button>
        </div>

        <div className="batch-toolbar">
          <input
            ref={fileInputRef}
            type="file"
            accept=".txt,.lst,.csv,.m3u"
            style={{ display: "none" }}
            onChange={handleFilePicked}
          />
          <button
            type="button"
            className="btn-subtle"
            onClick={() => fileInputRef.current?.click()}
          >
            <FileUp size={13} />
            <span>Import .txt File</span>
          </button>
          <span className="batch-count-pill">
            <ListPlus size={12} />
            {parsedUrls.length} unique URL{parsedUrls.length === 1 ? "" : "s"} detected
          </span>
        </div>

        <textarea
          className="batch-textarea"
          rows={8}
          placeholder={"https://example.com/archive-1.zip\nhttps://example.com/archive-2.zip\nhttps://www.youtube.com/watch?v=..."}
          value={rawText}
          onChange={(e) => setRawText(e.target.value)}
          autoFocus
        />

        <div className="modal-footer">
          <button type="button" className="btn-ghost" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn-ghost"
            disabled={parsedUrls.length === 0}
            onClick={() => onQueueScheduled(parsedUrls)}
            title={
              scheduleEnabled
                ? `Hold until scheduled start (${scheduleStartTime})`
                : "Add to deferred schedule queue"
            }
          >
            <Clock size={14} />
            <span>Schedule ({parsedUrls.length})</span>
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={parsedUrls.length === 0}
            onClick={() => onQueueNow(parsedUrls)}
          >
            <Download size={15} />
            <span>Start Now ({parsedUrls.length})</span>
          </button>
        </div>
      </section>
    </div>
  );
}
