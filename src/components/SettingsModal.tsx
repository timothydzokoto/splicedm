import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Folder,
  FolderSearch,
  Gauge,
  Globe,
  Loader2,
  Network,
  Puzzle,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { ALL_CATEGORIES, CATEGORY_LABELS } from "./CategoryIcon";

type SettingsTab = "general" | "engine" | "integrations";

const SEGMENT_OPTIONS = [1, 4, 8, 16] as const;
const CONCURRENT_OPTIONS = [1, 2, 3, 5, 8] as const;
const MIB = 1024 * 1024;
const SPEED_PRESETS: Array<{ label: string; bps: number }> = [
  { label: "Unlimited", bps: 0 },
  { label: "1 MB/s", bps: 1 * MIB },
  { label: "5 MB/s", bps: 5 * MIB },
  { label: "10 MB/s", bps: 10 * MIB },
  { label: "25 MB/s", bps: 25 * MIB },
];

interface SettingsModalProps {
  outputDir: string;
  defaultDownloadDir: string;
  onOutputDirChange: (dir: string) => void;
  segmentCount: number;
  onSegmentCountChange: (count: number) => void;
  speedLimitBps: number;
  onSpeedLimitChange: (bps: number) => void;
  maxConcurrent: number;
  onMaxConcurrentChange: (max: number) => void;
  organizeByCategory: boolean;
  onToggleOrganize: (checked: boolean) => void;
  compactHandoff: boolean;
  onToggleCompactHandoff: (checked: boolean) => void;
  autoCloseMini: boolean;
  onToggleAutoCloseMini: (checked: boolean) => void;
  clipboardMonitor: boolean;
  onToggleClipboardMonitor: (checked: boolean) => void;
  proxyUrl: string;
  onProxyUrlApply: (proxy: string) => Promise<void>;
  theme: "dark" | "light";
  onThemeChange: (theme: "dark" | "light") => void;
  onOpenAbout: () => void;
  onClose: () => void;
}

