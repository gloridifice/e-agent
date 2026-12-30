#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{io, time::Duration};

use tokio::{
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    time::{timeout_at, Instant},
};

const CLOSE_LIMIT: Duration = Duration::from_secs(5);

#[cfg(test)]
#[cfg(windows)]
mod tests;

pub enum ProcessError {
    Spawn(io::Error),
    Own(io::Error),
}

pub struct OwnedProcess {
    child: Child,
    tree: ProcessTree,
}

impl OwnedProcess {
    pub fn spawn(mut cmd: Command) -> Result<Self, ProcessError> {
        cmd.kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000 | 0x00000004); // CREATE_NO_WINDOW | CREATE_SUSPENDED
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        let audit = cmd.as_std().get_current_dir().map(|cwd| {
            let trusted = cmd.as_std().get_args().any(|arg| arg == "--trust");
            (
                cwd.to_owned(),
                cmd.as_std().get_program().to_owned(),
                trusted,
            )
        });
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        if let Some((cwd, _, trusted)) = &audit {
            crate::acceptance::reserve_launch(cwd, *trusted).map_err(ProcessError::Spawn)?;
        }
        let child = cmd.spawn().map_err(ProcessError::Spawn)?;
        let tree = ProcessTree::attach(&child).map_err(ProcessError::Own)?;
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        if let Some((cwd, program, trusted)) = audit {
            crate::acceptance::spawned(&cwd, &program, child.id(), trusted);
        }
        Ok(Self { child, tree })
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// Create before moving this process into the driver's cleanup guard.
    pub fn exit_signal(&self) -> ExitSignal {
        exit_signal(&self.child)
    }

    pub async fn wait_success(&mut self) -> io::Result<bool> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let pid = self
                .child
                .id()
                .ok_or_else(|| io::Error::other("missing child pid"))?;
            let mut exits = signal(SignalKind::child())?;
            // Leave the leader waitable until close has signalled its group.
            loop {
                if let Some(success) = e_runtime::platform::process::child_exit_success(pid)? {
                    return Ok(success);
                }
                exits.recv().await;
            }
        }
        #[cfg(windows)]
        self.child.wait().await.map(|status| status.success())
    }

    pub async fn close(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + CLOSE_LIMIT;
        #[cfg(windows)]
        let members = self.tree.members();
        #[cfg(unix)]
        let group = self.tree.0;
        let terminated = self.tree.terminate();
        let _ = self.child.start_kill();
        timeout_at(deadline, self.child.wait()).await??;
        #[cfg(unix)]
        if let Some(group) = group {
            return ProcessTree::wait_empty(group, deadline, terminated).await;
        }
        terminated?;
        #[cfg(windows)]
        self.tree.wait_empty(deadline, members?).await?;
        Ok(())
    }
}

pub type ExitSignal = std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<()>> + Send>>;

/// Read-only notification. The supervisor drops it before invoking cleanup;
/// only the process guard can signal a tree or reap its leader.
#[cfg(unix)]
pub fn exit_signal(child: &Child) -> ExitSignal {
    let pid = child.id();
    Box::pin(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let pid = pid.ok_or_else(|| io::Error::other("missing child pid"))?;
        let mut exits = signal(SignalKind::child())?;
        while e_runtime::platform::process::child_exit_success(pid)?.is_none() {
            exits
                .recv()
                .await
                .ok_or_else(|| io::Error::other("child signal closed"))?;
        }
        Ok(())
    })
}

