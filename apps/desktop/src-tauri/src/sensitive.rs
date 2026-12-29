use std::path::{Path, PathBuf};

pub fn blocked(canon: &Path) -> bool {
    blocked_for(canon, false)
}

pub fn blocked_for(canon: &Path, allow_home: bool) -> bool {
    // Reject filesystem root
    if canon.parent().is_none() {
        return true;
    }

    // Reject dangerous exact roots
    let blocked_exact = [
        Path::new("/"),
        Path::new("/private"),
        Path::new("/var"),
        Path::new("/private/var"),
        Path::new("/Volumes"),
    ];
    if blocked_exact.contains(&canon) {
        return true;
    }

    // Reject system directories and their descendants
    let blocked_prefixes = [
        Path::new("/dev"),
        Path::new("/cores"),
        Path::new("/System"),
        Path::new("/Library"),
        Path::new("/Applications"),
        Path::new("/usr"),
        Path::new("/bin"),
        Path::new("/sbin"),
        Path::new("/etc"),
        Path::new("/private/etc"),
        Path::new("/var/root"),
        Path::new("/private/var/root"),
        Path::new("/var/db"),
        Path::new("/private/var/db"),
        Path::new("/var/log"),
        Path::new("/private/var/log"),
        Path::new("/var/run"),
        Path::new("/private/var/run"),
        Path::new("/var/audit"),
        Path::new("/private/var/audit"),
        Path::new("/var/vm"),
        Path::new("/private/var/vm"),
    ];
    if blocked_prefixes
        .iter()
        .any(|p| canon == *p || canon.starts_with(p))
    {
        return true;
    }

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let home = home.canonicalize().unwrap_or(home);
        if home.starts_with(canon) && !(allow_home && home == canon) {
            return true;
        }
        for rel in [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            "Library",
            ".claude",
            ".claude.json",
            ".config",
            ".docker",
            ".npmrc",
            ".netrc",
            ".git-credentials",
        ] {
            let root = home.join(rel);
            if canon.starts_with(&root) || root.canonicalize().is_ok_and(|r| canon.starts_with(r)) {
                return true;
            }
        }
    }
    false
}

#[test]
fn rejects_private_paths() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert!(blocked(Path::new("/dev/null")));
    assert!(blocked(Path::new("/cores")));
    for name in [
        ".claude",
        ".config",
        ".docker",
        ".npmrc",
        ".netrc",
        ".git-credentials",
    ] {
        assert!(blocked(&home.join(name).join("secret")));
    }
}
