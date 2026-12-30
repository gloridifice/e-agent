#![allow(unsafe_code)]

use std::{
    env,
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
};

use tokio::process::{Child, Command};
use windows_sys::{
    core::w,
    Win32::System::{
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject},
        Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ},
        Threading::CREATE_NO_WINDOW,
    },
};

use crate::platform::{is_executable, ordered_path};

fn persisted_path() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for (root, key) in [
        (
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        ),
        (HKEY_CURRENT_USER, w!("Environment")),
    ] {
        let mut buf = vec![0u16; 32768];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: Both strings are terminated and size is the buffer capacity in bytes.
        // RegGetValueW expands REG_EXPAND_SZ before checking the returned type.
        let status = unsafe {
            RegGetValueW(
                root,
                key,
                w!("Path"),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == 0 {
            let len = buf.iter().position(|ch| *ch == 0).unwrap_or(buf.len());
            dirs.extend(env::split_paths(&OsString::from_wide(&buf[..len])));
        }
    }
    dirs
}

const PRINT_PATH: &str = r#"$b = [Text.Encoding]::UTF8.GetBytes("`0$env:Path`0"); [Console]::OpenStandardOutput().Write($b,0,$b.Length)"#;

pub(super) fn bootstrap() -> (Vec<PathBuf>, Option<Command>) {
    let persisted = persisted_path();
    let Some(root) = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return (persisted, None);
    };
    let path = ordered_path(persisted.iter().cloned());
    let program = env::split_paths(&path)
        .map(|dir| dir.join("pwsh.exe"))
        .find(|exe| is_executable(exe))
        .unwrap_or_else(|| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .current_dir(root)
        .env("PATH", path)
        .args(["-NoLogo", "-NonInteractive", "-Command", PRINT_PATH]);
    (persisted, Some(cmd))
}

#[cfg(test)]
#[tokio::test]
async fn powershell_output_is_not_part_of_the_recovered_path() {
    use std::time::Duration;
    use tokio::time::Instant;

    let system = PathBuf::from(env::var_os("SystemRoot").unwrap());
    let mut command = Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command.current_dir(system).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &format!(
            r#"[Console]::Write('C:\banner;'); $env:Path = 'C:\工具 1;C:\tools'; {PRINT_PATH}"#
        ),
    ]);
    let path = super::probe(command, Instant::now() + Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(path, r"C:\工具 1;C:\tools");
}

pub(super) fn job(child: &Child) -> Option<OwnedHandle> {
    let process = child.raw_handle()?;
    // SAFETY: The unnamed job is returned with a new handle; the process handle
    // is borrowed from the live child for this call only.
    unsafe {
        let handle = CreateJobObjectW(null(), null());
        if handle.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(handle);
        (AssignProcessToJobObject(handle, process) != 0).then_some(job)
    }
}

pub(super) fn stop(job: Option<OwnedHandle>) {
    if let Some(job) = job {
        // SAFETY: Only our profile probe and its descendants were assigned.
        unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
    }
}
