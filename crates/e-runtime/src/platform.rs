//! Headless host discovery shared by frontends, the service and native adapters.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

pub mod paths;
pub mod process;

/// The same ordered directories are used for discovery and child PATH. An
/// empty or relative component would let the workspace supply a launcher.
pub fn search_path() -> OsString {
    let inherited = env::var_os("PATH").unwrap_or_default();
    let mut dirs = Vec::new();
    let mut add = |dir: PathBuf| {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    for dir in env::split_paths(&inherited) {
        add(dir);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        for dir in [
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
            #[cfg(target_os = "macos")]
            "/opt/homebrew/bin",
            "/usr/local/bin",
        ] {
            add(dir.into());
        }
        if let Some(home) = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| env::join_paths([home]).is_ok())
        {
            for bin in [
                ".local/bin",
                ".pi/agent/bin",
                ".cargo/bin",
                ".npm-global/bin",
                #[cfg(target_os = "macos")]
                "Library/pnpm",
                #[cfg(target_os = "linux")]
                ".local/share/pnpm",
                #[cfg(target_os = "linux")]
                ".bun/bin",
                ".volta/bin",
            ] {
                add(home.join(bin));
            }
        }
    }
    #[cfg(unix)]
    if dirs.is_empty() {
        return "/usr/bin:/bin".into();
    }
    env::join_paths(dirs).expect("PATH components are representable")
}

/// Check absolute launch targets without resolving away executable symlinks.
pub fn is_executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    return rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok();
    #[cfg(not(unix))]
    true
}

/// Resolve an absolute path or a single program name. Windows shell shims
/// and package-specific launchers are opt-ins owned by individual adapters.
pub fn find_executable(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return is_executable(path).then(|| path.to_owned());
    }
    if path.file_name()? != path.as_os_str() {
        return None;
    }
    #[cfg(windows)]
    let path = if path.extension().is_none() {
        path.with_extension("exe")
    } else {
        path.to_owned()
    };
    env::split_paths(&search_path())
        .map(|dir| dir.join(path.as_os_str()))
        .find(|candidate| is_executable(candidate))
}

#[cfg(not(windows))]
pub fn default_shell() -> OsString {
    env::var_os("SHELL")
        .filter(|shell| is_executable(Path::new(shell)))
        .unwrap_or_else(|| "/bin/sh".into())
}

#[cfg(windows)]
pub fn default_shell() -> OsString {
    find_executable("pwsh.exe")
        .or_else(|| find_executable("powershell.exe"))
        .map(PathBuf::into_os_string)
        .unwrap_or_else(|| "powershell.exe".into())
}

#[cfg(all(unix, test))]
#[test]
fn launcher_and_shebang_use_only_absolute_search_directories() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    if let Some(home) = env::var_os("EAGENT_TEST_LAUNCHER_HOME") {
        let launcher = find_executable("pal-launcher").unwrap();
        assert_eq!(launcher, Path::new(&home).join("tools/pal-launcher"));
        assert!(find_executable("./pal-launcher").is_none());
        assert_eq!(default_shell(), "/bin/sh");
        let output = crate::background_process::command(launcher)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"trusted");
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let tools = home.join("tools");
    let bin = home.join(".local/bin");
    let first = home.join("first");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir(&tools).unwrap();
    fs::create_dir(&first).unwrap();
    fs::write(first.join("pal-launcher"), "not executable").unwrap();
    for (path, body) in [
        (home.join("pal-launcher"), "#!/bin/sh\nexit 1"),
        (home.join("pal-interpreter"), "#!/bin/sh\nexit 2"),
        (
            tools.join("pal-launcher"),
            "#!/usr/bin/env pal-interpreter\n",
        ),
        (bin.join("pal-interpreter"), "#!/bin/sh\nprintf trusted"),
    ] {
        fs::write(&path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut dirs = vec![Path::new(""), Path::new("."), &first, &tools];
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        dirs.push(&bin);
    }
    let result = Command::new(env::current_exe().unwrap())
        .arg("launcher_and_shebang_use_only_absolute_search_directories")
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("SHELL", "./pal-launcher")
        .env("PATH", env::join_paths(dirs).unwrap())
        .env("EAGENT_TEST_LAUNCHER_HOME", home)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}
