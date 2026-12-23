import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  ClipboardCopy,
  Code2,
  Download,
  ExternalLink,
  Loader2,
  RefreshCw,
  Scale,
  User,
  X,
} from "lucide-react";
import { checkForAppUpdate, type AppUpdateStatus } from "../utils/updater";

const DEVELOPER_NAME = "Timothy Dzokoto";
const DEVELOPER_URL = "https://github.com/timothydzokoto";

const CREDITS = [
  "Tauri v2",
  "Rust & Tokio",
  "Reqwest",
  "SQLite",
  "yt-dlp",
  "FFmpeg",
  "React 19",
];

interface AboutModalProps {
  activeDownloadsCount?: number;
  onClose: () => void;
}

export function AboutModal({ activeDownloadsCount = 0, onClose }: AboutModalProps) {
  const [appVersion, setAppVersion] = useState("0.6.2");
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [installPercent, setInstallPercent] = useState<number | null>(null);
  const [updateResult, setUpdateResult] = useState<AppUpdateStatus | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [diagCopied, setDiagCopied] = useState(false);

  useEffect(() => {
    let active = true;
    getVersion()
      .then((ver) => {
        if (active && ver) setAppVersion(ver);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  function openLink(url: string) {
    void invoke("open_external_url", { url }).catch(() => {});
  }

  async function handleCheckUpdates() {
    if (checkingUpdate || installingUpdate) return;
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const res = await checkForAppUpdate();
      setUpdateResult(res);
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Could not reach GitHub Releases";
      setUpdateError(msg);
    } finally {
      setCheckingUpdate(false);
    }
  }

  async function handleInstallSignedUpdate() {
    if (!updateResult || updateResult.kind !== "signed" || installingUpdate) return;
    if (activeDownloadsCount > 0) {
      setUpdateError(
        `Pause or finish ${activeDownloadsCount} active transfer(s) before installing and restarting.`,
      );
      return;
    }
    setInstallingUpdate(true);
    setUpdateError(null);
    try {
      await updateResult.install((pct) => setInstallPercent(pct));
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Update installation failed";
      setUpdateError(msg);
      setInstallingUpdate(false);
    }
  }

  async function handleCopyDiagnostics() {
    try {
      const summary = await invoke<string>("get_diagnostics_summary");
      await navigator.clipboard.writeText(summary);
      setDiagCopied(true);
      window.setTimeout(() => setDiagCopied(false), 2000);
    } catch {
      // Clipboard unavailable.
    }
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel about-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="About SpliceDM"
      >
        <div className="modal-top">
          <div className="about-hero">
            <img src="/logo.png" alt="SpliceDM" className="about-logo" />
            <div>
              <h2 className="modal-title">SpliceDM</h2>
              <p className="modal-subtitle">
                Version {appVersion} · Cross-Platform Download Manager
              </p>
            </div>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close about dialog"
          >
            <X size={16} />
          </button>
        </div>

        <p className="about-desc">
          High-performance multi-segment HTTP download engine with dynamic work stealing,
          crash-safe SQLite resume, bundled streaming media extraction, and a Manifest V3
          browser companion.
        </p>

        <div className="about-card">
          <div className="about-row">
            <span className="about-key">
              <User size={13} />
              Developer
            </span>
            <span className="about-val">{DEVELOPER_NAME}</span>
          </div>

          <div className="about-row">
            <span className="about-key">
              <Code2 size={13} />
              Website
            </span>
            <button
              type="button"
              className="about-link-btn"
              onClick={() => openLink(DEVELOPER_URL)}
            >
              <span>github.com/timothydzokoto</span>
              <ExternalLink size={12} />
            </button>
          </div>

          <div className="about-row">
            <span className="about-key">
              <Scale size={13} />
              License
            </span>
            <span className="about-val">GPLv3 · Copyright © 2026 {DEVELOPER_NAME}</span>
          </div>
        </div>

        <div className="setting-group">
          <div className="setting-label">Powered By</div>
          <div className="credits-chips">
            {CREDITS.map((name) => (
              <span key={name} className="credit-chip">
                {name}
              </span>
            ))}
          </div>
        </div>

        {updateResult?.kind === "upToDate" && (
          <div className="ytdlp-status-msg">
            SpliceDM v{updateResult.currentVersion} is up to date.
          </div>
        )}
        {updateResult?.kind === "signed" && (
          <div className="ytdlp-status-msg">
            SpliceDM v{updateResult.version} is ready to install.
          </div>
        )}
        {updateResult?.kind === "github" && (
          <div className="ytdlp-status-msg">
            SpliceDM v{updateResult.version} is available on GitHub Releases.
          </div>
        )}
        {updateError && <div className="ytdlp-status-err">{updateError}</div>}

        <div className="modal-footer modal-footer-between">
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            {updateResult?.kind === "signed" ? (
              <button
                type="button"
                className="btn-primary"
                disabled={installingUpdate}
                onClick={() => void handleInstallSignedUpdate()}
              >
                {installingUpdate ? (
                  <Loader2 size={13} className="spin" />
                ) : (
                  <Download size={13} />
                )}
                <span>
                  {installingUpdate
                    ? installPercent !== null
                      ? `Installing (${installPercent}%)...`
                      : "Installing..."
                    : `Install v${updateResult.version}`}
                </span>
              </button>
            ) : updateResult?.kind === "github" ? (
              <button
                type="button"
                className="btn-primary"
                onClick={() => openLink(updateResult.releaseUrl)}
              >
                <ExternalLink size={13} />
                <span>Download v{updateResult.version}</span>
              </button>
            ) : (
              <button
                type="button"
                className="btn-ghost"
                disabled={checkingUpdate}
                onClick={() => void handleCheckUpdates()}
              >
                {checkingUpdate ? (
                  <Loader2 size={13} className="spin" />
                ) : (
                  <RefreshCw size={13} />
                )}
                <span>{checkingUpdate ? "Checking..." : "Check for Updates"}</span>
              </button>
            )}
            <button
              type="button"
              className="btn-ghost"
              onClick={() => void handleCopyDiagnostics()}
              title="Copy privacy-safe system diagnostics for bug reports"
            >
              {diagCopied ? <Check size={13} /> : <ClipboardCopy size={13} />}
              <span>{diagCopied ? "Copied" : "Copy Diagnostics"}</span>
            </button>
          </div>
          <button type="button" className="btn-primary" onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  );
}
