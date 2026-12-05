#!/usr/bin/env bash
set -euo pipefail
if (( EUID != 0 )); then
  echo '请在 VM 的 root shell 中安装。' >&2
  exit 1
fi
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
locale-gen

if ! command -v node >/dev/null 2>&1 || ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
  hash -r
fi

npm install --global @anthropic-ai/claude-code chrome-devtools-mcp @playwright/mcp
export PATH="/usr/local/bin:/usr/bin:$PATH"

cat > /usr/local/bin/claudaddy-claude <<'CLAUDELAUNCHEOF'
#!/usr/bin/env bash
set -euo pipefail
export PATH="/usr/local/bin:/usr/bin:/bin:$PATH"
if ! command -v claude >/dev/null 2>&1; then
  printf '\n\033[1;33m[ClauDaddy]\033[0m 隔离虚拟机、Node.js、Chromium 与 MCP 已就绪。\n'
  printf '\033[1;33m[ClauDaddy]\033[0m 首次使用需联网安装最新官方原版 Claude Code（@anthropic-ai/claude-code）…\n\n'
  if ! npm install -g @anthropic-ai/claude-code; then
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
chmod +x /usr/local/bin/claudaddy-claude

cat > /usr/local/sbin/claudaddy-cdp-bridge.js <<'BRIDGEEOF'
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

cat > /usr/local/sbin/claudaddy-guest-boot.sh <<'BOOTEOF'
#!/usr/bin/env bash
set -euo pipefail
mount -o remount,rw / 2>/dev/null || true
modprobe virtiofs 2>/dev/null || true
mkdir -p /run/claudaddy-config /workspace /var/lib/claudaddy/chromium-profile
mount -t virtiofs claudaddy-config /run/claudaddy-config 2>/dev/null || true
mount -t virtiofs claudaddy-workspace /workspace 2>/dev/null || true

if [ -f /run/claudaddy-config/env.sh ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-config/env.sh
fi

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

SYNC_TZ="${TZ:-America/New_York}"
if [ -f "/usr/share/zoneinfo/${SYNC_TZ}" ]; then
  ln -sf "/usr/share/zoneinfo/${SYNC_TZ}" /etc/localtime
  echo "${SYNC_TZ}" > /etc/timezone
fi

REQ_LOCALE="${LANG:-en_US.UTF-8}"
SAFE_LOCALE="C.UTF-8"
NORM_LOCALE="$(printf '%s' "${REQ_LOCALE}" | sed -E 's/\.UTF-8$/.utf8/i')"
if locale -a 2>/dev/null | grep -iqFx "${NORM_LOCALE}" || locale -a 2>/dev/null | grep -iqFx "${REQ_LOCALE}"; then
  SAFE_LOCALE="${REQ_LOCALE}"
elif locale -a 2>/dev/null | grep -iqFx "en_US.utf8"; then
  SAFE_LOCALE="en_US.UTF-8"
fi

if [ -f /run/claudaddy-config/env.sh ]; then
  cp /run/claudaddy-config/env.sh /etc/profile.d/claudaddy.sh
  if [ "${SAFE_LOCALE}" != "${REQ_LOCALE}" ]; then
    printf "export LANG='%s'\nexport LC_ALL='%s'\n" "${SAFE_LOCALE}" "${SAFE_LOCALE}" >> /etc/profile.d/claudaddy.sh
  fi
fi

if [ -f /run/claudaddy-config/claudaddy-vsock-mcp-proxy ]; then
  install -m 0755 /run/claudaddy-config/claudaddy-vsock-mcp-proxy /usr/local/bin/claudaddy-vsock-mcp-proxy 2>/dev/null || true
fi
if [ -f /run/claudaddy-config/mcp.json ] && command -v node >/dev/null 2>&1; then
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

ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf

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
  nohup node /usr/local/sbin/claudaddy-cdp-bridge.js >/var/log/claudaddy-cdp-bridge.log 2>&1 &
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
BOOTEOF
chmod +x /usr/local/sbin/claudaddy-guest-boot.sh

cat > /etc/systemd/system/claudaddy-guest.service <<'SVCEOF'
[Unit]
Description=ClauDaddy Isolated Network, VirtioFS & Chromium CDP Service
After=systemd-remount-fs.service network-pre.target local-fs.target
Before=serial-getty@hvc0.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/claudaddy-guest-boot.sh

[Install]
WantedBy=multi-user.target
SVCEOF
systemctl daemon-reload
systemctl enable --now claudaddy-guest.service

endpoint=http://127.0.0.1:9222
for attempt in {1..20}; do
  if curl -fsS "$endpoint/json/version" >/dev/null 2>&1; then break; fi
  sleep 1
done
curl -fsS "$endpoint/json/version" >/dev/null
claude --version
claude mcp list
