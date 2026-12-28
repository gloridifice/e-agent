//! Identify the running Desktop, never another installation found on PATH.
use std::path::Path;

#[cfg(all(windows, target_arch = "x86_64"))]
mod registry;
#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) use registry::refresh_version;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Development,
    #[cfg(windows)]
    Portable,
    #[cfg(all(windows, target_arch = "x86_64"))]
    Setup,
    #[cfg(target_os = "macos")]
    Homebrew,
    #[cfg(target_os = "macos")]
    AppBundle,
    Unknown,
}

impl Source {
    pub(crate) fn detect() -> Self {
        std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(Path::parent)
            .map_or(Self::Unknown, Self::from_dir)
    }

    fn from_dir(dir: &Path) -> Self {
        if [".cargo-lock", ".cargo-artifact-lock"]
            .iter()
            .any(|name| dir.join(name).is_file())
        {
            return Self::Development;
        }
        #[cfg(windows)]
        if dir.join("portable.bundle").is_file() {
            return Self::Portable;
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        if registry::setup_key(dir, cfg!(feature = "preview")).is_some() {
            return Self::Setup;
        }
        #[cfg(target_os = "macos")]
        if let Some(app) = dir.parent().and_then(Path::parent)
            && dir.ends_with("Contents/MacOS")
            && app.extension().is_some_and(|ext| ext == "app")
        {
            let prefixes = std::env::var_os("HOMEBREW_PREFIX")
                .map(std::path::PathBuf::from)
                .into_iter()
                .chain(["/opt/homebrew".into(), "/usr/local".into()]);
            if prefixes
                .filter(|p| p.is_absolute())
                .any(|prefix| cask_owns(&prefix, app))
            {
                return Self::Homebrew;
            }
            return Self::AppBundle;
        }
        Self::Unknown
    }
}

#[cfg(target_os = "macos")]
fn cask_owns(prefix: &Path, app: &Path) -> bool {
    let link = prefix
        .join("Caskroom/e-agent")
        .join(env!("CARGO_PKG_VERSION"))
        .join("e Desktop.app");
    link.is_symlink()
        && link
            .canonicalize()
            .is_ok_and(|target| app.canonicalize().is_ok_and(|app| app == target))
}

#[cfg(all(test, windows))]
#[test]
fn portable_distribution_is_independent_of_private_storage() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    std::fs::write(dir.join("portable.flag"), "")?;
    assert_eq!(Source::from_dir(dir), Source::Unknown);
    std::fs::remove_file(dir.join("portable.flag"))?;
    std::fs::write(dir.join("portable.bundle"), "")?;
    assert_eq!(Source::from_dir(dir), Source::Portable);
    std::fs::write(dir.join(".cargo-artifact-lock"), "")?;
    assert_eq!(Source::from_dir(dir), Source::Development);
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn cask_must_link_to_the_running_copy() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let prefix = temp.path();
    let app = prefix.join("Applications/e Desktop.app");
    let other = prefix.join("Downloads/e Desktop.app");
    let cask = prefix
        .join("Caskroom/e-agent")
        .join(env!("CARGO_PKG_VERSION"));
    for directory in [&app, &other, &cask] {
        std::fs::create_dir_all(directory)?;
    }
    std::os::unix::fs::symlink(&app, cask.join("e Desktop.app"))?;
    assert!(cask_owns(prefix, &app));
    assert!(!cask_owns(prefix, &other));
    Ok(())
}
