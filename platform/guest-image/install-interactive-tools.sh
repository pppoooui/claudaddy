#!/usr/bin/env bash
set -euo pipefail
if (( EUID != 0 )); then
  echo '请在 VM 的 root shell 中安装。' >&2
  exit 1
fi

PLAYWRIGHT_MCP_VERSION="0.0.28"
CHROME_DEVTOOLS_MCP_VERSION="0.1.0"

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends chromium fonts-noto-cjk ca-certificates curl gnupg locales iproute2 procps python3

for loc in \
  "en_US.UTF-8 UTF-8" \
  "en_GB.UTF-8 UTF-8" \
  "en_AU.UTF-8 UTF-8" \
  "en_CA.UTF-8 UTF-8" \
  "en_SG.UTF-8 UTF-8" \
  "ja_JP.UTF-8 UTF-8" \
  "ko_KR.UTF-8 UTF-8" \
  "de_DE.UTF-8 UTF-8" \
  "fr_FR.UTF-8 UTF-8" \
  "zh_CN.UTF-8 UTF-8" \
  "zh_TW.UTF-8 UTF-8"; do
  grep -qxF "$loc" /etc/locale.gen || echo "$loc" >> /etc/locale.gen
done
locale-gen en_US.UTF-8
locale-gen

if ! id -u claudaddy-browser >/dev/null 2>&1; then
  useradd -r -M -s /usr/sbin/nologin -d /var/lib/claudaddy/chromium-home claudaddy-browser
fi
mkdir -p /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
chown -R claudaddy-browser:claudaddy-browser /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
chmod 0700 /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home

if ! command -v node >/dev/null 2>&1 || ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
  hash -r
fi

npm install --global --prefix /usr/local --no-audit --no-fund \
  @anthropic-ai/claude-code \
  "chrome-devtools-mcp@${CHROME_DEVTOOLS_MCP_VERSION}" \
  "@playwright/mcp@${PLAYWRIGHT_MCP_VERSION}"
test -x /usr/local/bin/chrome-devtools-mcp
test -x /usr/local/bin/mcp-server-playwright
export PATH="/usr/local/bin:/usr/bin:/bin:$PATH"

cat > /usr/local/bin/claudaddy-claude <<'CLAUDELAUNCHEOF'
#!/usr/bin/env bash
set -euo pipefail
if [ -r /etc/profile.d/claudaddy.sh ]; then source /etc/profile.d/claudaddy.sh; fi
export PATH="/usr/local/bin:/usr/bin:/bin:$PATH"
if ! command -v claude >/dev/null 2>&1; then
  printf '\n\033[1;33m[ClauDaddy]\033[0m 隔离虚拟机、Node.js、Chromium 与 MCP 已就绪。\n'
  printf '\033[1;33m[ClauDaddy]\033[0m 首次使用需联网安装最新官方原版 Claude Code（@anthropic-ai/claude-code）…\n\n'
  if ! npm install -g --prefix /usr/local --no-audit --no-fund @anthropic-ai/claude-code; then
    printf '\n\033[1;31m[ClauDaddy]\033[0m 官方 Claude Code 安装失败，请检查左下角「设置 → 静态住宅 IP」或网络连接后重试。\n'
    printf '可随时运行 \033[1mclaudaddy-claude\033[0m 重新安装并启动。\n\n'
    exit 1
  fi
  hash -r
  printf '\n\033[1;32m[ClauDaddy]\033[0m 官方原版 Claude Code 安装完成，正在启动…\n'
  sleep 0.6
  clear
fi
exec claude "$@"
CLAUDELAUNCHEOF
chmod 0755 /usr/local/bin/claudaddy-claude

cat > /usr/local/sbin/claudaddy-cdp-bridge.js <<'BRIDGEEOF'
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
    // A host credential should never reach the guest.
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
chmod 0755 /usr/local/sbin/claudaddy-cdp-bridge.js

cat > /usr/local/sbin/claudaddy-chromium-launch.sh <<'CHRLAUNCHEOF'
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
chmod 0755 /usr/local/sbin/claudaddy-chromium-launch.sh

cat > /usr/local/sbin/claudaddy-agent-launch.sh <<'AGENTLAUNCHEOF'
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
chmod 0755 /usr/local/sbin/claudaddy-agent-launch.sh

