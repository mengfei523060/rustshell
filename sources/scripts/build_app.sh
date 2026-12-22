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

# 4) ad-hoc bundle 签名（必需）：无 bundle 签名的包会被 macOS「本地网络」(TCC) 隐私拦截，
#    连局域网地址时 TCP 层直接 EHOSTUNREACH——日志表现为 CONNECT_NO_ROUTE / os error 65，
#    而 shell 侧 ping/nc 全通（2026-12-20 事故；12-21 重建后复发，见 PROGRESS.md）。
#    tauri build 无签名身份时不产生 bundle 级签名（二进制只余 linker ad-hoc 签名，
#    codesign -dv 显示 Identifier=rustshell + linker-signed 即未签 bundle）。
#    注意：TCC 权限按 cdhash 记录，重建改变二进制内容后需在系统弹窗重新放行一次；
#    一劳永逸 = Developer ID 签名+公证（sign_notarize.sh，待证书）。
codesign --force --deep --sign - "$DEST"
codesign --verify --deep --strict "$DEST" && echo "codesign verify: OK"
echo "OK: $DEST"
