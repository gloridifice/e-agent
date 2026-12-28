use super::super::manifest::Artifact;
use anyhow::{Context as _, Result, ensure};
use rustix::{
    fs::{self as sys, AtFlags, OFlags, StatVfsMountFlags, StatxFlags},
    process::geteuid,
};
use std::{
    fs::{self, File, Metadata, OpenOptions, Permissions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub(super) fn regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "Expected a single regular file"
    );
    Ok(file)
}

pub(super) fn marker(path: &Path) -> Result<Vec<u8>> {
    let file = regular(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.len() <= 9 && meta.mode() & 0o022 == 0,
        "Unsafe install marker"
    );
    let mut bytes = Vec::new();
    file.take(10).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn mount(file: &File) -> Result<u64> {
    let stat = sys::statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID)?;
    ensure!(
        stat.stx_mask & StatxFlags::MNT_ID.bits() != 0,
        "Cannot identify image mount"
    );
    Ok(stat.stx_mnt_id)
}

pub(super) fn mounted(root: &Path, exe: &Path) -> Result<()> {
    ensure!(
        root.is_absolute()
            && root.canonicalize()?.as_os_str() == root.as_os_str()
            && root.join("usr/lib/e-desktop/e-desktop") == exe,
        "Unexpected AppImage layout"
    );
    let dir = File::open(root)?;
    let image = mount(&dir)?;
    let parent = File::open(root.parent().context("Invalid AppDir")?)?;
    const FUSE: u64 = 0x65735546;
    const SQUASHFS: u64 = 0x73717368;
    ensure!(
        image != mount(&parent)?
            && image == mount(&File::open("/proc/self/exe")?)?
            && image == mount(&regular(exe)?)?
            && image == mount(&regular(&exe.with_file_name("install-kind"))?)?
            && image == mount(&regular(&exe.with_file_name("e-server"))?)?
            && matches!(sys::fstatfs(&dir)?.f_type as u64, FUSE | SQUASHFS)
            && sys::fstatvfs(&dir)?
                .f_flag
                .contains(StatVfsMountFlags::RDONLY),
        "Desktop is not on a read-only AppImage mount"
    );
    Ok(())
}

pub(super) fn directory(path: &Path) -> Result<File> {
    ensure!(
        path.is_absolute() && path.canonicalize()?.as_os_str() == path.as_os_str(),
        "Non-canonical update directory"
    );
    for ancestor in path.ancestors() {
        ensure!(
            e_runtime::platform::paths::trusted_ancestor(&fs::symlink_metadata(ancestor)?),
            "Untrusted update ancestor"
        );
    }
    let dir = File::open(path)?;
    let meta = dir.metadata()?;
    let uid = geteuid().as_raw();
    ensure!(
        uid != 0 && meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0,
        "Updates require a user-controlled directory"
    );
    Ok(dir)
}

pub(super) fn same_directory(a: &File, b: &File) -> Result<bool> {
    Identity::new(&a.metadata()?).matches(b)
}

pub(super) fn stage(parent: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    directory(parent)?;
    Ok(tempfile::Builder::new()
        .prefix(prefix)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)?)
}

pub(super) fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::update) struct Identity {
    pub dev: u64,
    pub ino: u64,
    changed: (i64, i64),
}

impl Identity {
    fn new(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    pub fn same_inode(self, other: Self) -> bool {
        (self.dev, self.ino) == (other.dev, other.ino)
    }

    pub fn matches(self, file: &File) -> Result<bool> {
        Ok(self.same_inode(Self::new(&file.metadata()?)))
    }

    pub fn read(path: &Path, executable: bool) -> Result<Self> {
        let file = regular(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.uid() == geteuid().as_raw()
                && meta.mode() & 0o6022 == 0
                && (!executable || meta.mode() & 0o100 != 0),
            "Unsafe update file permissions"
        );
        Ok(Self::new(&meta))
    }

    pub fn verify(self, path: &Path, asset: &Artifact, executable: bool) -> Result<()> {
        let file = regular(path)?;
        ensure!(
            Self::new(&file.metadata()?) == self,
            "Update file identity changed"
        );
        asset.transfer(file, io::sink(), |_| {})?;
        ensure!(
            Self::read(path, executable)? == self,
            "Update file changed during verification"
        );
        Ok(())
    }
}
