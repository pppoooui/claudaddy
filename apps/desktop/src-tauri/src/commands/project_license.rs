const MITNC_TEMPLATE: &str = include_str!("../../../../../LICENSE");
const MITNC_COPYRIGHT_LINE: &str = "Copyright (c) 2026 ClauDaddy Contributors";

fn render_mitnc(holder: &str, year: u16) -> Result<String, String> {
    let holder = holder.trim();
    if holder.is_empty()
        || holder.chars().count() > 150
        || holder.chars().any(char::is_control)
        || !(1900..=9999).contains(&year)
    {
        return Err("请填写有效的年份及单行版权人名称".into());
    }
    if !MITNC_TEMPLATE.contains(MITNC_COPYRIGHT_LINE) {
        return Err("内置 MITNC-1.0 许可模板异常，缺少版权声明占位行".into());
    }
    Ok(MITNC_TEMPLATE.replacen(
        MITNC_COPYRIGHT_LINE,
        &format!("Copyright (c) {year} {holder}"),
        1,
    ))
}

fn create_license_file(root: &Path, text: &str) -> Result<(), String> {
    for item in std::fs::read_dir(root).map_err(|err| err.to_string())? {
        let name = item.map_err(|err| err.to_string())?.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        let base = lower.split(['.', '-', '_']).next().unwrap_or_default();
        if matches!(
            base,
            "license" | "licence" | "licenses" | "licences" | "copying" | "unlicense"
        ) {
            return Err(format!(
                "已存在 {}，请先核对原有授权。未写入文件。",
                name.to_string_lossy()
            ));
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|err| err.to_string())?;
    file.write_all(text.as_bytes())
        .map_err(|err| err.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))
            .map_err(|err| err.to_string())?;
    }
    file.as_file().sync_all().map_err(|err| err.to_string())?;
    file.persist_noclobber(root.join("LICENSE"))
        .map_err(|err| format!("无法创建 LICENSE：{err}"))?;
    Ok(())
}

#[tauri::command]
fn preview_mitnc(holder: String, year: u16) -> Result<String, String> {
    render_mitnc(&holder, year)
}

#[tauri::command]
fn add_project_mitnc(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    host_dir: String,
    holder: String,
    year: u16,
    confirmed: bool,
) -> Result<(), String> {
    if !confirmed || window.label() != format!("workspace-{profile_id}") {
        return Err("请在对应工作区确认授权".into());
    }
    let profile = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    let root = writable_license_root(&profile, &host_dir, state.store.paths().data_dir())?;
    create_license_file(&root, &render_mitnc(&holder, year)?)
}

fn writable_license_root(
    profile: &ProfileConfig,
    host_dir: &str,
    data_dir: &Path,
) -> Result<PathBuf, String> {
    let canon = validate_project_dir_path(host_dir, data_dir)?;
    if profile.vm.read_only_dirs.contains(&canon) || !profile.vm.shared_dirs.contains(&canon) {
        return Err("请选择已授权读写的项目根目录".into());
    }
    Ok(PathBuf::from(canon))
}

#[cfg(test)]
mod project_license_tests {
    use super::*;

    #[test]
    fn readonly_aliases_cannot_create_license() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let dir = tmp.path().join("repo");
        std::fs::create_dir(&dir).unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(tmp.path(), &alias).unwrap();
        let canon = dir.canonicalize().unwrap().display().to_string();
        let mut profile = ProfileConfig::new("license", "license", 0).unwrap();
        profile.vm.shared_dirs.push(canon.clone());
        assert!(writable_license_root(&profile, &canon, &data).is_ok());
        assert!(writable_license_root(&profile, &format!("{canon}/../repo"), &data).is_err());
        profile.vm.read_only_dirs.push(canon.clone());
        for raw in [
            format!("{canon}/"),
            alias.join("repo").display().to_string(),
        ] {
            assert!(
                writable_license_root(&profile, &raw, &data)
                    .and_then(|root| create_license_file(&root, "test"))
                    .is_err()
            );
            assert!(!dir.join("LICENSE").exists());
        }
    }

    #[test]
    fn license_changes_only_the_notice_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        assert!(render_mitnc("A\nB", 2026).is_err());
        let text = render_mitnc("用户", 2026).unwrap();
        assert_eq!(
            text.replace("2026 用户", "2026 ClauDaddy Contributors"),
            MITNC_TEMPLATE
        );
        create_license_file(root.path(), &text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.path().join("LICENSE"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o644);
        }
        assert!(create_license_file(root.path(), "new").is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("LICENSE")).unwrap(),
            text
        );
    }

    #[test]
    fn refuses_existing_license_variants() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("Licence.md"), "original").unwrap();
        assert!(create_license_file(root.path(), MITNC_TEMPLATE).is_err());
        assert!(!root.path().join("LICENSE").exists());
    }
}
