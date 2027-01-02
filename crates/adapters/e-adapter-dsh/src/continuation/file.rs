use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use super::Refusal;

const LOG: &str = "session.v4.jsonl.zstd";
const COMPRESSED: u64 = 8 * 1024 * 1024;
const DECODED: u64 = 16 * 1024 * 1024;

pub(super) fn local(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
        && local_prefix(path)
}

pub(super) fn root(path: &Path) -> Option<PathBuf> {
    if !local(path) {
        return None;
    }
    #[cfg(target_os = "macos")]
    for alias in ["/tmp", "/var", "/etc"] {
        if let Ok(rest) = path.strip_prefix(alias) {
            let target = Path::new("/private").join(alias.trim_start_matches('/'));
            if fs::read_link(alias)
                .ok()
                .is_some_and(|link| link == target || Path::new("/").join(link) == target)
            {
                return Some(target.join(rest));
            }
        }
    }
    Some(path.components().collect())
}

pub(super) fn trusted_directory(path: &Path) -> bool {
    match open_directory(path) {
        Ok(_) => true,
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

pub(super) fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
}

pub(super) fn small_text(path: &Path) -> Option<String> {
    let opened = open(path.parent()?, path.file_name()?.to_str()?).ok()?;
    let (bytes, before) = read_stable(&opened.file, 8192).ok()?;
    unchanged(
        &opened,
        &before,
        path.parent()?,
        path.file_name()?.to_str()?,
    )
    .ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Artifact {
    pub bytes: Vec<u8>,
    pub identity: [u64; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Writer {
    Inactive,
    Active,
}

pub(super) fn read(directory: &Path, writer: Writer) -> Result<Artifact, Refusal> {
    let fail = |_| Refusal::Unverified;
    let _dir = match open_directory(directory) {
        Ok(dir) => dir,
        Err(err) if err.kind() == io::ErrorKind::NotFound && writer == Writer::Inactive => {
            #[cfg(windows)]
            writer_guard(directory, false, writer).map_err(fail)?;
            return Err(Refusal::Stale);
        }
        Err(_) => return Err(Refusal::Unverified),
    };
    // DSH selects the highest generation. Do not read v4 if another variant
    // may become the authoritative source on resume.
    let clean = || -> io::Result<bool> {
        for (index, entry) in fs::read_dir(directory)?.enumerate() {
            let name = entry?.file_name();
            let name = name.to_str().unwrap_or_default();
            if index >= 64
                || (name != LOG && name.starts_with("session.") && name.contains(".jsonl"))
            {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if !clean().map_err(fail)? {
        return Err(Refusal::Unverified);
    }
    let opened = match open(directory, LOG) {
        Ok(opened) => Some(opened),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(Refusal::Unverified),
    };
    let _guard = writer_guard(directory, opened.is_some(), writer).map_err(fail)?;
    let Some(opened) = opened else {
        if writer == Writer::Active || !clean().map_err(fail)? || !absent(&directory.join(LOG)) {
            return Err(Refusal::Unverified);
        }
        writer_guard(directory, false, writer).map_err(fail)?;
        return Err(Refusal::Stale);
    };
    let (bytes, before) = read_stable(&opened.file, COMPRESSED).map_err(fail)?;
    let identity = identity(&opened.file).map_err(fail)?;
    let decoded = decode(&bytes);
    unchanged(&opened, &before, directory, LOG).map_err(fail)?;
    if !clean().map_err(fail)? {
        return Err(Refusal::Unverified);
    }
    writer_guard(directory, true, writer).map_err(fail)?;
    Ok(Artifact {
        bytes: decoded?,
        identity,
    })
}

fn decode(bytes: &[u8]) -> Result<Vec<u8>, Refusal> {
    let mut remaining = bytes;
    for index in 0.. {
        if remaining.is_empty() {
            break;
        }
        if index >= super::MAX_EVENTS {
            return Err(Refusal::Unverified);
        }
        if !remaining.starts_with(&[0x28, 0xb5, 0x2f, 0xfd])
            || remaining
                .get(4)
                .is_none_or(|descriptor| descriptor & 4 == 0)
        {
            return Err(Refusal::Stale);
        }
        let size =
            zstd::zstd_safe::find_frame_compressed_size(remaining).map_err(|_| Refusal::Stale)?;
        remaining = remaining
            .get(size..)
            .filter(|_| size != 0)
            .ok_or(Refusal::Stale)?;
    }
    let mut reader = zstd::stream::read::Decoder::new(bytes).map_err(|_| Refusal::Unverified)?;
    reader.window_log_max(24).map_err(|_| Refusal::Unverified)?;
    let mut decoded = Vec::new();
    // All input is in memory. A decoder error is not a filesystem read failure.
    reader
        .take(DECODED + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| Refusal::Stale)?;
    if decoded.len() as u64 > DECODED {
        return Err(Refusal::Unverified);
    }
    if decoded.is_empty() || !decoded.ends_with(b"\n") {
        return Err(Refusal::Stale);
    }
    Ok(decoded)
}

fn read_stable(mut file: &File, bound: u64) -> io::Result<(Vec<u8>, Metadata)> {
    let before = file.metadata()?;
    if !before.is_file() || before.len() > bound {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(bound + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len() || !same_metadata(&before, &file.metadata()?)? {
        return Err(invalid());
    }
    Ok((bytes, before))
}

fn unchanged(opened: &Opened, before: &Metadata, directory: &Path, name: &str) -> io::Result<()> {
    let again = open(directory, name)?;
    if !same_file(&opened.file, &again.file)? || !same_metadata(before, &again.file.metadata()?)? {
        return Err(invalid());
    }
    Ok(())
}

fn same_metadata(a: &Metadata, b: &Metadata) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.ctime(), a.ctime_nsec()) != (b.ctime(), b.ctime_nsec()) {
            return Ok(false);
        }
    }
    Ok(a.len() == b.len() && a.modified()? == b.modified()?)
}

struct Opened {
    file: File,
    #[cfg(windows)]
    _pins: Vec<File>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Unqualified DSH artifact")
}

#[cfg(unix)]
fn local_prefix(_: &Path) -> bool {
    true
}

#[cfg(unix)]
fn open_at(dir: &File, name: &std::ffi::OsStr, flags: i32) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    let name = CString::new(name.as_bytes()).map_err(|_| invalid())?;
    // SAFETY: the directory descriptor and component name live through openat.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned an owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn open_directory(directory: &Path) -> io::Result<File> {
    if !local(directory) {
        return Err(invalid());
    }
    let mut dir = File::open("/")?;
    for (index, part) in directory.components().enumerate() {
        if index >= 64 {
            return Err(invalid());
        }
        if let Component::Normal(part) = part {
            dir = open_at(&dir, part, libc::O_DIRECTORY)?;
        }
    }
    Ok(dir)
}

#[cfg(unix)]
fn open(directory: &Path, name: &str) -> io::Result<Opened> {
    use std::os::unix::fs::MetadataExt;
    let dir = open_directory(directory)?;
    let file = open_at(&dir, name.as_ref(), 0)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.dev() != dir.metadata()?.dev() {
        return Err(invalid());
    }
    Ok(Opened { file })
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<[u64; 2]> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok([meta.dev(), meta.ino()])
}

#[cfg(unix)]
fn same_file(a: &File, b: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (a.metadata()?, b.metadata()?);
    Ok((a.dev(), a.ino(), a.len(), a.mtime(), a.mtime_nsec())
        == (b.dev(), b.ino(), b.len(), b.mtime(), b.mtime_nsec()))
}

#[cfg(unix)]
fn writer_guard(directory: &Path, log_exists: bool, writer: Writer) -> io::Result<Option<Opened>> {
    use std::os::fd::AsRawFd;
    let lock = match open(directory, "session.lock") {
        Ok(lock) => lock,
        Err(err)
            if !log_exists
                && writer == Writer::Inactive
                && err.kind() == io::ErrorKind::NotFound =>
        {
            return Ok(None)
        }
        Err(err) => return Err(err),
    };
    // SAFETY: the read-only descriptor supports a shared flock and drops it on close.
    let shared = unsafe { libc::flock(lock.file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0;
    if !shared {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(err);
        }
    }
    if shared != (writer == Writer::Inactive) {
        return Err(invalid());
    }
    let current = open(directory, "session.lock")?;
    if !same_file(&lock.file, &current.file)? {
        return Err(invalid());
    }
    Ok(Some(lock))
}

#[cfg(windows)]
fn local_prefix(path: &Path) -> bool {
    use std::path::Prefix;
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && path.components().all(|part| match part {
            Component::Normal(name) => name.to_str().is_some_and(|name| {
                let stem = name
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .trim_end()
                    .to_ascii_uppercase();
                !name.ends_with(['.', ' '])
                    && !name.contains(':')
                    && !matches!(
                        stem.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    && !stem
                        .strip_prefix("COM")
                        .or_else(|| stem.strip_prefix("LPT"))
                        .is_some_and(|n| {
                            matches!(
                                n,
                                "1" | "2"
                                    | "3"
                                    | "4"
                                    | "5"
                                    | "6"
                                    | "7"
                                    | "8"
                                    | "9"
                                    | "¹"
                                    | "²"
                                    | "³"
                            )
                        })
            }),
            _ => true,
        })
}

#[cfg(windows)]
fn info(
    file: &File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and the output points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut data) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(data)
}

#[cfg(windows)]
fn pin(path: &Path, directory: bool) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let data = info(&file)?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && data.nNumberOfLinks != 1)
    {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(windows)]
fn open_directory(directory: &Path) -> io::Result<Vec<File>> {
    if !local(directory) {
        return Err(invalid());
    }
    // Pin from the drive root outward; a substituted junction cannot become
    // an ancestor of a subsequent open while these handles deny deletion.
    let mut paths = Vec::new();
    for path in directory.ancestors().filter(|p| p.has_root()) {
        paths.push(path.to_owned());
    }
    if paths.len() > 64 {
        return Err(invalid());
    }
    paths.iter().rev().map(|p| pin(p, true)).collect()
}

#[cfg(windows)]
fn open(directory: &Path, name: &str) -> io::Result<Opened> {
    let pins = open_directory(directory)?;
    let file = pin(&directory.join(name), false)?;
    Ok(Opened { file, _pins: pins })
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<[u64; 2]> {
    let data = info(file)?;
    let index = (u64::from(data.nFileIndexHigh) << 32) | u64::from(data.nFileIndexLow);
    if index == 0 {
        return Err(invalid());
    }
    Ok([u64::from(data.dwVolumeSerialNumber), index])
}

#[cfg(windows)]
fn same_file(a: &File, b: &File) -> io::Result<bool> {
    let (a, b) = (info(a)?, info(b)?);
    Ok(a.dwVolumeSerialNumber == b.dwVolumeSerialNumber
        && (a.nFileIndexHigh != 0 || a.nFileIndexLow != 0)
        && a.nFileIndexHigh == b.nFileIndexHigh
        && a.nFileIndexLow == b.nFileIndexLow
        && a.nFileSizeHigh == b.nFileSizeHigh
        && a.nFileSizeLow == b.nFileSizeLow
        && a.ftLastWriteTime.dwHighDateTime == b.ftLastWriteTime.dwHighDateTime
        && a.ftLastWriteTime.dwLowDateTime == b.ftLastWriteTime.dwLowDateTime)
}

#[cfg(windows)]
fn writer_guard(directory: &Path, _: bool, writer: Writer) -> io::Result<Option<Opened>> {
    use std::fmt::Write;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND},
        Storage::FileSystem::SYNCHRONIZE,
        System::Threading::OpenSemaphoreW,
    };
    // Match the rc.5 native write lease without creating or changing the semaphore.
    let path = directory.join("session.lock");
    let digest = super::input_hash(&path.to_str().ok_or_else(invalid)?.to_lowercase());
    let mut name = r"Local\dsh-session-lock-".to_owned();
    for byte in digest {
        write!(&mut name, "{byte:02x}").expect("write to String");
    }
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name is NUL terminated and lives through the call.
    let handle = unsafe { OpenSemaphoreW(SYNCHRONIZE, 0, name.as_ptr()) };
    if !handle.is_null() {
        // SAFETY: this call closes the owned semaphore handle.
        unsafe { CloseHandle(handle) };
        return if writer == Writer::Active {
            Ok(None)
        } else {
            Err(invalid())
        };
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) {
        return Err(err);
    }
    if writer == Writer::Inactive {
        Ok(None)
    } else {
        Err(invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_corrupt_or_incomplete_artifact_is_stale() {
        let frame = |bytes: &[u8]| {
            use std::io::Write;
            let mut writer = zstd::stream::Encoder::new(Vec::new(), 0).unwrap();
            writer.include_checksum(true).unwrap();
            writer.write_all(bytes).unwrap();
            writer.finish().unwrap()
        };
        let scratch = tempfile::tempdir().unwrap();
        let directory = root(scratch.path()).unwrap();
        let log = directory.join(LOG);
        #[cfg(unix)]
        let lock = File::create(directory.join("session.lock")).unwrap();
        let mut frames = frame(b"header\n");
        frames.extend(frame(b"turn/end\n"));
        let read_inactive = || read(&directory, Writer::Inactive);
        fs::write(&log, &frames).unwrap();
        assert_eq!(read_inactive().unwrap().bytes, b"header\nturn/end\n");
        assert_eq!(read(&directory, Writer::Active), Err(Refusal::Unverified));

        let checksum = frames.pop().unwrap();
        fs::write(&log, &frames).unwrap();
        assert_eq!(read_inactive(), Err(Refusal::Stale));
        frames.push(checksum ^ 1);
        fs::write(&log, &frames).unwrap();
        assert_eq!(read_inactive(), Err(Refusal::Stale));
        fs::write(&log, frame(b"header\ntruncated JSONL row")).unwrap();
        assert_eq!(read_inactive(), Err(Refusal::Stale));

        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: keep the synthetic native writer's lock held through the read.
            assert_eq!(
                unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                0
            );
            assert_eq!(read_inactive(), Err(Refusal::Unverified));
            drop(lock);
        }
    }

    #[test]
    fn missing_v4_does_not_hide_a_conflicting_generation() {
        let scratch = tempfile::tempdir().unwrap();
        let directory = root(scratch.path()).unwrap();
        assert_eq!(read(&directory, Writer::Inactive), Err(Refusal::Stale));
        fs::write(
            directory.join("session.v5.jsonl.zstd"),
            b"foreign generation",
        )
        .unwrap();
        assert_eq!(read(&directory, Writer::Inactive), Err(Refusal::Unverified));
    }
}
