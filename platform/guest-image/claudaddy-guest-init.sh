#!/usr/bin/env bash
# Runs inside the isolated Debian arm64 VM at boot.
# 1. Mounts VirtioFS config & authorized project folders (/run/claudaddy-config, /workspace).
# 2. Applies per-profile device fingerprint (machine-id, hostname, TZ, safe UTF-8 locale).
# 3. Non-destructively merges ClauDaddy managed MCP servers into /root/.claude.json.
# 4. Brings up isolated eth0 (10.200.0.2 -> 10.200.0.1 Rust ZeroLeakGateway) — zero host direct route.
# 5. Starts headless Chromium with clean desktop fingerprint + CDP bridge (10.200.0.2:9222 -> 127.0.0.1:9222).
set -euo pipefail
mount -o remount,rw / 2>/dev/null || true

CMDLINE="$(cat /proc/cmdline || true)"
get_param() {
  local key="$1"
  for tok in $CMDLINE; do
    case "$tok" in
      "${key}="*) echo "${tok#*=}"; return 0 ;;
    esac
  done
  return 1
}

modprobe virtiofs 2>/dev/null || true
mkdir -p /run/claudaddy-config /workspace /var/lib/claudaddy/chromium-profile
mount -t virtiofs claudaddy-config /run/claudaddy-config 2>/dev/null || true
if ! mountpoint -q /workspace; then
  mount -t virtiofs claudaddy-workspace /workspace 2>/dev/null || true
fi

