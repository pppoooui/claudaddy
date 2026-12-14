#!/usr/bin/env bash
# Apply force-installed browser translation extensions (Google Translate + Immersive Translate)
# without changing the VM's Accept-Language / fingerprint, stopping Chromium cleanly before
# atomically updating Preferences, then restarting Chromium.
set -euo pipefail

HAS_SPLIT_SYSTEMD=0
if command -v systemctl >/dev/null 2>&1 && systemctl cat claudaddy-chromium.service >/dev/null 2>&1; then
  HAS_SPLIT_SYSTEMD=1
fi

# 1. Stop Chromium FIRST and wait for clean exit so Preferences are not overwritten on shutdown.
if [ "${HAS_SPLIT_SYSTEMD}" -eq 1 ]; then
  systemctl stop claudaddy-chromium.service 2>/dev/null || true
else
  pkill -TERM -f "remote-debugging-port=9222" 2>/dev/null || true
  for _ in $(seq 1 25); do
    if ! pgrep -f "remote-debugging-port=9222" >/dev/null 2>&1; then
      break
    fi
    sleep 0.2
  done
fi

# 2. Write managed translation policy atomically.
POLICY_DIR=/etc/chromium/policies/managed
mkdir -p "${POLICY_DIR}"
cat > "${POLICY_DIR}/claudaddy-translate.json.tmp" <<'TRANSLATE_POLICY'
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
chmod 0644 "${POLICY_DIR}/claudaddy-translate.json.tmp"
mv -f "${POLICY_DIR}/claudaddy-translate.json.tmp" "${POLICY_DIR}/claudaddy-translate.json"

# 3. Whole-page translation preference (does not alter the Accept-Language header).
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

mkdir -p /var/lib/claudaddy/chromium-home
if ! id -u claudaddy-browser >/dev/null 2>&1; then
  useradd -r -M -s /usr/sbin/nologin -d /var/lib/claudaddy/chromium-home claudaddy-browser 2>/dev/null || true
fi
if id -u claudaddy-browser >/dev/null 2>&1; then
  chown -R claudaddy-browser:claudaddy-browser /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
  chmod 0700 /var/lib/claudaddy/chromium-profile /var/lib/claudaddy/chromium-home
fi

# 4. Restart Chromium via systemd service (preferred) or hardened unprivileged launcher.
if [ "${HAS_SPLIT_SYSTEMD}" -eq 1 ]; then
  systemctl start claudaddy-chromium.service
elif [ -x /usr/local/sbin/claudaddy-chromium-launch.sh ]; then
  nohup /usr/local/sbin/claudaddy-chromium-launch.sh >/var/log/claudaddy-chromium.log 2>&1 &
else
  # Reuse the exact fingerprint-aligned language/UA/viewport values written by the app (without token).
  if [ -f /run/claudaddy-runtime.env ]; then
    # shellcheck disable=SC1091
    . /run/claudaddy-runtime.env
  elif [ -f /run/claudaddy-config/env.sh ]; then
    # shellcheck disable=SC1091
    . /run/claudaddy-config/env.sh
  fi
  unset CLAUDADDY_AGENT_TOKEN

  CHROME_LANG="${CLAUDADDY_CHROME_LANG:-en-US}"
  CHROME_ACCEPT="${CLAUDADDY_ACCEPT_LANG:-${CHROME_LANG}}"
  CHROME_UA="${CLAUDADDY_USER_AGENT:-Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36}"
  VP_W="${CLAUDADDY_VIEWPORT_W:-1440}"
  VP_H="${CLAUDADDY_VIEWPORT_H:-900}"
  DPR="${CLAUDADDY_DPR:-1}"
  BROWSER_TZ="${TZ:-UTC}"
  BROWSER_LANG="${LANG:-C.UTF-8}"
  BROWSER_LC_ALL="${LC_ALL:-${BROWSER_LANG}}"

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
    if ! setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- unshare --user true >/dev/null 2>&1; then
      CHROME_ARGS=(--no-sandbox "${CHROME_ARGS[@]}")
    fi
    nohup setpriv --reuid="${BROWSER_UID}" --regid="${BROWSER_GID}" --init-groups -- \
      env -i HOME=/var/lib/claudaddy/chromium-home USER=claudaddy-browser LOGNAME=claudaddy-browser \
      PATH=/usr/local/bin:/usr/bin:/bin TZ="${BROWSER_TZ}" LANG="${BROWSER_LANG}" LC_ALL="${BROWSER_LC_ALL}" \
      XDG_CONFIG_HOME=/var/lib/claudaddy/chromium-home/.config XDG_CACHE_HOME=/var/lib/claudaddy/chromium-home/.cache \
      chromium "${CHROME_ARGS[@]}" >/var/log/claudaddy-chromium.log 2>&1 &
  else
    nohup env -i HOME=/var/lib/claudaddy/chromium-home PATH=/usr/local/bin:/usr/bin:/bin \
      TZ="${BROWSER_TZ}" LANG="${BROWSER_LANG}" LC_ALL="${BROWSER_LC_ALL}" \
      chromium --no-sandbox "${CHROME_ARGS[@]}" >/var/log/claudaddy-chromium.log 2>&1 &
  fi
fi

sleep 1
echo "browser translation extensions applied; Chromium restarted with the existing fingerprint settings"
