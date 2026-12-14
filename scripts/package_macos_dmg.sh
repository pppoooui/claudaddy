#!/usr/bin/env bash
# Reproducible macOS Apple Silicon (aarch64) .app + .dmg build & signing pipeline.
# Usage:
#   ./scripts/package_macos_dmg.sh
# Optional env vars:
#   CLAUDADDY_BUNDLE_VM_IMAGE=1               # default 1: embed Debian+Node+Chromium+MCP (no Claude Code) inside .app/.dmg
#   CLAUDADDY_BUNDLED_IMAGE_DIR=/path/to/dir  # override pre-compressed vm-image cache dir
#   APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)"
#   APPLE_NOTARY_PROFILE="claudaddy-notary"   # created via `xcrun notarytool store-credentials`
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

VERSION="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "${ROOT_DIR}/apps/desktop/src-tauri/tauri.conf.json")"
if [ -z "${VERSION}" ]; then
  echo "ERROR: Failed to read version from apps/desktop/src-tauri/tauri.conf.json" >&2
  exit 1
fi
APP_NAME="Claudaddy"
BUILD_NUM="${VERSION}.$(date +%Y%m%d%H%M)"
BUNDLE_VM_IMAGE="${CLAUDADDY_BUNDLE_VM_IMAGE:-1}"
GOLDEN_IMG_DIR="$HOME/Library/Application Support/com.claudaddy.ClauDaddy/images/debian-arm64"
VM_IMAGE_CACHE="${CLAUDADDY_BUNDLED_IMAGE_DIR:-$HOME/Library/Caches/com.claudaddy.build/vm-image}"
SIGN_ID="${APPLE_SIGNING_IDENTITY:-}"
if [ -z "${SIGN_ID}" ]; then
  AUTO_DEV_ID="$(security find-identity -v -p codesigning 2>/dev/null | awk -F\" '/Developer ID Application:/ {print $2; exit}')"
  if [ -n "${AUTO_DEV_ID}" ]; then
    SIGN_ID="${AUTO_DEV_ID}"
  elif [ "${ALLOW_ADHOC_SIGN:-0}" = "1" ]; then
    echo "WARNING: No Developer ID certificate found; using ad-hoc signing because ALLOW_ADHOC_SIGN=1." >&2
    SIGN_ID="-"
  else
    echo "ERROR: No 'Developer ID Application' signing identity found." >&2
    echo "       Set APPLE_SIGNING_IDENTITY or pass ALLOW_ADHOC_SIGN=1 for local unsigned builds." >&2
    exit 1
  fi
fi
NOTARY_PROFILE="${APPLE_NOTARY_PROFILE:-}"
SIGN_FLAGS=()
if [ "${SIGN_ID}" != "-" ]; then
  SIGN_FLAGS=(--options runtime --timestamp)
fi

codesign_retry() {
  local attempt=1
  while [ "${attempt}" -le 3 ]; do
    if codesign "$@"; then
      return 0
    fi
    echo "    codesign attempt ${attempt} failed (e.g. Apple timestamp server blip); retrying in 2s..." >&2
    sleep 2
    attempt=$((attempt + 1))
  done
  codesign "$@"
}
HELPER_SRC="${ROOT_DIR}/platform/macos-vz-helper"
DESKTOP_DIR="${ROOT_DIR}/apps/desktop"
TAURI_DIR="${DESKTOP_DIR}/src-tauri"
BUNDLE_MACOS_DIR="${TAURI_DIR}/target/release/bundle/macos"
BUNDLE_DMG_DIR="${TAURI_DIR}/target/release/bundle/dmg"
DIST_DIR="${ROOT_DIR}/dist"

echo "==> Signing identity: ${SIGN_ID}"
echo "==> Bundle offline VM image (all-in-one except Claude Code): ${BUNDLE_VM_IMAGE}"
echo "==> [1/6] Building native Swift Virtualization.framework sidecar (arm64 release)..."
(cd "${HELPER_SRC}" && swift build -c release)
codesign --force --sign - --entitlements "${HELPER_SRC}/entitlements.plist" \
  "${HELPER_SRC}/.build/release/claudaddy-vz-helper"