if [ -f /run/claudaddy-config/env.sh ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-config/env.sh
fi

PROXY_PORT="$(get_param claudaddy_proxy_port || echo 18081)"
SYNC_TZ="${TZ:-$(get_param claudaddy_tz || echo America/New_York)}"
REQ_LOCALE="${LANG:-$(get_param claudaddy_lang || echo en_US.UTF-8)}"
FIRST_WORKSPACE="${CLAUDADDY_WORKDIR:-$(get_param claudaddy_workdir || echo '')}"

# 1. Apply per-profile machine-id, hostname, timezone & safe UTF-8 locale
if [ -n "${CLAUDADDY_MACHINE_ID:-}" ] && [[ "${CLAUDADDY_MACHINE_ID}" =~ ^[0-9a-f]{32}$ ]]; then
  printf '%s\n' "${CLAUDADDY_MACHINE_ID}" > /etc/machine-id
  mkdir -p /var/lib/dbus
  ln -sf /etc/machine-id /var/lib/dbus/machine-id
fi

if [ -n "${CLAUDADDY_HOSTNAME:-}" ]; then
  CLEAN_HOST="$(printf '%s' "${CLAUDADDY_HOSTNAME}" | tr -cd 'a-zA-Z0-9-')"
  if [ -n "${CLEAN_HOST}" ]; then
    printf '%s\n' "${CLEAN_HOST}" > /etc/hostname
    hostname "${CLEAN_HOST}" 2>/dev/null || true
    if grep -qE '^127\.0\.1\.1[[:space:]]' /etc/hosts 2>/dev/null; then
      sed -i "s/^127\.0\.1\.1.*/127.0.1.1\t${CLEAN_HOST}/" /etc/hosts
    else
      printf '127.0.1.1\t%s\n' "${CLEAN_HOST}" >> /etc/hosts
    fi
  fi
fi

if [ -f "/usr/share/zoneinfo/${SYNC_TZ}" ]; then
  ln -sf "/usr/share/zoneinfo/${SYNC_TZ}" /etc/localtime
  echo "${SYNC_TZ}" > /etc/timezone
fi

SAFE_LOCALE="C.UTF-8"
NORM_LOCALE="$(printf '%s' "${REQ_LOCALE}" | sed -E 's/\.UTF-8$/.utf8/i')"
if locale -a 2>/dev/null | grep -iqFx "${NORM_LOCALE}" || locale -a 2>/dev/null | grep -iqFx "${REQ_LOCALE}"; then
  SAFE_LOCALE="${REQ_LOCALE}"
elif locale -a 2>/dev/null | grep -iqFx "en_US.utf8"; then
  SAFE_LOCALE="en_US.UTF-8"
fi
export TZ="${SYNC_TZ}"
export LANG="${SAFE_LOCALE}"
export LC_ALL="${SAFE_LOCALE}"

# 2. Sync guest Vsock MCP proxy and safely merge managed MCP servers into /root/.claude.json
if [ -f /run/claudaddy-config/claudaddy-vsock-mcp-proxy ]; then
  install -m 0755 /run/claudaddy-config/claudaddy-vsock-mcp-proxy /usr/local/bin/claudaddy-vsock-mcp-proxy 2>/dev/null || true
fi
if [ -f /run/claudaddy-config/mcp.json ]; then
  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const dst = "/root/.claude.json";
      const src = "/run/claudaddy-config/mcp.json";
      let incoming;
      try {
        incoming = JSON.parse(fs.readFileSync(src, "utf8"));
        if (!incoming?.mcpServers || typeof incoming.mcpServers !== "object" || Array.isArray(incoming.mcpServers)) {
          throw new Error("incoming mcp.json is not a JSON object");
        }
      } catch (err) {
        console.error("[claudaddy-mcp-merge] skipped invalid incoming mcp.json:", err.message);
        process.exit(1);
      }
      let cur = {};
      try {
        cur = JSON.parse(fs.readFileSync(dst, "utf8"));
        if (!cur || typeof cur !== "object" || Array.isArray(cur) || ("mcpServers" in cur && (!cur.mcpServers || typeof cur.mcpServers !== "object" || Array.isArray(cur.mcpServers)))) {
          throw new Error("existing .claude.json is not a JSON object");
        }
      } catch (err) {
        if (err && err.code === "ENOENT") {
          cur = {};
        } else {
          console.error("[claudaddy-mcp-merge] aborted to preserve existing .claude.json:", err.message);
          process.exit(1);
        }
      }
      const managed = ["chrome-devtools", "playwright", "claudaddy-apple-bridge"];
      const nextMcp = cur.mcpServers && typeof cur.mcpServers === "object" && !Array.isArray(cur.mcpServers)
        ? { ...cur.mcpServers }
        : {};
      for (const k of managed) delete nextMcp[k];
      if (incoming.mcpServers && typeof incoming.mcpServers === "object" && !Array.isArray(incoming.mcpServers)) {
        Object.assign(nextMcp, incoming.mcpServers);
      }
      const merged = { ...cur, mcpServers: nextMcp };
      const tmp = `${dst}.tmp.${process.pid}`;
      const fd = fs.openSync(tmp, "w", 0o600);
      try {
        fs.writeFileSync(fd, JSON.stringify(merged, null, 2) + "\n");
        fs.fsyncSync(fd);
      } finally {
        fs.closeSync(fd);
      }
      fs.renameSync(tmp, dst);
    ' || true
  fi
fi

# 3. Configure isolated eth0 (gateway 10.200.0.1 -> Rust ZeroLeakGateway -> Static Residential IP)
ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf

# 4. Start Chromium CDP with fingerprint-aligned flags + TCP bridge on 10.200.0.2:9222
if command -v chromium >/dev/null 2>&1; then
  pkill -f "remote-debugging-port=9222" 2>/dev/null || true
  pkill -f "claudaddy-cdp-bridge.js" 2>/dev/null || true
  mkdir -p /etc/chromium/policies/managed
  cat > /etc/chromium/policies/managed/claudaddy-translate.json <<'TRANSLATE_POLICY'
{
  "TranslateEnabled": true,
  "ExtensionSettings": {
    "aapbdbdomjkkjkaonfhkkikfgjllcleb": {
      "installation_mode": "force_installed",
      "update_url": "https://clients2.google.com/service/update2/crx"
    },
    "bpoadfkcbjbfhfodiogcnhhhpibjhbnh": {
      "installation_mode": "force_installed",
      "update_url": "https://clients2.google.com/service/update2/crx"
    }
  }
}
TRANSLATE_POLICY
  # The official extension translates selections. Whole-page translation uses Chromium preferences.
  python3 - <<'TRANSLATE_PREFS' || echo "Could not initialize Chromium translation preferences" >&2
import json
import os
import tempfile
from pathlib import Path

profile = Path("/var/lib/claudaddy/chromium-profile/Default")
profile.mkdir(parents=True, exist_ok=True)
prefs = profile / "Preferences"
try:
    settings = json.loads(prefs.read_text())
except FileNotFoundError:
    settings = {}
settings["translate_recent_target"] = "zh-CN"
pairs = settings.setdefault("translate_allowlists", {})
for language in "en ja ko fr de es it pt ru ar hi id th vi tr nl pl sv uk".split():
    pairs.setdefault(language, "zh-CN")
with tempfile.NamedTemporaryFile(mode="w", dir=profile, delete=False) as output:
    json.dump(settings, output, ensure_ascii=False)
os.replace(output.name, prefs)
TRANSLATE_PREFS
  CHROME_LANG="${CLAUDADDY_CHROME_LANG:-en-US}"
  CHROME_ACCEPT="${CLAUDADDY_ACCEPT_LANG:-${CHROME_LANG}}"
  CHROME_UA="${CLAUDADDY_USER_AGENT:-Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36}"
  VP_W="${CLAUDADDY_VIEWPORT_W:-1440}"
  VP_H="${CLAUDADDY_VIEWPORT_H:-900}"
  DPR="${CLAUDADDY_DPR:-1}"
  nohup env TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" chromium \
    --headless=new \
    --no-sandbox \
    --disable-gpu \
    --disable-dev-shm-usage \
    --disable-software-rasterizer \
    --disable-blink-features=AutomationControlled \
    --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
    --lang="${CHROME_LANG}" \
    --accept-lang="${CHROME_ACCEPT}" \
    --user-agent="${CHROME_UA}" \
    --window-size="${VP_W},${VP_H}" \
    --force-device-scale-factor="${DPR}" \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port=9222 \
    --remote-allow-origins=* \
    --user-data-dir=/var/lib/claudaddy/chromium-profile \
    about:blank >/var/log/claudaddy-chromium.log 2>&1 &
  if command -v node >/dev/null 2>&1 && [ -f /usr/local/sbin/claudaddy-cdp-bridge.js ]; then
    nohup node /usr/local/sbin/claudaddy-cdp-bridge.js >/var/log/claudaddy-cdp-bridge.log 2>&1 &
  fi
fi

if command -v node >/dev/null 2>&1; then
  pkill -f "claudaddy-agent-daemon.js" 2>/dev/null || true
  AGENT_JS="/run/claudaddy-config/claudaddy-agent-daemon.js"
  [ -f "${AGENT_JS}" ] || AGENT_JS="/usr/local/sbin/claudaddy-agent-daemon.js"
  if [ -f "${AGENT_JS}" ]; then
    nohup env TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
      CLAUDADDY_AGENT_TOKEN="${CLAUDADDY_AGENT_TOKEN:-}" \
      node "${AGENT_JS}" >/var/log/claudaddy-agent.log 2>&1 &
  fi
fi

# 5. Persist Claude Code environment for interactive login shells
if [ -f /run/claudaddy-config/env.sh ]; then
  cp /run/claudaddy-config/env.sh /etc/profile.d/claudaddy.sh
  if [ "${SAFE_LOCALE}" != "${REQ_LOCALE}" ]; then
    printf "export LANG='%s'\nexport LC_ALL='%s'\n" "${SAFE_LOCALE}" "${SAFE_LOCALE}" >> /etc/profile.d/claudaddy.sh
  fi
else
  cat > /etc/profile.d/claudaddy.sh <<EOF
export ANTHROPIC_BASE_URL="http://10.200.0.1:${PROXY_PORT}"
export CLAUDADDY_CDP_URL="http://127.0.0.1:9222"
export TZ="${SYNC_TZ}"
export LANG="${SAFE_LOCALE}"
export LC_ALL="${SAFE_LOCALE}"
export TERM="xterm-256color"
EOF
fi

if [ -n "${FIRST_WORKSPACE}" ] && [ -d "/workspace/${FIRST_WORKSPACE}" ]; then
  cd "/workspace/${FIRST_WORKSPACE}"
elif [ -d /workspace ]; then
  cd /workspace
fi