# Keep a single canonical guest init script (/usr/local/sbin/claudaddy-guest-init.sh) instead of drifting copies.
SCRIPT_DIR="$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)"
if [ -n "${SCRIPT_DIR}" ] && [ -f "${SCRIPT_DIR}/claudaddy-guest-init.sh" ]; then
  install -m 0755 "${SCRIPT_DIR}/claudaddy-guest-init.sh" /usr/local/sbin/claudaddy-guest-init.sh
elif [ ! -x /usr/local/sbin/claudaddy-guest-init.sh ]; then
  cat > /usr/local/sbin/claudaddy-guest-init.sh <<'INITEOF'
#!/usr/bin/env bash
set -euo pipefail
mount -o remount,rw / 2>/dev/null || true

sh_quote() {
  printf "'%s'" "${1//\'/\'\\\'\'}"
}

CMDLINE="$(cat /proc/cmdline 2>/dev/null || true)"
get_param() {
  local key="$1"
  (
    set -f
    for tok in $CMDLINE; do
      case "$tok" in
        "${key}="*) printf '%s\n' "${tok#*=}"; exit 0 ;;
      esac
    done
    exit 1
  )
}

validate_tz() {
  local tz="$1"
  if [[ "${tz}" =~ ^[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+){1,2}$ ]] && [[ "${tz}" != *".."* ]] && [ -f "/usr/share/zoneinfo/${tz}" ]; then
    printf '%s\n' "${tz}"
    return 0
  fi
  printf '%s\n' "America/New_York"
}

validate_port() {
  local p="$1"
  if [[ "${p}" =~ ^[0-9]{1,5}$ ]] && [ "${p}" -ge 1 ] && [ "${p}" -le 65535 ]; then
    printf '%s\n' "${p}"
    return 0
  fi
  printf '%s\n' "18081"
}

modprobe virtiofs 2>/dev/null || true
mkdir -p /run/claudaddy-config /workspace /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
if ! mountpoint -q /run/claudaddy-config; then
  mount -t virtiofs claudaddy-config /run/claudaddy-config 2>/dev/null || true
fi
if ! mountpoint -q /workspace; then
  mount -t virtiofs claudaddy-workspace /workspace 2>/dev/null || true
fi

