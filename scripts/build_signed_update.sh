#!/usr/bin/env bash
# Builds a lightweight incremental app-only update tarball (keeping manifest.json,
# excluding only the 3 large VM image blobs) and generates an Ed25519-signed
# `latest.json` manifest (v2 payload) ready for GitHub Releases.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="${ROOT_DIR}/apps/desktop/src-tauri/target/release/bundle/macos/Claudaddy.app"
DIST_DIR="${ROOT_DIR}/dist"
KEY_PATH="${CLAUDADDY_UPDATER_KEY:-$HOME/.config/claudaddy-release/updater-ed25519.pem}"
OPENSSL_BIN="$(command -v /opt/homebrew/bin/openssl || command -v openssl)"
PLAT_KEY="${CLAUDADDY_UPDATE_PLATFORM:-darwin-aarch64}"

if [ ! -d "${APP_BUNDLE}" ]; then
  echo "ERROR: App bundle not found at ${APP_BUNDLE}. Run package_macos_dmg.sh first." >&2
  exit 1
fi
if [ ! -f "${KEY_PATH}" ]; then
  echo "ERROR: Ed25519 signing key not found at ${KEY_PATH}." >&2
  exit 1
fi

echo "==> Verifying macOS code signature on ${APP_BUNDLE}..."
codesign --verify --deep --strict "${APP_BUNDLE}"
if [ "${ALLOW_ADHOC_UPDATE:-0}" != "1" ]; then
  CODESIGN_INFO="$(codesign -dvv "${APP_BUNDLE}" 2>&1)"
  case "${CODESIGN_INFO}" in
    *"Authority=Developer ID Application:"*) ;;
    *)
      echo "ERROR: ${APP_BUNDLE} is not signed with a Developer ID Application certificate." >&2
      echo "       Pass ALLOW_ADHOC_UPDATE=1 only for local testing." >&2
      exit 1
      ;;
  esac
fi

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "${APP_BUNDLE}/Contents/Info.plist")"
PUB_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
TAR_NAME="Claudaddy_${VERSION}_aarch64_app.tar.gz"
TAR_PATH="${DIST_DIR}/${TAR_NAME}"
DOWNLOAD_URL="${CLAUDADDY_UPDATE_BASE_URL:-https://github.com/pppoooui/claudaddy/releases/download/v${VERSION}}/${TAR_NAME}"
NOTES="${CLAUDADDY_UPDATE_NOTES:-Claudaddy v${VERSION} 增量签名更新包（复用本地离线虚拟机镜像）}"

mkdir -p "${DIST_DIR}"
echo "==> Creating incremental app-only update archive (keeping vm-image/manifest.json, excluding large VM blobs)..."
/usr/bin/tar -czf "${TAR_PATH}" \
  --exclude="Claudaddy.app/Contents/Resources/vm-image/vmlinuz" \
  --exclude="Claudaddy.app/Contents/Resources/vm-image/initrd.img" \
  --exclude="Claudaddy.app/Contents/Resources/vm-image/debian-arm64-base.raw.zst" \
  -C "$(dirname "${APP_BUNDLE}")" \
  "Claudaddy.app"

TAR_SHA256="$(shasum -a 256 "${TAR_PATH}" | awk '{print $1}')"
TAR_SIZE="$(stat -f%z "${TAR_PATH}")"

VM_DIR="${APP_BUNDLE}/Contents/Resources/vm-image"
VM_IMAGE_SHA256=""
VM_KERNEL_SHA256=""
VM_INITRD_SHA256=""
if [ -f "${VM_DIR}/debian-arm64-base.raw.zst" ]; then
  VM_IMAGE_SHA256="$(shasum -a 256 "${VM_DIR}/debian-arm64-base.raw.zst" | awk '{print $1}')"
fi
if [ -f "${VM_DIR}/vmlinuz" ]; then
  VM_KERNEL_SHA256="$(shasum -a 256 "${VM_DIR}/vmlinuz" | awk '{print $1}')"
fi
if [ -f "${VM_DIR}/initrd.img" ]; then
  VM_INITRD_SHA256="$(shasum -a 256 "${VM_DIR}/initrd.img" | awk '{print $1}')"
fi

NOTES_SHA256="$(printf '%s' "${NOTES}" | shasum -a 256 | awk '{print $1}')"

CANONICAL_FILE="$(mktemp)"
SIG_FILE="$(mktemp)"
trap 'rm -f "${CANONICAL_FILE}" "${SIG_FILE}"' EXIT

printf 'claudaddy-update-v2\n%s\n%s\n%s\n%s\n%s\n%s' \
  "${VERSION}" "${PLAT_KEY}" "${DOWNLOAD_URL}" "${TAR_SHA256}" "${TAR_SIZE}" "${NOTES_SHA256}" \
  > "${CANONICAL_FILE}"

"${OPENSSL_BIN}" pkeyutl -sign -inkey "${KEY_PATH}" -rawin -in "${CANONICAL_FILE}" -out "${SIG_FILE}"
SIG_B64="$(base64 < "${SIG_FILE}" | tr -d '\n')"

python3 - "${DIST_DIR}/latest.json" \
  "${VERSION}" "${PUB_DATE}" "${NOTES}" "${PLAT_KEY}" \
  "${DOWNLOAD_URL}" "${TAR_SHA256}" "${TAR_SIZE}" \
  "${VM_IMAGE_SHA256}" "${VM_KERNEL_SHA256}" "${VM_INITRD_SHA256}" "${SIG_B64}" <<'PYEOF'
import json, sys

(
    out_path, version, pub_date, notes, plat_key,
    download_url, tar_sha256, tar_size,
    vm_image_sha, vm_kernel_sha, vm_initrd_sha, sig_b64
) = sys.argv[1:]

def opt_str(v):
    v = v.strip()
    return v if v else None

manifest = {
    "version": version,
    "pub_date": pub_date,
    "notes": notes,
    "platforms": {
        plat_key: {
            "url": download_url,
            "sha256": tar_sha256,
            "size": int(tar_size),
            "vm_image_sha256": opt_str(vm_image_sha),
            "vm_kernel_sha256": opt_str(vm_kernel_sha),
            "vm_initrd_sha256": opt_str(vm_initrd_sha),
            "signature": sig_b64,
        }
    },
}

with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(manifest, fh, ensure_ascii=False, indent=2)
    fh.write("\n")
PYEOF

echo "==> Signed update manifest generated:"
echo "    Archive:  ${TAR_PATH} ($(du -sh "${TAR_PATH}" | awk '{print $1}'))"
echo "    Manifest: ${DIST_DIR}/latest.json"
