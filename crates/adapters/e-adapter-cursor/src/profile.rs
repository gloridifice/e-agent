use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
    time::Duration,
};

use e_runtime::{RuntimeError, RuntimeErrorKind as Kind};
use tempfile::TempDir;
use tokio::process::Command;

use super::error;

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

// Cursor's ACP setters write native preferences. Keep a private snapshot of
// preferences and user tool policy; credentials and workspace trust stay in place.
pub(super) struct Profile(TempDir);

impl Profile {
    pub async fn prepare() -> Result<Self, RuntimeError> {
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(Self::create),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(Result::ok)
        .ok_or_else(|| {
            error(
                Kind::Rejected,
                "Could not prepare an isolated Cursor Agent configuration",
            )
        })
    }

    fn create() -> io::Result<Self> {
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let source = path_env("CURSOR_CONFIG_DIR")
            .or_else(|| path_env("XDG_CONFIG_HOME").map(|path| path.join("cursor")))
            .or_else(|| path_env(home).map(|path| path.join(".cursor")))
            .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().join(".cursor")))
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("no absolute Cursor configuration directory"))?;
        let dir = tempfile::Builder::new().prefix("e-cursor-").tempdir()?;
        for name in ["cli-config.json", "acp-config.json", "permissions.json"] {
            let path = source.join(name);
            match path.metadata() {
                Ok(meta) if meta.is_file() && meta.len() <= MAX_CONFIG_BYTES => {
                    let mut input = fs::File::open(path)?.take(MAX_CONFIG_BYTES + 1);
                    let mut output = fs::File::create_new(dir.path().join(name))?;
                    if io::copy(&mut input, &mut output)? > MAX_CONFIG_BYTES {
                        return Err(io::Error::other("Cursor configuration too large"));
                    }
                }
                Ok(_) => return Err(io::Error::other("invalid Cursor configuration file")),
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => return Err(err),
            }
        }
        Ok(Self(dir))
    }

    pub fn path(&self) -> &std::path::Path {
        self.0.path()
    }

    pub fn configure(&self, cmd: &mut Command) {
        cmd.env("CURSOR_CONFIG_DIR", self.0.path());
    }

    pub fn probe_directory(&self) -> io::Result<PathBuf> {
        let path = self.0.path().join("metadata");
        fs::create_dir(&path)?;
        Ok(path)
    }
}

fn path_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|path| !path.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}