if [ -f /run/claudaddy-config/env.sh ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-config/env.sh
fi
unset CLAUDADDY_AGENT_TOKEN

RAW_PROXY_PORT="$(get_param claudaddy_proxy_port || echo 18081)"
PROXY_PORT="$(validate_port "${RAW_PROXY_PORT}")"
RAW_TZ="${TZ:-$(get_param claudaddy_tz || echo America/New_York)}"
SYNC_TZ="$(validate_tz "${RAW_TZ}")"
REQ_LOCALE="${LANG:-$(get_param claudaddy_lang || echo en_US.UTF-8)}"

if [ -n "${CLAUDADDY_MACHINE_ID:-}" ]; then
  LOWER_MACHINE_ID="$(printf '%s' "${CLAUDADDY_MACHINE_ID}" | tr 'A-F' 'a-f')"
  if [[ "${LOWER_MACHINE_ID}" =~ ^[0-9a-f]{32}$ ]]; then
    printf '%s\n' "${LOWER_MACHINE_ID}" > /etc/machine-id
    mkdir -p /var/lib/dbus
    ln -sf /etc/machine-id /var/lib/dbus/machine-id
  fi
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
  printf '%s\n' "${SYNC_TZ}" > /etc/timezone
fi

SAFE_LOCALE="C.UTF-8"
if [[ "${REQ_LOCALE}" =~ ^[A-Za-z0-9_.-]{1,64}$ ]]; then
  NORM_LOCALE="$(printf '%s' "${REQ_LOCALE}" | sed -E 's/\.UTF-8$/.utf8/i')"
  if locale -a 2>/dev/null | grep -iqFx "${NORM_LOCALE}" || locale -a 2>/dev/null | grep -iqFx "${REQ_LOCALE}"; then
    SAFE_LOCALE="${REQ_LOCALE}"
  elif locale -a 2>/dev/null | grep -iqFx "en_US.utf8"; then
    SAFE_LOCALE="en_US.UTF-8"
  fi
elif locale -a 2>/dev/null | grep -iqFx "en_US.utf8"; then
  SAFE_LOCALE="en_US.UTF-8"
fi

if [ -f /run/claudaddy-config/claudaddy-vsock-mcp-proxy ]; then
  install -m 0755 /run/claudaddy-config/claudaddy-vsock-mcp-proxy /usr/local/bin/claudaddy-vsock-mcp-proxy 2>/dev/null || true
fi

if [ -f /run/claudaddy-config/mcp.json ] && command -v node >/dev/null 2>&1; then
  node -e '
    const fs = require("fs");
    const dst = "/root/.claude.json";
    const src = "/run/claudaddy-config/mcp.json";
    const UNSAFE = new Set(["__proto__", "constructor", "prototype"]);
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
    const nextMcp = {};
    if (cur.mcpServers && typeof cur.mcpServers === "object" && !Array.isArray(cur.mcpServers)) {
      for (const [k, v] of Object.entries(cur.mcpServers)) {
        if (!UNSAFE.has(k)) nextMcp[k] = v;
      }
    }
    const disabledMcp = {};
    if (cur.claudaddyDisabledMcpServers && typeof cur.claudaddyDisabledMcpServers === "object" && !Array.isArray(cur.claudaddyDisabledMcpServers)) {
      for (const [k, v] of Object.entries(cur.claudaddyDisabledMcpServers)) {
        if (!UNSAFE.has(k)) disabledMcp[k] = v;
      }
    }
    for (const k of managed) delete nextMcp[k];
    for (const [k, v] of Object.entries(incoming.mcpServers)) {
      if (UNSAFE.has(k)) continue;
      if (Object.prototype.hasOwnProperty.call(disabledMcp, k)) {
        disabledMcp[k] = v;
      } else {
        nextMcp[k] = v;
      }
    }
    const merged = { ...cur, mcpServers: nextMcp };
    if (Object.keys(disabledMcp).length > 0 || "claudaddyDisabledMcpServers" in cur) {
      merged.claudaddyDisabledMcpServers = disabledMcp;
    }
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

ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf

CHROME_LANG="${CLAUDADDY_CHROME_LANG:-en-US}"
CHROME_ACCEPT="${CLAUDADDY_ACCEPT_LANG:-${CHROME_LANG}}"
CHROME_UA="${CLAUDADDY_USER_AGENT:-Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36}"
VP_W="${CLAUDADDY_VIEWPORT_W:-1440}"
VP_H="${CLAUDADDY_VIEWPORT_H:-900}"
DPR="${CLAUDADDY_DPR:-1}"

{
  printf 'export TZ=%s\n' "$(sh_quote "${SYNC_TZ}")"
  printf 'export LANG=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
  printf 'export LC_ALL=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
  printf 'export CLAUDADDY_CHROME_LANG=%s\n' "$(sh_quote "${CHROME_LANG}")"
  printf 'export CLAUDADDY_ACCEPT_LANG=%s\n' "$(sh_quote "${CHROME_ACCEPT}")"
  printf 'export CLAUDADDY_USER_AGENT=%s\n' "$(sh_quote "${CHROME_UA}")"
  printf 'export CLAUDADDY_VIEWPORT_W=%s\n' "$(sh_quote "${VP_W}")"
  printf 'export CLAUDADDY_VIEWPORT_H=%s\n' "$(sh_quote "${VP_H}")"
  printf 'export CLAUDADDY_DPR=%s\n' "$(sh_quote "${DPR}")"
} > /run/claudaddy-runtime.env
chmod 0644 /run/claudaddy-runtime.env

if [ -f /run/claudaddy-config/env.sh ]; then
  grep -E '^(export (PATH|ANTHROPIC_BASE_URL|TZ|LANG|LC_ALL|TERM)=|(export |unset )(DISABLE_TELEMETRY|DISABLE_ERROR_REPORTING|CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY|DISABLE_FEEDBACK_COMMAND|DISABLE_BUG_COMMAND|CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC)(=1)?$)' /run/claudaddy-config/env.sh \
    | sed -E "s#/opt/claudaddy-claude/bin:##g" > /etc/profile.d/claudaddy.sh
  {
    printf 'export TZ=%s\n' "$(sh_quote "${SYNC_TZ}")"
    printf 'export LANG=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
    printf 'export LC_ALL=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
  } >> /etc/profile.d/claudaddy.sh
else
  {
    printf 'export PATH=%s\n' "$(sh_quote '/usr/local/bin:/usr/bin:/bin')"
    printf 'export ANTHROPIC_BASE_URL=%s\n' "$(sh_quote "http://10.200.0.1:${PROXY_PORT}")"
    printf '%s\n' 'export DISABLE_TELEMETRY=1' 'export DISABLE_ERROR_REPORTING=1' 'export CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1' 'export DISABLE_FEEDBACK_COMMAND=1' 'export DISABLE_BUG_COMMAND=1' 
    printf 'export TZ=%s\n' "$(sh_quote "${SYNC_TZ}")"
    printf 'export LANG=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
    printf 'export LC_ALL=%s\n' "$(sh_quote "${SAFE_LOCALE}")"
    printf 'export TERM=%s\n' "$(sh_quote 'xterm-256color')"
  } > /etc/profile.d/claudaddy.sh
fi
chmod 0644 /etc/profile.d/claudaddy.sh
# CDP token verification occurs on the host, before TCP forwarding, including for old images.
# Chromium's loopback endpoint stays private to VM tools.
if [ -f /run/claudaddy-config/agent/status.js ] && command -v node >/dev/null; then
  node -e 'require("/run/claudaddy-config/agent/status.js").syncClaudePrivacy()' || echo "Claude privacy settings unchanged" >&2
fi
rm -f /etc/profile.d/claudaddy-shared-claude.sh

if command -v chromium >/dev/null 2>&1; then
  systemctl stop claudaddy-chromium.service 2>/dev/null || true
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
  chmod 0644 /etc/chromium/policies/managed/claudaddy-translate.json
  python3 - <<'TRANSLATE_PREFS' || echo "Could not initialize Chromium translation preferences" >&2
import json
import os
import tempfile
from pathlib import Path

profile = Path("/var/lib/claudaddy/chromium-profile/Default")
profile.mkdir(parents=True, exist_ok=True)
prefs = profile / "Preferences"
try:
    loaded = json.loads(prefs.read_text(encoding="utf-8"))
    settings = loaded if isinstance(loaded, dict) else {}
except (FileNotFoundError, json.JSONDecodeError, ValueError, OSError):
    settings = {}
settings["translate_recent_target"] = "zh-CN"
pairs = settings.get("translate_allowlists")
if not isinstance(pairs, dict):
    pairs = {}
    settings["translate_allowlists"] = pairs
for language in "en ja ko fr de es it pt ru ar hi id th vi tr nl pl sv uk".split():
    pairs.setdefault(language, "zh-CN")
with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=profile, delete=False) as output:
    json.dump(settings, output, ensure_ascii=False)
    tmp_name = output.name
