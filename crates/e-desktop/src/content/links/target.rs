use std::path::{Component, Path, PathBuf};
use url::Url;

pub(super) enum Target {
    Web(Url),
    File(PathBuf, bool),
    Folder(PathBuf),
}

pub(super) fn resolve(raw: &str, cwd: &Path) -> Option<Target> {
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    if let Some((scheme, rest)) = raw.split_once("://")
        && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
    {
        if rest.is_empty() || rest.starts_with('/') || raw.contains(['\\', ' ']) {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        return url.has_host().then_some(Target::Web(url));
    }
    let path = if raw
        .get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:/"))
    {
        let url = Url::parse(raw).ok()?;
        if url.host().is_some() || url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        url.to_file_path().ok()?
    } else {
        let path = raw.split('#').next()?;
        if path.contains('?') {
            return None;
        }
        PathBuf::from(
            percent_encoding::percent_decode_str(path)
                .decode_utf8()
                .ok()?
                .as_ref(),
        )
    };
    let text = path.to_str()?;
    if text.is_empty()
        || text.chars().any(char::is_control)
        || text.starts_with("//")
        || text.starts_with(r"\\")
    {
        return None;
    }
    let relative = !path.is_absolute();
    if relative && path.has_root()
        || path.components().any(|component| match component {
            Component::Prefix(prefix) => {
                relative || !matches!(prefix.kind(), std::path::Prefix::Disk(_))
            }
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.contains(':') || cfg!(windows) && (name.ends_with(['.', ' ']) || device(&name))
            }
            _ => false,
        })
    {
        return None;
    }
    let path = if relative {
        let root = cwd.canonicalize().ok()?;
        let file = root.join(path).canonicalize().ok()?;
        if !file.starts_with(root) {
            return None;
        }
        file
    } else {
        path.canonicalize().ok()?
    };
    #[cfg(windows)]
    let path = {
        // Shell associations expect an ordinary drive path, not a verbatim or UNC name.
        let path = PathBuf::from(path.to_str()?.strip_prefix(r"\\?\")?);
        if !path.is_absolute()
            || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            return None;
        }
        path
    };
    let metadata = path.metadata().ok()?;
    if metadata.is_dir() {
        return Some(Target::Folder(path));
    }
    if !metadata.is_file() {
        return None;
    }
    // Never hand scripts, shortcuts or unknown file associations to the shell.
    const PASSIVE: &[&str] = &[
        "txt", "md", "markdown", "rst", "log", "csv", "tsv", "pdf", "json", "jsonl", "toml",
        "yaml", "yml", "xml", "html", "css", "rs", "c", "cpp", "h", "hpp", "go", "java", "ts",
        "tsx", "jsx", "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "mp4", "mp3", "wav",
    ];
    let safe = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| PASSIVE.contains(&ext.to_ascii_lowercase().as_str()));
    #[cfg(unix)]
    let safe =
        safe && std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o111 == 0;
    Some(Target::File(path, safe))
}

fn device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "AUX" | "NUL" | "PRN" | "CON" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(suffix, "¹" | "²" | "³")
                || (suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
        })
    })
}
