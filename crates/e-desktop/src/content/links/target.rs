use std::path::{Component, Path, PathBuf};
use url::Url;

pub(super) enum Target {
    Web(Url),
    File(PathBuf),
    Folder(PathBuf),
}

pub(super) fn resolve(raw: &str, local_root: Option<&Path>) -> Option<Target> {
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    let (scheme, rest) = raw.split_once("://").unwrap_or_default();
    if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
        if rest.is_empty() || rest.starts_with('/') || raw.contains(['\\', ' ']) {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        return url.has_host().then_some(Target::Web(url));
    }
    let cwd = local_root?;
    let path = local_path(raw)?;
    let page = scheme.eq_ignore_ascii_case("file") && is_html(&path);
    let target = resolve_local(path, cwd, LocalUse::Link)?;
    if page
        && let Target::File(file) = &target
        && is_html(file)
    {
        return Url::from_file_path(file).ok().map(Target::Web);
    }
    Some(target)
}

fn is_html(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

pub(super) fn local_path(raw: &str) -> Option<PathBuf> {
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
    Some(path)
}

pub(super) enum LocalUse {
    Link,
    ImagePreview,
}

pub(super) fn resolve_local(path: PathBuf, cwd: &Path, usage: LocalUse) -> Option<Target> {
    let path = if path.is_relative() {
        let root = cwd.canonicalize().ok()?;
        let file = root.join(path).canonicalize().ok()?;
        if matches!(usage, LocalUse::ImagePreview) && !file.starts_with(root) {
            return None;
        }
        file
    } else {
        path.canonicalize().ok()?
    };
    #[cfg(windows)]
    let path = {
        // Shell operations expect an ordinary drive path, not a verbatim or UNC name.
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
    metadata.is_file().then_some(Target::File(path))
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
