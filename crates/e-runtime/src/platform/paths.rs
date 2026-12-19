use std::path::PathBuf;

/// IPC and storage require real directories owned by root or the current user.
/// Shared temporary ancestors must protect their entries with the sticky bit.
#[cfg(unix)]
pub fn trusted_ancestor(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.is_dir()
        && (meta.uid() == 0 || meta.uid() == rustix::process::geteuid().as_raw())
        && (meta.mode() & 0o022 == 0 || meta.mode() & 0o1000 != 0)
}

/// Expand only the two system aliases used by macOS temporary directories.
/// The caller still validates every component below the alias without following links.
pub fn storage_path(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    for (alias, target) in [("/tmp", "private/tmp"), ("/var", "private/var")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            let expected = std::path::Path::new("/").join(target);
            if std::fs::read_link(alias)
                .is_ok_and(|link| link == std::path::Path::new(target) || link == expected)
            {
                return expected.join(rest);
            }
        }
    }
    path
}
