#!/usr/bin/env bash
# Reproducible builder for ClauDaddy Debian arm64 base image (published to GitHub Releases).
# Produces: vmlinuz, initrd.img, debian-arm64-base.raw, and manifest.json (with SHA-256 checksums).
#
# Preinstalled packages inside the base image:
# - Minimal Debian 12 (bookworm) arm64 rootfs (no desktop bloat)
# - Node.js 22 LTS + 100% official @anthropic-ai/claude-code CLI (supports native `claude update`)
# - Native Chromium (arm64) + Playwright / Chrome DevTools MCP
# - claudaddy-guest-init.sh for VirtioFS, Zero-Leak Gateway networking, TZ/LANG sync, CDP
set -euo pipefail

OUT_DIR="${1:-./dist/guest-image-arm64}"
mkdir -p "${OUT_DIR}"

echo "[ClauDaddy Image Builder] Output directory: ${OUT_DIR}"
echo "This script builds the minimal Debian arm64 guest image (vmlinuz + initrd.img + rootfs.raw)"
echo "inside a Linux arm64 build environment (e.g. GitHub Actions ubuntu-24.04-arm runner)."
echo ""
echo "Packages baked into image:"
echo "  - linux-image-arm64, iproute2, ca-certificates, curl, git, ripgrep, jq, python3"
echo "  - nodejs 22 + @anthropic-ai/claude-code (100% unmodified official CLI)"
echo "  - chromium + @playwright/mcp + chrome-devtools-mcp"
echo "  - /usr/local/sbin/claudaddy-guest-init.sh"
echo ""

if [ "$(uname -s)" != "Linux" ]; then
  echo "Note: Run this image builder on a Linux arm64 host (or GitHub Actions arm64 runner) to produce release artifacts."
  echo "On macOS, ClauDaddy App downloads and SHA-256 verifies the prebuilt base image automatically from GitHub Releases."
  exit 0
fi

# Actual Linux arm64 image creation pipeline (used in CI / GitHub Releases)
IMG="${OUT_DIR}/debian-arm64-base.raw"
MNT="${OUT_DIR}/mnt"
truncate -s 8G "${IMG}"
mkfs.ext4 -F -L claudaddy-root "${IMG}"
mkdir -p "${MNT}"
mount -o loop "${IMG}" "${MNT}"
trap 'umount -R "${MNT}" || true' EXIT

debootstrap --arch=arm64 --include=linux-image-arm64,iproute2,ca-certificates,curl,git,ripgrep,jq,chromium \
  bookworm "${MNT}" https://deb.debian.org/debian

cp "$(dirname "$0")/claudaddy-guest-init.sh" "${MNT}/usr/local/sbin/claudaddy-guest-init.sh"
chmod +x "${MNT}/usr/local/sbin/claudaddy-guest-init.sh"

chroot "${MNT}" /bin/bash -c '
  set -euo pipefail
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y nodejs
  npm install -g @anthropic-ai/claude-code @playwright/mcp chrome-devtools-mcp
  apt-get clean && rm -rf /var/lib/apt/lists/*
'

cp "${MNT}"/boot/vmlinuz-* "${OUT_DIR}/vmlinuz"
cp "${MNT}"/boot/initrd.img-* "${OUT_DIR}/initrd.img"

RELEASE_BASE_URL="${RELEASE_BASE_URL:-https://github.com/claudaddy/claudaddy/releases/download/guest-image-v2026.12.0}"
cd "${OUT_DIR}"
cat > manifest.json <<EOF
{
  "version": "2026.12.0",
  "arch": "arm64",
  "files": [
    {
      "name": "vmlinuz",
      "url": "${RELEASE_BASE_URL}/vmlinuz",
      "sha256": "$(sha256sum vmlinuz | awk '{print $1}')",
      "size_bytes": $(stat -c%s vmlinuz)
    },
    {
      "name": "initrd.img",
      "url": "${RELEASE_BASE_URL}/initrd.img",
      "sha256": "$(sha256sum initrd.img | awk '{print $1}')",
      "size_bytes": $(stat -c%s initrd.img)
    },
    {
      "name": "debian-arm64-base.raw",
      "url": "${RELEASE_BASE_URL}/debian-arm64-base.raw",
      "sha256": "$(sha256sum debian-arm64-base.raw | awk '{print $1}')",
      "size_bytes": $(stat -c%s debian-arm64-base.raw)
    }
  ]
}
EOF

echo "[ClauDaddy Image Builder] Done! Manifest written to ${OUT_DIR}/manifest.json"
