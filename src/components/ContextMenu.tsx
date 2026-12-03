import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronUp,
  Copy,
  ExternalLink,
  FolderOpen,
  Link2,
  Pause,
  Play,
  RefreshCw,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import type { DownloadItemState } from "../types/download";

interface ContextMenuProps {
  x: number;
  y: number;
  item: DownloadItemState;
  expanded: boolean;
  onClose: () => void;
  onPause: () => void;
  onResume: () => void;
  onForceStart: () => void;
  onCancel: () => void;
  onOpenFile: (path: string) => void;
  onReveal: (path: string) => void;
  onToggleExpand: () => void;
  onCopyUrl: (url: string) => void;
  onCopyPath: (path: string) => void;
  onEditUrl: () => void;
  onDelete: () => void;
}

export function ContextMenu({
  x,
  y,
  item,
  expanded,
  onClose,
  onPause,
  onResume,
  onForceStart,
  onCancel,
  onOpenFile,
  onReveal,
  onToggleExpand,
  onCopyUrl,
  onCopyPath,
  onEditUrl,
  onDelete,
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const maxLeft = Math.max(8, window.innerWidth - rect.width - 10);
    const maxTop = Math.max(8, window.innerHeight - rect.height - 10);
    setPos({
      left: Math.min(x, maxLeft),
      top: Math.min(y, maxTop),
    });
  }, [x, y]);

  useEffect(() => {
    const handleDismiss = () => onClose();
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("mousedown", handleDismiss);
    window.addEventListener("scroll", handleDismiss, true);
    window.addEventListener("keydown", handleKey);
    return () => {
      window.removeEventListener("mousedown", handleDismiss);
      window.removeEventListener("scroll", handleDismiss, true);
      window.removeEventListener("keydown", handleKey);
    };
  }, [onClose]);

  const isActive =
    item.status === "queued" ||
    item.status === "connecting" ||
    item.status === "downloading" ||
    item.status === "recovering" ||
    item.status === "merging";

  const canPause =
    (item.status === "downloading" || item.status === "recovering") &&
    (item.kind === "media" || item.supportsRanges);

  const canResume =
    (item.status === "paused" || item.status === "failed") &&
    ((item.kind === "http" && item.supportsRanges && item.segments.length > 0) ||
      (item.kind === "media" && item.supportsRanges));

  return (
    <div
      ref={menuRef}
      className="ctx-menu"
      style={{ left: pos.left, top: pos.top }}
      role="menu"
      onMouseDown={(e) => e.stopPropagation()}
    >
      {!isActive && item.status === "completed" && item.outputPath && (
        <>
          <button
            type="button"
            className="ctx-item"
            onClick={() => {
              onOpenFile(item.outputPath as string);
              onClose();
            }}
          >
            <ExternalLink size={13} />
            <span>Open File</span>
          </button>
          <button
            type="button"
            className="ctx-item"
            onClick={() => {
              onReveal(item.outputPath as string);
              onClose();
            }}
          >
            <FolderOpen size={13} />
            <span>Show in Folder</span>
          </button>
          <div className="ctx-divider" />
        </>
      )}

      {item.status === "queued" && (
        <button
          type="button"
          className="ctx-item"
          onClick={() => {
            onForceStart();
            onClose();
          }}
        >
          <Zap size={13} />
          <span>Force Start Now</span>
        </button>
      )}

      {canPause && (
        <button
          type="button"
          className="ctx-item"
          onClick={() => {
            onPause();
            onClose();
          }}
        >
          <Pause size={13} />
          <span>Pause Transfer</span>
        </button>
      )}

      {canResume && (
        <>
          <button
            type="button"
            className="ctx-item"
            onClick={() => {
              onResume();
              onClose();
            }}
          >
            <Play size={13} />
            <span>Resume Transfer</span>
          </button>
          <button
            type="button"
            className="ctx-item"
            onClick={() => {
              onEditUrl();
              onClose();
            }}
          >
            <RefreshCw size={13} />
            <span>Update Download Link...</span>
          </button>
        </>
      )}

      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onCopyUrl(item.url);
          onClose();
        }}
      >
        <Link2 size={13} />
        <span>Copy Source URL</span>
      </button>

      {item.outputPath && (
        <button
          type="button"
          className="ctx-item"
          onClick={() => {
            onCopyPath(item.outputPath as string);
            onClose();
          }}
        >
          <Copy size={13} />
          <span>Copy File Path</span>
        </button>
      )}

      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onToggleExpand();
          onClose();
        }}
      >
        {expanded ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
        <span>{expanded ? "Hide Details" : "Inspect Segments & SHA-256"}</span>
      </button>

      <div className="ctx-divider" />

      {isActive ? (
        <button
          type="button"
          className="ctx-item ctx-item-danger"
          onClick={() => {
            onCancel();
            onClose();
          }}
        >
          <X size={13} />
          <span>Cancel Download</span>
        </button>
      ) : (
        <button
          type="button"
          className="ctx-item ctx-item-danger"
          onClick={() => {
            onDelete();
            onClose();
          }}
        >
          <Trash2 size={13} />
          <span>Remove from List</span>
        </button>
      )}
    </div>
  );
}
