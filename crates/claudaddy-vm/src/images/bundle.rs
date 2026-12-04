use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use super::{
    ImageDownloadProgress, ImageManifest,
    validate_manifest_completeness, validate_safe_filename,
};
use crate::backend::{VmError, VmResult};

struct CountingReader<R> {
    inner: R,
    bytes_read: Arc<AtomicU64>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn is_all_zero(buf: &[u8]) -> bool {
    let (chunks, rem) = buf.as_chunks::<8>();
    chunks.iter().all(|c| *c == [0u8; 8]) && rem.iter().all(|&b| b == 0)
}

pub(crate) fn install_from_bundle_blocking<F>(
    image_dir: &Path,
    bundle_dir: &Path,
    on_progress: &F,
) -> VmResult<()>
where
    F: Fn(ImageDownloadProgress),
{
    let manifest_raw = fs::read_to_string(bundle_dir.join("manifest.json")).map_err(|e| {
        VmError::Runtime(format!(
            "failed to read bundled manifest at {}: {e}",
            bundle_dir.display()
        ))
    })?;
    let manifest: ImageManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| VmError::Runtime(format!("invalid bundled manifest.json: {e}")))?;

    validate_manifest_completeness(&manifest, false)?;

    fs::create_dir_all(image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
    let staging =
        tempfile::tempdir_in(image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;

    let mut buf = vec![0u8; 1024 * 1024];

    for entry in &manifest.files {
        validate_safe_filename(&entry.name)?;
        let staged_dst = staging.path().join(&entry.name);

        let compressed_src = entry.compressed_name.as_deref().and_then(|cname| {
            if validate_safe_filename(cname).is_err() {
                return None;
            }
            let p = bundle_dir.join(cname);
            p.is_file().then_some(p)
        });

        let mut hasher = Sha256::new();
        let mut out = File::create(&staged_dst).map_err(|e| VmError::Runtime(e.to_string()))?;

        if let Some(zst_path) = compressed_src {
            let total_compressed = fs::metadata(&zst_path)
                .map(|m| m.len())
                .unwrap_or(entry.compressed_size_bytes);
            let src_file = File::open(&zst_path).map_err(|e| VmError::Runtime(e.to_string()))?;
            let bytes_read = Arc::new(AtomicU64::new(0));
            let reader = CountingReader {
                inner: src_file,
                bytes_read: Arc::clone(&bytes_read),
            };
            let mut decoder = zstd::stream::read::Decoder::new(reader)
                .map_err(|e| VmError::Runtime(format!("zstd decoder init failed: {e}")))?;

            let mut total_uncompressed = 0u64;
            let mut trailing_hole = false;
            let mut last_reported = 0u64;

            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: 0,
                total_bytes: total_compressed,
                stage: "extracting_bundle".into(),
            });

            loop {
                let n = decoder
                    .read(&mut buf)
                    .map_err(|e| VmError::Runtime(format!("zstd decode error: {e}")))?;
                if n == 0 {
                    break;
                }
                let slice = &buf[..n];
                hasher.update(slice);
                if is_all_zero(slice) {
                    out.seek(SeekFrom::Current(n as i64))
                        .map_err(|e| VmError::Runtime(e.to_string()))?;
                    trailing_hole = true;
                } else {
                    out.write_all(slice)
                        .map_err(|e| VmError::Runtime(e.to_string()))?;
                    trailing_hole = false;
                }
                total_uncompressed += n as u64;

                let cur = bytes_read.load(Ordering::Relaxed);
                if cur.saturating_sub(last_reported) >= 4 * 1024 * 1024 {
                    last_reported = cur;
                    on_progress(ImageDownloadProgress {
                        file_name: entry.name.clone(),
                        downloaded_bytes: cur.min(total_compressed),
                        total_bytes: total_compressed,
                        stage: "extracting_bundle".into(),
                    });
                }
            }

            if trailing_hole {
                out.set_len(total_uncompressed)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
            }
            out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
            out.sync_all().map_err(|e| VmError::Runtime(e.to_string()))?;
            drop(out);

            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: total_compressed,
                total_bytes: total_compressed,
                stage: "verified".into(),
            });
        } else {
            let src_path = bundle_dir.join(&entry.name);
            let total_size = fs::metadata(&src_path)
                .map(|m| m.len())
                .unwrap_or(entry.size_bytes);
            let mut src = File::open(&src_path).map_err(|e| {
                VmError::Runtime(format!("missing bundled file {}: {e}", src_path.display()))
            })?;
            let mut copied = 0u64;
            let mut trailing_hole = false;
            let mut last_reported = 0u64;

            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: 0,
                total_bytes: total_size,
                stage: "extracting_bundle".into(),
            });

            loop {
                let n = src
                    .read(&mut buf)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                if n == 0 {
                    break;
                }
                let slice = &buf[..n];
                hasher.update(slice);
                if is_all_zero(slice) {
                    out.seek(SeekFrom::Current(n as i64))
                        .map_err(|e| VmError::Runtime(e.to_string()))?;
                    trailing_hole = true;
                } else {
                    out.write_all(slice)
                        .map_err(|e| VmError::Runtime(e.to_string()))?;
                    trailing_hole = false;
                }
                copied += n as u64;
                if copied.saturating_sub(last_reported) >= 4 * 1024 * 1024 {
                    last_reported = copied;
                    on_progress(ImageDownloadProgress {
                        file_name: entry.name.clone(),
                        downloaded_bytes: copied.min(total_size),
                        total_bytes: total_size,
                        stage: "extracting_bundle".into(),
                    });
                }
            }

            if trailing_hole {
                out.set_len(copied)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
            }
            out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
            out.sync_all().map_err(|e| VmError::Runtime(e.to_string()))?;
            drop(out);

            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: total_size,
                total_bytes: total_size,
                stage: "verified".into(),
            });
        }

        if !entry.sha256.trim().is_empty() {
            let actual_hex = hex::encode(hasher.finalize());
            if !actual_hex.eq_ignore_ascii_case(entry.sha256.trim()) {
                return Err(VmError::Runtime(format!(
                    "bundled SHA-256 mismatch for {}: expected {}, got {}",
                    entry.name, entry.sha256, actual_hex
                )));
            }
        }

    }

    let staged_manifest = staging.path().join("manifest.json");
    let manifest_json =
        serde_json::to_string_pretty(&manifest).map_err(|e| VmError::Runtime(e.to_string()))?;
    fs::write(&staged_manifest, manifest_json).map_err(|e| VmError::Runtime(e.to_string()))?;

    super::publish::activate(image_dir, staging)
}
