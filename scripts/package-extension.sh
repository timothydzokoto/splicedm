#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EXT_DIR="$REPO_ROOT/extension"
VERSION="$(node -p "require('$EXT_DIR/manifest.json').version")"

echo "Building SpliceDM Browser Companion v$VERSION..."
pnpm --dir "$EXT_DIR" run build

OUT_DIR="$REPO_ROOT/dist-release"
mkdir -p "$OUT_DIR"
ZIP_PATH="$OUT_DIR/splicedm-extension-v$VERSION.zip"
rm -f "$ZIP_PATH"

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

cp "$EXT_DIR/manifest.json" "$EXT_DIR/popup.html" "$EXT_DIR/popup.css" "$STAGE_DIR/"
cp -R "$EXT_DIR/icons" "$STAGE_DIR/icons"
cp -R "$EXT_DIR/dist" "$STAGE_DIR/dist"

(cd "$STAGE_DIR" && zip -r "$ZIP_PATH" .)
echo "Packaged store-ready extension archive: $ZIP_PATH"
