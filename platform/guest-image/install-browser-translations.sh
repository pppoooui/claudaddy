#!/bin/bash
# Apply force-installed browser translation extensions (Google Translate + Immersive Translate)
# without changing the VM's Accept-Language / fingerprint, then restart Chromium.
set -euo pipefail

POLICY_DIR=/etc/chromium/policies/managed
mkdir -p "${POLICY_DIR}"
cat > "${POLICY_DIR}/claudaddy-translate.json" <<'TRANSLATE_POLICY'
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

# Whole-page translation preference (does not alter the Accept-Language header).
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

# Reuse the exact fingerprint-aligned language/UA/viewport values written by the app.
if [ -f /run/claudaddy-config/env.sh ]; then
  set -a
  . /run/claudaddy-config/env.sh
  set +a
fi

CHROME_LANG="${CLAUDADDY_CHROME_LANG:-en-US}"
CHROME_ACCEPT="${CLAUDADDY_ACCEPT_LANG:-${CHROME_LANG}}"
CHROME_UA="${CLAUDADDY_USER_AGENT:-Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36}"
VP_W="${CLAUDADDY_VIEWPORT_W:-1440}"
VP_H="${CLAUDADDY_VIEWPORT_H:-900}"
DPR="${CLAUDADDY_DPR:-1}"
BROWSER_TZ="${TZ:-UTC}"
BROWSER_LANG="${LANG:-C.UTF-8}"
BROWSER_LC_ALL="${LC_ALL:-${BROWSER_LANG}}"

pkill -f "remote-debugging-port=9222" 2>/dev/null || true
sleep 1
nohup env TZ="${BROWSER_TZ}" LANG="${BROWSER_LANG}" LC_ALL="${BROWSER_LC_ALL}" chromium \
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

sleep 1
echo "browser translation extensions applied; Chromium restarted with the existing fingerprint settings"
