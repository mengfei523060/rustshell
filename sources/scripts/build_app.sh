#!/usr/bin/env bash
# 构建 RustShell.app 并复制到 rustshell 根目录（用户约定：.app 产物放根目录）。
# 用法：bash sources/scripts/build_app.sh
# 说明：--bundles app 只打 .app——DMG 需 hdiutil（沙箱内被拒，P6.5 待沙箱外权限）；
#       CI/沙箱外可改回 --bundles dmg,app 产出双格式。
# 说明：sources/ 非标准布局（web/ 与 src-tauri/ 为兄弟目录）下，tauri CLI 的项目发现
# 要求 tauri.conf.json 在 cwd 或其子目录——从 web/ 运行会报 "Couldn't recognize the
# current folder as a Tauri project"。且 beforeDev/BuildCommand 钩子在 sources/（tauri
# 目录的父目录）执行、那里没有 package.json——故钩子已从 tauri.conf.json 移除，前端
# 构建在此手动执行，CLI 从 src-tauri/ 目录运行。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# 1) 前端构建
cd "$ROOT/sources/web"
npm run build

# 2) Tauri 打包（从 src-tauri/ 运行，CLI 可发现 tauri.conf.json）
cd "$ROOT/sources/src-tauri"
../web/node_modules/.bin/tauri build --bundles app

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
