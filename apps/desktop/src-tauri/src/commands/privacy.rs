// Only the main settings window may change policy or erase local data.
fn require_settings_window(window: &tauri::Window) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("请在主窗口设置中操作".into())
    }
}

#[tauri::command]
async fn set_cli_privacy(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    privacy: claudaddy_core::profile::CliPrivacy,
) -> Result<ProfileView, String> {
    require_settings_window(&window)?;
    let _guard = state.lock_vm(&profile_id).await;
    let profile = state
        .store
        .update_profile(&profile_id, |p| {
            p.vm.cli_privacy = privacy;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile_id);
    let _ = app.emit("profile-updated", &profile_id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn restart_shared_vm(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<bool, String> {
    if window.label() != format!("workspace-{profile_id}") {
        require_settings_window(&window)?;
    }
    state.apply_vm_changes_immediately(&profile_id).await
}

#[tauri::command]
fn set_log_retention_days(
    window: tauri::Window,
    state: State<'_, AppState>,
    days: u16,
) -> Result<(), String> {
    require_settings_window(&window)?;
    state
        .store
        .set_log_retention_days(days)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_diagnostics_logs(
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    require_settings_window(&window)?;
    diagnostics::clean_logs(&state, false)
}

#[tauri::command]
fn clear_translation_cache(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<usize, String> {
    require_settings_window(&window)?;
    state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    ProfileCache::open(
        &profile_id,
        &state.store.paths().profile_cache_path(&profile_id),
    )
    .and_then(|db| db.clear_translations())
    .map_err(|e| e.to_string())
}

fn open_shared_root(
    state: &AppState,
    id: &str,
    dir: &str,
    write: bool,
) -> Result<std::os::fd::OwnedFd, String> {
    use rustix::fs::{Mode, OFlags, open};
    let profile = state.store.load_profile(id).map_err(|e| e.to_string())?;
    if !profile.vm.shared_dirs.iter().any(|root| root == dir)
        || (write && profile.vm.read_only_dirs.iter().any(|root| root == dir))
        || validate_project_dir_path(dir, state.store.paths().data_dir())? != dir
    {
        return Err("目录未授权或仅供读取".into());
    }
    open(
        dir,
        OFlags::CLOEXEC | OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|e| e.to_string())
}

fn scan_git_config(root: &std::os::fd::OwnedFd) -> std::io::Result<bool> {
    use rustix::fs::{Mode, OFlags, openat};
    let flags = OFlags::CLOEXEC | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let git = openat(root, ".git", flags | OFlags::DIRECTORY, Mode::empty())?;
    let file = std::fs::File::from(openat(&git, "config", flags, Mode::empty())?);
    if !file.metadata()?.is_file() || file.metadata()?.len() > 1024 * 1024 {
        return Err(std::io::Error::other("配置不是常规文件或超过 1 MiB"));
    }
    let mut body = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut body)?;
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = PATTERN.get_or_init(|| regex::Regex::new(
        r"(?im)^\s*email\s*=\s*\S|https?://[^/\s]+@|\b(?:password|(?:[\w-]+_)?token)\s*=|extraheader\s*=.*authorization"
    ).unwrap());
    Ok(pattern.is_match(&String::from_utf8_lossy(&body)))
}

#[tauri::command]
fn check_project_git(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<String, String> {
    require_settings_window(&window)?;
    let root = open_shared_root(&state, &profile_id, &dir_path, false)?;
    match scan_git_config(&root) {
        Ok(true) => Ok("发现可能的邮箱或内嵌凭据，请检查 .git/config".into()),
        Ok(false) => Ok("未发现常见凭据或邮箱配置".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("未找到 .git/config".into()),
        Err(_) => Err("无法安全检查此 Git 配置".into()),
    }
}

fn clear_staged_files(root: &std::os::fd::OwnedFd) -> std::io::Result<usize> {
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
    let dir = match openat(
        root,
        ".claudaddy-attachments",
        OFlags::CLOEXEC | OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    ) {
        Ok(dir) => dir,
        Err(rustix::io::Errno::NOENT) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let managed = regex::Regex::new(r"^[0-9]{13}-[0-9a-f]{8}-.+$").unwrap();
    use rustix::io::Errno;
    let mut names = Vec::new();
    for entry in Dir::read_from(&dir)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        let name = entry.file_name();
        if managed.is_match(&name.to_string_lossy()) {
            names.push(name.to_owned());
        }
    }
    let mut count = 0;
    for name in names {
        let stat = match statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile {
            match unlinkat(&dir, &name, AtFlags::empty()) {
                Ok(()) => count += 1,
                Err(Errno::NOENT) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(count)
}

#[tauri::command]
async fn clear_project_attachments(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<usize, String> {
    require_settings_window(&window)?;
    let _guard = state.lock_vm(&profile_id).await;
    let root = open_shared_root(&state, &profile_id, &dir_path, true)?;
    clear_staged_files(&root).map_err(|e| e.to_string())
}

#[test]
fn project_privacy_actions_ignore_links_and_unmanaged_files() {
    let project = tempfile::tempdir().unwrap();
    let root = std::os::fd::OwnedFd::from(std::fs::File::open(project.path()).unwrap());
    let git = project.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("config"), "url = https://test@example.com/project").unwrap();
    assert!(scan_git_config(&root).unwrap());
    let attachments = project.path().join(".claudaddy-attachments");
    std::fs::create_dir(&attachments).unwrap();
    std::fs::write(attachments.join("1234567890123-abcdef12-demo"), "test").unwrap();
    std::fs::write(attachments.join("manual"), "test").unwrap();
    std::os::unix::fs::symlink(&git, attachments.join("1234567890123-abcdef12-link")).unwrap();
    assert_eq!(clear_staged_files(&root).unwrap(), 1);
    assert!(attachments.join("manual").exists());
    assert!(git.join("config").exists());
}

#[test]
fn git_lossy_tokens_and_attachment_batches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::os::fd::OwnedFd::from(std::fs::File::open(tmp.path()).unwrap());
    let git = tmp.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    for key in ["oauth_token", "private_token", "api_token"] {
        let mut bytes = vec![0xff, b'\n'];
        bytes.extend(format!("{key} = secret").as_bytes());
        std::fs::write(git.join("config"), bytes).unwrap();
        assert!(scan_git_config(&root).unwrap());
    }
    let dir = tmp.path().join(".claudaddy-attachments");
    std::fs::create_dir(&dir).unwrap();
    for i in 0..300 {
        std::fs::write(dir.join(format!("1234567890123-abcdef12-{i}")), "").unwrap();
    }
    assert_eq!(clear_staged_files(&root).unwrap(), 300);
    assert_eq!(clear_staged_files(&root).unwrap(), 0);
}
