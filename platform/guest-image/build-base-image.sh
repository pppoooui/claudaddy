#!/usr/bin/env bash
# Reproducible builder for ClauDaddy Debian arm64 base image (published to GitHub Releases).
# Produces: vmlinuz, initrd.img, debian-arm64-base.raw (partitioned with /dev/vda1 matching
# root=/dev/vda1), and manifest.json (computed strictly AFTER clean unmount & loop detach).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
RAW_OUT_DIR="${1:-./dist/guest-image-arm64}"
mkdir -p "${RAW_OUT_DIR}"
OUT_DIR="$(cd "${RAW_OUT_DIR}" && pwd)"

PLAYWRIGHT_MCP_VERSION="0.0.28"
CHROME_DEVTOOLS_MCP_VERSION="0.1.0"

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
  if [ -n "${MNT}" ] && mountpoint -q "${MNT}/proc"; then
    umount "${MNT}/proc" 2>/dev/null || true
  fi
  if [ -n "${MNT}" ] && mountpoint -q "${MNT}"; then
    umount -R "${MNT}" 2>/dev/null || true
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
ln -sf /usr/local/sbin/claudaddy-guest-init.sh "${MNT}/usr/local/sbin/claudaddy-guest-boot.sh"
install -m 0755 "${SCRIPT_DIR}/claudaddy-agent-daemon.js" "${MNT}/usr/local/sbin/claudaddy-agent-daemon.js"
install -m 0644 "${SCRIPT_DIR}/agent/shared-claude.js" "${MNT}/usr/local/sbin/agent/shared-claude.js"
install -m 0644 "${SCRIPT_DIR}/agent/status.js" "${MNT}/usr/local/sbin/agent/status.js"
install -m 0644 "${SCRIPT_DIR}/agent/sessions.js" "${MNT}/usr/local/sbin/agent/sessions.js"
install -m 0644 "${SCRIPT_DIR}/agent/auth-install.js" "${MNT}/usr/local/sbin/agent/auth-install.js"
install -m 0755 "${SCRIPT_DIR}/claudaddy-vsock-mcp-proxy" "${MNT}/usr/local/bin/claudaddy-vsock-mcp-proxy"

cat > "${MNT}/usr/local/sbin/claudaddy-cdp-bridge.js" <<'BRIDGEEOF'
"use strict";

const net = require("net");
const { pipeline } = require("stream");

const LISTEN_HOST = "10.200.0.2";
const LISTEN_PORT = 9222;
const UPSTREAM_HOST = "127.0.0.1";
const UPSTREAM_PORT = 9222;
const MAX_HEADER_BYTES = 16 * 1024;
const HEADER_TIMEOUT_MS = 5000;
const LOOPBACK_ORIGIN_RE = /^https?:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d{1,5})?$/i;

function hasForbiddenOrigin(headerBlock) {
  const lines = headerBlock.split("\r\n");
  for (let i = 1; i < lines.length; i += 1) {
    const idx = lines[i].indexOf(":");
    if (idx <= 0) continue;
    const name = lines[i].slice(0, idx).trim().toLowerCase();
    // Host-only credentials must be removed before forwarding to this bridge.
    if (name === "x-claudaddy-cdp") return true;
    if (name === "origin") {
      const val = lines[i].slice(idx + 1).trim();
      if (!val || !LOOPBACK_ORIGIN_RE.test(val)) {
        return true;
      }
    }
  }
  return false;
}

