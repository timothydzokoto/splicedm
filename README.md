# SpliceDM

**High-performance, cross-platform Internet Download Manager (IDM) alternative built with Tauri v2, Rust, React/TypeScript, SQLite, bundled `yt-dlp`/`ffmpeg` sidecars, and a Manifest V3 browser companion.**

![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-Tokio%20%2B%20Reqwest%20%2B%20SQLite-DEA584?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/Frontend-React%2019%20%2B%20TypeScript-61DAFB?logo=react&logoColor=black)
![Extension](https://img.shields.io/badge/Browser-Manifest%20V3%20(Chrome%20%2F%20Edge%20%2F%20Firefox)-4285F4?logo=googlechrome&logoColor=white)
![License](https://img.shields.io/badge/License-MIT-green)

---

## Features

- **Multi-Segment Parallel HTTP/HTTPS Engine**
  - Probes servers via `HEAD` for `Accept-Ranges: bytes` and `Content-Length`, splitting files into 1–16 concurrent HTTP `Range` streams writing directly at exact byte offsets (`SeekFrom::Start`).
  - Automatic single-stream fallback when a server does not support byte ranges, disallows `HEAD`, or serves files smaller than 64 KiB.
  - Real-time throttled progress (`bytes`, `total`, EMA-smoothed speed, and IDM-style per-segment progress grid) streamed over Tauri IPC Channels (`tauri::ipc::Channel`).
- **Crash-Safe SQLite Persistence & Resume**
  - Persists download metadata, segment byte offsets, `ETag`/`Last-Modified`, and request headers in a bundled SQLite database (WAL mode).
  - Atomic `.part` staging files with automatic startup recovery so interrupted or paused downloads resume cleanly across app restarts.
- **Streaming Media Extraction & Lossless Merging (`yt-dlp` + `ffmpeg`)**
  - Automatically detects YouTube, HLS (`.m3u8`), DASH (`.mpd`), and major video platforms.
  - Extracts available quality formats via the bundled `yt-dlp` sidecar and losslessly merges separate video/audio streams (or remuxes raw HLS `.ts` streams) using the bundled `ffmpeg` sidecar.
- **Manifest V3 Browser Companion (Chrome / Edge / Firefox)**
  - Intercepts direct file downloads (`chrome.downloads`) and hands off URLs, cookies, `User-Agent`, and `Referer` headers to the desktop engine via Native Messaging (`com.splicedm.host`), falling back to the browser automatically if SpliceDM is closed.
  - Sniffs HLS (`.m3u8`) and DASH (`.mpd`) network manifests (`chrome.webRequest`) per tab with one-click handoff from the extension popup.
- **Smart CDN Auto-Recovery**
  - Maintains a persistent bidirectional Native Messaging channel (`Subscribe` ↔ `RefreshCredentials`).
  - If a multi-segment download fails mid-transfer with `HTTP 403 Forbidden`, `401 Unauthorized`, or `410 Gone`, the Rust core checkpoints exact segment offsets, requests fresh cookies/headers/URL from the browser extension, persists them to SQLite, and resumes seamlessly.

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

- **Run the Rust test suite (23 unit & integration tests covering HTTP chunking, SQLite resume, crash recovery, media parsing, Native Messaging framing, and 403 CDN auto-recovery):**
  ```bash
  cargo test --manifest-path src-tauri/Cargo.toml
  ```
- **Type-check and build the desktop UI & browser extension:**
  ```bash
  pnpm run build
  pnpm --dir extension run build
  ```
- **Build production desktop bundle & release Native Messaging host:**
  ```bash
  pnpm tauri build
  cargo build --manifest-path src-tauri/Cargo.toml --bin splicedm-host --release
  ```
  *(On Windows, re-run `install-native-host.ps1 -Release -ExtensionId <ID>` to point Chrome to the release host binary.)*

---

## Troubleshooting (Windows)

- **PowerShell script execution disabled:** Run scripts with `powershell -ExecutionPolicy Bypass -File .\scripts\<script>.ps1`.
- **`os error 4551` (Application Control policy blocked `build_script_build`):** Windows Smart App Control blocks unsigned executables generated locally by Cargo. Check **Windows Security → App & browser control → Smart App Control settings** (or use an IT-approved Dev Drive on managed devices).
- **`Error: Port 1420 is already in use`:** Stop any leftover `vite` / `pnpm tauri dev` process holding port `1420`:
  ```powershell
  Get-NetTCPConnection -LocalPort 1420 -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.OwningProcess -Force }
  ```

---

## Roadmap

- [x] **Milestone 1:** Single-threaded streaming HTTP downloader & Tauri v2 IPC Channel boilerplate
- [x] **Milestone 2:** Multi-segment parallel HTTP `Range` chunking (`SeekFrom::Start`) & SQLite resume
- [x] **Milestone 3:** Bundled `yt-dlp` & `ffmpeg` sidecar integration (YouTube, HLS `.m3u8`, DASH `.mpd`)
- [x] **Milestone 4:** Manifest V3 browser extension, Native Messaging host & auto-registration scripts
- [x] **Milestone 5:** Smart CDN Auto-Recovery (`403`/`401`/`410` credential refresh via Native Messaging) & polish

---

## License

MIT
