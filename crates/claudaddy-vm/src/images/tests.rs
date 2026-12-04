use super::*;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[test]
fn verifies_sha256_and_local_status() {
    let tmp = TempDir::new().unwrap();
    let mgr = BaseImageManager::from_dir(tmp.path());
    assert!(!mgr.inspect_local_status().ready);

    fs::write(mgr.rootfs_path(), b"rootfs-test").unwrap();
    let efi_st = mgr.inspect_local_status();
    assert!(efi_st.ready);
    assert_eq!(efi_st.boot_mode, "efi");

    fs::write(mgr.kernel_path(), b"kernel-test").unwrap();
    fs::write(mgr.initrd_path(), b"initrd-test").unwrap();
    let linux_st = mgr.inspect_local_status();
    assert!(linux_st.ready);
    assert_eq!(linux_st.boot_mode, "linux");

    let expected = hex::encode(Sha256::digest(b"kernel-test"));
    assert!(verify_file_sha256(&mgr.kernel_path(), &expected).unwrap());
    assert!(!verify_file_sha256(&mgr.kernel_path(), "0000").unwrap());
}

#[tokio::test]
async fn rejects_empty_or_diskless_manifest_for_bundle_and_online() {
    let bundle = TempDir::new().unwrap();
    let dst = TempDir::new().unwrap();

    let empty_manifest = ImageManifest {
        version: "9.9.9-empty".into(),
        arch: "aarch64".into(),
        files: vec![],
    };
    fs::write(
        bundle.path().join("manifest.json"),
        serde_json::to_string_pretty(&empty_manifest).unwrap(),
    )
    .unwrap();

    let mgr = BaseImageManager::from_dir(dst.path());
    assert!(mgr.install_from_bundle(bundle.path(), |_| {}).await.is_err());
    let st = mgr.inspect_local_status();
    assert!(!st.ready);
    assert!(st.installed_version.is_none());
}

#[tokio::test]
async fn online_upgrade_preserves_previous_version_when_last_file_checksum_fails() {
    let dst = TempDir::new().unwrap();
    let mgr = BaseImageManager::from_dir(dst.path());

    // Pre-existing valid v1 installation
    fs::write(mgr.kernel_path(), b"v1-kernel").unwrap();
    fs::write(mgr.initrd_path(), b"v1-initrd").unwrap();
    fs::write(mgr.rootfs_path(), b"v1-rootfs").unwrap();
    fs::write(
        mgr.manifest_path(),
        r#"{"version":"v1","arch":"aarch64","files":[]}"#,
    )
    .unwrap();

    let v2_kernel = b"v2-kernel-new";
    let v2_initrd = b"v2-initrd-new";
    let v2_rootfs_bad = b"v2-rootfs-corrupted";

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let manifest_body = serde_json::to_string(&ImageManifest {
        version: "v2".into(),
        arch: "aarch64".into(),
        files: vec![
            ImageFileEntry {
                name: "vmlinuz".into(),
                url: format!("http://127.0.0.1:{port}/vmlinuz"),
                sha256: hex::encode(Sha256::digest(v2_kernel)),
                size_bytes: v2_kernel.len() as u64,
                compressed_name: None,
                compressed_size_bytes: 0,
            },
            ImageFileEntry {
                name: "initrd.img".into(),
                url: format!("http://127.0.0.1:{port}/initrd.img"),
                sha256: hex::encode(Sha256::digest(v2_initrd)),
                size_bytes: v2_initrd.len() as u64,
                compressed_name: None,
                compressed_size_bytes: 0,
            },
            ImageFileEntry {
                name: "debian-arm64-base.raw".into(),
                url: format!("http://127.0.0.1:{port}/rootfs"),
                // Deliberately mismatched checksum on the LAST file!
                sha256: "f".repeat(64),
                size_bytes: v2_rootfs_bad.len() as u64,
                compressed_name: None,
                compressed_size_bytes: 0,
            },
        ],
    })
    .unwrap();

    tokio::spawn(async move {
        for _ in 0..5 {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            let mut req = [0u8; 1024];
            let n = s.read(&mut req).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&req[..n]);
            let body: &[u8] = if head.contains("GET /manifest.json") {
                manifest_body.as_bytes()
            } else if head.contains("GET /vmlinuz") {
                v2_kernel
            } else if head.contains("GET /initrd.img") {
                v2_initrd
            } else {
                v2_rootfs_bad
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.write_all(body).await;
        }
    });

    let err = mgr
        .download_and_verify(Some(&format!("http://127.0.0.1:{port}/manifest.json")), |_| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("SHA-256 mismatch"));

    // Existing v1 kernel, initrd, rootfs, and manifest MUST remain completely untouched!
    assert_eq!(fs::read(mgr.kernel_path()).unwrap(), b"v1-kernel");
    assert_eq!(fs::read(mgr.initrd_path()).unwrap(), b"v1-initrd");
    assert_eq!(fs::read(mgr.rootfs_path()).unwrap(), b"v1-rootfs");
    assert_eq!(mgr.inspect_local_status().installed_version.as_deref(), Some("v1"));
}

