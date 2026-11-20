# Bundled Sidecar Binaries (`yt-dlp` & `ffmpeg`)

Tauri v2 requires `externalBin` binaries to be suffixed with the Rust target triple during development and bundling.

For Windows (`x86_64-pc-windows-msvc`):
- `yt-dlp-x86_64-pc-windows-msvc.exe`
- `ffmpeg-x86_64-pc-windows-msvc.exe`

For macOS Apple Silicon (`aarch64-apple-darwin`):
- `yt-dlp-aarch64-apple-darwin`
- `ffmpeg-aarch64-apple-darwin`

For Linux x86_64 (`x86_64-unknown-linux-gnu`):
- `yt-dlp-x86_64-unknown-linux-gnu`
- `ffmpeg-x86_64-unknown-linux-gnu`

Run the helper script from the repository root to download official binaries automatically:
- Windows PowerShell: `.\scripts\fetch-sidecars.ps1`
- macOS / Linux: `./scripts/fetch-sidecars.sh`