const server = net.createServer((client) => {
  let headerBuf = Buffer.alloc(0);
  let decided = false;
  client.setTimeout(HEADER_TIMEOUT_MS);

  const rejectClient = (statusLine) => {
    if (decided) return;
    decided = true;
    client.setTimeout(0);
    client.removeAllListeners("data");
    try {
      client.end(`${statusLine}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
    } catch {
      client.destroy();
    }
  };

  const onTimeout = () => {
    if (!decided) client.destroy();
  };
  client.on("timeout", onTimeout);
  client.on("error", () => {
    client.destroy();
  });

  const onData = (chunk) => {
    if (decided) return;
    headerBuf = Buffer.concat([headerBuf, chunk]);
    const headerEnd = headerBuf.indexOf("\r\n\r\n");
    if (headerEnd === -1) {
      if (headerBuf.length > MAX_HEADER_BYTES) {
        rejectClient("HTTP/1.1 431 Request Header Fields Too Large");
      }
      return;
    }

    const headerText = headerBuf.slice(0, headerEnd).toString("latin1");
    if (hasForbiddenOrigin(headerText)) {
      rejectClient("HTTP/1.1 403 Forbidden");
      return;
    }

    decided = true;
    client.setTimeout(0);
    client.removeListener("timeout", onTimeout);
    client.removeListener("data", onData);
    client.pause();

    const upstream = net.connect({ host: UPSTREAM_HOST, port: UPSTREAM_PORT });
    const teardown = () => {
      if (!client.destroyed) client.destroy();
      if (!upstream.destroyed) upstream.destroy();
    };
    upstream.on("error", teardown);
    client.on("close", () => {
      if (!upstream.destroyed) upstream.destroy();
    });
    upstream.on("close", () => {
      if (!client.destroyed) client.destroy();
    });

    upstream.once("connect", () => {
      if (client.destroyed) {
        upstream.destroy();
        return;
      }
      upstream.write(headerBuf);
      headerBuf = Buffer.alloc(0);
      pipeline(client, upstream, () => teardown());
      pipeline(upstream, client, () => teardown());
      client.resume();
    });
  };

  client.on("data", onData);
});

server.on("error", (err) => {
  console.error("[claudaddy-cdp-bridge] server error:", err);
});

server.listen(LISTEN_PORT, LISTEN_HOST, () => {
  console.log(`[claudaddy-cdp-bridge] forwarding ${LISTEN_HOST}:${LISTEN_PORT} -> ${UPSTREAM_HOST}:${UPSTREAM_PORT}`);
});
BRIDGEEOF
chmod 0755 "${MNT}/usr/local/sbin/claudaddy-cdp-bridge.js"

cat > "${MNT}/usr/local/sbin/claudaddy-chromium-launch.sh" <<'CHRLAUNCHEOF'
#!/usr/bin/env bash
set -euo pipefail

if [ -f /run/claudaddy-runtime.env ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-runtime.env
elif [ -f /run/claudaddy-config/env.sh ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-config/env.sh
fi
unset CLAUDADDY_AGENT_TOKEN

SYNC_TZ="${TZ:-America/New_York}"
SAFE_LOCALE="${LANG:-C.UTF-8}"
CHROME_LANG="${CLAUDADDY_CHROME_LANG:-en-US}"
CHROME_ACCEPT="${CLAUDADDY_ACCEPT_LANG:-${CHROME_LANG}}"
CHROME_UA="${CLAUDADDY_USER_AGENT:-Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36}"
VP_W="${CLAUDADDY_VIEWPORT_W:-1440}"
VP_H="${CLAUDADDY_VIEWPORT_H:-900}"
DPR="${CLAUDADDY_DPR:-1}"

mkdir -p /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
if ! id -u claudaddy-browser >/dev/null 2>&1; then
  useradd -r -M -s /usr/sbin/nologin -d /var/lib/claudaddy/chromium-home claudaddy-browser 2>/dev/null || true
fi

CHROME_ARGS=(
  --headless=new
  --disable-gpu
  --disable-dev-shm-usage
  --disable-software-rasterizer
  --disable-blink-features=AutomationControlled
  --force-webrtc-ip-handling-policy=disable_non_proxied_udp
  --lang="${CHROME_LANG}"
  --accept-lang="${CHROME_ACCEPT}"
  --user-agent="${CHROME_UA}"
  --window-size="${VP_W},${VP_H}"
  --force-device-scale-factor="${DPR}"
  --remote-debugging-address=127.0.0.1
  --remote-debugging-port=9222
  --remote-allow-origins=http://127.0.0.1:9222
  --user-data-dir=/var/lib/claudaddy/chromium-profile
  about:blank
)

if id -u claudaddy-browser >/dev/null 2>&1; then
  chown -R claudaddy-browser:claudaddy-browser /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  chmod 0700 /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  BROWSER_UID="$(id -u claudaddy-browser)"
  BROWSER_GID="$(id -g claudaddy-browser)"
  # Enable Chromium's sandbox when the VM kernel permits unprivileged user namespaces;
  # fall back to --no-sandbox only if user namespaces are unavailable, still running unprivileged.
  if ! setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- unshare --user true >/dev/null 2>&1; then
    CHROME_ARGS=(--no-sandbox "${CHROME_ARGS[@]}")
  fi
  exec setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- \
    env -i HOME=/var/lib/claudaddy/chromium-home USER=claudaddy-browser LOGNAME=claudaddy-browser \
    PATH=/usr/local/bin:/usr/bin:/bin TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
    XDG_CONFIG_HOME=/var/lib/claudaddy/chromium-home/.config XDG_CACHE_HOME=/var/lib/claudaddy/chromium-home/.cache \
    chromium "${CHROME_ARGS[@]}"
fi

exec env -i HOME=/var/lib/claudaddy/chromium-home PATH=/usr/local/bin:/usr/bin:/bin \
  TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
  chromium --no-sandbox "${CHROME_ARGS[@]}"
CHRLAUNCHEOF
chmod 0755 "${MNT}/usr/local/sbin/claudaddy-chromium-launch.sh"

cat > "${MNT}/usr/local/sbin/claudaddy-agent-launch.sh" <<'AGENTLAUNCHEOF'
#!/usr/bin/env bash
set -euo pipefail

if [ -f /run/claudaddy-runtime.env ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-runtime.env
fi
unset CLAUDADDY_AGENT_TOKEN

SYNC_TZ="${TZ:-America/New_York}"
SAFE_LOCALE="${LANG:-C.UTF-8}"
AGENT_JS="/run/claudaddy-config/claudaddy-agent-daemon.js"
[ -f "${AGENT_JS}" ] || AGENT_JS="/usr/local/sbin/claudaddy-agent-daemon.js"

exec env TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" node "${AGENT_JS}"
AGENTLAUNCHEOF
chmod 0755 "${MNT}/usr/local/sbin/claudaddy-agent-launch.sh"

# Split systemd services: oneshot bootstrap + independent Type=simple Restart=always daemons.
cat > "${MNT}/etc/systemd/system/claudaddy-guest.service" <<'SVCEOF'
[Unit]
Description=ClauDaddy Isolated Network, VirtioFS & Guest Bootstrap
After=systemd-remount-fs.service network-pre.target local-fs.target
Before=serial-getty@hvc0.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/claudaddy-guest-init.sh

[Install]
WantedBy=multi-user.target
SVCEOF

cat > "${MNT}/etc/systemd/system/claudaddy-chromium.service" <<'SVCEOF'
[Unit]
Description=ClauDaddy Isolated Headless Chromium (Unprivileged)
After=claudaddy-guest.service
Wants=claudaddy-guest.service

[Service]
Type=simple
Restart=always
RestartSec=2
ExecStart=/usr/local/sbin/claudaddy-chromium-launch.sh

[Install]
WantedBy=multi-user.target
SVCEOF

cat > "${MNT}/etc/systemd/system/claudaddy-cdp-bridge.service" <<'SVCEOF'
[Unit]
Description=ClauDaddy Chromium CDP Origin-Checked TCP Bridge
After=claudaddy-guest.service claudaddy-chromium.service
Wants=claudaddy-guest.service

[Service]
Type=simple
Restart=always
RestartSec=2
ExecStart=/usr/bin/env node /usr/local/sbin/claudaddy-cdp-bridge.js

[Install]
WantedBy=multi-user.target
SVCEOF

cat > "${MNT}/etc/systemd/system/claudaddy-agent.service" <<'SVCEOF'
[Unit]
Description=ClauDaddy Guest Agent Control Daemon
After=claudaddy-guest.service
Wants=claudaddy-guest.service

[Service]
Type=simple
Restart=always
RestartSec=2
ExecStart=/usr/local/sbin/claudaddy-agent-launch.sh

[Install]
WantedBy=multi-user.target
SVCEOF

for svc in claudaddy-guest.service claudaddy-chromium.service claudaddy-cdp-bridge.service claudaddy-agent.service; do
  ln -sf "/etc/systemd/system/${svc}" \
    "${MNT}/etc/systemd/system/multi-user.target.wants/${svc}"
done

# Mount /proc for chroot so locale-gen, NodeSource, and npm work reliably (cleaned up by trap).
mount -t proc proc "${MNT}/proc"

chroot "${MNT}" /bin/bash -c "
  set -euo pipefail
  for loc in \
    'en_US.UTF-8 UTF-8' \
    'en_GB.UTF-8 UTF-8' \
    'en_AU.UTF-8 UTF-8' \
    'en_CA.UTF-8 UTF-8' \
    'en_SG.UTF-8 UTF-8' \
    'ja_JP.UTF-8 UTF-8' \
    'ko_KR.UTF-8 UTF-8' \
    'de_DE.UTF-8 UTF-8' \
    'fr_FR.UTF-8 UTF-8' \
    'zh_CN.UTF-8 UTF-8' \
    'zh_TW.UTF-8 UTF-8'; do
    grep -qxF \"\$loc\" /etc/locale.gen || echo \"\$loc\" >> /etc/locale.gen
  done
  locale-gen en_US.UTF-8
  locale-gen

  if ! id -u claudaddy-browser >/dev/null 2>&1; then
    useradd -r -M -s /usr/sbin/nologin -d /var/lib/claudaddy/chromium-home claudaddy-browser
  fi
  mkdir -p /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  chown -R claudaddy-browser:claudaddy-browser /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  chmod 0700 /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home

  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
  npm install -g --prefix /usr/local --no-audit --no-fund \"@playwright/mcp@${PLAYWRIGHT_MCP_VERSION}\" \"chrome-devtools-mcp@${CHROME_DEVTOOLS_MCP_VERSION}\"
  test -x /usr/local/bin/chrome-devtools-mcp
  test -x /usr/local/bin/mcp-server-playwright
  apt-get clean && rm -rf /var/lib/apt/lists/*
"

umount "${MNT}/proc"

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
