import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { Code2, ExternalLink, Scale, User, X } from "lucide-react";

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
  onClose: () => void;
}

export function AboutModal({ onClose }: AboutModalProps) {
  const [appVersion, setAppVersion] = useState("0.4.0");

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
            <span className="about-val">MIT · Copyright © 2026 {DEVELOPER_NAME}</span>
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

        <div className="modal-footer">
          <button type="button" className="btn-primary" onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  );
}
