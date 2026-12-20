#!/usr/bin/env bash
# 构建 RustShell.app 并复制到 rustshell 根目录（用户约定：.app 产物放根目录）。
# 用法：bash sources/scripts/build_app.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT/sources/web"

npm run tauri build

APP_DIR="$ROOT/sources/src-tauri/target/release/bundle/macos"
APP="$(find "$APP_DIR" -maxdepth 1 -name '*.app' 2>/dev/null | head -1 || true)"
if [ -z "$APP" ]; then
  echo "ERROR: 未在 $APP_DIR 找到 .app 产物" >&2
  exit 1
fi

DEST="$ROOT/$(basename "$APP")"
rm -rf "$DEST"
cp -R "$APP" "$DEST"
echo "OK: $DEST"
