use super::*;
use crate::AppPaths;
use tempfile::TempDir;

#[test]
fn profile_crud_and_port_isolation() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    let p1 = store.create_profile("work", Some("Work US"), None).unwrap();
    assert_eq!(p1.proxy_port, DEFAULT_PROXY_START_PORT);
    assert!(store.paths().profile_vm_dir("work").exists());

    let p2 = store.create_profile("personal", None, None).unwrap();
    assert_eq!(p2.proxy_port, DEFAULT_PROXY_START_PORT + 1);

    // Duplicate ID fails
    assert!(matches!(
        store.create_profile("work", None, None),
        Err(CoreError::ProfileAlreadyExists(_))
    ));

    // Port conflict fails
    assert!(matches!(
        store.create_profile("third", None, Some(p1.proxy_port)),
        Err(CoreError::PortConflict(_, _))
    ));

    let global = store.load_global().unwrap();
    assert_eq!(global.active_profile_id.as_deref(), Some("work"));

    store.delete_profile("work").unwrap();
    let global = store.load_global().unwrap();
    assert_eq!(global.active_profile_id.as_deref(), Some("personal"));
}

#[test]
fn redact_secret_masks_middle() {
    assert_eq!(redact_secret("sk-ant-api03-1234567890abcd"), "sk-a****abcd");
    assert_eq!(redact_secret("short"), "****");
    assert_eq!(redact_secret("  "), "<empty>");
}

#[test]
fn profile_generates_unique_valid_device_fingerprints_and_region_presets() {
    let p1 = ProfileConfig::new("us-work", "US Work", 18081).unwrap();
    let p2 = ProfileConfig::new("jp-work", "JP Work", 18082).unwrap();

    assert!(validate_mac_address(&p1.fingerprint.mac_address));
    assert!(validate_mac_address(&p2.fingerprint.mac_address));
    assert_ne!(p1.fingerprint.mac_address, p2.fingerprint.mac_address);
    assert_ne!(p1.fingerprint.machine_id, p2.fingerprint.machine_id);
    assert_ne!(p1.fingerprint.hostname, p2.fingerprint.hostname);
    assert_eq!(p1.fingerprint.machine_id.len(), 32);
    assert!(!p1.fingerprint.user_agent.contains("HeadlessChrome"));

    let mut fp = p2.fingerprint.clone();
    fp.apply_region_preset(Some("JP"), Some("Asia/Tokyo"));
    assert_eq!(fp.timezone, "Asia/Tokyo");
    assert_eq!(fp.locale, "ja_JP.UTF-8");
    assert_eq!(fp.primary_bcp47_lang(), "ja-JP");
    assert_eq!(fp.suggested_upstream_lang(), "Japanese");
    assert!(!is_utc_plus_eight_timezone(&fp.timezone));

    fp.apply_region_preset(Some("SG"), Some("Asia/Singapore"));
    assert!(is_utc_plus_eight_timezone(&fp.timezone));
    assert_eq!(fp.locale, "en_SG.UTF-8");
}

#[test]
fn utc_plus_eight_timezone_table_is_sorted_case_insensitive_and_accurate() {
    assert!(UTC_PLUS_EIGHT_TIMEZONES.windows(2).all(|w| w[0] < w[1]));
    for tz in [
        "Asia/Makassar",
        "asia/makassar",
        "Asia/Brunei",
        "Asia/Kuching",
        "Asia/Irkutsk",
        "Asia/Ulaanbaatar",
        "Hongkong",
        "SINGAPORE",
        "ROC",
        "PRC",
        "Etc/GMT-8",
    ] {
        assert!(is_utc_plus_eight_timezone(tz), "expected UTC+8 for {tz}");
    }
    assert!(!is_utc_plus_eight_timezone("Asia/Urumqi"));
    assert!(!is_utc_plus_eight_timezone("America/New_York"));
}

