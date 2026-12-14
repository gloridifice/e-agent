use std::path::PathBuf;

#[cfg(windows)]
static DATA: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Resolve the bundle once, before any config or service lookup. A running
/// process must not change its state root if the marker is subsequently moved.
pub fn initialize_portable() -> super::Result<()> {
    #[cfg(windows)]
    {
        use super::{root, Error};
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or(Error::Invalid("missing executable directory"))?;
        if !root::check_if_exists(&dir.join("portable.flag"), false)? {
            return Ok(());
        }
        if !root::check_if_exists(&dir.join("portable.bundle"), false)? {
            return Err(Error::Invalid(
                "portable.flag requires the portable distribution",
            ));
        }
        for parent in dir.ancestors() {
            root::check(parent, true)?;
        }
        let data = dir.join("data");
        root::private_directory(&data, true)?;
        root::private_directory(&data.join("config"), true)?;
        DATA.set(data)
            .map_err(|_| Error::Invalid("duplicate portable initialization"))?;
    }
    Ok(())
}

pub(super) fn portable_root() -> Option<PathBuf> {
    #[cfg(windows)]
    return DATA.get().cloned();
    #[cfg(not(windows))]
    None
}

pub fn config_root() -> Option<PathBuf> {
    std::env::var_os("EAGENT_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| portable_root().map(|dir| dir.join("config")))
        .or_else(|| {
            directories::BaseDirs::new().map(|dirs| {
                if cfg!(target_os = "macos") {
                    dirs.home_dir().join(".config/e")
                } else {
                    dirs.config_dir().join("e")
                }
            })
        })
}
