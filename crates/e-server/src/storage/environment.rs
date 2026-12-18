use std::path::PathBuf;

#[cfg(any(windows, target_os = "macos"))]
use super::Error;
use super::{root, Result};
#[cfg(windows)]
use std::fs;
#[cfg(any(windows, target_os = "macos"))]
use std::path::Path;

#[cfg(any(windows, target_os = "macos"))]
static DATA: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Pin the default roots before opening configuration, storage or IPC. Moving
/// the portable marker must not change the environment of a running process.
pub fn initialize_environment() -> super::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or(Error::Invalid("missing executable directory"))?;
        let data = select_root(dir)?;
        DATA.set(data)
            .map_err(|_| Error::Invalid("duplicate environment initialization"))?;
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
fn development_root(dir: &Path) -> Result<Option<PathBuf>> {
    if !root::check_if_exists(&dir.join(".cargo-lock"), false)?
        && !root::check_if_exists(&dir.join(".cargo-artifact-lock"), false)?
    {
        return Ok(None);
    }
    let base =
        directories::BaseDirs::new().ok_or(Error::Invalid("missing development data directory"))?;
    Ok(Some(e_runtime::platform::paths::storage_path(
        base.data_local_dir().join("e-agent-dev"),
    )))
}

#[cfg(target_os = "macos")]
fn select_root(dir: &Path) -> Result<Option<PathBuf>> {
    let Some(data) = development_root(dir)? else {
        return Ok(None);
    };
    if config_override().is_none() {
        root::prepare_directory(&data, true, true)?;
        root::private_directory(&data.join("config"), true)?;
    }
    Ok(Some(data))
}

#[cfg(windows)]
fn select_root(dir: &Path) -> Result<Option<PathBuf>> {
    let portable = root::check_if_exists(&dir.join("portable.flag"), false)?;
    let data = if portable {
        if !root::check_if_exists(&dir.join("portable.bundle"), false)? {
            return Err(Error::Invalid(
                "portable.flag requires the portable distribution",
            ));
        }
        dir.join("data")
    } else if let Some(data) = development_root(dir)? {
        data
    } else {
        return Ok(None);
    };
    for parent in data.ancestors().skip(1) {
        root::check(parent, true)?;
    }
    root::private_directory(&data, true)?;
    let config = data.join("config");
    if !portable && config_override().is_none() && !root::check_if_exists(&config, true)? {
        seed_development_config(&data, &config)?;
    }
    root::private_directory(&config, true)?;
    Ok(Some(data))
}

#[cfg(windows)]
fn seed_development_config(data: &Path, config: &Path) -> Result<()> {
    let Some(source) = user_config() else {
        return Ok(());
    };
    if !matches!(root::check(&source, true), Ok(())) {
        return Ok(());
    }
    let staging = data.join(format!("config-new-{}", std::process::id()));
    if root::check_if_exists(&staging, true)? {
        return Ok(());
    }
    root::private_directory(&staging, true)?;
    let copy = |file: &Path, dest: &Path| {
        if root::check(file, false).is_ok() {
            if let Err(error) = fs::copy(file, dest) {
                eprintln!("Cannot seed {}: {error}", dest.display());
            }
        }
    };
    for name in ["config.toml", "key_mapping.toml", "desktop-theme.toml"] {
        copy(&source.join(name), &staging.join(name));
    }
    let themes = source.join("themes");
    if root::check(&themes, true).is_ok() {
        let dest = staging.join("themes");
        root::private_directory(&dest, true)?;
        for file in fs::read_dir(themes)? {
            let file = file?;
            if file.path().extension().is_some_and(|ext| ext == "toml") {
                copy(&file.path(), &dest.join(file.file_name()));
            }
        }
    }
    // Another client may have initialized this environment concurrently.
    if let Err(error) = fs::rename(&staging, config) {
        if !root::check_if_exists(config, true)? {
            return Err(error.into());
        }
        fs::remove_dir_all(staging)?;
    }
    Ok(())
}

pub(super) fn state_root(override_path: Option<PathBuf>, create: bool) -> Result<PathBuf> {
    if override_path.is_none() {
        if let Some(data) = data_root() {
            #[cfg(target_os = "macos")]
            root::prepare_directory(&data, create, true)?;
            return root::resolve(Some(data.join("state")), create);
        }
    }
    root::resolve(override_path, create)
}

fn data_root() -> Option<PathBuf> {
    #[cfg(any(windows, target_os = "macos"))]
    return DATA.get().cloned().flatten();
    #[cfg(not(any(windows, target_os = "macos")))]
    None
}

fn config_override() -> Option<PathBuf> {
    std::env::var_os("EAGENT_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn user_config() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| {
        if cfg!(target_os = "macos") {
            dirs.home_dir().join(".config/e")
        } else {
            dirs.config_dir().join("e")
        }
    })
}

pub fn config_root() -> Option<PathBuf> {
    config_override()
        .or_else(|| data_root().map(|dir| dir.join("config")))
        .or_else(user_config)
}
