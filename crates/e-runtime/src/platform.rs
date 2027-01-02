//! Headless host discovery shared by frontends, the service and native adapters.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod node_package;
#[cfg(windows)]
pub use node_package::find_node_binary;

pub mod paths;
pub mod process;
mod shell_path;

pub use shell_path::{prepare_search_path, refresh_search_path};

/// The same ordered directories are used for discovery and child PATH.
pub fn search_path() -> OsString {
    shell_path::cached().unwrap_or_else(|| compose_path([]))
}

fn ordered_path(extra: impl IntoIterator<Item = PathBuf>) -> OsString {
    let inherited = env::var_os("PATH").unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    // Empty or relative entries would let the workspace supply a launcher.
    let dirs = env::split_paths(&inherited).chain(extra).filter(|dir| {
        if !dir.is_absolute() {
            return false;
        }
        #[cfg(windows)]
        let key = PathBuf::from(dir.as_os_str().to_ascii_lowercase());
        #[cfg(not(windows))]
        let key = dir.clone();
        seen.insert(key)
    });
    env::join_paths(dirs).expect("PATH components are representable")
}

fn compose_path(recovered: impl IntoIterator<Item = PathBuf>) -> OsString {
    let mut known = Vec::new();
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
            known.push(PathBuf::from(dir));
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
                known.push(home.join(bin));
            }
        }
    }
    #[cfg(windows)]
    for (root, bin) in [
        ("APPDATA", "npm"),
        ("PNPM_HOME", "bin"),
        ("PNPM_HOME", ""),
        ("LOCALAPPDATA", "omp"),
        ("LOCALAPPDATA", "pnpm/bin"),
        ("LOCALAPPDATA", "pnpm"),
        ("LOCALAPPDATA", "Volta/bin"),
        ("USERPROFILE", "scoop/shims"),
        ("USERPROFILE", ".cargo/bin"),
        ("USERPROFILE", ".bun/bin"),
        ("ProgramFiles", "nodejs"),
    ] {
        if let Some(root) = env::var_os(root).filter(|root| env::join_paths([root]).is_ok()) {
            known.push(PathBuf::from(root).join(bin));
        }
    }
    let path = ordered_path(recovered.into_iter().chain(known));
    #[cfg(unix)]
    if path.is_empty() {
        return "/usr/bin:/bin".into();
    }
    path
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

#[cfg(all(windows, test))]
#[tokio::test]
async fn npm_launcher_survives_unavailable_profile() {
    use std::{fs, process::Command};

    const ROOT: &str = "EAGENT_TEST_NPM_HOME";
    if let Some(home) = env::var_os(ROOT) {
        let home = PathBuf::from(home);
        prepare_search_path().await;
        assert_eq!(
            find_executable("pal-cli"),
            Some(home.join("npm/pal-cli.exe"))
        );
        assert_eq!(
            find_executable("pal-tool"),
            Some(home.join("first/pal-tool.exe"))
        );
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::create_dir(home.join("npm")).unwrap();
    fs::create_dir(home.join("first")).unwrap();
    for file in [
        "npm/pal-cli.exe",
        "npm/pal-tool.exe",
        "first/pal-tool.exe",
        "pal-cli.exe",
    ] {
        fs::write(home.join(file), []).unwrap();
    }
    let result = Command::new(env::current_exe().unwrap())
        .arg("npm_launcher_survives_unavailable_profile")
        .current_dir(home)
        .env_clear()
        .env(ROOT, home)
        .env("APPDATA", home)
        .env(
            "PATH",
            env::join_paths([PathBuf::from("."), home.join("first")]).unwrap(),
        )
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[cfg(all(test, target_os = "linux"))]
mod bash_tests;

#[cfg(all(unix, test))]
#[tokio::test]
async fn launcher_and_shebang_use_only_absolute_search_directories() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    if let Some(home) = env::var_os("EAGENT_TEST_LAUNCHER_HOME") {
        let home = PathBuf::from(home);
        let inherited = env::var_os("PATH");
        tokio::join!(prepare_search_path(), prepare_search_path());
        assert_eq!(env::var_os("PATH"), inherited);
        assert!(find_executable("./pal-launcher").is_none());
        let launcher = find_executable("pal-launcher").unwrap();
        assert_eq!(launcher, home.join("tools/pal-launcher"));
        let (target, expected) = if env::var_os("SHELL").unwrap() == "./pal-launcher" {
            assert_eq!(default_shell(), "/bin/sh");
            (launcher, "trusted")
        } else {
            assert_eq!(fs::read(home.join("calls")).unwrap(), b"x");
            let cli = find_executable("pal-cli").unwrap();
            assert_eq!(cli, home.join("profile/pal-cli"));
            (cli, "profile")
        };
        let output = crate::background_process::command(target).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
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
    let profile = home.join("profile");
    fs::create_dir(&profile).unwrap();
    fs::write(first.join("pal-launcher"), "not executable").unwrap();
    for (path, body) in [
        (home.join("pal-launcher"), "#!/bin/sh\nexit 1"),
        (home.join("pal-interpreter"), "#!/bin/sh\nexit 2"),
        (
            tools.join("pal-launcher"),
            "#!/usr/bin/env pal-interpreter\n",
        ),
        (bin.join("pal-interpreter"), "#!/bin/sh\nprintf trusted"),
        (profile.join("pal-launcher"), "#!/bin/sh\nexit 3"),
        (profile.join("pal-cli"), "#!/usr/bin/env pal-interpreter\n"),
        (profile.join("pal-interpreter"), "#!/bin/sh\nprintf profile"),
        (
            home.join("login"),
            r#"#!/bin/sh
[ "$PWD" = / ] || exit 1
printf x >> "$HOME/calls"
printf banner
export PATH=".:$HOME/profile:$PATH"
exec /bin/sh -c "$2"
"#,
        ),
    ] {
        fs::write(&path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut dirs = vec![Path::new(""), Path::new("."), &first, &tools];
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        dirs.push(&bin);
    }
    for shell in [PathBuf::from("./pal-launcher"), home.join("login")] {
        let result = Command::new(env::current_exe().unwrap())
            .arg("launcher_and_shebang_use_only_absolute_search_directories")
            .current_dir(home)
            .env_clear()
            .env("HOME", home)
            .env("SHELL", shell)
            .env("PATH", env::join_paths(&dirs).unwrap())
            .env("EAGENT_TEST_LAUNCHER_HOME", home)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
}