#[test]
fn legacy_utc_plus_eight_configs_preserve_utc8_on_load() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    // Case 1: entire fingerprint object missing
    let p1_dir = store.paths().profile_dir("legacy1");
    std::fs::create_dir_all(&p1_dir).unwrap();
    std::fs::write(
        p1_dir.join("profile.json"),
        r#"{
            "id": "legacy1",
            "name": "Legacy 1",
            "proxy_port": 18081,
            "vm": { "utc_plus_eight": true },
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }"#,
    )
    .unwrap();

    // Case 2: fingerprint present but timezone field omitted
    let p2_dir = store.paths().profile_dir("legacy2");
    std::fs::create_dir_all(&p2_dir).unwrap();
    std::fs::write(
        p2_dir.join("profile.json"),
        r#"{
            "id": "legacy2",
            "name": "Legacy 2",
            "proxy_port": 18082,
            "vm": { "utc_plus_eight": true },
            "fingerprint": { "hostname": "dev-old-01" },
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }"#,
    )
    .unwrap();

    let loaded1 = store.load_profile("legacy1").unwrap();
    assert!(loaded1.vm.utc_plus_eight);
    assert!(is_utc_plus_eight_timezone(&loaded1.fingerprint.timezone));

    let loaded2 = store.load_profile("legacy2").unwrap();
    assert!(loaded2.vm.utc_plus_eight);
    assert!(is_utc_plus_eight_timezone(&loaded2.fingerprint.timezone));
}

#[test]
fn corrupted_profile_does_not_block_healthy_profiles_and_reserves_port() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    let good = store.create_profile("good", Some("Good"), Some(18081)).unwrap();

    let bad_dir = store.paths().profile_dir("broken");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(
        bad_dir.join("profile.json"),
        r#"{"id": "broken", "proxy_port": 18082, "truncated"#,
    )
    .unwrap();

    let report = store.list_profiles_report().unwrap();
    assert_eq!(report.profiles.len(), 1);
    assert_eq!(report.profiles[0].id, good.id);
    assert_eq!(report.corrupted.len(), 1);
    assert_eq!(report.corrupted[0].id, "broken");
    assert_eq!(report.corrupted[0].recovered_port, Some(18082));

    // Port 18082 from corrupted profile is reserved; next profile gets 18083
    assert!(matches!(
        store.create_profile("conflict", None, Some(18082)),
        Err(CoreError::PortConflict(18082, _))
    ));
    let next = store.create_profile("healthy2", None, None).unwrap();
    assert_eq!(next.proxy_port, 18083);
}

#[test]
fn concurrent_profile_creation_and_updates_do_not_collide() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    store.create_profile("shared", None, Some(18081)).unwrap();

    std::thread::scope(|s| {
        let handles: Vec<_> = (0..6)
            .map(|i| {
                let st = store.clone();
                s.spawn(move || st.create_profile(&format!("p{i}"), None, None).unwrap())
            })
            .collect();
        let ports: std::collections::HashSet<u16> = handles
            .into_iter()
            .map(|h| h.join().unwrap().proxy_port)
            .collect();
        assert_eq!(ports.len(), 6);
    });

    std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let st = store.clone();
                s.spawn(move || {
                    let mode = if i % 2 == 0 {
                        TranslationMode::ZhOnly
                    } else {
                        TranslationMode::Bilingual
                    };
                    st.update_translation_mode("shared", mode).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    });
}

#[test]
fn update_profile_preserves_concurrent_changes_and_refuses_deleted() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    store.create_profile("work", None, None).unwrap();

    store
        .update_profile("work", |p| {
            p.vm.shared_dirs.push("/tmp/a/repo".into());
            Ok(())
        })
        .unwrap();
    let updated = store
        .update_translation_mode("work", TranslationMode::Off)
        .unwrap();
    assert_eq!(updated.translation.mode, TranslationMode::Off);
    assert_eq!(updated.vm.shared_dirs, vec!["/tmp/a/repo"]);
    assert!(updated.translation.api_key.is_none());

    store.delete_profile("work").unwrap();
    assert!(matches!(
        store.update_translation_mode("work", TranslationMode::Bilingual),
        Err(CoreError::ProfileNotFound(_))
    ));
    assert!(!store.paths().profile_dir("work").exists());
}

#[test]
fn duplicate_project_basenames_get_stable_unique_guest_mounts() {
    let mut aliases = std::collections::BTreeMap::new();
    let dirs = vec!["/Users/a/work/repo".to_string(), "/Users/a/personal/repo".to_string()];
    let mounts = sync_project_mount_aliases(&dirs, &mut aliases);
    assert_eq!(mounts.len(), 2);
    assert_eq!(mounts[0].guest_name, "repo");
    assert_ne!(mounts[0].guest_name, mounts[1].guest_name);
    assert!(mounts[1].guest_name.starts_with("repo-"));

    // Removing the first dir keeps the second dir's stable alias intact
    let second_name = mounts[1].guest_name.clone();
    let remaining = vec!["/Users/a/personal/repo".to_string()];
    let after = sync_project_mount_aliases(&remaining, &mut aliases);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].guest_name, second_name);
}