#[tokio::test]
async fn extracts_sparse_zstd_bundle_and_verifies_sha256() {
    let bundle = TempDir::new().unwrap();
    let dst = TempDir::new().unwrap();

    let mut raw_disk = vec![0u8; 4 * 1024 * 1024];
    raw_disk[0..16].copy_from_slice(b"CLAUDADDY_HEADER");
    raw_disk[2 * 1024 * 1024 + 512..2 * 1024 * 1024 + 528].copy_from_slice(b"CLAUDADDY_MIDDLE");
    let raw_sha = hex::encode(Sha256::digest(&raw_disk));
    let zst_bytes = zstd::stream::encode_all(raw_disk.as_slice(), 3).unwrap();
    fs::write(bundle.path().join("debian-arm64-base.raw.zst"), &zst_bytes).unwrap();

    let kernel = b"fake-vmlinuz-arm64-bytes";
    let initrd = b"fake-initrd-arm64-bytes";
    fs::write(bundle.path().join("vmlinuz"), kernel).unwrap();
    fs::write(bundle.path().join("initrd.img"), initrd).unwrap();

    let manifest = ImageManifest {
        version: "1.1.2-debian12-arm64-aio".into(),
        arch: "aarch64".into(),
        files: vec![
            ImageFileEntry {
                name: "vmlinuz".into(),
                url: String::new(),
                sha256: hex::encode(Sha256::digest(kernel)),
                size_bytes: kernel.len() as u64,
                compressed_name: None,
                compressed_size_bytes: 0,
            },
            ImageFileEntry {
                name: "initrd.img".into(),
                url: String::new(),
                sha256: hex::encode(Sha256::digest(initrd)),
                size_bytes: initrd.len() as u64,
                compressed_name: None,
                compressed_size_bytes: 0,
            },
            ImageFileEntry {
                name: "debian-arm64-base.raw".into(),
                url: String::new(),
                sha256: raw_sha.clone(),
                size_bytes: raw_disk.len() as u64,
                compressed_name: Some("debian-arm64-base.raw.zst".into()),
                compressed_size_bytes: zst_bytes.len() as u64,
            },
        ],
    };
    fs::write(
        bundle.path().join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let mgr = BaseImageManager::from_dir(dst.path());
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let events_cb = Arc::clone(&events);
    let status = mgr
        .install_from_bundle(bundle.path(), move |p| {
            events_cb
                .lock()
                .unwrap()
                .push(format!("{}:{}", p.file_name, p.stage));
        })
        .await
        .unwrap();

    assert!(status.ready);
    assert_eq!(status.boot_mode, "linux");
    assert_eq!(
        status.installed_version.as_deref(),
        Some("1.1.2-debian12-arm64-aio")
    );
    assert_eq!(fs::read(mgr.rootfs_path()).unwrap(), raw_disk);
    assert!(verify_file_sha256(&mgr.rootfs_path(), &raw_sha).unwrap());
    assert!(!events.lock().unwrap().is_empty());

    let bad_dst = TempDir::new().unwrap();
    let mut bad_manifest = manifest;
    bad_manifest.files[2].sha256 = "0".repeat(64);
    fs::write(
        bundle.path().join("manifest.json"),
        serde_json::to_string_pretty(&bad_manifest).unwrap(),
    )
    .unwrap();
    let bad_mgr = BaseImageManager::from_dir(bad_dst.path());
    let err = bad_mgr
        .install_from_bundle(bundle.path(), |_| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("SHA-256 mismatch"));
    assert!(!bad_mgr.rootfs_path().exists());
}
