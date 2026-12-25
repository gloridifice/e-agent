#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::ExitStatus,
    ptr::{null, null_mut},
};

use sha2::{Digest, Sha256};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, LocalFree, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
        GetSecurityDescriptorOwner, GetTokenInformation, TokenUser, ACE_HEADER, ACL,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES,
        SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, FileIdInfo, GetDriveTypeW, GetFileInformationByHandle,
        GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS,
        READ_CONTROL, SECURITY_IDENTIFICATION,
    },
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{
            CreateProcessW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
            WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, PROCESS_INFORMATION,
            STARTUPINFOW,
        },
        WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    },
};

use super::{denied, Stream};

#[derive(Clone)]
pub(super) struct Address {
    pipe: String,
    user: String,
}

pub(super) fn address(path: &Path) -> io::Result<(PathBuf, Address)> {
    local_drive(path)?;
    let user = current_user()?;
    let expected = Descriptor::private(&user, true)?;
    let parent = path.parent().unwrap().canonicalize()?;
    local_drive(&parent)?;
    let path = parent.join(path.file_name().unwrap());
    let path_wide = wide(&path)?;
    let attrs = expected.attributes();
    // SAFETY: the null-terminated path and descriptor outlive the synchronous call.
    if unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) } == 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    let canonical = path.canonicalize()?;
    local_drive(&canonical)?;
    let state_path = canonical
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .map(PathBuf::from)
        .ok_or_else(|| denied(&canonical))?;
    if state_path.file_name().is_none() || state_path.canonicalize()? != canonical {
        return Err(denied(&canonical));
    }
    let directory = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&canonical)?;
    let attributes = file_info(&directory)?.dwFileAttributes;
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(denied(&canonical));
    }
    let actual = Descriptor::read(&directory, true)?;
    if actual.owner()? != user || !actual.protected()? || !expected.same_single_ace(&actual)? {
        return Err(denied(&canonical));
    }
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: the handle and writable identity buffer are valid for their declared types.
    if unsafe {
        GetFileInformationByHandleEx(
            directory.as_raw_handle(),
            FileIdInfo,
            (&mut identity as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut key = Sha256::new();
    key.update(identity.VolumeSerialNumber.to_le_bytes());
    key.update(identity.FileId.Identifier);
    key.update(user.as_bytes());
    let pipe = format!(r"\\.\pipe\e-session-{:x}", key.finalize());
    Ok((state_path, Address { pipe, user }))
}

fn local_drive(path: &Path) -> io::Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(denied(path));
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(denied(path));
    };
    let drive = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: drive is a null-terminated drive root.
    if !matches!(
        unsafe { GetDriveTypeW(drive.as_ptr()) },
        DRIVE_FIXED | DRIVE_RAMDISK | DRIVE_REMOVABLE
    ) {
        return Err(denied(path));
    }
    Ok(())
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut result: Vec<_> = path.as_os_str().encode_wide().collect();
    if result.contains(&0) {
        return Err(denied(path));
    }
    result.push(0);
    Ok(result)
}

impl Address {
    pub(super) fn open_lock(&self, path: &Path) -> io::Result<File> {
        let descriptor = Descriptor::private(&self.user, false)?;
        let attrs = descriptor.attributes();
        let name = wide(path)?;
        // SAFETY: the path and security attributes are valid for the synchronous call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &attrs,
                OPEN_ALWAYS,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful call returned an owned file handle.
        let file = unsafe { File::from_raw_handle(handle) };
        let info = file_info(&file)?;
        if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
            || info.nNumberOfLinks != 1
        {
            return Err(denied(path));
        }
        let actual = Descriptor::read(&file, true)?;
        if actual.owner()? != self.user
            || !actual.protected()?
            || !descriptor.same_single_ace(&actual)?
        {
            return Err(denied(path));
        }
        Ok(file)
    }

    pub(super) fn listen(&self) -> io::Result<Listener> {
        Ok(Listener {
            pending: self.instance(true)?,
            address: self.clone(),
        })
    }

    fn instance(&self, first: bool) -> io::Result<NamedPipeServer> {
        let descriptor = Descriptor::private(&self.user, false)?;
        let mut attrs = descriptor.attributes();
        // SAFETY: the descriptor and attributes are valid until CreateNamedPipeW returns.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    &self.pipe,
                    (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
                )
        }
    }

    pub(super) async fn connect(&self) -> io::Result<Stream> {
        let client = ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&self.pipe)
            .map_err(|error| {
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
                    io::Error::new(io::ErrorKind::WouldBlock, error)
                } else {
                    error
                }
            })?;
        if !self.owns(&client)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "session pipe is not owned by the current user",
            ));
        }
        Ok(Box::new(client))
    }

    fn owns(&self, handle: &impl AsRawHandle) -> io::Result<bool> {
        Ok(Descriptor::read(handle, false)?.owner()? == self.user)
    }
}

pub(super) struct Listener {
    pending: NamedPipeServer,
    address: Address,
}

impl Listener {
    pub(super) async fn accept(&mut self) -> io::Result<(Stream, Option<u32>)> {
        self.pending.connect().await?;
        let next = self.address.instance(false)?;
        let pipe = std::mem::replace(&mut self.pending, next);
        let mut pid = 0;
        // SAFETY: pipe owns the handle and pid is a writable output.
        let known = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) };
        Ok((Box::new(pipe), (known != 0).then_some(pid)))
    }
}

