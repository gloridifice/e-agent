use std::{ffi::c_void, io, mem::size_of, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetNamedSecurityInfoW, SE_FILE_OBJECT,
        },
        EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
        GetTokenInformation, TokenUser, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

use super::{check, Error, Result};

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
        // SAFETY: only constructed for an actual, owned token handle.
        unsafe { CloseHandle(self.0) };
    }
}

pub(super) fn private_directory(path: &Path, create: bool) -> Result<()> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if name[..name.len() - 1].contains(&0) {
        return Err(Error::UnsafePath(path.into()));
    }
    // SAFETY: outputs use valid writable storage; buffers and returned descriptors
    // stay alive as long as any SID/ACL pointer borrowed from them is used.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let token = Token(token);
        let mut len = 0;
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len);
        if len < size_of::<TOKEN_USER>() as u32 || len > 4096 {
            return Err(Error::Invalid("cannot determine the Windows state owner"));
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
            return Err(io::Error::last_os_error().into());
        }
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut sid_string = null_mut();
        if ConvertSidToStringSidW(sid, &mut sid_string) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let _sid_string = Allocation(sid_string.cast());
        let len = (0..185)
            .find(|&i| *sid_string.add(i) == 0)
            .ok_or(Error::Invalid("invalid Windows state owner SID"))?;
        let owner = String::from_utf16(std::slice::from_raw_parts(sid_string, len))
            .map_err(|_| Error::Invalid("invalid Windows state owner SID"))?;
        let sddl: Vec<_> = format!("O:{owner}D:P(A;OICI;FA;;;{owner})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut expected = Allocation(null_mut());
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut expected.0,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: expected.0,
            bInheritHandle: 0,
        };
        if create && CreateDirectoryW(name.as_ptr(), &attrs) == 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
        }
        check(path, true)?;
        let mut actual = Allocation(null_mut());
        let (mut actual_owner, mut actual_acl) = (null_mut(), null_mut());
        let result = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut actual_owner,
            null_mut(),
            &mut actual_acl,
            null_mut(),
            &mut actual.0,
        );
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32).into());
        }
        let (mut control, mut revision) = (0, 0);
        let (mut present, mut defaulted, mut expected_acl) = (0, 0, null_mut());
        if actual_owner.is_null()
            || EqualSid(actual_owner, sid) == 0
            || GetSecurityDescriptorControl(actual.0, &mut control, &mut revision) == 0
            || control & SE_DACL_PROTECTED == 0
            || GetSecurityDescriptorDacl(
                expected.0,
                &mut present,
                &mut expected_acl,
                &mut defaulted,
            ) == 0
            || present == 0
            || !same_private_acl(actual_acl, expected_acl)
        {
            return Err(Error::UnsafePath(path.into()));
        }
    }
    Ok(())
}

// SAFETY caller contract: ACL pointers must be null or valid for the call.
unsafe fn same_private_acl(actual: *const ACL, expected: *const ACL) -> bool {
    unsafe {
        if actual.is_null()
            || expected.is_null()
            || (*actual).AceCount != 1
            || (*expected).AceCount != 1
        {
            return false;
        }
        let (mut left, mut right) = (null_mut(), null_mut());
        if GetAce(actual, 0, &mut left) == 0 || GetAce(expected, 0, &mut right) == 0 {
            return false;
        }
        let len = (*left.cast::<ACE_HEADER>()).AceSize as usize;
        len == (*right.cast::<ACE_HEADER>()).AceSize as usize
            && std::slice::from_raw_parts(left.cast::<u8>(), len)
                == std::slice::from_raw_parts(right.cast::<u8>(), len)
    }
}
