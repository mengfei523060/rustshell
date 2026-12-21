#!/usr/bin/env bash
# P6.6 macOS 正式签名 + 公证 + 打桩 一站式脚本。
#
# 一次性前置（需要 Apple Developer Program 会员，¥688/年）：
#   1) 在 developer.apple.com 创建并安装「Developer ID Application」证书到钥匙串
#      （Xcode → Settings → Accounts → Download Manual Signing Certificates，
#       或证书助理 CSR → 网站签发后双击 .cer 安装）；
#   2) 存公证凭据到钥匙串（二选一）：
#      App 专用密码方式：
#        xcrun notarytool store-credentials rustshell-notary \
#          --apple-id <your@apple.id> --team-id <TEAMID> --password <app专用密码>
#      API 密钥方式（推荐）：
#        xcrun notarytool store-credentials rustshell-notary \
#          --key-id <KEYID> --issuer <ISSUER-UUID> --key <AuthKey_XXXXXXXXXX.p8>
#
# 用法：
#   bash sources/scripts/sign_notarize.sh
#   可选环境变量：
#     RUSTSHELL_SIGN_ID        指定签名身份（缺省自动取钥匙串第一个
#                              Developer ID Application）
#     RUSTSHELL_NOTARY_PROFILE 公证钥匙串 profile 名（默认 rustshell-notary）
#
# 产物：仓库根目录 RustShell-<version>.dmg（已签名+公证+打桩，分发无需绕 Gatekeeper）。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
PROFILE="${RUSTSHELL_NOTARY_PROFILE:-rustshell-notary}"
VER="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' sources/src-tauri/tauri.conf.json | head -1)"
VER="${VER:-0.1.0}"

if [[ -z "${RUSTSHELL_SIGN_ID:-}" ]]; then
  RUSTSHELL_SIGN_ID="$(security find-identity -v -p codesigning \
    | awk -F'"' '/Developer ID Application/{print $2; exit}')"
fi
if [[ -z "$RUSTSHELL_SIGN_ID" ]]; then
  echo "ERROR: 钥匙串里没有 Developer ID Application 证书。" >&2
  echo "       先完成脚本头注释的一次性前置 1)。" >&2
  exit 1
fi
echo "==> 签名身份: $RUSTSHELL_SIGN_ID"

echo "==> 1/4 构建 .app"
bash sources/scripts/build_app.sh

echo "==> 2/4 签名（hardened runtime + 时间戳 + entitlements）"
codesign --force --options runtime --timestamp \
  --entitlements sources/scripts/entitlements.plist \
  --sign "$RUSTSHELL_SIGN_ID" RustShell.app
codesign --verify --deep --strict --verbose=2 RustShell.app

echo "==> 3/4 打 DMG"
DMG="RustShell-${VER}.dmg"
rm -rf .dmg-staging "$DMG"
mkdir -p .dmg-staging
cp -R RustShell.app .dmg-staging/
ln -s /Applications .dmg-staging/Applications
hdiutil create -volname RustShell -srcfolder .dmg-staging -ov -format UDZO "$DMG"
rm -rf .dmg-staging

echo "==> 4/4 公证 + 打桩（submit 后等 Apple 回执，约 1-5 分钟）"
xcrun notarytool submit "$DMG" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$DMG"
xcrun stapler validate "$DMG"
echo "==> 完成: $DMG（签名+公证+打桩；可直接分发）"