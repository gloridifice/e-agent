//! Lexical keys for typed native paths. Never rewrite wire arguments or use these as filesystem identity.
use std::{borrow::Cow, path::Path};

pub fn key(raw: &str) -> Cow<'_, str> {
    if !cfg!(windows) {
        return raw.into();
    }
    let path = dunce::simplified(Path::new(raw)).to_str().unwrap_or(raw);
    if [r"\\?\", r"\\.\", "//?/", "//./"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
    {
        return path.into();
    }
    let drive = path.strip_prefix('/').unwrap_or(path);
    let absolute_drive = matches!(drive.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    let path = if absolute_drive { drive } else { path };
    let mut key: Cow<'_, str> = if path.contains('/') {
        path.replace('/', "\\").into()
    } else {
        path.into()
    };
    if absolute_drive && key.as_bytes()[0].is_ascii_lowercase() {
        key.to_mut()[..1].make_ascii_uppercase();
    }
    key
}

pub fn equivalent(left: &str, right: &str) -> bool {
    left == right || key(left) == key(right)
}

pub fn is_absolute(raw: &str) -> bool {
    Path::new(key(raw).as_ref()).is_absolute()
}

pub fn native(path: &Path) -> Cow<'_, Path> {
    match path.to_str().map(key) {
        Some(Cow::Borrowed(s)) => Cow::Borrowed(Path::new(s)),
        Some(Cow::Owned(s)) => Cow::Owned(s.into()),
        None => Cow::Borrowed(path),
    }
}

/// For native workspace reports that allow an existing filesystem alias. Performs blocking IO.
pub fn same_workspace(requested: &Path, reported: &Path) -> bool {
    let reported = native(reported);
    requested.is_absolute()
        && reported.is_absolute()
        && (requested == reported.as_ref()
            || requested
                .canonicalize()
                .ok()
                .zip(reported.canonicalize().ok())
                .is_some_and(|(a, b)| a == b))
}
