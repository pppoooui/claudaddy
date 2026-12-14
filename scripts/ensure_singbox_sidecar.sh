#!/usr/bin/env bash
# Install the pinned sing-box executable for the requested macOS target.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="${ROOT_DIR}/apps/desktop/src-tauri/binaries"
case "${1:-$(uname -m)}" in
  aarch64-apple-darwin|arm64) GO_ARCH=arm64; MACH_ARCH=arm64; TARGET=aarch64-apple-darwin ;;
  x86_64-apple-darwin|x86_64) GO_ARCH=amd64; MACH_ARCH=x86_64; TARGET=x86_64-apple-darwin ;;
  *) echo "Unsupported macOS target: ${1:-$(uname -m)}" >&2; exit 1 ;;
esac

VERSION="${SING_BOX_VERSION:-1.14.7}"
DEST="${BIN_DIR}/sing-box-${TARGET}"
mkdir -p "${BIN_DIR}"

# Pinned official SHA-256 digests for sing-box v1.14.7 macOS release archives
PINNED_SHA256=""
if [ "${VERSION}" = "1.14.7" ]; then
  case "${GO_ARCH}" in
    arm64) PINNED_SHA256="51856cf9ee9fcf7878bb0aadf6ac8579474a0bbf22621aa6ad5214012ddd436b" ;;
    amd64) PINNED_SHA256="f43d03b64526300b6fd2137f9981302b82d62cc2b37a60ff242c458249e833d9" ;;
  esac
fi
EXPECTED_SHA256="${SING_BOX_SHA256:-${PINNED_SHA256}}"

matches_target() {
  [ -x "$1" ] && lipo "$1" -verify_arch "${MACH_ARCH}" &&
    [ "$("$1" version | sed -n '1p')" = "sing-box version ${VERSION}" ]
}

if [ -z "${SING_BOX_BIN:-}" ] && matches_target "${DEST}"; then
  exit 0
fi

TMP_DIR="$(mktemp -d "${BIN_DIR}/.sing-box.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT
if [ -n "${SING_BOX_BIN:-}" ]; then
  if [ -n "${SING_BOX_SHA256:-}" ]; then
    echo "${SING_BOX_SHA256}  ${SING_BOX_BIN}" | shasum -a 256 -c -
  fi
  cp "${SING_BOX_BIN}" "${TMP_DIR}/candidate"
else
  if [ -z "${EXPECTED_SHA256}" ]; then
    echo "ERROR: No pinned SHA-256 for sing-box v${VERSION} (${GO_ARCH}). Set SING_BOX_SHA256 explicitly." >&2
    exit 1
  fi
  NAME="sing-box-${VERSION}-darwin-${GO_ARCH}"
  URL="https://github.com/SagerNet/sing-box/releases/download/v${VERSION}/${NAME}.tar.gz"
  curl -fLsS --retry 3 "${URL}" -o "${TMP_DIR}/archive.tar.gz"
  echo "${EXPECTED_SHA256}  ${TMP_DIR}/archive.tar.gz" | shasum -a 256 -c -
  tar -xzf "${TMP_DIR}/archive.tar.gz" -C "${TMP_DIR}" "${NAME}/sing-box"
  mv "${TMP_DIR}/${NAME}/sing-box" "${TMP_DIR}/candidate"
fi

chmod +x "${TMP_DIR}/candidate"
if ! matches_target "${TMP_DIR}/candidate"; then
  echo "Expected sing-box ${VERSION} for ${TARGET}" >&2
  exit 1
fi
mv -f "${TMP_DIR}/candidate" "${DEST}"
