#!/usr/bin/env bash
set -euo pipefail

TRIPLE="${1:-$(rustc -vV | awk '/host:/ { print $2 }')}"
BIN_DIR="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
mkdir -p "$BIN_DIR"

YTDLP_DEST="$BIN_DIR/yt-dlp-$TRIPLE"
FFMPEG_DEST="$BIN_DIR/ffmpeg-$TRIPLE"

if [ ! -f "$YTDLP_DEST" ]; then
  echo "Downloading yt-dlp for $TRIPLE..."
  case "$TRIPLE" in
    *apple-darwin*) URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos" ;;
    aarch64*linux*) URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64" ;;
    *)              URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux" ;;
  esac
  curl -fsSL "$URL" -o "$YTDLP_DEST"
  chmod +x "$YTDLP_DEST"
fi

if [ ! -f "$FFMPEG_DEST" ]; then
  echo "Downloading static ffmpeg for $TRIPLE..."
  case "$TRIPLE" in
    aarch64-apple-darwin)
      FFMPEG_URL="https://github.com/eugeneware/ffmpeg-static/releases/latest/download/ffmpeg-darwin-arm64"
      ;;
    x86_64-apple-darwin)
      FFMPEG_URL="https://github.com/eugeneware/ffmpeg-static/releases/latest/download/ffmpeg-darwin-x64"
      ;;
    aarch64*linux*)
      FFMPEG_URL="https://github.com/eugeneware/ffmpeg-static/releases/latest/download/ffmpeg-linux-arm64"
      ;;
    x86_64*linux*)
      FFMPEG_URL="https://github.com/eugeneware/ffmpeg-static/releases/latest/download/ffmpeg-linux-x64"
      ;;
    *)
      FFMPEG_URL=""
      ;;
  esac

  if [ -n "$FFMPEG_URL" ]; then
    curl -fsSL "$FFMPEG_URL" -o "$FFMPEG_DEST"
    chmod +x "$FFMPEG_DEST"
  elif command -v ffmpeg >/dev/null 2>&1; then
    cp "$(command -v ffmpeg)" "$FFMPEG_DEST"
    chmod +x "$FFMPEG_DEST"
    echo "Copied system ffmpeg to $FFMPEG_DEST"
  else
    echo "No static ffmpeg URL configured for $TRIPLE and ffmpeg is not on PATH." >&2
    exit 1
  fi
fi

if command -v file >/dev/null 2>&1; then
  file "$YTDLP_DEST" "$FFMPEG_DEST" || true
fi

echo "Sidecars ready in $BIN_DIR"
