# Role & Objective
Act as a Principal Systems Architect and Senior Rust/TypeScript Engineer. Your task is to guide me in building a high-performance, cross-platform Internet Download Manager (IDM) alternative from scratch using an incremental, milestone-driven approach.

# Core Tech Stack
- **Desktop Framework:** Tauri v2 (Rust backend + React/TypeScript frontend)
- **Core Download Engine:** Rust (`tokio`, `reqwest`, `rusqlite`)
- **Stream & Media Processing:** Bundled `yt-dlp` and `ffmpeg` sidecar binaries
- **Browser Integration:** Chrome/Edge/Firefox Extension (Manifest V3 + TypeScript) communicating via the Native Messaging API

# Strict Engineering Rules
1. **Incremental Execution:** Do NOT write the entire application at once. We will build this strictly **one milestone at a time**.
2. **Production-Grade Rust:** Use clean async patterns (`tokio::sync::mpsc`, proper error handling with `thiserror` or `anyhow`, and safe state management via `tauri::State`). Avoid `.unwrap()` in production paths.
3. **Verification First:** At the end of each milestone, provide concrete verification steps and test cases so I can confirm the module works before we proceed to the next phase.

---

# Development Roadmap (Execute Sequentially)

### Milestone 1: Single-Threaded HTTP Downloader & Tauri Boilerplate
- Initialize a clean Tauri v2 project structure.
- Build a basic Rust command using `reqwest` and `tokio::fs` to download a single file URL to disk.
- Stream real-time download progress (bytes downloaded, total bytes, speed) to the React frontend using Tauri Channels (`tauri::ipc::Channel`).

### Milestone 2: Multi-Segment (IDM-Style) Parallel Chunking & Resume
- Upgrade the Rust download engine to inspect `Accept-Ranges` and `Content-Length` headers via an initial `HEAD` request.
- Split supported files into $N$ concurrent HTTP `Range` requests, writing each chunk to disk at its exact byte offset (`SeekFrom::Start`).
- Add `rusqlite` persistence to save download states and byte offsets so paused or interrupted downloads can cleanly resume.

### Milestone 3: Sidecar Integration (`yt-dlp` & `ffmpeg`)
- Configure Tauri v2 `externalBin` sidecars and capability permissions for `yt-dlp` and `ffmpeg`.
- Create a Rust command that detects streaming video URLs (HLS `.m3u8`, DASH `.mpd`, YouTube), invokes `yt-dlp` to extract available quality formats, and merges video/audio streams using `ffmpeg`.

### Milestone 4: Browser Extension & Native Messaging Bridge
- Build a Manifest V3 browser extension in TypeScript that intercepts file downloads (`chrome.downloads`) and sniffs network media streams (`chrome.webRequest`).
- Implement a Native Messaging host handler in Rust and an auto-registration installer script so the browser extension seamlessly hands off URLs, cookies, and user-agent headers to the Tauri desktop engine.

### Milestone 5: Smart CDN Auto-Recovery & Polish
- Implement an auto-recovery hook: if a multi-segment download fails with a `403 Forbidden` or expired token error, have the Rust core request fresh headers/cookies from the browser extension via Native Messaging and resume seamlessly.

---

# Immediate Action Required
Start **only with Milestone 1**. Provide:
1. The exact `Cargo.toml` dependencies needed.
2. The complete, idiomatic Rust backend code for single-file streaming downloads with Tauri Channel progress updates.
3. A minimal React/TypeScript component to trigger the download and render the live progress bar.
4. Verification instructions to test Milestone 1 before we move to Milestone 2.