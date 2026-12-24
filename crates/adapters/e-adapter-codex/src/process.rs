use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
};

use tokio::process::Child;
#[cfg(windows)]
use tokio::process::Command;

#[cfg(not(windows))]
pub(crate) fn discover() -> Option<PathBuf> {
    e_runtime::platform::find_executable("codex")
}

#[cfg(windows)]
pub(crate) fn discover() -> Option<PathBuf> {
    for dir in std::env::split_paths(&e_runtime::platform::search_path()) {
        let candidate = dir.join("codex.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
        let arch = match std::env::consts::ARCH {
            "x86_64" => Some(("x64", "x86_64-pc-windows-msvc")),
            "aarch64" => Some(("arm64", "aarch64-pc-windows-msvc")),
            _ => None,
        };
        if let Some((npm_arch, target)) = arch {
            let candidate = dir.join(format!(
                "node_modules/@openai/codex/node_modules/@openai/codex-win32-{npm_arch}/vendor/{target}/bin/codex.exe"
            ));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) struct Process {
    #[cfg(windows)]
    tree: platform::Tree,
    pub child: Child,
}

impl Process {
    pub(crate) fn spawn(executable: &Path, cwd: &Path) -> io::Result<Self> {
        let mut cmd = e_runtime::background_process::async_command(executable);
        e_agent_adapter::process::detach_pane_context(&mut cmd);
        cmd.args(["app-server", "--listen", "stdio://"])
            .current_dir(cwd)
            .env_remove("EAGENT_APP_BRIDGE_URL")
            .env_remove("EAGENT_APP_BRIDGE_TOKEN")
            .env_remove("PIE_APP_BRIDGE_URL")
            .env_remove("PIE_APP_BRIDGE_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Never mix native diagnostics (which may contain secrets) with frontend events.
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        let child = cmd.process_group(0).spawn()?;
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        e_agent_adapter::acceptance::reserve_launch(cwd, false)?;
        #[cfg(windows)]
        let (child, tree) = platform::spawn(cmd)?;
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        e_agent_adapter::acceptance::spawned(cwd, executable.as_os_str(), child.id(), false);
        Ok(Self {
            #[cfg(windows)]
            tree,
            child,
        })
    }

    pub(crate) async fn shutdown(mut self) -> io::Result<()> {
        #[cfg(unix)]
        {
            let group = self
                .child
                .id()
                .ok_or_else(|| io::Error::other("missing child pid"))?;
            let stopped = e_runtime::platform::process::kill_process_group(group as i32);
            if stopped.is_err() {
                let _ = self.child.start_kill();
            }
            self.child.wait().await?;
            e_runtime::platform::process::confirm_group_stop(group as i32, stopped)
        }
        #[cfg(windows)]
        {
            self.tree.stop()?;
            self.child.wait().await?;
            self.tree.wait_empty().await
        }
    }
}

#[cfg(unix)]
impl Drop for Process {
    fn drop(&mut self) {
        // Child::id is cleared on reap. Never cache the group past that point.
        if let Some(group) = self.child.id() {
            let _ = e_runtime::platform::process::kill_process_group(group as i32);
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
                SetInformationJobObject, TerminateJobObject,
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Threading::{
                OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
            },
        },
    };

    pub(crate) struct Tree(OwnedHandle);

    impl Tree {
        pub(crate) fn stop(&mut self) -> io::Result<()> {
            if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub(crate) async fn wait_empty(&self) -> io::Result<()> {
            loop {
                let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                let ok = unsafe {
                    QueryInformationJobObject(
                        self.0.as_raw_handle(),
                        JobObjectBasicAccountingInformation,
                        (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                        size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if info.ActiveProcesses == 0 {
                    return Ok(());
                }
                // Termination is asynchronous; the caller owns the cleanup deadline.
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    }

    pub(crate) fn spawn(mut cmd: Command) -> io::Result<(Child, Tree)> {
        // Assign the process before its initial thread runs; no launcher can escape
        // containment by forking between spawn and assignment.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let child = cmd
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        let handle = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("missing process handle"))?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("missing child pid"))?;
        resume_initial_thread(pid)?;
        Ok((child, Tree(job)))
    }

    fn resume_initial_thread(pid: u32) -> io::Result<()> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut valid = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
        while valid != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            valid = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
        }
        Err(io::Error::other("suspended child thread not found"))
    }
}
