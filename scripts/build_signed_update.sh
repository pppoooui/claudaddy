#!/usr/bin/env bash
# Builds a lightweight incremental app-only update tarball (excluding the 546MB vm-image)
# and generates an Ed25519-signed `latest.json` manifest ready for GitHub Releases.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="${ROOT_DIR}/apps/desktop/src-tauri/target/release/bundle/macos/Claudaddy.app"
DIST_DIR="${ROOT_DIR}/dist"
KEY_PATH="${CLAUDADDY_UPDATER_KEY:-$HOME/.config/claudaddy-release/updater-ed25519.pem}"
OPENSSL_BIN="$(command -v /opt/homebrew/bin/openssl || command -v openssl)"

if [ ! -d "${APP_BUNDLE}" ]; then
  echo "ERROR: App bundle not found at ${APP_BUNDLE}. Run package_macos_dmg.sh first." >&2
  exit 1
fi
if [ ! -f "${KEY_PATH}" ]; then
  echo "ERROR: Ed25519 signing key not found at ${KEY_PATH}." >&2
  exit 1
fi

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "${APP_BUNDLE}/Contents/Info.plist")"
PUB_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
TAR_NAME="Claudaddy_${VERSION}_aarch64_app.tar.gz"
TAR_PATH="${DIST_DIR}/${TAR_NAME}"
DOWNLOAD_URL="${CLAUDADDY_UPDATE_BASE_URL:-https://github.com/pppoooui/claudaddy/releases/download/v${VERSION}}/${TAR_NAME}"

mkdir -p "${DIST_DIR}"
echo "==> Creating incremental app-only update archive (excluding vm-image)..."
/usr/bin/tar -czf "${TAR_PATH}" \
  --exclude="Claudaddy.app/Contents/Resources/vm-image" \
  -C "$(dirname "${APP_BUNDLE}")" \
  "Claudaddy.app"

TAR_SHA256="$(shasum -a 256 "${TAR_PATH}" | awk '{print $1}')"
TAR_SIZE="$(stat -f%z "${TAR_PATH}")"
VM_ZST="${APP_BUNDLE}/Contents/Resources/vm-image/debian-arm64-base.raw.zst"
VM_IMAGE_SHA256=""
if [ -f "${VM_ZST}" ]; then
  VM_IMAGE_SHA256="$(shasum -a 256 "${VM_ZST}" | awk '{print $1}')"
fi

CANONICAL_FILE="$(mktemp)"
SIG_FILE="$(mktemp)"
trap 'rm -f "${CANONICAL_FILE}" "${SIG_FILE}"' EXIT

printf 'claudaddy-update-v1\n%s\n%s\n%s\n%s\n%s\n%s' \
  "${VERSION}" "${PUB_DATE}" "${DOWNLOAD_URL}" "${TAR_SHA256}" "${TAR_SIZE}" "${VM_IMAGE_SHA256}" \
  > "${CANONICAL_FILE}"

"${OPENSSL_BIN}" pkeyutl -sign -inkey "${KEY_PATH}" -rawin -in "${CANONICAL_FILE}" -out "${SIG_FILE}"
SIG_B64="$(base64 < "${SIG_FILE}" | tr -d '\n')"

cat > "${DIST_DIR}/latest.json" <<EOF
{
  "version": "${VERSION}",
  "pub_date": "${PUB_DATE}",
  "notes": "Claudaddy v${VERSION} 增量签名更新包（复用本地离线虚拟机镜像）",
  "platforms": {
    "darwin-aarch64": {
      "url": "${DOWNLOAD_URL}",
      "sha256": "${TAR_SHA256}",
      "size": ${TAR_SIZE},
      "vm_image_sha256": "${VM_IMAGE_SHA256}",
      "signature": "${SIG_B64}",
      "deltas": {}
    }
  }
}
EOF

echo "==> Signed update manifest generated:"
echo "    Archive:  ${TAR_PATH} ($(du -sh "${TAR_PATH}" | awk '{print $1}'))"
echo "    Manifest: ${DIST_DIR}/latest.json"