#[test]
fn delete_profile_refuses_while_vm_lock_is_held_and_succeeds_after_release() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    store.create_profile("active-vm", None, None).unwrap();

    let lock_path = store.paths().profile_vm_lock_path("active-vm");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    lock_file.lock().unwrap();

    let err = store.delete_profile("active-vm").unwrap_err();
    assert!(
        matches!(err, CoreError::VmRunning(_)),
        "expected VmRunning error, got {err:?}"
    );
    assert!(store.paths().profile_dir("active-vm").exists());

    drop(lock_file);

    store.delete_profile("active-vm").unwrap();
    assert!(!store.paths().profile_dir("active-vm").exists());
}

#[test]
fn save_profile_refuses_to_resurrect_deleted_profile() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    let mut prof = store.create_profile("ephemeral", None, None).unwrap();
    store.delete_profile("ephemeral").unwrap();

    prof.name = "Resurrected".into();
    let err = store.save_profile(&mut prof).unwrap_err();
    assert!(matches!(err, CoreError::ProfileNotFound(_)));
    assert!(!store.paths().profile_dir("ephemeral").exists());
}

#[test]
fn load_profile_rejects_mismatched_or_traversal_id_in_json() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    let dir = store.paths().profile_dir("legit");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("profile.json"),
        r#"{
            "id": "../../evil",
            "name": "Bad",
            "proxy_port": 18085,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }"#,
    )
    .unwrap();

    assert!(matches!(
        store.load_profile("legit"),
        Err(CoreError::InvalidProfileId(_))
    ));
    let report = store.list_profiles_report().unwrap();
    assert!(report.profiles.is_empty());
    assert_eq!(report.corrupted.len(), 1);
}

#[test]
fn fingerprint_rejects_malicious_timezone_and_normalizes_machine_id() {
    assert!(validate_timezone("America/New_York"));
    assert!(validate_timezone("America/Argentina/Buenos_Aires"));
    assert!(!validate_timezone("America/New_York init=/bin/sh"));
    assert!(!validate_timezone("../../etc/shadow"));
    assert!(!validate_timezone("Asia/Tokyo\nexport X=1"));

    let mut fp = DeviceFingerprintConfig::default();
    fp.apply_region_preset(Some("JP"), Some("America/New_York init=/bin/sh"));
    assert_eq!(fp.timezone, "Asia/Tokyo");

    fp.apply_region_preset(None, Some("../../etc/shadow"));
    assert_eq!(fp.timezone, "America/New_York");

    fp.timezone = "America/New_York init=/bin/sh".into();
    fp.locale = "en_US.UTF-8; id".into();
    fp.hostname = "BAD HOST!".into();
    fp.machine_id = "ABCDEF0123456789ABCDEF0123456789".into();
    fp.ensure_populated("p1", false);
    assert_eq!(fp.timezone, "America/New_York");
    assert_eq!(fp.locale, "en_US.UTF-8");
    assert!(validate_hostname(&fp.hostname));
    assert_eq!(fp.machine_id, "abcdef0123456789abcdef0123456789");
    assert!(validate_machine_id(&fp.machine_id));

    // Random entropy on fresh migration produces distinct hardware IDs across two calls
    let mut fp_a = DeviceFingerprintConfig::empty_for_deserialize();
    let mut fp_b = DeviceFingerprintConfig::empty_for_deserialize();
    fp_a.ensure_populated("default", false);
    fp_b.ensure_populated("default", false);
    assert_ne!(fp_a.machine_id, fp_b.machine_id);
}

#[test]
fn privacy_defaults_and_read_only_grants_are_per_profile() {
    let dir = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(dir.path()));
    let old: VmProfileConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(old.cli_privacy.flags().iter().filter(|(_, on)| *on).count(), 5);
    assert!(!old.cli_privacy.disable_nonessential_traffic);
    store.create_profile("a", None, None).unwrap();
    store.create_profile("b", None, None).unwrap();
    store.update_profile("a", |p| {
        p.vm.cli_privacy.disable_nonessential_traffic = true;
        p.vm.shared_dirs.push("/tmp/demo".into());
        p.vm.read_only_dirs.push("/tmp/demo".into());
        Ok(())
    }).unwrap();
    let a = store.load_profile("a").unwrap();
    assert!(a.vm.cli_privacy.disable_nonessential_traffic);
    assert!(a.vm.resolved_project_mounts()[0].read_only);
    assert_eq!(store.load_profile("b").unwrap().vm.cli_privacy, old.cli_privacy);
    store.update_profile("a", |p| { p.vm.shared_dirs.clear(); Ok(()) }).unwrap();
    assert!(store.load_profile("a").unwrap().vm.read_only_dirs.is_empty());
}
