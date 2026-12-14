set -eu
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
exec 9>/run/cd-desktop.lock
flock -w 10 9
export DEBIAN_FRONTEND=noninteractive
if ! test -f /var/lib/claudaddy-desktop-ready || ! command -v claude-desktop >/dev/null; then
    apt-get update -qq
    apt-get -o Acquire::Retries=3 install -y --no-upgrade --no-install-recommends curl gnupg ca-certificates
    key=/usr/share/keyrings/claude-desktop-archive-keyring.asc
    curl -fsSL https://downloads.claude.ai/claude-desktop/key.asc -o /run/cd-signing.asc
    fingerprint=$(gpg --show-keys --with-colons /run/cd-signing.asc | awk -F: '/^pub/{f=1} f && /^fpr/{print $10; exit}')
    test "$fingerprint" = 31DDDE24DDFAB679F42D7BD2BAA929FF1A7ECACE || { echo 'Anthropic signing key mismatch' >&2; exit 1; }
    install -m644 /run/cd-signing.asc "$key"
    echo "deb [arch=arm64 signed-by=$key] https://downloads.claude.ai/claude-desktop/apt/stable stable main" >/etc/apt/sources.list.d/claude-desktop.list
    apt-get update -qq
    apt-get -o Acquire::Retries=3 install -y --no-upgrade --no-install-recommends claude-desktop tigervnc-standalone-server openbox xauth x11-utils dbus-x11 xdg-utils socat gnome-keyring fonts-noto-cjk
    touch /var/lib/claudaddy-desktop-ready
fi
if ! id cdviewer >/dev/null 2>&1; then
    if getent passwd "$3" >/dev/null 2>&1; then
        useradd -m -s /bin/bash cdviewer
    else
        useradd -m -u "$3" -s /bin/bash cdviewer
    fi
fi
install -d -m700 -o cdviewer -g cdviewer /run/cdviewer
runuser -u cdviewer -- env -u ANTHROPIC_BASE_URL DISPLAY=:73 XDG_RUNTIME_DIR=/run/cdviewer bash -s -- "$1" "$2" <<'USER'
set -eu
cd "$1"
test -r . || exit 1
export XAUTHORITY=$HOME/.Xauthority
if ! xdpyinfo >/dev/null 2>&1; then
    xauth add :73 . "$(mcookie)"
    nohup Xtigervnc :73 -auth "$XAUTHORITY" -nolisten tcp -rfbport -1 -rfbunixpath /run/cdviewer/rfb -SecurityTypes None -geometry 1280x800 -depth 24 9>&- </dev/null >"$HOME/display.log" 2>&1 &
    for i in {1..50}; do xdpyinfo >/dev/null 2>&1 && break; sleep .2; done
    xdpyinfo >/dev/null || { tail "$HOME/display.log" >&2; exit 1; }
    dbus-launch --sh-syntax 9>&- > /run/cdviewer/bus
    source /run/cdviewer/bus
    sed 's|</applications>|<application class="*laude*" type="normal"><decor>no</decor><maximized>yes</maximized></application></applications>|' /etc/xdg/openbox/rc.xml > /run/cdviewer/wm.xml
    nohup openbox --config-file /run/cdviewer/wm.xml 9>&- </dev/null >"$HOME/wm.log" 2>&1 &
    xdg-settings set default-web-browser chromium.desktop || true
fi
source /run/cdviewer/bus
nohup claude-desktop "$2" 9>&- </dev/null >"$HOME/claude-launch.log" 2>&1 &
pid=$!
sleep 2
if ! kill -0 "$pid" 2>/dev/null; then wait "$pid" || { tail "$HOME/claude-launch.log" >&2; exit 1; }; fi
USER
