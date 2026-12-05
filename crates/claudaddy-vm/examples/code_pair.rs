use claudaddy_core::{AppPaths, ProfileConfig};
use claudaddy_vm::{MacVzBackend, MountSpec, VmBackend};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = AppPaths::resolve();
    let b = MacVzBackend::new(
        paths.clone(),
        Some("platform/macos-vz-helper/.build/release/claudaddy-vz-helper".into()),
    );
    let dir = tempfile::tempdir()?;
    println!("{}", dir.path().display());
    let mut ids = vec![];
    for n in ["a", "b"] {
        let id = format!("pair-{}-{n}", std::process::id());
        if paths.profile_dir(&id).exists() {
            return Err("test profile already exists".into());
        }
        let mut p = ProfileConfig::new(id.clone(), n, 18199)?;
        p.vm.memory_mb = 2048;
        p.vm.chromium_cdp_port = 0;
        p.static_proxy.enabled = false;
        p.static_proxy.kill_switch = false;
        let d = dir.path().join(n);
        std::fs::create_dir(&d)?;
        std::fs::write(d.join("marker"), n)?;
        p.vm.shared_dirs = vec![d.display().to_string()];
        let mounts: Vec<_> =
            p.vm.sync_project_mounts()
                .into_iter()
                .map(|m| MountSpec {
                    host_path: m.host_path.into(),
                    guest_tag: m.guest_name,
                    guest_mount_point: m.guest_path,
                    read_only: false,
                })
                .collect();
        b.start(&p, &mounts).await?;
        std::fs::write(
            dir.path().join(format!("{n}.json")),
            serde_json::to_vec(&b.host_agent_endpoint(&id).await)?,
        )?;
        ids.push(id);
    }
    while !dir.path().join("stop").exists() {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    for id in ids {
        b.stop(&id).await?;
        std::fs::remove_dir_all(paths.profile_dir(&id))?;
    }
    Ok(())
}
