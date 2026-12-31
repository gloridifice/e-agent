use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// Find a direct executable or a scoped package's native Windows dependency.
/// Inspect pnpm shims as data only; never run them during discovery.
pub fn find_node_binary(name: &str, package: &str, entry: &str, binary: &str) -> Option<PathBuf> {
    let exe = format!("{name}.exe");
    let arch = match std::env::consts::ARCH {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        _ => None,
    };
    let dependency = arch.map(|arch| format!("{package}-win32-{arch}/{binary}"));
    for dir in std::env::split_paths(&super::search_path()) {
        let direct = dir.join(&exe);
        if direct.is_file() {
            return Some(direct);
        }
        let Some(dependency) = &dependency else {
            continue;
        };
        let nested = dir
            .join("node_modules")
            .join(package)
            .join("node_modules")
            .join(dependency);
        if nested.is_file() {
            return Some(nested);
        }
        if let Some(modules) = pnpm_modules(&dir, name, package, entry) {
            let candidate = modules.join(dependency);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_pnpm_global(relative: &str) -> bool {
    let valid =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    match relative.split('/').collect::<Vec<_>>().as_slice() {
        ["..", "global", version, id] => valid(version) && valid(id),
        ["global", version] => valid(version),
        _ => false,
    }
}

fn pnpm_modules(dir: &Path, name: &str, package: &str, entry: &str) -> Option<PathBuf> {
    let shim = dir.join(format!("{name}.cmd"));
    if !shim.is_file() {
        return None;
    }
    let mut text = String::new();
    let file = File::open(shim).ok()?;
    file.take(16 * 1024).read_to_string(&mut text).ok()?;
    let suffix = format!("/node_modules/{package}/{entry}");
    for quoted in text.split('"').skip(1).step_by(2) {
        let path = quoted.replace('\\', "/");
        let Some(prefix) = path
            .strip_prefix("%~dp0")
            .and_then(|p| p.strip_suffix(&suffix))
        else {
            continue;
        };
        let relative = prefix.strip_prefix('/').unwrap_or(prefix);
        if !is_pnpm_global(relative) {
            continue;
        }
        let root = dir.join(relative).join("node_modules").join(package);
        if root.join(entry).is_file() {
            // Follow the package junction, not the shim's apparent node_modules.
            let resolved = root.canonicalize().ok()?;
            if resolved.ends_with(package) {
                return Some(resolved.parent()?.parent()?.to_owned());
            }
        }
    }
    None
}