os.replace(tmp_name, prefs)
TRANSLATE_PREFS
  if id -u claudaddy-browser >/dev/null 2>&1; then
    chown -R claudaddy-browser:claudaddy-browser /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
    chmod 0700 /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  fi
fi
INITEOF
  chmod 0755 /usr/local/sbin/claudaddy-guest-init.sh
fi
ln -sf /usr/local/sbin/claudaddy-guest-init.sh /usr/local/sbin/claudaddy-guest-boot.sh

cat > /etc/systemd/system/claudaddy-guest.service <<'SVCEOF'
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

cat > /etc/systemd/system/claudaddy-chromium.service <<'SVCEOF'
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

cat > /etc/systemd/system/claudaddy-cdp-bridge.service <<'SVCEOF'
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

cat > /etc/systemd/system/claudaddy-agent.service <<'SVCEOF'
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

systemctl daemon-reload
systemctl enable claudaddy-guest.service claudaddy-chromium.service claudaddy-cdp-bridge.service claudaddy-agent.service
systemctl restart claudaddy-guest.service
systemctl restart claudaddy-chromium.service claudaddy-cdp-bridge.service claudaddy-agent.service

endpoint=http://127.0.0.1:9222
for attempt in {1..20}; do
  if curl -fsS "$endpoint/json/version" >/dev/null 2>&1; then break; fi
  sleep 1
done
curl -fsS "$endpoint/json/version" >/dev/null
claude --version
claude mcp list
