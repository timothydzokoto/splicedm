#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EXT_ID="${1:-}"
PROFILE="${2:-debug}"
HOST_BIN="$REPO_ROOT/src-tauri/target/$PROFILE/splicedm-host"

if [ -z "$EXT_ID" ]; then
  echo "Usage: $0 <chrome-extension-id> [debug|release]" >&2
  exit 1
fi

if [ ! -f "$HOST_BIN" ]; then
  echo "Building splicedm-host ($PROFILE)..."
  if [ "$PROFILE" = "release" ]; then
    cargo build --manifest-path "$REPO_ROOT/src-tauri/Cargo.toml" --bin splicedm-host --release
  else
    cargo build --manifest-path "$REPO_ROOT/src-tauri/Cargo.toml" --bin splicedm-host
  fi
fi

CHROMIUM_JSON=$(cat <<EOF
{
  "name": "com.splicedm.host",
  "description": "SpliceDM Native Messaging Host",
  "path": "$HOST_BIN",
  "type": "stdio",
  "allowed_origins": [
    "chrome-extension://$EXT_ID/"
  ]
}
EOF
)

FIREFOX_JSON=$(cat <<EOF
{
  "name": "com.splicedm.host",
  "description": "SpliceDM Native Messaging Host",
  "path": "$HOST_BIN",
  "type": "stdio",
  "allowed_extensions": [
    "splicedm@splicedm.app"
  ]
}
EOF
)

if [[ "$(uname -s)" == "Darwin" ]]; then
  CHROME_DIRS=(
    "$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts"
    "$HOME/Library/Application Support/Microsoft Edge/NativeMessagingHosts"
    "$HOME/Library/Application Support/Chromium/NativeMessagingHosts"
    "$HOME/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts"
    "$HOME/Library/Application Support/Vivaldi/NativeMessagingHosts"
    "$HOME/Library/Application Support/Arc/User Data/NativeMessagingHosts"
  )
  FIREFOX_DIR="$HOME/Library/Application Support/Mozilla/NativeMessagingHosts"
else
  CHROME_DIRS=(
    "$HOME/.config/google-chrome/NativeMessagingHosts"
    "$HOME/.config/microsoft-edge/NativeMessagingHosts"
    "$HOME/.config/chromium/NativeMessagingHosts"
    "$HOME/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts"
    "$HOME/.config/vivaldi/NativeMessagingHosts"
  )
  FIREFOX_DIR="$HOME/.mozilla/native-messaging-hosts"
fi

for dir in "${CHROME_DIRS[@]}"; do
  mkdir -p "$dir"
  printf '%s\n' "$CHROMIUM_JSON" > "$dir/com.splicedm.host.json"
  echo "Installed $dir/com.splicedm.host.json"
done

mkdir -p "$FIREFOX_DIR"
printf '%s\n' "$FIREFOX_JSON" > "$FIREFOX_DIR/com.splicedm.host.json"
echo "Installed $FIREFOX_DIR/com.splicedm.host.json"
