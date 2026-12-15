use std::{
    fs,
    io::Read,
    path::{Component, Path},
};

/// Read an ordinary local file for a frontend, never a URL, device or network path.
pub fn load(workspace: &Path, target: &str, max_bytes: usize) -> Option<Vec<u8>> {
    if target.is_empty()
        || target.len() > 4096
        || target.chars().any(char::is_control)
        || target.starts_with("//")
        || target.starts_with('\\')
    {
        return None;
    }
    let target = Path::new(target);
    let path = if target.is_absolute() {
        target.to_path_buf()
    } else {
        if target.has_root() || matches!(target.components().next(), Some(Component::Prefix(_))) {
            return None;
        }
        workspace.join(target)
    };
    if !local_absolute(&path)
        || !path.components().all(|part| match part {
            Component::Normal(name) => ordinary_name(name.to_str().unwrap_or_default()),
            _ => true,
        })
    {
        return None;
    }
    let path = fs::canonicalize(path).ok()?;
    if !local_absolute(&path) || !fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        fs::File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .ok()?,
        )
    };
    #[cfg(not(unix))]
    let file = {
        let mut options = fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        options.read(true).open(path).ok()?
    };
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > max_bytes as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= max_bytes).then_some(bytes)
}

fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        !path.as_os_str().to_string_lossy().starts_with("//")
    }
}

fn ordinary_name(name: &str) -> bool {
    if name.is_empty() || name.contains(':') {
        return false;
    }
    #[cfg(windows)]
    {
        if name.ends_with([' ', '.']) || name.contains(['<', '>', '"', '|', '?', '*']) {
            return false;
        }
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| number.chars().count() == 1 && "0123456789¹²³".contains(number))
        {
            return false;
        }
    }
    true
}
