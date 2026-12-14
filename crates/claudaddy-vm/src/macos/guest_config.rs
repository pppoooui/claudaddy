use std::fs;
use std::path::Path;

use claudaddy_core::{DeviceFingerprintConfig, ProfileConfig};
use serde::Serialize;

use crate::backend::{VmError, VmResult};
use crate::chromium::build_guest_mcp_config;

#[derive(Debug, Serialize)]
pub(crate) struct HelperSharedDir {
    pub host_path: String,
    pub guest_name: String,
    pub read_only: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct HelperLaunchConfig {
    pub profile_id: String,
    pub boot_mode: String,
    pub kernel_path: Option<String>,
    pub initrd_path: Option<String>,
    pub efi_vars_path: String,
    pub machine_id_path: String,
    pub disk_path: String,
    pub cmdline: Option<String>,
    pub cpus: u32,
    pub memory_mb: u64,
    pub net_socket_fd: Option<i32>,
    pub mac_address: Option<String>,
    pub shared_dirs: Vec<HelperSharedDir>,
    pub guest_config_dir: String,
    pub shared_claude_dir: String,
    pub status_file_path: String,
    pub apple_bridge_socket_path: Option<String>,
}

pub(crate) fn generate_agent_token() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 24];
    if let Ok(mut f) = fs::File::open("/dev/urandom")
        && f.read_exact(&mut bytes).is_ok()
    {
        return hex::encode(bytes);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    format!("{:032x}{:016x}", nanos, std::process::id())
}

const AGENT_DAEMON_JS: &str =
    include_str!("../../../../platform/guest-image/claudaddy-agent-daemon.js");
const AGENT_SHARED_CLAUDE_JS: &str =
    include_str!("../../../../platform/guest-image/agent/shared-claude.js");
const AGENT_STATUS_JS: &str = include_str!("../../../../platform/guest-image/agent/status.js");
const AGENT_SESSIONS_JS: &str = include_str!("../../../../platform/guest-image/agent/sessions.js");
const AGENT_AUTH_INSTALL_JS: &str =
    include_str!("../../../../platform/guest-image/agent/auth-install.js");
const VSOCK_MCP_PROXY_PY: &str =
    include_str!("../../../../platform/guest-image/claudaddy-vsock-mcp-proxy");

pub(crate) fn write_guest_config_bundle(
    guest_cfg_dir: &Path,
    profile: &ProfileConfig,
    fp: &DeviceFingerprintConfig,
    agent_token: &str,
    first_workdir: &str,
) -> VmResult<()> {
    let tz = fp.timezone.as_str();
    let lang = fp.locale.as_str();
    let primary_bcp47 = fp.primary_bcp47_lang();
    let chrome_accept_langs = fp.chrome_accept_lang_list();

    let env_sh = format!(
        concat!(
            "export PATH='/usr/local/bin:/usr/bin:/bin'\n",
            "export ANTHROPIC_BASE_URL={}\n",
            "export CLAUDADDY_CDP_URL='http://127.0.0.1:9222'\n",
            "export TZ={}\n",
            "export LANG={}\n",
            "export LC_ALL={}\n",
            "export CLAUDADDY_WORKDIR={}\n",
            "export CLAUDADDY_HOSTNAME={}\n",
            "export CLAUDADDY_MACHINE_ID={}\n",
            "export CLAUDADDY_ACCEPT_LANG={}\n",
            "export CLAUDADDY_CHROME_LANG={}\n",
            "export CLAUDADDY_USER_AGENT={}\n",
            "export CLAUDADDY_VIEWPORT_W={}\n",
            "export CLAUDADDY_VIEWPORT_H={}\n",
            "export CLAUDADDY_DPR={}\n",
        ),
        sh_quote(&format!("http://10.200.0.1:{}", profile.proxy_port)),
        sh_quote(tz),
        sh_quote(lang),
        sh_quote(lang),
        sh_quote(first_workdir),
        sh_quote(&fp.hostname),
        sh_quote(&fp.machine_id),
        sh_quote(&chrome_accept_langs),
        sh_quote(&primary_bcp47),
        sh_quote(&fp.user_agent),
        fp.viewport_width,
        fp.viewport_height,
        fp.device_scale_factor,
    );

    ensure_dir_0700(guest_cfg_dir)?;
    ensure_dir_0700(&guest_cfg_dir.join("agent"))?;
    write_private_file(&guest_cfg_dir.join("env.sh"), env_sh.as_bytes())?;
    write_private_file(
        &guest_cfg_dir.join("agent.token"),
        agent_token.trim().as_bytes(),
    )?;
    fs::write(
        guest_cfg_dir.join("claudaddy-agent-daemon.js"),
        AGENT_DAEMON_JS,
    )
    .map_err(|e| VmError::Runtime(e.to_string()))?;
    fs::write(
        guest_cfg_dir.join("agent/shared-claude.js"),
        AGENT_SHARED_CLAUDE_JS,
    )
    .map_err(|e| VmError::Runtime(e.to_string()))?;
    fs::write(guest_cfg_dir.join("agent/status.js"), AGENT_STATUS_JS)
        .map_err(|e| VmError::Runtime(e.to_string()))?;
    fs::write(guest_cfg_dir.join("agent/sessions.js"), AGENT_SESSIONS_JS)
        .map_err(|e| VmError::Runtime(e.to_string()))?;
    fs::write(
        guest_cfg_dir.join("agent/auth-install.js"),
        AGENT_AUTH_INSTALL_JS,
    )
    .map_err(|e| VmError::Runtime(e.to_string()))?;

    let proxy_dst = guest_cfg_dir.join("claudaddy-vsock-mcp-proxy");
    fs::write(&proxy_dst, VSOCK_MCP_PROXY_PY).map_err(|e| VmError::Runtime(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&proxy_dst, fs::Permissions::from_mode(0o755));
    }

    write_private_file(
        &guest_cfg_dir.join("fingerprint.json"),
        serde_json::to_string_pretty(fp)
            .unwrap_or_default()
            .as_bytes(),
    )?;

    let mcp_json = build_guest_mcp_config(
        "http://127.0.0.1:9222",
        profile.vm.apple_bridge_enabled,
    );
    write_private_file(
        &guest_cfg_dir.join("mcp.json"),
        serde_json::to_string_pretty(&mcp_json)
            .unwrap_or_default()
            .as_bytes(),
    )?;

    Ok(())
}

fn ensure_dir_0700(dir: &Path) -> VmResult<()> {
    fs::create_dir_all(dir).map_err(|e| VmError::Runtime(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| VmError::Runtime(e.to_string()))?;
    }
    Ok(())
}

fn write_private_file(path: &Path, contents: &[u8]) -> VmResult<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| VmError::Runtime(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| VmError::Runtime(e.to_string()))?;
    }
    file.write_all(contents)
        .map_err(|e| VmError::Runtime(e.to_string()))?;
    file.sync_all()
        .map_err(|e| VmError::Runtime(e.to_string()))?;
    Ok(())
}

pub(crate) fn sh_quote(val: &str) -> String {
    format!("'{}'", val.replace('\'', "'\\''"))
}