mkdir -p "${TAURI_DIR}/binaries"
cp "${HELPER_SRC}/.build/release/claudaddy-vz-helper" \
   "${TAURI_DIR}/binaries/claudaddy-vz-helper-aarch64-apple-darwin"
codesign_retry --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${HELPER_SRC}/entitlements.plist" \
  "${TAURI_DIR}/binaries/claudaddy-vz-helper-aarch64-apple-darwin"
bash "${ROOT_DIR}/scripts/ensure_singbox_sidecar.sh" aarch64-apple-darwin
codesign_retry --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  "${TAURI_DIR}/binaries/sing-box-aarch64-apple-darwin"

echo "==> [2/6] Verifying app icons..."
if [ ! -f "${TAURI_DIR}/icons/icon.icns" ]; then
  swift "${ROOT_DIR}/scripts/gen_icons.swift" "${TAURI_DIR}/icons"
  iconutil -c icns "${TAURI_DIR}/icons/ClauDaddy.iconset" -o "${TAURI_DIR}/icons/icon.icns"
  rm -rf "${TAURI_DIR}/icons/ClauDaddy.iconset"
fi

echo "==> [3/6] Building Tauri v2 macOS release app bundle..."
(cd "${DESKTOP_DIR}" && npx tauri build --bundles app)

APP_BUNDLE="${BUNDLE_MACOS_DIR}/${APP_NAME}.app"
if [ ! -d "${APP_BUNDLE}" ]; then
  echo "ERROR: Expected app bundle not found at ${APP_BUNDLE}" >&2
  exit 1
fi

