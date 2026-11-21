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
  if command -v ffmpeg >/dev/null 2>&1; then
    cp "$(command -v ffmpeg)" "$FFMPEG_DEST"
    chmod +x "$FFMPEG_DEST"
    echo "Copied system ffmpeg to $FFMPEG_DEST"
  elif [[ "$TRIPLE" == *linux* ]]; then
    echo "Downloading static Linux ffmpeg (BtbN GPL)..."
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR"' EXIT
    curl -fsSL "https://github.com/BtbN/FFmpeg-Builds/releases/latest/download/ffmpeg-master-latest-linux64-gpl.tar.xz" -o "$TMP_DIR/ffmpeg.tar.xz"
    tar -xf "$TMP_DIR/ffmpeg.tar.xz" -C "$TMP_DIR"
    FOUND="$(find "$TMP_DIR" -type f -name ffmpeg | head -n 1)"
    cp "$FOUND" "$FFMPEG_DEST"
    chmod +x "$FFMPEG_DEST"
  else
    echo "Please install ffmpeg (e.g. 'brew install ffmpeg') or place a static ffmpeg binary at $FFMPEG_DEST" >&2
    exit 1
  fi
fi

echo "Sidecars ready in $BIN_DIR"
