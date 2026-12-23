# SpliceDM

**High-performance, cross-platform Internet Download Manager (IDM) alternative built with Tauri v2, Rust, React/TypeScript, SQLite, bundled `yt-dlp`/`ffmpeg` sidecars, and a Manifest V3 browser companion.**

![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-Tokio%20%2B%20Reqwest%20%2B%20SQLite-DEA584?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/Frontend-React%2019%20%2B%20TypeScript-61DAFB?logo=react&logoColor=black)
![Extension](https://img.shields.io/badge/Browser-Manifest%20V3%20(Chrome%20%2F%20Edge%20%2F%20Firefox)-4285F4?logo=googlechrome&logoColor=white)
![License](https://img.shields.io/badge/License-GPLv3-blue)

**Website:** https://timothydzokoto.github.io/splicedm/ · **Releases:** https://github.com/timothydzokoto/splicedm/releases · **Privacy:** [Privacy Policy](docs/privacy.html)

---

## Features

- **Multi-Segment Parallel HTTP/HTTPS Engine + Dynamic Work Stealing**
  - Probes servers via `HEAD` for `Accept-Ranges: bytes` and `Content-Length`, splitting files into 1–16 concurrent HTTP `Range` streams writing directly at exact byte offsets (`SeekFrom::Start`).
  - **IDM-style work stealing:** When a fast segment completes early, it automatically splits the slowest active remaining segment (`>= 256 KiB`) in half with zero byte overlap or gaps.
  - Per-segment exponential-backoff retries (`408`/`429`/`5xx`/EOF) and automatic single-stream fallback when a server does not support byte ranges.
- **Live Speed Limiter, Concurrency Queue, Proxy & Scheduler**
  - Live async token-bucket **Global Speed Limit** adjustable mid-transfer via the sidebar 1-click speed-cap popover or Settings (also forwarded to `yt-dlp` via `--limit-rate`).
  - Live **HTTP / HTTPS / SOCKS5 Proxy** support applied to both the Rust `reqwest` engine and `yt-dlp`.
  - Configurable **Max Concurrent Downloads** (`1..=8`) with automatic `queued` state, **Force Start Now** queue override, and instant slot handoff.
  - **Batch URL Import** (multi-line paste, `.txt` list, or window drag-and-drop), **Download Scheduler** (`HH:MM` start/stop windows), opt-in **Smart Clipboard URL Monitor**, and completion chimes/toasts.
- **Compact Floating Active-Transfer Mini-Window & System Tray**
  - When SpliceDM is closed or minimized to the tray, browser downloads open a sleek, draggable, always-on-top **compact mini-window** anchored at the bottom-right corner with inline stream quality selection, live transfer bars, 4-second completion banners (*Open File / Show in Folder*), and automatic hide-to-tray when finished.
  - **Launch at System Startup** (`--minimized` to tray) on Windows, macOS, and Linux so browser handoffs work immediately from boot.
- **Crash-Safe SQLite Persistence, Auto-Categorization & Checksums**
  - Persists both HTTP and `yt-dlp` media downloads, dynamic segment offsets, `ETag`/`Last-Modified`, and request headers in bundled SQLite (WAL mode).
  - Auto-sorts completed files into `Video/`, `Audio/`, `Programs/`, `Compressed/`, `Documents/`, `Images/`, and `Other/` subfolders, with right-click context menus, **Open File**, **Reveal in Folder**, live 28-second throughput sparkline, and streaming **SHA-256 checksum verification**.
- **Resumable Streaming Media Extraction, Playlists, Subtitles & Writable `yt-dlp` Auto-Updater**
  - Detects YouTube videos & **playlists** (`--flat-playlist` checklist picker), HLS (`.m3u8`), DASH (`.mpd`), and embedded streaming players.
  - **Pause & Resume for `yt-dlp` media streams** (`--continue` with preserved `.part` staging and automatic track skipping on resume, surviving app restarts).
  - Losslessly merges video + audio and optional **English subtitles** (`mov_text` / `srt`) via the bundled `ffmpeg` sidecar.
  - Seeds a writable `yt-dlp` binary inside `<app_data_dir>/bin/` (automatically stripping macOS Gatekeeper quarantine attributes) with a one-click **Update `yt-dlp`** button in Settings.
- **Manifest V3 Browser Companion (Chrome / Edge / Brave / Vivaldi / Firefox)**
  - Intercepts direct file downloads (`chrome.downloads`) and hands off URLs, cookies, `User-Agent`, and `Referer` headers via Native Messaging (`com.splicedm.host`), auto-launching SpliceDM silently if closed.
  - **Right-click Context Menu** (*"Download with SpliceDM"* on links/media and *"Send Page Video to SpliceDM"* on pages) plus configurable **Skip Filters** (ignored domains & file extensions) in the popup.
  - **IDM-style floating "Download with SpliceDM" overlay button** on web `<video>` players (Shadow DOM, iframe-aware) + per-tab HLS/DASH stream sniffer capturing iframe `Referer`/`Cookie` headers.
  - **Smart CDN Auto-Recovery:** Automatically refreshes expired `403`/`401`/`410` cookies/tokens mid-download via bidirectional Native Messaging without losing progress.
  - **One-click in-app host registration** in **Settings → Integrations → Browser Extension Host** (no manual shell scripts required).

---

## Architecture

```mermaid
flowchart LR
    EXT["Browser Extension (MV3)<br/>chrome.downloads / webRequest / cookies"]
    HOST["splicedm-host (Rust)<br/>Native Messaging stdio (4-byte LE JSON)"]
    BRIDGE["Loopback Bridge (127.0.0.1)<br/>256-bit Token Auth + RecoveryBroker"]
    ENGINE["Rust Download Engine<br/>Multi-Segment Range + Auto-Recovery"]
    DB["SQLite (rusqlite bundled)<br/>WAL + Segment Offsets"]
    SIDECAR["Tauri Sidecars<br/>yt-dlp + ffmpeg"]
    UI["React / TypeScript UI<br/>tauri::ipc::Channel"]

    EXT <-->|"stdin / stdout"| HOST
    HOST <-->|"Authenticated TCP"| BRIDGE
    BRIDGE -->|"Handoffs & Fresh Credentials"| ENGINE
    ENGINE <--> DB
    UI <-->|"IPC Commands & Channels"| ENGINE
    UI <-->|"Inspect & Stream"| SIDECAR
```

### Repository Structure

```text
├── src/                          # React 19 + TypeScript desktop UI
│   ├── App.tsx                   # Main app, live segment bars, stream format picker
│   ├── types/download.ts         # Shared IPC & event types
│   └── utils/format.ts           # Byte, speed, and duration formatters
├── src-tauri/                    # Tauri v2 Rust backend
│   ├── capabilities/default.json # Scoped Tauri v2 sidecar permissions
│   ├── binaries/                 # Target-triple yt-dlp & ffmpeg sidecars (gitignored)
│   └── src/
│       ├── downloader.rs         # Multi-segment HTTP engine + 403 CDN auto-recovery
│       ├── db.rs                 # Bundled SQLite persistence & crash recovery
│       ├── media.rs              # Stream detection, yt-dlp inspection & ffmpeg merge
│       ├── bridge.rs             # Authenticated loopback bridge & RecoveryBroker
│       ├── protocol.rs           # Native Messaging framing & shared DTOs
│       ├── state.rs              # Shared reqwest pool & pause/cancel control state
│       ├── error.rs              # Structured thiserror domain errors
│       ├── lib.rs                # Tauri commands & app setup
│       └── bin/splicedm-host.rs  # Standalone Native Messaging host executable
├── extension/                    # Manifest V3 TypeScript browser extension
│   ├── manifest.json             # Chrome / Edge / Firefox MV3 manifest
│   ├── popup.html / popup.css    # Extension popup UI
│   └── src/                      # Service worker (background.ts) & popup.ts
└── scripts/
    ├── fetch-sidecars.ps1 / .sh  # Downloads official yt-dlp & ffmpeg binaries
    └── install-native-host.ps1 / .sh # Registers Native Messaging manifests
```

---

## Prerequisites

- **Rust** (`rustup` / `cargo`, stable toolchain)
- **Node.js** (v20+) & **pnpm**
- **Tauri v2 OS dependencies:**
  - **Windows:** Visual Studio C++ Build Tools (Desktop development with C++) & Microsoft Edge WebView2
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`)
  - **Linux:** WebKitGTK & build essentials (see [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/))

---

## Quick Start (Desktop App)

1. **Clone the repository and install frontend dependencies:**
   ```bash
   git clone https://github.com/timothydzokoto/splicedm.git
   cd splicedm
   pnpm install
   ```

2. **Download the `yt-dlp` and `ffmpeg` sidecar binaries:**
   - **Windows (PowerShell):**
     ```powershell
     powershell -ExecutionPolicy Bypass -File .\scripts\fetch-sidecars.ps1
     ```
   - **macOS / Linux:**
     ```bash
     chmod +x ./scripts/fetch-sidecars.sh
     ./scripts/fetch-sidecars.sh
     ```

3. **Launch SpliceDM in development mode:**
   ```bash
   pnpm tauri dev
   ```

---

## Browser Extension & Native Messaging Setup

1. **Install dependencies and build the Manifest V3 extension:**
   ```bash
   pnpm --dir extension install
   pnpm --dir extension run build
   ```

2. **Load the unpacked extension in Chrome (or Edge):**
   - Open `chrome://extensions` (or `edge://extensions`).
   - Enable **Developer mode**.
   - Click **Load unpacked** and select the `extension/` folder.
   - Copy the **32-character Extension ID** displayed on the **SpliceDM Browser Companion** card.

3. **Register the Native Messaging Host (no admin privileges required):**
   - **Windows (PowerShell):**
     ```powershell
     powershell -ExecutionPolicy Bypass -File .\scripts\install-native-host.ps1 -ExtensionId <YOUR_32_CHAR_EXTENSION_ID>
     ```
   - **macOS / Linux:**
     ```bash
     chmod +x ./scripts/install-native-host.sh
     ./scripts/install-native-host.sh <YOUR_32_CHAR_EXTENSION_ID>
     ```

4. **Verify connection:**
   - Start SpliceDM (`pnpm tauri dev`).
   - Click the **SpliceDM** extension icon in Chrome — it should show **`Connected · Recovery`**, and the desktop app header will show **`Chrome Recovery Live`**.

---

## Testing & Production Builds

- **Run the Rust test suite (48 unit & integration tests covering HTTP chunking, dynamic work stealing, live speed throttling, concurrency queuing, force-start, proxy validation, SQLite resume & link refresh, media/playlist parsing, JS runtime & stale-extractor self-healing, compact mini-window geometry, semver update checks, persistent Native Messaging handoffs, SHA-256 verification, and 403 CDN auto-recovery):**
  ```bash
  cargo test --manifest-path src-tauri/Cargo.toml
  ```
- **Type-check and build the desktop UI & browser extension:**
  ```bash
  pnpm run build
  pnpm --dir extension run build
  ```
- **Build production desktop installers (`.msi`/`.exe` on Windows, `.dmg` on macOS, `.AppImage`/`.deb` on Linux) & store-ready extension `.zip`:**
  - **Windows (PowerShell):**
    ```powershell
    powershell -ExecutionPolicy Bypass -File .\scripts\fetch-sidecars.ps1
    powershell -ExecutionPolicy Bypass -File .\scripts\stage-host-sidecar.ps1 -Release
    pnpm tauri build
    powershell -ExecutionPolicy Bypass -File .\scripts\package-extension.ps1
    ```
  - **macOS / Linux:**
    ```bash
    ./scripts/fetch-sidecars.sh
    ./scripts/stage-host-sidecar.sh release
    pnpm tauri build
    ./scripts/package-extension.sh
    ```
- **Automated Cross-Platform Releases:** Push a version tag (e.g. `git tag v0.4.0 && git push origin v0.4.0`) to trigger [`.github/workflows/release.yml`](.github/workflows/release.yml), which builds Windows, macOS (Apple Silicon + Intel), and Linux installers plus the browser extension `.zip` as a GitHub Release.

---

## Troubleshooting

### Windows
- **PowerShell script execution disabled:** Run scripts with `powershell -ExecutionPolicy Bypass -File .\scripts\<script>.ps1`.
- **`os error 4551` (Application Control policy blocked `build_script_build`):** Windows Smart App Control blocks unsigned executables generated locally by Cargo. Check **Windows Security → App & browser control → Smart App Control settings** (or use an IT-approved Dev Drive on managed devices).
- **`Error: Port 1420 is already in use`:** Stop any leftover `vite` / `pnpm tauri dev` process holding port `1420`:
  ```powershell
  Get-NetTCPConnection -LocalPort 1420 -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.OwningProcess -Force }
  ```

### macOS
- **"SpliceDM" or "Python.framework" is damaged and can't be opened:** GitHub release `.dmg` builds are currently unsigned. After dragging `SpliceDM.app` to `/Applications`, clear the Gatekeeper quarantine attribute once in Terminal:
  ```bash
  xattr -dr com.apple.quarantine /Applications/SpliceDM.app
  ```

---

## Roadmap

- [x] **Milestone 1–5:** Parallel HTTP `Range` engine, SQLite crash recovery, `yt-dlp` + `ffmpeg` sidecars, MV3 extension, and `403` CDN auto-recovery
- [x] **Tier 1 (`v0.2`):** Per-segment backoff retries, system tray, native folder picker, media SQLite history, Open File & SHA-256 verification
- [x] **Tier 2 (`v0.3`):** Live global speed limiter, concurrency queue, dynamic segment work stealing, writable `yt-dlp` updater & subtitle embedding
- [x] **Tier 3 (`v0.4`):** IDM-style floating video overlay button, YouTube/media playlists, batch URL import, download scheduler & completion alerts
- [x] **Tier 4 (`v0.4` Release):** Cross-platform installers (`.msi`/`.exe`/`.dmg`/`.AppImage`/`.deb`), bundled `splicedm-host`, in-app host registration, store-ready extension `.zip`, and GitHub Actions CI/CD
- [x] **v0.5.x:** Custom branding & UI polish (throughput sparkline, tabbed settings, context menu, drag-and-drop), autostart tray mode, HTTP/SOCKS5 proxy, queue Force Start, smart clipboard monitor, compact floating active-transfer mini-window & cold-start handoff queue
- [x] **v0.6.0:** Pause & resume for `yt-dlp` media streams (`--continue`), Update Download Link without losing `.part` progress, post-queue power actions (Quit / Sleep / Shut Down with 15s countdown), browser right-click context menus & domain/extension skip filters, automatic macOS sidecar quarantine stripping

---

## License

SpliceDM is licensed under the **GNU General Public License v3.0 (`GPL-3.0-only`)** — see [LICENSE](LICENSE) for the full text.

> **Brand Notice:** While the source code is licensed under GPLv3, the **SpliceDM** name and custom logo remain the property of Timothy Dzokoto. Forks or redistributed derivatives should use a distinct name and icon. See [CONTRIBUTING.md](CONTRIBUTING.md) if you plan to submit pull requests.