export function SettingsModal({
  outputDir,
  defaultDownloadDir,
  onOutputDirChange,
  segmentCount,
  onSegmentCountChange,
  speedLimitBps,
  onSpeedLimitChange,
  maxConcurrent,
  onMaxConcurrentChange,
  organizeByCategory,
  onToggleOrganize,
  compactHandoff,
  onToggleCompactHandoff,
  autoCloseMini,
  onToggleAutoCloseMini,
  clipboardMonitor,
  onToggleClipboardMonitor,
  proxyUrl,
  onProxyUrlApply,
  theme,
  onThemeChange,
  onOpenAbout,
  onClose,
}: SettingsModalProps) {
  const [activeTab, setActiveTab] = useState<SettingsTab>("general");
  const [customMbInput, setCustomMbInput] = useState<string>(() =>
    speedLimitBps > 0 ? String(Number((speedLimitBps / MIB).toFixed(2))) : "",
  );
  const [proxyInput, setProxyInput] = useState(proxyUrl);
  const [proxySaving, setProxySaving] = useState(false);
  const [proxyMsg, setProxyMsg] = useState<string | null>(null);
  const [proxyErr, setProxyErr] = useState<string | null>(null);
  const [autostartEnabled, setAutostartEnabled] = useState(false);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [ytdlpVersion, setYtdlpVersion] = useState<string | null>(null);
  const [ytdlpUpdating, setYtdlpUpdating] = useState(false);
  const [ytdlpMessage, setYtdlpMessage] = useState<string | null>(null);
  const [ytdlpError, setYtdlpError] = useState<string | null>(null);
  const [extIdInput, setExtIdInput] = useState("");
  const [extRegistering, setExtRegistering] = useState(false);
  const [extMessage, setExtMessage] = useState<string | null>(null);
  const [extError, setExtError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    invoke<string>("get_ytdlp_version")
      .then((ver) => {
        if (active) setYtdlpVersion(ver);
      })
      .catch(() => {
        if (active) setYtdlpVersion("Unavailable");
      });
    invoke<boolean>("get_autostart_enabled")
      .then((enabled) => {
        if (active) setAutostartEnabled(enabled);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  async function handleToggleAutostart(checked: boolean) {
    if (autostartBusy) return;
    setAutostartBusy(true);
    try {
      const next = await invoke<boolean>("set_autostart_enabled", { enabled: checked });
      setAutostartEnabled(next);
    } catch {
      // Revert silently if OS blocks startup registration.
    } finally {
      setAutostartBusy(false);
    }
  }

  async function handleApplyProxy(nextVal: string) {
    if (proxySaving) return;
    setProxySaving(true);
    setProxyMsg(null);
    setProxyErr(null);
    try {
      await onProxyUrlApply(nextVal);
      setProxyInput(nextVal.trim());
      setProxyMsg(
        nextVal.trim()
          ? "Proxy applied to HTTP downloads and yt-dlp."
          : "Proxy cleared — using direct connection.",
      );
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Invalid proxy URL (use http://, https://, or socks5://)";
      setProxyErr(msg);
    } finally {
      setProxySaving(false);
    }
  }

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

  function handleSelectPreset(bps: number) {
    onSpeedLimitChange(bps);
    setCustomMbInput(bps > 0 ? String(Number((bps / MIB).toFixed(2))) : "");
  }

  function handleCustomSpeedChange(raw: string) {
    setCustomMbInput(raw);
    const trimmed = raw.trim();
    if (!trimmed) {
      onSpeedLimitChange(0);
      return;
    }
    const parsed = Number(trimmed);
    if (Number.isFinite(parsed) && parsed >= 0) {
      onSpeedLimitChange(Math.round(parsed * MIB));
    }
  }

  async function handleUpdateYtdlp() {
    if (ytdlpUpdating) return;
    setYtdlpUpdating(true);
    setYtdlpMessage(null);
    setYtdlpError(null);
    try {
      const summary = await invoke<string>("update_ytdlp");
      setYtdlpMessage(summary);
      const latestVer = await invoke<string>("get_ytdlp_version");
      setYtdlpVersion(latestVer);
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to update yt-dlp";
      setYtdlpError(msg);
    } finally {
      setYtdlpUpdating(false);
    }
  }

  async function handleRegisterNativeHost() {
    const trimmed = extIdInput.trim();
    if (!trimmed || extRegistering) return;
    setExtRegistering(true);
    setExtMessage(null);
    setExtError(null);
    try {
      const summary = await invoke<string>("register_native_host", {
        extensionId: trimmed,
      });
      setExtMessage(summary);
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to register native messaging host";
      setExtError(msg);
    } finally {
      setExtRegistering(false);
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
              Applies live to active transfers, queued items, media streams, and Chrome handoffs.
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

        <div className="segmented-tabs">
          <button
            type="button"
            className={`seg-tab ${activeTab === "general" ? "seg-tab-active" : ""}`}
            onClick={() => setActiveTab("general")}
          >
            <SlidersHorizontal size={13} />
            General
          </button>
          <button
            type="button"
            className={`seg-tab ${activeTab === "engine" ? "seg-tab-active" : ""}`}
            onClick={() => setActiveTab("engine")}
          >
            <Gauge size={13} />
            Engine
          </button>
          <button
            type="button"
            className={`seg-tab ${activeTab === "integrations" ? "seg-tab-active" : ""}`}
            onClick={() => setActiveTab("integrations")}
          >
            <Puzzle size={13} />
            Integrations
          </button>
        </div>

        <div className="settings-body">
          {activeTab === "general" && (
            <>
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
                <label className="switch-row">
                  <div>
                    <div className="setting-label">
                      Compact floating window for browser downloads
                    </div>
                    <div className="setting-hint">
                      Shows a small active-transfer card when SpliceDM is closed or minimized
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    className="toggle-input"
                    checked={compactHandoff}
                    onChange={(e) => onToggleCompactHandoff(e.target.checked)}
                  />
                </label>
              </div>

              {compactHandoff && (
                <div className="setting-group">
                  <label className="switch-row">
                    <div>
                      <div className="setting-label">
                        Auto-close progress window when finished
                      </div>
                      <div className="setting-hint">
                        Hides the floating window to the tray shortly after the last download completes
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      className="toggle-input"
                      checked={autoCloseMini}
                      onChange={(e) => onToggleAutoCloseMini(e.target.checked)}
                    />
                  </label>
                </div>
              )}

              <div className="setting-group">
                <label className="switch-row">
                  <div>
                    <div className="setting-label">Launch at system startup</div>
                    <div className="setting-hint">
                      Starts silently in the system tray so browser handoffs work from boot
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    className="toggle-input"
                    checked={autostartEnabled}
                    disabled={autostartBusy}
                    onChange={(e) => void handleToggleAutostart(e.target.checked)}
                  />
                </label>
              </div>

              <div className="setting-group">
                <label className="switch-row">
                  <div>
                    <div className="setting-label">Monitor clipboard for download links</div>
                    <div className="setting-hint">
                      Shows a quick prompt when you copy a direct file, YouTube, or stream URL
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    className="toggle-input"
                    checked={clipboardMonitor}
                    onChange={(e) => onToggleClipboardMonitor(e.target.checked)}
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
            </>
          )}

          {activeTab === "engine" && (
            <>
              <div className="setting-group">
                <div className="setting-label-row">
                  <span className="setting-label">Global Speed Limit</span>
                  <span className="setting-hint">Live token bucket · 0 = Unlimited</span>
                </div>
                <div className="pill-selector">
                  {SPEED_PRESETS.map((preset) => (
                    <button
                      key={preset.label}
                      type="button"
                      className={`pill-opt ${speedLimitBps === preset.bps ? "pill-opt-active" : ""}`}
                      onClick={() => handleSelectPreset(preset.bps)}
                    >
                      {preset.label}
                    </button>
                  ))}
                </div>
                <div className="custom-speed-row">
                  <Gauge size={13} className="custom-speed-icon" />
                  <input
                    type="number"
                    min="0"
                    step="0.5"
                    className="custom-speed-input"
                    placeholder="Custom cap in MB/s (e.g. 2.5)"
                    value={customMbInput}
                    onChange={(e) => handleCustomSpeedChange(e.target.value)}
                  />
                  <span className="custom-speed-unit">MB/s</span>
                </div>
              </div>

              <div className="setting-group">
                <div className="setting-label-row">
                  <span className="setting-label">Max Concurrent Downloads</span>
                  <span className="setting-hint">Excess transfers auto-queue</span>
                </div>
                <div className="pill-selector">
                  {CONCURRENT_OPTIONS.map((n) => (
                    <button
                      key={n}
                      type="button"
                      className={`pill-opt ${maxConcurrent === n ? "pill-opt-active" : ""}`}
                      onClick={() => onMaxConcurrentChange(n)}
                    >
                      {n}
                    </button>
                  ))}
                </div>
              </div>

              <div className="setting-group">
                <div className="setting-label-row">
                  <span className="setting-label">Parallel HTTP Segments</span>
                  <span className="setting-hint">Auto-splits slow segments</span>
                </div>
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
                <div className="setting-label-row">
                  <span className="setting-label">HTTP / HTTPS / SOCKS5 Proxy</span>
                  <span className="setting-hint">Applies to HTTP engine &amp; yt-dlp</span>
                </div>
                <div className="dir-input-row">
                  <div className="dir-input-wrap">
                    <Network size={14} className="dir-icon" />
                    <input
                      type="text"
                      className="text-input"
                      value={proxyInput}
                      placeholder="e.g. socks5://127.0.0.1:1080 or http://user:pass@host:8080"
                      onChange={(e) => setProxyInput(e.target.value)}
                    />
                  </div>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={proxySaving}
                    onClick={() => void handleApplyProxy(proxyInput)}
                  >
                    {proxySaving ? <Loader2 size={14} className="spin" /> : null}
                    <span>Apply</span>
                  </button>
                  {proxyUrl && (
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={proxySaving}
                      onClick={() => void handleApplyProxy("")}
                      title="Clear proxy and use direct connection"
                    >
                      <X size={13} />
                    </button>
                  )}
                </div>
                {proxyMsg && <div className="ytdlp-status-msg">{proxyMsg}</div>}
                {proxyErr && <div className="ytdlp-status-err">{proxyErr}</div>}
              </div>
            </>
          )}

          {activeTab === "integrations" && (
            <>
              <div className="setting-group">
                <div className="setting-label">yt-dlp Media Engine</div>
                <div className="ytdlp-engine-row">
                  <div>
                    <span className="ytdlp-version-pill">
                      {ytdlpVersion ? `v${ytdlpVersion}` : "Checking..."}
                    </span>
                    <div className="setting-hint">
                      Writable sidecar for YouTube, HLS &amp; DASH extraction
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={() => void handleUpdateYtdlp()}
                    disabled={ytdlpUpdating}
                  >
                    {ytdlpUpdating ? (
                      <Loader2 size={14} className="spin" />
                    ) : (
                      <RefreshCw size={14} />
                    )}
                    <span>{ytdlpUpdating ? "Updating..." : "Update yt-dlp"}</span>
                  </button>
                </div>
                {ytdlpMessage && <div className="ytdlp-status-msg">{ytdlpMessage}</div>}
                {ytdlpError && <div className="ytdlp-status-err">{ytdlpError}</div>}
              </div>

              <div className="setting-group">
                <div className="setting-label-row">
                  <span className="setting-label">Browser Extension Host</span>
                  <span className="setting-hint">Chrome, Edge, Brave, Vivaldi &amp; Firefox</span>
                </div>
                <div className="dir-input-row">
                  <div className="dir-input-wrap">
                    <Globe size={14} className="dir-icon" />
                    <input
                      type="text"
                      className="text-input"
                      value={extIdInput}
                      placeholder="Paste 32-char Extension ID from chrome://extensions"
                      onChange={(e) => setExtIdInput(e.target.value)}
                    />
                  </div>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={() => void handleRegisterNativeHost()}
                    disabled={!extIdInput.trim() || extRegistering}
                  >
                    {extRegistering ? <Loader2 size={14} className="spin" /> : null}
                    <span>{extRegistering ? "Registering..." : "Register Host"}</span>
                  </button>
                </div>
                {extMessage && <div className="ytdlp-status-msg">{extMessage}</div>}
                {extError && <div className="ytdlp-status-err">{extError}</div>}
              </div>
            </>
          )}
        </div>

        <div className="modal-footer modal-footer-between">
          <button
            type="button"
            className="btn-ghost"
            onClick={() => {
              onClose();
              onOpenAbout();
            }}
          >
            About SpliceDM
          </button>
          <button type="button" className="btn-primary" onClick={onClose}>
            Done
          </button>
        </div>
      </section>
    </div>
  );
}
