use std::fs;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use claudaddy_core::{AppPaths, StaticProxyConfig};
use claudaddy_gateway::{HostForwardSpec, RunningUnixGateway, ZeroLeakGatewayConfig};
use claudaddy_vm::probe_chromium_cdp;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// One-shot live provisioner: boots the local Debian 12 arm64 base image via Apple's
/// `Virtualization.framework` + our Rust `RunningUnixGateway`, installs Chromium (arm64),
/// Node.js 22, official `@anthropic-ai/claude-code`, and ClauDaddy's guest boot service,
/// then live-tests Host -> Guest Chromium CDP forwarding (`127.0.0.1:<port>` -> `10.200.0.2:9222`)!
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = AppPaths::resolve();
    let img_dir = paths.data_dir().join("images/debian-arm64");
    let raw_disk = img_dir.join("debian-arm64-base.raw");
    let vmlinuz = img_dir.join("vmlinuz");
    let initrd = img_dir.join("initrd.img");
    let helper = PathBuf::from("platform/macos-vz-helper/.build/release/claudaddy-vz-helper");

    assert!(raw_disk.exists(), "missing {}", raw_disk.display());
    assert!(helper.exists(), "missing {}", helper.display());

    let export_dir = tempfile::tempdir()?;
    let cfg_path = export_dir.path().join("provision-launch.json");
    let status_path = export_dir.path().join("status.json");
    let out_share = export_dir.path().join("share");
    fs::create_dir_all(&out_share)?;

    let (host_sock, guest_sock) = UnixDatagram::pair()?;
    let gw_cfg = ZeroLeakGatewayConfig {
        profile_id: "base-provisioner".into(),
        static_proxy: StaticProxyConfig {
            enabled: false,
            raw_spec: None,
            kill_switch: false, // Allow direct internet during one-time base image apt/npm build
            ..Default::default()
        },
        allowed_host_proxy_port: 18081,
        host_forwards: vec![HostForwardSpec {
            host_port: 0,
            guest_port: 9222,
        }],
        connect_timeout: Duration::from_secs(30),
    };

    let gateway = RunningUnixGateway::spawn_on_datagram(host_sock, gw_cfg).await?;
    let host_cdp_port = gateway
        .host_port_for_guest(9222)
        .expect("CDP host forward bound");
    println!("[Provisioner] ZeroLeakGateway running; Host->Guest CDP forward at 127.0.0.1:{host_cdp_port}");

    let guest_fd = guest_sock.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(guest_fd, libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(guest_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
        }
        let buf_sz: libc::c_int = 4 * 1024 * 1024;
        libc::setsockopt(
            guest_fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&buf_sz as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        libc::setsockopt(
            guest_fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&buf_sz as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }

    let skip_initrd = std::env::var("CLAUDADDY_SKIP_INITRD").as_deref() == Ok("1");
    let launch_cfg = json!({
        "profile_id": "base-provisioner",
        "boot_mode": "linux",
        "kernel_path": vmlinuz.display().to_string(),
        "initrd_path": initrd.display().to_string(),
        "disk_path": raw_disk.display().to_string(),
        "cmdline": "console=hvc0 root=/dev/vda1 ro fastboot arm64.nosme arm64.nosve net.ifnames=0",
        "cpus": 2,
        "memory_mb": 2048,
        "net_socket_fd": guest_fd,
        "shared_dirs": [{
            "host_path": out_share.display().to_string(),
            "guest_name": "export",
            "read_only": false
        }],
        "status_file_path": status_path.display().to_string()
    });
    fs::write(&cfg_path, serde_json::to_vec_pretty(&launch_cfg)?)?;
    if skip_initrd {
        fs::write(out_share.join("SKIP_INITRD"), b"1")?;
    }

    // Write the guest provisioning script into VirtioFS share so it executes cleanly!
    let guest_script = r#"#!/usr/bin/env bash
set -euo pipefail
exec > >(tee /mnt/export/provision.log) 2>&1
export DEBIAN_FRONTEND=noninteractive

echo ">>> [1/6] Configuring isolated gateway network (10.200.0.2 -> 10.200.0.1)..."
systemctl disable --now systemd-networkd systemd-networkd.socket systemd-resolved 2>/dev/null || true
ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
rm -f /etc/resolv.conf
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf
ip addr show eth0
ip route
cat /etc/resolv.conf

echo ">>> [2/6] Expanding root partition to 12GB and installing tools + UTF-8 locales..."
dpkg --configure -a || true
apt-get install -f -y --no-install-recommends || true
apt-get update
apt-get install -y --no-install-recommends cloud-guest-utils e2fsprogs curl ca-certificates gnupg git ripgrep jq iproute2 procps locales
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
growpart /dev/vda 1 || true
resize2fs /dev/vda1 || true
df -h /

echo ">>> [3/6] Installing Node.js 22 LTS + official @anthropic-ai/claude-code + native arm64 Chromium..."
if ! command -v node >/dev/null 2>&1 || [ "$(node -v | cut -d. -f1)" != "v22" ]; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
fi
if ! command -v chromium >/dev/null 2>&1; then
  apt-get install -y --no-install-recommends chromium fonts-noto-cjk
fi
if ! command -v claude >/dev/null 2>&1; then
  npm install -g @anthropic-ai/claude-code @playwright/mcp chrome-devtools-mcp
fi
apt-get clean && rm -rf /var/lib/apt/lists/*

echo ">>> [4/6] Writing permanent ClauDaddy guest boot service & VirtioFS auto-mount..."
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

# 1. Mount VirtioFS config & authorized workspace folders
modprobe virtiofs 2>/dev/null || true
mkdir -p /run/claudaddy-config /workspace /var/lib/claudaddy/chromium-profile
mount -t virtiofs claudaddy-config /run/claudaddy-config 2>/dev/null || true
mount -t virtiofs claudaddy-workspace /workspace 2>/dev/null || true

if [ -f /run/claudaddy-config/env.sh ]; then
  # shellcheck disable=SC1091
  source /run/claudaddy-config/env.sh
fi

# 2. Apply per-profile hardware / OS identity (machine-id, hostname, timezone, safe locale)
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

# 3. Non-destructively merge ClauDaddy managed MCP servers into /root/.claude.json
#    (preserves oauthAccount, hasCompletedOnboarding, projects, and user custom MCPs!)
if [ -f /run/claudaddy-config/mcp.json ]; then
  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const dst = "/root/.claude.json";
      const src = "/run/claudaddy-config/mcp.json";
      let cur = {};
      try { cur = JSON.parse(fs.readFileSync(dst, "utf8")); } catch {}
      if (!cur || typeof cur !== "object" || Array.isArray(cur)) cur = {};
      let incoming = {};
      try { incoming = JSON.parse(fs.readFileSync(src, "utf8")); } catch {}
      const managed = ["chrome-devtools", "playwright", "claudaddy-apple-bridge"];
      const nextMcp = { ...(cur.mcpServers && typeof cur.mcpServers === "object" ? cur.mcpServers : {}) };
      for (const k of managed) delete nextMcp[k];
      if (incoming.mcpServers && typeof incoming.mcpServers === "object") {
        Object.assign(nextMcp, incoming.mcpServers);
      }
      const merged = { ...cur, mcpServers: nextMcp };
      fs.writeFileSync(dst, JSON.stringify(merged, null, 2) + "\n", { mode: 0o600 });
    ' || true
  elif [ ! -f /root/.claude.json ]; then
    cp /run/claudaddy-config/mcp.json /root/.claude.json
  fi
fi

# 4. Lock 100% VM network to Rust ZeroLeakGateway (10.200.0.1)
ip link set lo up || true
ip link set eth0 up || true
ip addr flush dev eth0 || true
ip addr add 10.200.0.2/24 dev eth0 || true
ip route replace default via 10.200.0.1 dev eth0 || true
printf 'nameserver 10.200.0.1\n' > /etc/resolv.conf

# 5. Launch native arm64 Chromium with clean desktop fingerprint + anti-headless flags + CDP bridge
if command -v chromium >/dev/null 2>&1; then
  pkill -f "remote-debugging-port=9222" 2>/dev/null || true
  pkill -f "claudaddy-cdp-bridge.js" 2>/dev/null || true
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
BOOTEOF
chmod +x /usr/local/sbin/claudaddy-guest-boot.sh

cat > /etc/systemd/system/claudaddy-guest.service <<'SVCEOF'
[Unit]
Description=ClauDaddy Isolated Network, VirtioFS & Chromium CDP Service
After=network-pre.target local-fs.target
Before=serial-getty@hvc0.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/claudaddy-guest-boot.sh

[Install]
WantedBy=multi-user.target
SVCEOF
ln -sf /etc/systemd/system/claudaddy-guest.service /etc/systemd/system/multi-user.target.wants/claudaddy-guest.service

mkdir -p /etc/systemd/system/serial-getty@hvc0.service.d
cat > /etc/systemd/system/serial-getty@hvc0.service.d/autologin.conf <<'GETTYEOF'
[Service]
ExecStart=
ExecStart=-/sbin/agetty -o '-p -f -- \\u' --noclear --autologin root -L 115200 %I xterm-256color
GETTYEOF
ln -sf /lib/systemd/system/serial-getty@.service /etc/systemd/system/getty.target.wants/serial-getty@hvc0.service

cat > /root/.bashrc <<'RC'
[ -f /etc/profile.d/claudaddy.sh ] && source /etc/profile.d/claudaddy.sh
export TERM=xterm-256color
if [ -n "${CLAUDADDY_WORKDIR:-}" ] && [ -d "/workspace/${CLAUDADDY_WORKDIR}" ]; then
  cd "/workspace/${CLAUDADDY_WORKDIR}"
elif [ -d /workspace ] && [ "$(ls -A /workspace 2>/dev/null)" ]; then
  cd /workspace
fi
RC

echo ">>> [5/6] Baking virtio drivers + devtmpfs fallback into initramfs and GRUB..."
for mod in virtio_pci virtio_blk virtio_net virtio_console virtiofs ext4; do
  grep -qxF "$mod" /etc/initramfs-tools/modules || echo "$mod" >> /etc/initramfs-tools/modules
done
mkdir -p /etc/initramfs-tools/scripts/init-bottom
cat > /etc/initramfs-tools/scripts/init-bottom/claudaddy-dev <<'DEVEOF'
#!/bin/sh
PREREQ=""
prereqs() { echo "$PREREQ"; }
case "$1" in prereqs) prereqs; exit 0 ;; esac
if [ ! -e "${rootmnt}/dev/null" ]; then
  mount -t devtmpfs devtmpfs "${rootmnt}/dev" 2>/dev/null || true
fi
DEVEOF
chmod +x /etc/initramfs-tools/scripts/init-bottom/claudaddy-dev
if [ ! -f /mnt/export/SKIP_INITRD ]; then
  update-initramfs -u
  cp /boot/initrd.img-* /mnt/export/initrd.img
  cp /boot/vmlinuz-* /mnt/export/vmlinuz
else
  echo ">>> Skipping initramfs rebuild (CLAUDADDY_SKIP_INITRD=1 — preserving golden initrd.img)"
fi

if [ -f /etc/default/grub ]; then
  sed -i 's/^GRUB_CMDLINE_LINUX=.*/GRUB_CMDLINE_LINUX="console=hvc0 arm64.nosme arm64.nosve net.ifnames=0"/' /etc/default/grub || true
  update-grub || true
fi

echo ">>> [6/6] Hardening /etc/fstab (removing inline discard), disabling noisy cloud timers, & starting claudaddy-guest.service..."
if [ -f /etc/fstab ]; then
  sed -i -E 's/rw,discard,errors=remount-ro(,x-systemd\.growfs)?/rw,noatime,nodiratime,commit=30,errors=remount-ro/g' /etc/fstab
  sed -i -E 's/(vfat[[:space:]]+)defaults/\1ro,nofail/g' /etc/fstab
fi
systemctl disable --now fstrim.timer e2scrub_all.timer apt-daily.timer apt-daily-upgrade.timer man-db.timer 2>/dev/null || true
rm -f /etc/systemd/system/claudaddy-firstboot.service \
      /etc/systemd/system/multi-user.target.wants/claudaddy-firstboot.service
systemctl daemon-reload
systemctl restart claudaddy-guest.service
sleep 3
node -v
claude --version
chromium --version
ss -tlnp | grep 9222 || true
curl -s http://10.200.0.2:9222/json/version || true
echo ""
touch /mnt/export/PROVISION_DONE
echo "=== CLAUDADDY_PROVISION_COMPLETE ==="
"#;
    fs::write(out_share.join("provision.sh"), guest_script)?;

    let mut child = Command::new(&helper)
        .arg("--config")
        .arg(&cfg_path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    drop(guest_sock);

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let start = Instant::now();
    let mut verified_cdp = false;
    let mut triggered_script = false;
    let mut console_buf = String::new();
    let mut buf = [0u8; 4096];
    let done_marker = out_share.join("PROVISION_DONE");

    while start.elapsed() < Duration::from_secs(600) {
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(500), stdout.read(&mut buf)).await {
            if n == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&buf[..n]);
            print!("{text}");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            if !triggered_script {
                console_buf.push_str(&text);
                if console_buf.contains("root@") || console_buf.contains(":~#") || console_buf.contains("/workspace#") {
                    triggered_script = true;
                    println!("\n[Provisioner] Interactive root shell detected; launching /mnt/export/provision.sh...");
                    let cmd = b"\nmodprobe virtiofs 2>/dev/null || true; mkdir -p /workspace /mnt && (mountpoint -q /workspace || mount -t virtiofs claudaddy-workspace /workspace) && rm -rf /mnt/export && ln -sfn /workspace/export /mnt/export && bash /mnt/export/provision.sh\n";
                    let _ = stdin.write_all(cmd).await;
                    let _ = stdin.flush().await;
                }
            }
        }

        if !verified_cdp && done_marker.exists() {
            verified_cdp = true;
            println!("\n[Provisioner] Guest provisioning complete! Verifying Host -> Guest Chromium CDP at 127.0.0.1:{host_cdp_port}...");
            tokio::time::sleep(Duration::from_secs(2)).await;
            let cdp = probe_chromium_cdp(&format!("http://127.0.0.1:{host_cdp_port}")).await;
            println!("[Provisioner] LIVE HOST->GUEST CDP PROBE: {cdp:#?}");
            assert!(cdp.available, "Expected VM Chromium CDP to be reachable from macOS host!");

            // Clean ephemeral Chromium profile & wait for clean guest poweroff (clean ext4 unmount!)
            let _ = stdin
                .write_all(b"\npkill -f chromium || true; rm -rf /var/lib/claudaddy/chromium-profile/* /root/.claude.json; sync && poweroff\n")
                .await;
            let _ = stdin.flush().await;
            if tokio::time::timeout(Duration::from_secs(15), child.wait()).await.is_err() {
                if let Some(pid) = child.id() {
                    unsafe {
                        libc::kill(pid as libc::pid_t, libc::SIGTERM);
                    }
                }
            }
            break;
        }

        if child.try_wait()?.is_some() {
            break;
        }
    }

    let _ = tokio::time::timeout(Duration::from_secs(15), child.wait()).await;
    let _ = child.kill().await;
    gateway.shutdown().await;

    if !skip_initrd {
        // Copy freshly rebuilt initrd.img (with native virtio_console + virtiofs baked in!) into images/debian-arm64/
        let new_initrd = out_share.join("initrd.img");
        if new_initrd.exists() {
            fs::copy(&new_initrd, &initrd)?;
            println!("[Provisioner] Updated golden initrd.img ({} bytes)", fs::metadata(&initrd)?.len());
        }
        let new_vmlinuz = out_share.join("vmlinuz");
        if new_vmlinuz.exists() {
            fs::copy(&new_vmlinuz, &vmlinuz)?;
        }
    }

    assert!(verified_cdp, "Provisioning did not complete with live CDP verification");
    println!("[Provisioner] SUCCESS! Golden Debian 12 arm64 base image with Chromium + Node 22 + Official Claude Code is ready!");
    Ok(())
}