#[cfg(windows)]
pub fn exit_signal(child: &Child) -> ExitSignal {
    use std::os::windows::io::BorrowedHandle;
    use std::sync::Arc;
    use tokio::sync::Notify;
    use windows_sys::Win32::{
        Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
        System::Threading::{
            RegisterWaitForSingleObject, UnregisterWaitEx, WaitForSingleObject, INFINITE,
            WT_EXECUTEONLYONCE,
        },
    };
    struct Registration {
        wait: usize,
        wake: Arc<Notify>,
        process: OwnedHandle,
    }
    impl Drop for Registration {
        fn drop(&mut self) {
            // Wait for an in-flight callback before freeing its context.
            if unsafe { UnregisterWaitEx(self.wait as _, INVALID_HANDLE_VALUE) } == 0 {
                std::mem::forget(self.wake.clone());
            }
        }
    }
    unsafe extern "system" fn notify(context: *mut std::ffi::c_void, _: bool) {
        // Registration pins the shared notification until the callback has returned.
        unsafe { &*context.cast::<Notify>() }.notify_one();
    }
    let process = child
        .raw_handle()
        .ok_or_else(|| io::Error::other("missing child handle"))
        .and_then(|raw| unsafe { BorrowedHandle::borrow_raw(raw) }.try_clone_to_owned());
    Box::pin(async move {
        let process = process?;
        if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        let registration = {
            let wake = Arc::new(Notify::new());
            let mut wait = std::ptr::null_mut();
            if unsafe {
                RegisterWaitForSingleObject(
                    &mut wait,
                    process.as_raw_handle(),
                    Some(notify),
                    Arc::as_ptr(&wake).cast(),
                    INFINITE,
                    WT_EXECUTEONLYONCE,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Registration {
                wait: wait as usize,
                wake,
                process,
            }
        };
        registration.wake.notified().await;
        if unsafe { WaitForSingleObject(registration.process.as_raw_handle(), 0) } != WAIT_OBJECT_0
        {
            return Err(io::Error::other("unverified process exit"));
        }
        Ok(())
    })
}

#[cfg(unix)]
struct ProcessTree(Option<i32>);

#[cfg(unix)]
impl ProcessTree {
    fn attach(child: &Child) -> io::Result<Self> {
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|id| *id > 0)
            .map(|id| Self(Some(id)))
            .ok_or_else(|| io::Error::other("invalid process group"))
    }

    fn terminate(&mut self) -> io::Result<()> {
        if let Some(group) = self.0.take() {
            e_runtime::platform::process::kill_process_group(group)?;
        }
        Ok(())
    }

    async fn wait_empty(
        group: i32,
        deadline: Instant,
        terminated: io::Result<()>,
    ) -> io::Result<()> {
        // Darwin returns EPERM for a group containing only zombies. After reaping
        // the leader, probe without signalling and require the whole group to vanish.
        if let Err(error) = terminated {
            if error.raw_os_error() != Some(libc::EPERM) {
                return Err(error);
            }
        }
        loop {
            match e_runtime::platform::process::process_group_exists(group) {
                Ok(false) => return Ok(()),
                Err(error) if error.raw_os_error() != Some(libc::EPERM) => return Err(error),
                _ => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Native process group did not empty",
                ));
            }
            tokio::time::sleep_until((now + Duration::from_millis(10)).min(deadline)).await;
        }
    }
}

#[cfg(windows)]
struct ProcessTree(Option<OwnedHandle>);

#[cfg(windows)]
#[derive(Default)]
struct JobMembers {
    total: u32,
    handles: Vec<OwnedHandle>,
}

