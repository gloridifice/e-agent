use super::*;
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};

fn isolated_home(test: &str) -> Option<PathBuf> {
    const ROOT: &str = "EAGENT_TEST_BASH_HOME";
    let Some(home) = env::var_os(ROOT) else {
        if !is_executable(Path::new("/bin/bash")) {
            return None;
        }
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let result = Command::new(env::current_exe().unwrap())
            .arg(test)
            .env_clear()
            .env(ROOT, &home)
            .env("HOME", &home)
            .env("SHELL", "/bin/bash")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        return None;
    };
    let home = PathBuf::from(home);
    fs::create_dir(&home).unwrap();
    Some(home)
}

#[tokio::test]
async fn bash_recovers_rc_and_login_tools() {
    let Some(home) = isolated_home("bash_recovers_rc_and_login_tools") else {
        return;
    };
    for dir in ["rc", "login", "new"] {
        fs::create_dir(home.join(dir)).unwrap();
    }
    for (file, body) in [
        ("rc/agent-cli", "#!/usr/bin/env agent-node\n"),
        ("rc/agent-node", "#!/bin/sh\nprintf rc"),
        ("login/agent-node", "#!/bin/sh\nprintf login"),
        ("login/login-tool", "#!/bin/sh\nexit 0"),
        ("new/agent-cli", "#!/bin/sh\nexit 0"),
    ] {
        let path = home.join(file);
        fs::write(&path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let rc = home.join(".bashrc");
    let profile = home.join(".bash_profile");
    fs::write(&rc, r#"export PATH="$HOME/rc:$PATH""#).unwrap();
    fs::write(&profile, r#"export PATH="$HOME/login:$PATH""#).unwrap();
    prepare_search_path().await;
    let cli = find_executable("agent-cli").expect("launcher from .bashrc");
    let output = crate::background_process::command(cli).output().unwrap();
    assert_eq!(output.stdout, b"rc");
    let login_tool = home.join("login/login-tool");
    assert_eq!(find_executable("login-tool").as_ref(), Some(&login_tool));

    fs::write(&rc, r#"export PATH="$HOME/new:$PATH""#).unwrap();
    fs::write(&profile, "exit 1").unwrap();
    refresh_search_path(Duration::ZERO).await;
    assert_eq!(
        find_executable("agent-cli"),
        Some(home.join("new/agent-cli"))
    );
    assert_eq!(find_executable("login-tool"), Some(login_tool));
    assert_eq!(
        find_executable("agent-node"),
        Some(home.join("login/agent-node"))
    );
}

#[tokio::test]
async fn bash_retries_failed_scan_without_restarting() {
    let Some(home) = isolated_home("bash_retries_failed_scan_without_restarting") else {
        return;
    };
    let profile = home.join(".bash_profile");
    fs::write(&profile, "exit 1").unwrap();
    fs::write(home.join(".bashrc"), "exit 1").unwrap();
    prepare_search_path().await;
    fs::write(
        &profile,
        "echo scan >> \"$HOME/calls\"\nexport PATH=\"$HOME/bin:$PATH\"",
    )
    .unwrap();
    fs::write(home.join(".bashrc"), "").unwrap();
    prepare_search_path().await;
    let calls = home.join("calls");
    assert!(!calls.exists());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(16)).await;
    tokio::time::resume();
    tokio::join!(prepare_search_path(), prepare_search_path());
    assert!(env::split_paths(&search_path()).any(|dir| dir == home.join("bin")));
    refresh_search_path(Duration::from_secs(10)).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::time::resume();
    prepare_search_path().await;
    assert_eq!(fs::read_to_string(&calls).unwrap(), "scan\n");

    // Drop the model query while two other clients join its refresh.
    tokio::select! {
        biased;
        _ = refresh_search_path(Duration::from_secs(10)) => panic!("stale scan was reused"),
        _ = std::future::ready(()) => {}
    }
    tokio::join!(prepare_search_path(), prepare_search_path());
    assert_eq!(fs::read_to_string(calls).unwrap(), "scan\nscan\n");
}
