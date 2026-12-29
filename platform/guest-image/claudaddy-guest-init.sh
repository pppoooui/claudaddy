#!/usr/bin/env bash
# Runs inside the isolated Debian arm64 VM at boot.
# 1. Mounts VirtioFS config & authorized project folders (/run/claudaddy-config, /workspace).
# 2. Applies per-profile device fingerprint (machine-id, hostname, validated TZ, safe UTF-8 locale).
# 3. Non-destructively merges ClauDaddy managed MCP servers into /root/.claude.json while honoring disabled servers.
# 4. Brings up isolated eth0 (10.200.0.2 -> 10.200.0.1 Rust ZeroLeakGateway) — zero host direct route.
# 5. Prepares unprivileged Chromium user/policy/preferences and writes sanitized runtime/profile env (never exporting agent token).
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
# Never keep CLAUDADDY_AGENT_TOKEN in init shell env or propagate it to child services/profile.d.
unset CLAUDADDY_AGENT_TOKEN

RAW_PROXY_PORT="$(get_param claudaddy_proxy_port || echo 18081)"
PROXY_PORT="$(validate_port "${RAW_PROXY_PORT}")"
RAW_TZ="${TZ:-$(get_param claudaddy_tz || echo America/New_York)}"
SYNC_TZ="$(validate_tz "${RAW_TZ}")"
REQ_LOCALE="${LANG:-$(get_param claudaddy_lang || echo en_US.UTF-8)}"
FIRST_WORKSPACE="${CLAUDADDY_WORKDIR:-$(get_param claudaddy_workdir || echo '')}"

# 1. Apply per-profile machine-id, hostname, timezone & safe UTF-8 locale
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
export TZ="${SYNC_TZ}"
export LANG="${SAFE_LOCALE}"
export LC_ALL="${SAFE_LOCALE}"

# 2. Sync guest Vsock MCP proxy and safely merge managed MCP servers into /root/.claude.json
if [ -f /run/claudaddy-config/claudaddy-vsock-mcp-proxy ]; then
  install -m 0755 /run/claudaddy-config/claudaddy-vsock-mcp-proxy /usr/local/bin/claudaddy-vsock-mcp-proxy 2>/dev/null || true
fi
# Managed MCP entries select the preinstalled binaries directly. Preserve
# their positional arguments for the pinned legacy-image fallback.
if [ -f /run/claudaddy-config/mcp.json ]; then
  if command -v node >/dev/null 2>&1; then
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
        // Honor user-disabled managed MCP servers across VM reboots.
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
fi

# 3. Configure isolated eth0 (gateway 10.200.0.1 -> Rust ZeroLeakGateway -> Static Residential IP)
ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf

# 4. Write sanitized runtime environment for systemd services and interactive login shells
# (never export CLAUDADDY_AGENT_TOKEN, never prepend /opt/claudaddy-claude/bin to PATH).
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
  # Filter out CLAUDADDY_AGENT_TOKEN and unsafe /opt/claudaddy-claude/bin PATH prefix.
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

# 5. Prepare dedicated unprivileged Chromium user, policy, and atomic Preferences
if ! id -u claudaddy-browser >/dev/null 2>&1; then
  useradd -r -M -s /usr/sbin/nologin -d /var/lib/claudaddy/chromium-home claudaddy-browser 2>/dev/null || true
fi

HAS_SPLIT_SYSTEMD=0
if command -v systemctl >/dev/null 2>&1 && systemctl cat claudaddy-chromium.service >/dev/null 2>&1; then
  HAS_SPLIT_SYSTEMD=1
fi

stop_chromium_wait() {
  if [ "${HAS_SPLIT_SYSTEMD}" -eq 1 ]; then
    # During boot Chromium is queued behind this service. Leave that start job in place.
    if systemctl is-active --quiet claudaddy-chromium.service; then
      systemctl stop claudaddy-chromium.service 2>/dev/null || true
    fi
    return
  fi
  pkill -TERM -f "remote-debugging-port=9222" 2>/dev/null || true
  for _ in $(seq 1 25); do
    if ! pgrep -f "remote-debugging-port=9222" >/dev/null 2>&1; then
      break
    fi
    sleep 0.2
  done
}

