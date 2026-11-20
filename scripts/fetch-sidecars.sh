#!/usr/bin/env bash
set -euo pipefail

TRIPLE="$(rustc -vV | awk '/host:/ { print $2 }')"
BIN_DIR="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
mkdir -p "$BIN_DIR"

YTDLP_DEST="$BIN_DIR/yt-dlp-$TRIPLE"
FFMPEG_DEST="$BIN_DIR/ffmpeg-$TRIPLE"

if [ ! -f "$YTDLP_DEST" ]; then
  echo "Downloading yt-dlp for $TRIPLE..."
  case "$TRIPLE" in
    *apple-darwin*) URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos" ;;
    *)              URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux" ;;
  esac
  curl -fsSL "$URL" -o "$YTDLP_DEST"
  chmod +x "$YTDLP_DEST"
fi

if [ ! -f "$FFMPEG_DEST" ]; then
  if command -v ffmpeg >/dev/null 2>&1; then
    cp "$(command -v ffmpeg)" "$FFMPEG_DEST"
    chmod +x "$FFMPEG_DEST"
    echo "Copied system ffmpeg to $FFMPEG_DEST"
  else
    echo "Please install ffmpeg or place a static ffmpeg binary at $FFMPEG_DEST" >&2
    exit 1
  fi
fi

echo "Sidecars ready in $BIN_DIR"
