#!/usr/bin/env bash
# Reproducible builder for ClauDaddy Debian arm64 base image (published to GitHub Releases).
# Produces: vmlinuz, initrd.img, debian-arm64-base.raw (partitioned with /dev/vda1 matching
# root=/dev/vda1), and manifest.json (computed strictly AFTER clean unmount & loop detach).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
RAW_OUT_DIR="${1:-./dist/guest-image-arm64}"
mkdir -p "${RAW_OUT_DIR}"
OUT_DIR="$(cd "${RAW_OUT_DIR}" && pwd)"

echo "[ClauDaddy Image Builder] Output directory: ${OUT_DIR}"
echo "This script builds the minimal Debian arm64 guest image (vmlinuz + initrd.img + rootfs.raw)"
echo "inside a Linux arm64 build environment (e.g. GitHub Actions ubuntu-24.04-arm runner)."
echo ""

if [ "$(uname -s)" != "Linux" ]; then
  echo "Note: Run this image builder on a Linux arm64 host (or GitHub Actions arm64 runner) to produce release artifacts."
  echo "On macOS, ClauDaddy App downloads and SHA-256 verifies the prebuilt base image automatically from GitHub Releases."
  exit 0
fi

IMG="${OUT_DIR}/debian-arm64-base.raw"
MNT="${OUT_DIR}/mnt"
LOOP_DEV=""

cleanup() {
  set +e
  if [ -n "${MNT}" ] && mountpoint -q "${MNT}"; then
    umount -R "${MNT}"
  fi
  if [ -n "${LOOP_DEV}" ]; then
    losetup -d "${LOOP_DEV}" 2>/dev/null || true
    LOOP_DEV=""
  fi
  rmdir "${MNT}" 2>/dev/null || true
}
trap cleanup EXIT

# Create a GPT-partitioned raw image with partition 1 (`/dev/vda1`) so direct Linux boot
# (`root=/dev/vda1`) matches the image layout cleanly.
rm -f "${IMG}"
truncate -s 8G "${IMG}"
sfdisk "${IMG}" <<'SFDISK'
label: gpt
size=+, type=linux
SFDISK

LOOP_DEV="$(losetup --find --show --partscan "${IMG}")"
PART_DEV="${LOOP_DEV}p1"
mkfs.ext4 -F -L claudaddy-root "${PART_DEV}"
mkdir -p "${MNT}"
mount "${PART_DEV}" "${MNT}"

debootstrap --arch=arm64 --include=linux-image-arm64,iproute2,ca-certificates,curl,git,ripgrep,jq,chromium,python3,procps,locales \
  bookworm "${MNT}" https://deb.debian.org/debian

mkdir -p "${MNT}/usr/local/sbin/agent" "${MNT}/usr/local/bin" "${MNT}/etc/systemd/system/multi-user.target.wants"
install -m 0755 "${SCRIPT_DIR}/claudaddy-guest-init.sh" "${MNT}/usr/local/sbin/claudaddy-guest-init.sh"
install -m 0755 "${SCRIPT_DIR}/claudaddy-agent-daemon.js" "${MNT}/usr/local/sbin/claudaddy-agent-daemon.js"
install -m 0644 "${SCRIPT_DIR}/agent/shared-claude.js" "${MNT}/usr/local/sbin/agent/shared-claude.js"
install -m 0644 "${SCRIPT_DIR}/agent/status.js" "${MNT}/usr/local/sbin/agent/status.js"
install -m 0644 "${SCRIPT_DIR}/agent/sessions.js" "${MNT}/usr/local/sbin/agent/sessions.js"
install -m 0644 "${SCRIPT_DIR}/agent/auth-install.js" "${MNT}/usr/local/sbin/agent/auth-install.js"
install -m 0755 "${SCRIPT_DIR}/claudaddy-vsock-mcp-proxy" "${MNT}/usr/local/bin/claudaddy-vsock-mcp-proxy"

cat > "${MNT}/usr/local/sbin/claudaddy-cdp-bridge.js" <<'BRIDGEEOF'
const net = require('net');
const server = net.createServer((client) => {
  const upstream = net.connect({ host: '127.0.0.1', port: 9222 });
  client.pipe(upstream);
  upstream.pipe(client);
  client.on('error', () => upstream.destroy());
  upstream.on('error', () => client.destroy());
});
server.listen(9222, '10.200.0.2', () => {
  console.log('[claudaddy-cdp-bridge] forwarding 10.200.0.2:9222 -> 127.0.0.1:9222');
});
BRIDGEEOF

cat > "${MNT}/etc/systemd/system/claudaddy-guest.service" <<'SVCEOF'
[Unit]
Description=ClauDaddy Isolated Network, VirtioFS, Agent & Chromium CDP Service
After=systemd-remount-fs.service network-pre.target local-fs.target
Before=serial-getty@hvc0.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/claudaddy-guest-init.sh

[Install]
WantedBy=multi-user.target
SVCEOF
ln -sf /etc/systemd/system/claudaddy-guest.service \
  "${MNT}/etc/systemd/system/multi-user.target.wants/claudaddy-guest.service"

chroot "${MNT}" /bin/bash -c '
  set -euo pipefail
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
  npm install -g @playwright/mcp chrome-devtools-mcp
  apt-get clean && rm -rf /var/lib/apt/lists/*
'

cp "${MNT}"/boot/vmlinuz-* "${OUT_DIR}/vmlinuz"
cp "${MNT}"/boot/initrd.img-* "${OUT_DIR}/initrd.img"

# Flush, unmount, and detach loop device BEFORE computing SHA-256 and file sizes so dirty
# ext4 metadata writes can never invalidate the manifest checksums!
sync
umount -R "${MNT}"
losetup -d "${LOOP_DEV}"
LOOP_DEV=""
rmdir "${MNT}" 2>/dev/null || true

RELEASE_BASE_URL="${RELEASE_BASE_URL:-https://github.com/pppoooui/claudaddy/releases/download/guest-image-v2026.12.0}"
cat > "${OUT_DIR}/manifest.json" <<EOF
{
  "version": "2026.12.0",
  "arch": "arm64",
  "files": [
    {
      "name": "vmlinuz",
      "url": "${RELEASE_BASE_URL}/vmlinuz",
      "sha256": "$(sha256sum "${OUT_DIR}/vmlinuz" | awk '{print $1}')",
      "size_bytes": $(stat -c%s "${OUT_DIR}/vmlinuz")
    },
    {
      "name": "initrd.img",
      "url": "${RELEASE_BASE_URL}/initrd.img",
      "sha256": "$(sha256sum "${OUT_DIR}/initrd.img" | awk '{print $1}')",
      "size_bytes": $(stat -c%s "${OUT_DIR}/initrd.img")
    },
    {
      "name": "debian-arm64-base.raw",
      "url": "${RELEASE_BASE_URL}/debian-arm64-base.raw",
      "sha256": "$(sha256sum "${OUT_DIR}/debian-arm64-base.raw" | awk '{print $1}')",
      "size_bytes": $(stat -c%s "${OUT_DIR}/debian-arm64-base.raw")
    }
  ]
}
EOF

echo "[ClauDaddy Image Builder] Done! Manifest written to ${OUT_DIR}/manifest.json"