pub(super) struct Child(OwnedHandle);

impl Child {
    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: Child owns a valid process handle; a zero timeout never blocks.
        unsafe {
            match WaitForSingleObject(self.0.as_raw_handle(), 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    if GetExitCodeProcess(self.0.as_raw_handle(), &mut code) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(Some(ExitStatus::from_raw(code)))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}

pub(super) fn spawn(executable: &Path, state_dir: &Path) -> io::Result<Child> {
    let program = wide(executable)?;
    let cwd = wide(executable.parent().unwrap())?;
    let mut state = wide(state_dir)?;
    state.pop();
    if state.contains(&(b'"' as u16)) || state.last() == Some(&(b'\\' as u16)) {
        return Err(denied(state_dir));
    }
    let mut args: Vec<_> = "e-server --state-dir \"".encode_utf16().collect();
    args.extend(state);
    args.extend([b'"' as u16, 0]);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: buffers and structures are valid until the synchronous call returns.
    // Disabling inheritance prevents the detached child from holding client pipes or locks.
    unsafe {
        if CreateProcessW(
            program.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            0,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            null(),
            cwd.as_ptr(),
            &startup,
            &mut process,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _thread = OwnedHandle::from_raw_handle(process.hThread);
        Ok(Child(OwnedHandle::from_raw_handle(process.hProcess)))
    }
}

fn file_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the input handle and info is a writable output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

struct Allocation(*mut c_void);

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: this exclusively owns a LocalAlloc result or NULL.
        unsafe { LocalFree(self.0) };
    }
}

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: only constructed for an owned token handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn current_user() -> io::Result<String> {
    // SAFETY: the token and aligned output buffer outlive all uses of TOKEN_USER.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Token(token);
        let mut len = 0;
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len);
        if len < size_of::<TOKEN_USER>() as u32 || len > 4096 {
            return Err(io::Error::other(
                "cannot determine the Windows session IPC user",
            ));
        }
        let mut buffer = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            len,
            &mut len,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

// `sid` must come from the OS and remain valid as long as this conversion runs.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: callers pass the SID from a live token buffer or security descriptor.
    unsafe {
        if sid.is_null() {
            return Err(super::invalid_data("missing Windows owner SID"));
        }
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _text = Allocation(text.cast());
        let len = (0..).find(|&i| *text.add(i) == 0).unwrap();
        String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(super::invalid_data)
    }
}

struct Descriptor(Allocation);

impl Descriptor {
    fn private(user: &str, directory: bool) -> io::Result<Self> {
        let inherit = if directory { "OICI" } else { "" };
        let sddl: Vec<_> = format!("O:{user}D:P(A;{inherit};FA;;;{user})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut result = Allocation(null_mut());
        // SAFETY: sddl is null-terminated and result is writable.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut result.0,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(result))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: 0,
        }
    }

    fn read(handle: &impl AsRawHandle, with_acl: bool) -> io::Result<Self> {
        let mut result = Allocation(null_mut());
        let mut info = OWNER_SECURITY_INFORMATION;
        if with_acl {
            info |= DACL_SECURITY_INFORMATION;
        }
        // SAFETY: the descriptor output is writable and other outputs are optional.
        let error = unsafe {
            GetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                info,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut result.0,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(Self(result))
    }

    fn owner(&self) -> io::Result<String> {
        let (mut sid, mut defaulted) = (null_mut(), 0);
        // SAFETY: the descriptor owns the returned SID, and the outputs are writable.
        unsafe {
            if GetSecurityDescriptorOwner(self.0 .0, &mut sid, &mut defaulted) == 0 {
                return Err(io::Error::last_os_error());
            }
            sid_text(sid)
        }
    }

    fn protected(&self) -> io::Result<bool> {
        let (mut control, mut revision) = (0, 0);
        // SAFETY: the descriptor and output locations are valid.
        if unsafe { GetSecurityDescriptorControl(self.0 .0, &mut control, &mut revision) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(control & SE_DACL_PROTECTED != 0)
    }

    fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut acl, mut defaulted) = (0, null_mut(), 0);
        // SAFETY: the ACL is borrowed from the descriptor and the outputs are writable.
        if unsafe { GetSecurityDescriptorDacl(self.0 .0, &mut present, &mut acl, &mut defaulted) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(if present == 0 { null_mut() } else { acl })
    }

    fn same_single_ace(&self, actual: &Self) -> io::Result<bool> {
        let expected = self.dacl()?;
        let actual = actual.dacl()?;
        // SAFETY: both ACLs borrow live descriptors for this call and the
        // lengths come from GetAce entries.
        unsafe {
            if expected.is_null()
                || actual.is_null()
                || (*expected).AceCount != 1
                || (*actual).AceCount != 1
            {
                return Ok(false);
            }
            let (mut a, mut b) = (null_mut(), null_mut());
            if GetAce(expected, 0, &mut a) == 0 || GetAce(actual, 0, &mut b) == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = (*a.cast::<ACE_HEADER>()).AceSize as usize;
            Ok(len == (*b.cast::<ACE_HEADER>()).AceSize as usize
                && std::slice::from_raw_parts(a.cast::<u8>(), len)
                    == std::slice::from_raw_parts(b.cast::<u8>(), len))
        }
    }
}