echo "==> [4/6] Preparing bundled offline VM image resources..."
rm -rf "${APP_BUNDLE}/Contents/Resources/vm-image"
if [ "${BUNDLE_VM_IMAGE}" = "1" ]; then
  mkdir -p "${VM_IMAGE_CACHE}"
  REBUILD_CACHE=0
  if [ -n "${CLAUDADDY_BUNDLED_IMAGE_DIR:-}" ]; then
    # Explicit pre-compressed cache dir provided by caller: reuse directly if complete.
    for req_f in manifest.json vmlinuz initrd.img debian-arm64-base.raw.zst; do
      if [ ! -f "${VM_IMAGE_CACHE}/${req_f}" ]; then
        echo "ERROR: CLAUDADDY_BUNDLED_IMAGE_DIR missing required file: ${VM_IMAGE_CACHE}/${req_f}" >&2
        exit 1
      fi
    done
  else
    if [ ! -f "${GOLDEN_IMG_DIR}/debian-arm64-base.raw" ] || [ ! -f "${GOLDEN_IMG_DIR}/vmlinuz" ] || [ ! -f "${GOLDEN_IMG_DIR}/initrd.img" ]; then
      echo "ERROR: Golden VM image files missing in ${GOLDEN_IMG_DIR}" >&2
      echo "       Run provision_base_image first, or build light DMG with CLAUDADDY_BUNDLE_VM_IMAGE=0." >&2
      exit 1
    fi
    VMLINUZ_SHA=$(shasum -a 256 "${GOLDEN_IMG_DIR}/vmlinuz" | awk '{print $1}')
    INITRD_SHA=$(shasum -a 256 "${GOLDEN_IMG_DIR}/initrd.img" | awk '{print $1}')
    RAW_SHA=$(shasum -a 256 "${GOLDEN_IMG_DIR}/debian-arm64-base.raw" | awk '{print $1}')
    IMAGE_HASH_SHORT="$(printf 'vmlinuz=%s\ninitrd=%s\nraw=%s\n' "${VMLINUZ_SHA}" "${INITRD_SHA}" "${RAW_SHA}" | shasum -a 256 | awk '{print substr($1, 1, 16)}')"
    IMAGE_VERSION="debian12-arm64-${IMAGE_HASH_SHORT}"
    EXPECTED_KEY="image=${IMAGE_VERSION} vmlinuz=${VMLINUZ_SHA} initrd=${INITRD_SHA} raw=${RAW_SHA}"
    CURRENT_KEY="$(cat "${VM_IMAGE_CACHE}/.cache-key.sha256" 2>/dev/null || true)"
    if [ "${CURRENT_KEY}" != "${EXPECTED_KEY}" ] \
       || [ ! -f "${VM_IMAGE_CACHE}/debian-arm64-base.raw.zst" ] \
       || [ ! -f "${VM_IMAGE_CACHE}/manifest.json" ] \
       || [ ! -f "${VM_IMAGE_CACHE}/vmlinuz" ] \
       || [ ! -f "${VM_IMAGE_CACHE}/initrd.img" ]; then
      REBUILD_CACHE=1
    else
      echo "    Reusing verified VM image cache (matches content hash ${IMAGE_VERSION})."
    fi
  fi

  if [ "${REBUILD_CACHE}" = "1" ]; then
    # Invalidate the old key before changing any cached output.
    : > "${VM_IMAGE_CACHE}/.cache-key.sha256"
    echo "    Compressing updated golden Debian arm64 image with zstd -T0 -12..."
    zstd -T0 -12 --force "${GOLDEN_IMG_DIR}/debian-arm64-base.raw" -o "${VM_IMAGE_CACHE}/debian-arm64-base.raw.zst"
    VMLINUZ_SZ=$(stat -f%z "${GOLDEN_IMG_DIR}/vmlinuz")
    INITRD_SZ=$(stat -f%z "${GOLDEN_IMG_DIR}/initrd.img")
    RAW_SZ=$(stat -f%z "${GOLDEN_IMG_DIR}/debian-arm64-base.raw")
    ZST_SZ=$(stat -f%z "${VM_IMAGE_CACHE}/debian-arm64-base.raw.zst")
    cp -c "${GOLDEN_IMG_DIR}/vmlinuz" "${VM_IMAGE_CACHE}/vmlinuz" 2>/dev/null || cp "${GOLDEN_IMG_DIR}/vmlinuz" "${VM_IMAGE_CACHE}/vmlinuz"
    cp -c "${GOLDEN_IMG_DIR}/initrd.img" "${VM_IMAGE_CACHE}/initrd.img" 2>/dev/null || cp "${GOLDEN_IMG_DIR}/initrd.img" "${VM_IMAGE_CACHE}/initrd.img"
    cat > "${VM_IMAGE_CACHE}/manifest.json" <<MANIFESTEOF
{
  "version": "${IMAGE_VERSION}",
  "arch": "aarch64",
  "files": [
    {
      "name": "vmlinuz",
      "url": "",
      "sha256": "${VMLINUZ_SHA}",
      "size_bytes": ${VMLINUZ_SZ}
    },
    {
      "name": "initrd.img",
      "url": "",
      "sha256": "${INITRD_SHA}",
      "size_bytes": ${INITRD_SZ}
    },
    {
      "name": "debian-arm64-base.raw",
      "url": "",
      "sha256": "${RAW_SHA}",
      "size_bytes": ${RAW_SZ},
      "compressed_name": "debian-arm64-base.raw.zst",
      "compressed_size_bytes": ${ZST_SZ}
    }
  ]
}
MANIFESTEOF
    printf '%s\n' "${EXPECTED_KEY}" > "${VM_IMAGE_CACHE}/.cache-key.sha256"
  fi

  mkdir -p "${APP_BUNDLE}/Contents/Resources/vm-image"
  for f in manifest.json vmlinuz initrd.img debian-arm64-base.raw.zst; do
    cp -c "${VM_IMAGE_CACHE}/${f}" "${APP_BUNDLE}/Contents/Resources/vm-image/${f}" 2>/dev/null \
      || cp "${VM_IMAGE_CACHE}/${f}" "${APP_BUNDLE}/Contents/Resources/vm-image/${f}"
  done
  echo "    Embedded offline VM image into ${APP_BUNDLE}/Contents/Resources/vm-image:"
  ls -lh "${APP_BUNDLE}/Contents/Resources/vm-image/"
fi

echo "==> [5/6] Applying macOS Virtualization entitlements & code signature (${SIGN_ID})..."
# Stamp a monotonic CFBundleVersion so macOS Launchpad / IconServices immediately invalidates old cached icons
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${BUILD_NUM}" "${APP_BUNDLE}/Contents/Info.plist" 2>/dev/null || true
codesign_retry --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${HELPER_SRC}/entitlements.plist" \
  "${APP_BUNDLE}/Contents/MacOS/claudaddy-vz-helper"
if [ -f "${APP_BUNDLE}/Contents/MacOS/sing-box" ]; then
  codesign_retry --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
    "${APP_BUNDLE}/Contents/MacOS/sing-box"
