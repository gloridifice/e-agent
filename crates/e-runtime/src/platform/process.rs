/// Detach from any controlling terminal and lead a private process group.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn new_session(command: &mut tokio::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe; the hook does not allocate or access shared state.
    unsafe {
        command
            .as_std_mut()
            .pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
    }
}

/// None while running; otherwise report success without releasing the group ID.
#[cfg(unix)]
pub fn child_exit_success(pid: u32) -> std::io::Result<Option<bool>> {
    use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};
    let child = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| std::io::Error::other("invalid child pid"))?;
    let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(
        rustix::io::retry_on_intr(|| waitid(WaitId::Pid(child), flags))?
            .map(|status| status.exit_status() == Some(0)),
    )
}

/// After reaping, distinguish Darwin's zombie-only EPERM from a failed signal.
#[cfg(unix)]
pub fn confirm_group_stop(_pgid: i32, stop: std::io::Result<()>) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if stop
        .as_ref()
        .is_err_and(|e| e.raw_os_error() == Some(rustix::io::Errno::PERM.raw_os_error()))
        && !process_group_exists(_pgid)?
    {
        return Ok(());
    }
    stop
}

#[cfg(unix)]
pub fn process_group_exists(pgid: i32) -> std::io::Result<bool> {
    use rustix::process::{test_kill_process_group, Pid};
    if pgid <= 1 {
        return Err(std::io::Error::other("invalid child process group"));
    }
    match test_kill_process_group(Pid::from_raw(pgid).expect("positive group id")) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Stop an owned Unix job. The caller must establish group ownership before
/// signalling and must not retain an identifier after the job is reaped.
#[cfg(unix)]
pub fn kill_process_group(pgid: i32) -> std::io::Result<()> {
    use rustix::process::{getpgrp, kill_process_group, Pid, Signal};
    if pgid <= 1 || pgid == getpgrp().as_raw_pid() {
        return Err(std::io::Error::other("invalid child process group"));
    }
    let group = Pid::from_raw(pgid).expect("positive group id");
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
