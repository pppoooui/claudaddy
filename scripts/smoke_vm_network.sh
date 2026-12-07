#!/usr/bin/env bash
# Lightweight regression & smoke verification for Claudaddy's AF_UNIX + smoltcp
# network stack, Swift Virtualization sidecar, and Tauri backend.
# Recommended before major releases and after macOS major OS upgrades.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

echo "============================================================"
echo " Claudaddy Network & Virtualization Regression Smoke Suite"
echo " macOS $(sw_vers -productVersion 2>/dev/null || echo unknown) ($(uname -m))"
echo "============================================================"

echo ""
echo "==> [1/5] Running claudaddy-gateway (smoltcp / FakeIP / Kill Switch / CDP / Clash) tests..."
(cd "${ROOT_DIR}" && cargo test -p claudaddy-gateway)

echo ""
echo "==> [2/5] Running workspace tests + strict Clippy (-D warnings)..."
(cd "${ROOT_DIR}" && cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings)

echo ""
echo "==> [3/5] Running Tauri backend tests + strict Clippy (-D warnings)..."
(cd "${ROOT_DIR}/apps/desktop/src-tauri" && cargo test && cargo clippy --all-targets -- -D warnings)

echo ""
echo "==> [4/5] Building & probing Swift Virtualization.framework sidecar..."
HELPER_SRC="${ROOT_DIR}/platform/macos-vz-helper"
(cd "${HELPER_SRC}" && swift build -c release)
HELPER_BIN="${HELPER_SRC}/.build/release/claudaddy-vz-helper"
codesign --force --sign - --entitlements "${HELPER_SRC}/entitlements.plist" "${HELPER_BIN}" >/dev/null
"${HELPER_BIN}" --check

echo ""
echo "==> [5/5] Verifying local app bundle signature & offline base image..."
if [ -d "/Applications/Claudaddy.app" ]; then
  codesign --verify --deep --strict /Applications/Claudaddy.app
  APP_VER="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' /Applications/Claudaddy.app/Contents/Info.plist 2>/dev/null || echo unknown)"
  echo "    /Applications/Claudaddy.app v${APP_VER}: signature OK"
else
  echo "    /Applications/Claudaddy.app not installed (skipped)"
fi

IMG_DIR="$HOME/Library/Application Support/com.claudaddy.ClauDaddy/images/debian-arm64"
if [ -f "${IMG_DIR}/debian-arm64-base.raw" ] && [ -f "${IMG_DIR}/vmlinuz" ] && [ -f "${IMG_DIR}/initrd.img" ]; then
  echo "    Base Debian arm64 image: present in ${IMG_DIR}"
else
  echo "    Base Debian arm64 image: not unpacked yet (will auto-unpack from app bundle on first launch)"
fi

echo ""
echo "============================================================"
echo " ALL AUTOMATED REGRESSION CHECKS PASSED"
echo "------------------------------------------------------------"
echo " macOS Major-Upgrade Manual Smoke Checklist (5 items):"
echo "  [ ] 1. VM Boot: start #1 & #2 VMs concurrently -> both reach running"
echo "  [ ] 2. CDP 9222: click '浏览器' / '检测' -> Chromium loads cleanly"
echo "  [ ] 3. Kill Switch: uncheck direct & clear proxy -> guest has 0 leaks"
echo "  [ ] 4. Static Proxy / Node: switch node -> '一键测速' shows expected IP"
echo "  [ ] 5. Sleep / Wake: close lid > 5 min, wake -> VM & Claude still respond"
echo "============================================================"
