use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Resolved stable mapping between an authorized host directory and its unique guest mount name
/// under `/workspace/<guest_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedProjectMount {
    pub host_path: String,
    pub guest_name: String,
    pub guest_path: String,
    #[serde(default)]
    pub read_only: bool,
}

/// Sanitize a host directory's basename into a safe single-segment mount name.
pub fn sanitize_mount_basename(host_path: &str) -> String {
    let raw = Path::new(host_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed.to_string()
    }
}

fn short_path_hash(host_path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"claudaddy-mount-v1:");
    hasher.update(host_path.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..3])
}

/// Resolve deterministic, collision-free guest mount names for all configured shared directories.
///
/// - Existing persisted aliases in `aliases` (`host_path -> guest_name`) are preserved whenever
///   valid and not colliding with an earlier entry.
/// - First occurrence of a basename uses the plain sanitized basename (backward compatible with
///   existing single-directory workspaces).
/// - Any subsequent directory sharing the same basename receives a stable deterministic suffix
///   `<base>-<6hex>` derived from its full host path (with numeric tie-breaker if ever needed).
pub fn resolve_project_mounts(
    shared_dirs: &[String],
    aliases: &BTreeMap<String, String>,
) -> Vec<ResolvedProjectMount> {
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(shared_dirs.len());

    // First pass: claim valid, non-colliding persisted aliases for dirs still in `shared_dirs`.
    let mut assigned: Vec<Option<String>> = vec![None; shared_dirs.len()];
    for (idx, host_path) in shared_dirs.iter().enumerate() {
        if let Some(saved) = aliases.get(host_path) {
            let clean = sanitize_mount_basename(saved);
            if clean == *saved && !used.contains(&clean) {
                used.insert(clean.clone());
                assigned[idx] = Some(clean);
            }
        }
    }

    // Second pass: allocate unique stable names for any remaining directories.
    for (idx, host_path) in shared_dirs.iter().enumerate() {
        let guest_name = if let Some(name) = assigned[idx].take() {
            name
        } else {
            let base = sanitize_mount_basename(host_path);
            if !used.contains(&base) {
                used.insert(base.clone());
                base
            } else {
                let hash = short_path_hash(host_path);
                let mut candidate = format!("{base}-{hash}");
                let mut n = 2usize;
                while used.contains(&candidate) {
                    candidate = format!("{base}-{hash}-{n}");
                    n += 1;
                }
                used.insert(candidate.clone());
                candidate
            }
        };
        let guest_path = format!("/workspace/{guest_name}");
        out.push(ResolvedProjectMount {
            host_path: host_path.clone(),
            guest_name,
            guest_path,
            read_only: false,
        });
    }

    out
}

/// Ensure `aliases` records a stable unique guest name for every entry in `shared_dirs`,
/// and prune aliases for directories no longer present in `shared_dirs`.
pub fn sync_project_mount_aliases(
    shared_dirs: &[String],
    aliases: &mut BTreeMap<String, String>,
) -> Vec<ResolvedProjectMount> {
    let resolved = resolve_project_mounts(shared_dirs, aliases);
    aliases.clear();
    for m in &resolved {
        aliases.insert(m.host_path.clone(), m.guest_name.clone());
    }
    resolved
}