if command -v chromium >/dev/null 2>&1; then
  # Stop Chromium BEFORE writing Preferences so a live browser cannot overwrite our changes.
  stop_chromium_wait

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

# 6. Legacy fallback ONLY when split Type=simple systemd units are not installed on this image.
# When split units exist, systemd starts & restarts claudaddy-chromium, claudaddy-cdp-bridge, and claudaddy-agent cleanly.
if [ "${HAS_SPLIT_SYSTEMD}" -eq 0 ]; then
  if command -v chromium >/dev/null 2>&1; then
    if [ -x /usr/local/sbin/claudaddy-chromium-launch.sh ]; then
      nohup /usr/local/sbin/claudaddy-chromium-launch.sh >/var/log/claudaddy-chromium.log 2>&1 &
    else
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
        BROWSER_UID="$(id -u claudaddy-browser)"
        BROWSER_GID="$(id -g claudaddy-browser)"
        # Keep Chromium sandbox enabled whenever the VM kernel supports unprivileged user namespaces.
        if ! setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- unshare --user true >/dev/null 2>&1; then
          CHROME_ARGS=(--no-sandbox "${CHROME_ARGS[@]}")
        fi
        nohup setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- \
          env -i HOME=/var/lib/claudaddy/chromium-home USER=claudaddy-browser LOGNAME=claudaddy-browser \
          PATH=/usr/local/bin:/usr/bin:/bin TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
          XDG_CONFIG_HOME=/var/lib/claudaddy/chromium-home/.config XDG_CACHE_HOME=/var/lib/claudaddy/chromium-home/.cache \
          chromium "${CHROME_ARGS[@]}" >/var/log/claudaddy-chromium.log 2>&1 &
      else
        nohup env -i HOME=/var/lib/claudaddy/chromium-home PATH=/usr/local/bin:/usr/bin:/bin \
          TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
          chromium --no-sandbox "${CHROME_ARGS[@]}" >/var/log/claudaddy-chromium.log 2>&1 &
      fi
    fi

    if command -v node >/dev/null 2>&1 && [ -f /usr/local/sbin/claudaddy-cdp-bridge.js ]; then
      pkill -TERM -f "claudaddy-cdp-bridge.js" 2>/dev/null || true
      for _ in $(seq 1 15); do
        pgrep -f "claudaddy-cdp-bridge.js" >/dev/null 2>&1 || break
        sleep 0.1
      done
      nohup node /usr/local/sbin/claudaddy-cdp-bridge.js >/var/log/claudaddy-cdp-bridge.log 2>&1 &
    fi
  fi

  if command -v node >/dev/null 2>&1; then
    pkill -TERM -f "claudaddy-agent-daemon.js" 2>/dev/null || true
    for _ in $(seq 1 15); do
      pgrep -f "claudaddy-agent-daemon.js" >/dev/null 2>&1 || break
      sleep 0.1
    done
    AGENT_JS="/run/claudaddy-config/claudaddy-agent-daemon.js"
    [ -f "${AGENT_JS}" ] || AGENT_JS="/usr/local/sbin/claudaddy-agent-daemon.js"
    if [ -f "${AGENT_JS}" ]; then
      nohup env TZ="${SYNC_TZ}" LANG="${SAFE_LOCALE}" LC_ALL="${SAFE_LOCALE}" \
        node "${AGENT_JS}" >/var/log/claudaddy-agent.log 2>&1 &
    fi
  fi
fi

if [ -n "${FIRST_WORKSPACE}" ] && [[ "${FIRST_WORKSPACE}" != *".."* ]] && [ -d "/workspace/${FIRST_WORKSPACE}" ]; then
  cd "/workspace/${FIRST_WORKSPACE}"
elif [ -d /workspace ]; then
  cd /workspace
fi