fi
codesign_retry --force --sign "${SIGN_ID}" ${SIGN_FLAGS[@]+"${SIGN_FLAGS[@]}"} \
  --entitlements "${TAURI_DIR}/entitlements.plist" \
  "${APP_BUNDLE}"
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

echo "==> [6/6] Creating styled macOS Apple Silicon DMG with drag-arrow installer window..."
STAGING="$(mktemp -d)"
RW_DMG="${STAGING}.rw.dmg"
MOUNT_DEV=""
cleanup_dmg() {
  if [ -n "${MOUNT_DEV}" ]; then
    hdiutil detach "${MOUNT_DEV}" -quiet 2>/dev/null || hdiutil detach -force "${MOUNT_DEV}" -quiet 2>/dev/null || true
  fi
  rm -rf "${STAGING}" "${RW_DMG}"
}
trap cleanup_dmg EXIT

cp -cR "${APP_BUNDLE}" "${STAGING}/${APP_NAME}.app" 2>/dev/null || cp -R "${APP_BUNDLE}" "${STAGING}/${APP_NAME}.app"
ln -s /Applications "${STAGING}/Applications"

# Generate dual-resolution HiDPI background artwork (660x420 @1x + 1320x840 @2x)
mkdir -p "${STAGING}/.background"
swift "${ROOT_DIR}/scripts/gen_dmg_bg.swift" "${STAGING}/.background/dmg-bg.tiff" "${VERSION}"

mkdir -p "${BUNDLE_DMG_DIR}" "${DIST_DIR}"
DMG_NAME="${APP_NAME}_${VERSION}_aarch64.dmg"
DMG_OUT="${DIST_DIR}/${DMG_NAME}"
rm -f "${DMG_OUT}" "${BUNDLE_DMG_DIR}/${DMG_NAME}"

# Detach any stale read-only mounts of our previous DMG so our new volume mounts cleanly at /Volumes/Claudaddy
while IFS= read -r stale_dev; do
  [ -n "${stale_dev}" ] || continue
  echo "    Detaching stale ${APP_NAME} DMG mount: ${stale_dev}"
  hdiutil detach "${stale_dev}" -quiet 2>/dev/null || hdiutil detach -force "${stale_dev}" -quiet 2>/dev/null || true
done < <(
  hdiutil info | awk -v target="${DMG_OUT}" '
    /^image-path/ { match_img = (index(tolower($0), tolower(target)) > 0) }
    match_img && /^\/dev\/disk/ { print $1; match_img = 0 }
  '
)

# Calculate tight writable HFS+ image size (staging size + 64 MB headroom) to stay disk-friendly
STAGING_KB="$(du -sk "${STAGING}" | awk '{print $1}')"
RW_MB="$(( (STAGING_KB / 1024) + 64 ))"

hdiutil create \
  -volname "${APP_NAME}" \
  -srcfolder "${STAGING}" \
  -fs HFS+ \
  -fsargs "-c c=64,a=16,e=16" \
  -size "${RW_MB}m" \
  -format UDRW \
  -ov \
  "${RW_DMG}" >/dev/null

ATTACH_OUT="$(hdiutil attach -readwrite -noverify -noautoopen "${RW_DMG}")"
MOUNT_DEV="$(echo "${ATTACH_OUT}" | awk '/^\/dev\/disk/ {print $1; exit}')"
MOUNT_DIR="$(echo "${ATTACH_OUT}" | awk -F'\t' '/\/Volumes\// {print $NF; exit}')"
MOUNT_NAME="$(basename "${MOUNT_DIR}")"
echo "    Mounted writable DMG at ${MOUNT_DIR} (${MOUNT_DEV})"

# Install custom volume icon directly on mounted HFS+ volume (hdiutil -srcfolder skips .VolumeIcon.icns)
cp "${TAURI_DIR}/icons/icon.icns" "${MOUNT_DIR}/.VolumeIcon.icns"