#[cfg(windows)]
impl ProcessTree {
    fn attach(child: &Child) -> io::Result<Self> {
        use winapi::um::{jobapi2::*, winnt::*};

        // The job handle is owned by this guard and is not inheritable.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let owned = OwnedHandle::from_raw_handle(job.cast());
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if AssignProcessToJobObject(
                job,
                child
                    .raw_handle()
                    .ok_or_else(|| io::Error::other("missing process handle"))?
                    .cast(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            debug_assert_eq!(owned.as_raw_handle(), job.cast());
            resume_initial_thread(
                child
                    .id()
                    .ok_or_else(|| io::Error::other("missing process ID"))?,
            )?;
            Ok(Self(Some(owned)))
        }
    }

    fn terminate(&mut self) -> io::Result<()> {
        use winapi::um::jobapi2::TerminateJobObject;
        if let Some(job) = &self.0 {
            if unsafe { TerminateJobObject(job.as_raw_handle().cast(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn accounting(
        job: &OwnedHandle,
    ) -> io::Result<windows_sys::Win32::System::JobObjects::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>
    {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        if unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut accounting).cast(),
                size_of_val(&accounting) as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(accounting)
    }

    // Job accounting can reach zero before a terminating descendant signals exit.
    // Pin the actual processes before termination, not just their reusable PIDs.
    fn members(&self) -> io::Result<JobMembers> {
        use windows_sys::Win32::{
            Foundation::{ERROR_INVALID_PARAMETER, ERROR_MORE_DATA},
            System::{
                JobObjects::{
                    IsProcessInJob, JobObjectBasicProcessIdList, QueryInformationJobObject,
                    JOBOBJECT_BASIC_PROCESS_ID_LIST,
                },
                Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
            },
        };
        let Some(job) = &self.0 else {
            return Ok(JobMembers::default());
        };
        let total = Self::accounting(job)?.TotalProcesses;
        let job = job.as_raw_handle();
        const HEADER: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / size_of::<usize>();
        let mut buffer = vec![0usize; HEADER + 16];
        let ids = loop {
            // The variable-sized list has pointer alignment and a two-DWORD header.
            let list = buffer
                .as_mut_ptr()
                .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            let size = size_of_val(buffer.as_slice())
                .try_into()
                .map_err(io::Error::other)?;
            if unsafe {
                QueryInformationJobObject(
                    job,
                    JobObjectBasicProcessIdList,
                    list.cast(),
                    size,
                    std::ptr::null_mut(),
                )
            } != 0
            {
                let count = unsafe { (*list).NumberOfProcessIdsInList } as usize;
                break &buffer[HEADER..HEADER + count];
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32)
                || buffer.len() - HEADER >= total as usize
            {
                return Err(error);
            }
            buffer.resize(buffer.len() * 2, 0);
        };
        let mut handles = Vec::with_capacity(ids.len());
        for &id in ids {
            let handle = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    id as u32,
                )
            };
            if handle.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                    continue; // Exited between enumeration and OpenProcess.
                }
                return Err(error);
            }
            let process = unsafe { OwnedHandle::from_raw_handle(handle) };
            let mut member = 0;
            if unsafe { IsProcessInJob(handle, job, &mut member) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if member != 0 {
                handles.push(process);
            }
        }
        Ok(JobMembers { total, handles })
    }

    async fn wait_empty(&mut self, deadline: Instant, mut members: JobMembers) -> io::Result<()> {
        use windows_sys::Win32::{
            Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
        };

        let Some(job) = &self.0 else { return Ok(()) };
        loop {
            let accounting = Self::accounting(job)?;
            if accounting.TotalProcesses != members.total {
                return Err(io::Error::other(
                    "Native process joined the job during cleanup",
                ));
            }
            while let Some(process) = members.handles.last() {
                match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
                    WAIT_OBJECT_0 => {
                        members.handles.pop();
                    }
                    WAIT_TIMEOUT => break,
                    _ => return Err(io::Error::last_os_error()),
                }
            }
            if accounting.ActiveProcesses == 0 && members.handles.is_empty() {
                self.0 = None;
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Native process job did not empty",
                ));
            }
            tokio::time::sleep_until((now + Duration::from_millis(10)).min(deadline)).await;
        }
    }
}

#[cfg(windows)]
fn resume_initial_thread(pid: u32) -> io::Result<()> {
    use winapi::um::{
        handleapi::INVALID_HANDLE_VALUE,
        processthreadsapi::{OpenThread, ResumeThread},
        tlhelp32::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        winnt::THREAD_SUSPEND_RESUME,
    };

    // The process is still suspended, so the only thread belongs to the launcher itself.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot.cast());
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut valid = Thread32First(snapshot.as_raw_handle().cast(), &mut entry);
        while valid != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let thread = OwnedHandle::from_raw_handle(thread.cast());
                if ResumeThread(thread.as_raw_handle().cast()) == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            entry.dwSize = std::mem::size_of_val(&entry) as u32;
            valid = Thread32Next(snapshot.as_raw_handle().cast(), &mut entry);
        }
    }
    Err(io::Error::other("suspended process thread not found"))
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

pub fn detach_pane_context(command: &mut tokio::process::Command) {
    for key in [
        "HERDR_ENV",
        "HERDR_PANE_ID",
        "HERDR_TAB_ID",
        "HERDR_WORKSPACE_ID",
        "HERDR_SOCKET_PATH",
        "HERDR_BIN_PATH",
    ] {
        command.env_remove(key);
    }
}
