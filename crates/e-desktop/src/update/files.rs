use anyhow::{Context as _, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt as _,
        fs::{MetadataExt as _, OpenOptionsExt as _},
    },
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDriveTypeW, GetVolumeInformationW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

pub(super) const STAGE_PREFIX: &str = ".e-desktop-update-";

fn drive_root(path: &Path) -> Result<[u16; 4]> {
    let root = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(c) | Prefix::VerbatimDisk(c) => c,
            _ => anyhow::bail!("Update directories must use a local drive"),
        },
        _ => anyhow::bail!("Expected an absolute update directory"),
    };
    ensure!(path.is_absolute(), "Expected an absolute update directory");
    Ok([u16::from(root), b':' as u16, b'\\' as u16, 0])
}

pub(super) fn fixed_directory(path: &Path) -> Result<()> {
    let root = drive_root(path)?;
    ensure!(
        unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED,
        "Update directories must use a fixed drive"
    );
    for dir in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(dir)
            .with_context(|| format!("Cannot inspect {}", dir.display()))?;
        ensure!(
            m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Update directory is not a plain directory: {}",
            dir.display()
        );
    }
    Ok(())
}

pub(super) fn open_regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    checked_file(&file)?;
    Ok(file)
}

fn checked_file(file: &File) -> Result<()> {
    let m = file.metadata()?;
    ensure!(
        m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Update file is not a regular file"
    );
    Ok(())
}

pub(super) fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    open_regular(path)?.take(limit + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= limit,
        "Update metadata exceeds its maximum size"
    );
    Ok(data)
}

pub(super) fn new_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().write(true).create_new(true).open(path)?)
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = new_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn guard(dir: &Path, exclusive: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(if exclusive {
            0
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(".e-desktop-update.lock"))?;
    checked_file(&file)?;
    Ok(file)
}

pub(super) fn precheck(path: &Path) -> Result<bool> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Cannot replace {} (it may be in use)", path.display()));
        }
    };
    checked_file(&file)?;
    Ok(true)
}

pub(super) fn replace(src: &Path, dst: &Path) -> Result<()> {
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    let (from, to) = (wide(src), wide(dst));
    // Do not specify COPY_ALLOWED: the replacement must be one same-volume rename.
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("Cannot atomically replace {}", dst.display()));
    }
    Ok(())
}

pub(super) fn install_root(exe: &Path) -> Result<&Path> {
    let dir = exe.parent().context("No application directory")?;
    fixed_directory(dir)?;
    let root = drive_root(dir)?;
    let mut fs_type = [0u16; 32];
    let null = std::ptr::null_mut();
    ensure!(
        unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                null,
                0,
                null.cast(),
                null.cast(),
                null.cast(),
                fs_type.as_mut_ptr(),
                fs_type.len() as u32,
            )
        } != 0
            && fs_type.starts_with(&[78, 84, 70, 83, 0]),
        "Desktop replacement requires an NTFS installation"
    );
    for marker in [".cargo-lock", ".cargo-artifact-lock"] {
        ensure!(
            !dir.join(marker).try_exists()?,
            "Cargo output directories are not managed installations"
        );
    }
    ensure!(
        exe.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(super::manifest::DESKTOP)),
        "Not a managed Desktop executable"
    );
    Ok(dir)
}

pub(super) fn is_stage_name(name: &str) -> bool {
    name.strip_prefix(STAGE_PREFIX).is_some_and(|suffix| {
        suffix.len() == 12 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}