# Wait for Finder to register the newly mounted volume, then configure exact 660x420 window & icon layout
echo "    Configuring Finder DMG installer window layout..."
sleep 2
osascript <<APPLESCRIPT
tell application "Finder"
  repeat 20 times
    if exists disk "${MOUNT_NAME}" then exit repeat
    delay 0.5
  end repeat
  tell disk "${MOUNT_NAME}"
    open
    delay 1
    set w to container window
    set current view of w to icon view
    set toolbar visible of w to false
    set statusbar visible of w to false
    delay 0.5
    -- Content area 660x420 pt + 28 pt macOS titlebar = 660x448 exact window bounds
    set bounds of w to {280, 160, 940, 608}
    delay 0.5
    set vo to icon view options of w
    set arrangement of vo to not arranged
    set icon size of vo to 112
    set text size of vo to 13
    set label position of vo to bottom
    set background picture of vo to file ".background:dmg-bg.tiff"
    set position of item "${APP_NAME}.app" of w to {175, 200}
    set position of item "Applications" of w to {485, 200}
    set bounds of w to {280, 160, 940, 608}
    update without registering applications
    delay 2
    close w
  end tell
end tell
APPLESCRIPT

# Apply custom volume icon & ensure hidden metadata files stay invisible
if command -v SetFile >/dev/null 2>&1; then
  SetFile -c icnC "${MOUNT_DIR}/.VolumeIcon.icns" 2>/dev/null || true
  SetFile -a C "${MOUNT_DIR}" 2>/dev/null || true
  SetFile -a V "${MOUNT_DIR}/.background" 2>/dev/null || true
  SetFile -a V "${MOUNT_DIR}/.VolumeIcon.icns" 2>/dev/null || true
fi
chflags hidden "${MOUNT_DIR}/.background" 2>/dev/null || true
chflags hidden "${MOUNT_DIR}/.VolumeIcon.icns" 2>/dev/null || true

sync
sleep 1
if [ ! -f "${MOUNT_DIR}/.DS_Store" ]; then
  echo "WARNING: .DS_Store was not generated in ${MOUNT_DIR}" >&2
else
  echo "    Verified .DS_Store ($(stat -f%z "${MOUNT_DIR}/.DS_Store") bytes) + HiDPI background inside DMG."
fi

# Clean up any Finder/Spotlight temp dirs before final compression
rm -rf "${MOUNT_DIR}/.fseventsd" "${MOUNT_DIR}/.Trashes" 2>/dev/null || true
sync

hdiutil detach "${MOUNT_DEV}" -quiet
MOUNT_DEV=""

ZLIB_LEVEL=9
if [ "${BUNDLE_VM_IMAGE}" = "1" ]; then
  # The embedded debian-arm64-base.raw.zst (~469 MB) is already zstd-compressed; zlib-level=1
  # produces virtually identical size while completing 10x faster.
  ZLIB_LEVEL=1
fi

hdiutil convert "${RW_DMG}" \
  -format UDZO \
  -imagekey "zlib-level=${ZLIB_LEVEL}" \
  -ov \
  -o "${DMG_OUT}" >/dev/null
rm -f "${RW_DMG}"

if [ "${SIGN_ID}" != "-" ]; then
  echo "==> Signing DMG with Developer ID (${SIGN_ID})..."
  codesign_retry --force --sign "${SIGN_ID}" --timestamp "${DMG_OUT}"
fi

if [ -n "${NOTARY_PROFILE}" ] && [ "${SIGN_ID}" != "-" ]; then
  echo "==> Submitting DMG for Apple Notarization (profile: ${NOTARY_PROFILE})..."
  xcrun notarytool submit "${DMG_OUT}" --keychain-profile "${NOTARY_PROFILE}" --wait
  echo "==> Stapling Apple Notarization ticket to DMG..."
  xcrun stapler staple "${DMG_OUT}"
  xcrun stapler validate "${DMG_OUT}"
fi

cp -c "${DMG_OUT}" "${BUNDLE_DMG_DIR}/${DMG_NAME}" 2>/dev/null || cp "${DMG_OUT}" "${BUNDLE_DMG_DIR}/${DMG_NAME}"
(cd "${DIST_DIR}" && shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256")

echo ""
echo "Build complete!"
echo "  App Bundle: ${APP_BUNDLE}"
echo "  DMG Output: ${DMG_OUT} ($(du -sh "${DMG_OUT}" | awk '{print $1}'))"
echo "  SHA-256:    $(cat "${DIST_DIR}/${DMG_NAME}.sha256")"
