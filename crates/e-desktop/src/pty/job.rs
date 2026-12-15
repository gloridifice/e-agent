use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{Diagnostics::ToolHelp::*, JobObjects::*},
};

pub(super) struct Job {
    _handle: OwnedHandle,
    shell: u32,
}

impl Job {
    pub fn attach(child: &dyn portable_pty::Child) -> anyhow::Result<Self> {
        let process = child
            .as_raw_handle()
            .ok_or_else(|| io::Error::other("Missing PTY child handle"))?;
        // The handle is private and non-inheritable. Closing it stops the entire terminal job.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let job = Self {
            _handle: unsafe { OwnedHandle::from_raw_handle(raw) },
            shell: child
                .process_id()
                .ok_or_else(|| io::Error::other("Missing PTY process ID"))?,
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if unsafe {
            SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )
        } == 0
            || unsafe { AssignProcessToJobObject(raw, process) } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(job)
    }

    pub fn busy(&self) -> bool {
        // Store-packaged PowerShell can launch children outside the shell's job.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return true;
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            return true;
        }
        loop {
            if entry.th32ParentProcessID == self.shell {
                return true;
            }
            if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
                return false;
            }
        }
    }
}
