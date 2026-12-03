#!/usr/bin/env bash
# Reproducible macOS Apple Silicon (aarch64) .app + .dmg build & signing pipeline.
# Usage:
#   ./scripts/package_macos_dmg.sh
# Optional public distribution & Apple Notarization env vars:
#   APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)"
#   APPLE_NOTARY_PROFILE="claudaddy-notary"   # created via `xcrun notarytool store-credentials`
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

VERSION="1.1.2"
APP_NAME="ClauDaddy"
SIGN_ID="${APPLE_SIGNING_IDENTITY:-}"
if [ -z "${SIGN_ID}" ]; then
  AUTO_DEV_ID="$(security find-identity -v -p codesigning 2>/dev/null | awk -F\" '/Developer ID Application:/ {print $2; exit}')"
  if [ -n "${AUTO_DEV_ID}" ]; then
    SIGN_ID="${AUTO_DEV_ID}"
  else
    SIGN_ID="-"
  fi
fi
NOTARY_PROFILE="${APPLE_NOTARY_PROFILE:-}"
SIGN_FLAGS=()
if [ "${SIGN_ID}" != "-" ]; then
  SIGN_FLAGS=(--options runtime --timestamp)
fi
HELPER_SRC="${ROOT_DIR}/platform/macos-vz-helper"
DESKTOP_DIR="${ROOT_DIR}/apps/desktop"
TAURI_DIR="${DESKTOP_DIR}/src-tauri"
BUNDLE_MACOS_DIR="${TAURI_DIR}/target/release/bundle/macos"
BUNDLE_DMG_DIR="${TAURI_DIR}/target/release/bundle/dmg"
DIST_DIR="${ROOT_DIR}/dist"

echo "==> Signing identity: ${SIGN_ID}"
echo "==> [1/5] Building native Swift Virtualization.framework sidecar (arm64 release)..."
(cd "${HELPER_SRC}" && swift build -c release)
mkdir -p "${TAURI_DIR}/binaries"
cp "${HELPER_SRC}/.build/release/claudaddy-vz-helper" \
   "${TAURI_DIR}/binaries/claudaddy-vz-helper-aarch64-apple-darwin"
codesign --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${HELPER_SRC}/entitlements.plist" \
  "${TAURI_DIR}/binaries/claudaddy-vz-helper-aarch64-apple-darwin"

echo "==> [2/5] Verifying app icons..."
if [ ! -f "${TAURI_DIR}/icons/icon.icns" ]; then
  swift "${ROOT_DIR}/scripts/gen_icons.swift" "${TAURI_DIR}/icons"
  iconutil -c icns "${TAURI_DIR}/icons/ClauDaddy.iconset" -o "${TAURI_DIR}/icons/icon.icns"
  rm -rf "${TAURI_DIR}/icons/ClauDaddy.iconset"
fi

echo "==> [3/5] Building Tauri v2 macOS release app bundle..."
(cd "${DESKTOP_DIR}" && npx tauri build --bundles app)

APP_BUNDLE="${BUNDLE_MACOS_DIR}/${APP_NAME}.app"
if [ ! -d "${APP_BUNDLE}" ]; then
  echo "ERROR: Expected app bundle not found at ${APP_BUNDLE}" >&2
  exit 1
fi

echo "==> [4/5] Applying macOS Virtualization entitlements & code signature (${SIGN_ID})..."
codesign --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${HELPER_SRC}/entitlements.plist" \
  "${APP_BUNDLE}/Contents/MacOS/claudaddy-vz-helper"
codesign --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${TAURI_DIR}/entitlements.plist" \
  "${APP_BUNDLE}"
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

echo "==> [5/5] Creating compressed macOS Apple Silicon DMG..."
STAGING="$(mktemp -d)"
trap 'rm -rf "${STAGING}"' EXIT
cp -R "${APP_BUNDLE}" "${STAGING}/${APP_NAME}.app"
ln -s /Applications "${STAGING}/Applications"

mkdir -p "${BUNDLE_DMG_DIR}" "${DIST_DIR}"
DMG_NAME="${APP_NAME}_${VERSION}_aarch64.dmg"
DMG_OUT="${DIST_DIR}/${DMG_NAME}"
rm -f "${DMG_OUT}" "${BUNDLE_DMG_DIR}/${DMG_NAME}"

hdiutil create \
  -volname "${APP_NAME}" \
  -srcfolder "${STAGING}" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "${DMG_OUT}"

if [ "${SIGN_ID}" != "-" ]; then
  echo "==> Signing DMG with Developer ID (${SIGN_ID})..."
  codesign --force --sign "${SIGN_ID}" --timestamp "${DMG_OUT}"
fi

if [ -n "${NOTARY_PROFILE}" ] && [ "${SIGN_ID}" != "-" ]; then
  echo "==> Submitting DMG for Apple Notarization (profile: ${NOTARY_PROFILE})..."
  xcrun notarytool submit "${DMG_OUT}" --keychain-profile "${NOTARY_PROFILE}" --wait
  echo "==> Stapling Apple Notarization ticket to DMG..."
  xcrun stapler staple "${DMG_OUT}"
  xcrun stapler validate "${DMG_OUT}"
fi

cp "${DMG_OUT}" "${BUNDLE_DMG_DIR}/${DMG_NAME}"
(cd "${DIST_DIR}" && shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256")

echo ""
echo "Build complete!"
echo "  App Bundle: ${APP_BUNDLE}"
echo "  DMG Output: ${DMG_OUT}"
echo "  SHA-256:    $(cat "${DIST_DIR}/${DMG_NAME}.sha256")"
