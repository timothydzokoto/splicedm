#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${1:-release}"
TARGET_TRIPLE="${2:-$(rustc -vV | awk '/host:/ { print $2 }')}"

CARGO_ARGS=(build --manifest-path "$REPO_ROOT/src-tauri/Cargo.toml" --bin splicedm-host)
if [ "$PROFILE" = "release" ]; then
  CARGO_ARGS+=(--release)
fi

if [ "$TARGET_TRIPLE" != "$(rustc -vV | awk '/host:/ { print $2 }')" ]; then
  CARGO_ARGS+=(--target "$TARGET_TRIPLE")
  SRC_BIN="$REPO_ROOT/src-tauri/target/$TARGET_TRIPLE/$PROFILE/splicedm-host"
else
  SRC_BIN="$REPO_ROOT/src-tauri/target/$PROFILE/splicedm-host"
fi

echo "Building splicedm-host ($PROFILE, $TARGET_TRIPLE)..."
cargo "${CARGO_ARGS[@]}"

BIN_DIR="$REPO_ROOT/src-tauri/binaries"
mkdir -p "$BIN_DIR"
DEST_BIN="$BIN_DIR/splicedm-native-host-$TARGET_TRIPLE"
cp "$SRC_BIN" "$DEST_BIN"
chmod +x "$DEST_BIN"
echo "Staged Native Messaging host sidecar: $DEST_BIN"
