use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use e_runtime::{NativeContinuation, ParentContinuity};
use serde_json::{json, Value};

use super::{bounded, native_id, Journal, Refusal, Result, Seal, BACKEND, MODEL_ID, VERSION};

const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const PREFIX: &str = "omp-";
const CLEAN: &str = "closed-proof";

pub(in crate::acp) struct Scope {
    home: PathBuf,
    reference: String,
    cwd: PathBuf,
    fingerprint: Seal,
    _lock: File,
}

impl Scope {
    pub(in crate::acp) async fn open(
        cwd: PathBuf,
        executable: PathBuf,
        instructions: Vec<String>,
        candidate: Option<(NativeContinuation, Seal)>,
    ) -> Result<Option<Arc<Self>>> {
        bounded(move || Self::inspect(cwd, executable, instructions, candidate)).await?
    }

    fn inspect(
        cwd: PathBuf,
        executable: PathBuf,
        instructions: Vec<String>,
        candidate: Option<(NativeContinuation, Seal)>,
    ) -> Result<Option<Arc<Self>>> {
        let (Some(root), Ok(endpoint)) = (
            std::env::var_os("EAGENT_OMP_CONTINUATION_DIR").map(PathBuf::from),
            std::env::var("EAGENT_OMP_CONTINUATION_URL"),
        ) else {
            return if candidate.is_some() {
                Err(Refusal::Stale)
            } else {
                Ok(None)
            };
        };
        let local_endpoint = endpoint
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|port| {
                port.bytes().all(|c| c.is_ascii_digit())
                    && port.parse::<u16>().is_ok_and(|p| p != 0)
            });
        if !local_endpoint || !root.is_absolute() || !cwd.is_absolute() {
            return if candidate.is_some() {
                Err(Refusal::Stale)
            } else {
                Ok(None)
            };
        }
        directory(&root).map_err(io_refusal)?;
        let root = native_path(&root)?;
        let cwd = native_path(&cwd)?;
        if root.starts_with(&cwd) || cwd.starts_with(&root) {
            return if candidate.is_some() {
                Err(Refusal::Stale)
            } else {
                Ok(None)
            };
        }
        let executable = native_path(&executable)?;
        let exe = fs::metadata(&executable).map_err(io_refusal)?;
        let fingerprint = hash(&json!([
            "e-omp-isolated-loopback-v1",
            VERSION,
            cwd,
            executable,
            exe.len(),
            timestamp(exe.modified().map_err(io_refusal)?)?,
            endpoint,
            instructions,
        ]))?;
        let (home, reference, fresh) = if let Some((native, _)) = &candidate {
            if native.backend != BACKEND
                || !native_id(&native.source_id)
                || !profile_id(&native.resume_ref)
            {
                return Err(Refusal::Stale);
            }
            let home = root.join(&native.resume_ref);
            directory(&home).map_err(io_refusal)?;
            (home, native.resume_ref.clone(), false)
        } else {
            let home = tempfile::Builder::new()
                .prefix(PREFIX)
                .rand_bytes(24)
                .tempdir_in(&root)
                .map_err(io_refusal)?;
            let reference = home
                .path()
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| profile_id(n))
                .ok_or(Refusal::Unverified)?
                .to_owned();
            (home.keep(), reference, true)
        };
        // One worker per private profile, held from before preflight until the
        // supervised process tree is gone. A service crash leaves no exit proof.
        let lock_path = home.join("binding.lock");
        let lock = if fresh {
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&lock_path)
        } else {
            open_file(&lock_path, true)
        }
        .map_err(|_| Refusal::Unverified)?;
        file_identity(&lock).map_err(|_| Refusal::Unverified)?;
        lock.try_lock().map_err(|_| Refusal::Unverified)?;
        let scope = Arc::new(Self {
            home,
            reference,
            cwd,
            fingerprint,
            _lock: lock,
        });
        if fresh {
            scope.create_profile(&endpoint)?;
        }
        scope.check_profile(&endpoint)?;
        Ok(Some(scope))
    }

    fn agent(&self) -> PathBuf {
        self.home.join("agent")
    }

    pub(in crate::acp) fn configure(&self, cmd: &mut tokio::process::Command) {
        cmd.env_clear();
        for key in [
            "PATH",
            "SystemDrive",
            "SystemRoot",
            "ComSpec",
            "PATHEXT",
            "TEMP",
            "TMP",
            "WINDIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            cmd.env(key, &self.home);
        }
        cmd.env("PI_CODING_AGENT_DIR", self.agent())
            .env("CI", "1")
            .env("PI_NO_TITLE", "1")
            .env("PI_SKIP_VERSION_CHECK", "1")
            .args(["--no-extensions", "--no-skills"]);
    }

    fn create_profile(&self, endpoint: &str) -> Result<()> {
        let agent = self.agent();
        fs::create_dir(&agent).map_err(io_refusal)?;
        for (name, value) in profile_config(endpoint) {
            fs::write(
                agent.join(name),
                serde_json::to_vec(&value).map_err(|_| Refusal::Unverified)?,
            )
            .map_err(io_refusal)?;
        }
        Ok(())
    }

    fn check_profile(&self, endpoint: &str) -> Result<()> {
        let agent = self.agent();
        directory(&agent).map_err(io_refusal)?;
        for (name, value) in profile_config(endpoint) {
            let path = agent.join(name);
            let expected = serde_json::to_vec(&value).map_err(|_| Refusal::Unverified)?;
            if read_file(&path, 4096)?.0 != expected {
                return Err(Refusal::Stale);
            }
        }
        for path in [
            agent.join(".env"),
            self.home.join(".omp/.env"),
            self.cwd.join(".env"),
        ] {
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(Refusal::Unverified),
            }
        }
        Ok(())
    }

    pub(in crate::acp) fn native(&self, session: &str) -> NativeContinuation {
        NativeContinuation {
            backend: BACKEND,
            source_id: session.into(),
            resume_ref: self.reference.clone(),
        }
    }

    pub(in crate::acp) async fn preflight(
        self: &Arc<Self>,
        session: String,
        seal: Seal,
    ) -> Result<Journal> {
        let this = self.clone();
        bounded(move || {
            let (closed, _) =
                read_file(&this.home.join(CLEAN), 32).map_err(|_| Refusal::Unverified)?;
            let journal = this.journal(&session)?;
            if closed != seal || journal.seal != Some(seal) {
                return Err(Refusal::Stale);
            }
            fs::remove_file(this.home.join(CLEAN)).map_err(|_| Refusal::Unverified)?;
            Ok(journal)
        })
        .await?
    }

    pub(in crate::acp) async fn activated(
        self: &Arc<Self>,
        session: String,
        prior: Journal,
    ) -> Result<Journal> {
        let this = self.clone();
        bounded(move || {
            let journal = this.journal(&session)?;
            if journal.seal != prior.seal
                || !journal.extends(&prior.stamp)
                || journal.rows != prior.rows + 1
                || !journal.activation
            {
                return Err(Refusal::Unverified);
            }
            Ok(journal)
        })
        .await?
    }

    pub(in crate::acp) async fn baseline(self: &Arc<Self>, session: String) -> Option<Journal> {
        let this = self.clone();
        bounded(move || {
            this.journal(&session)
                .ok()
                .filter(|journal| journal.replay.is_empty())
        })
        .await
        .ok()?
    }

    pub(in crate::acp) async fn close(self: Arc<Self>, session: String, seal: Seal) {
        // The caller has already confirmed process-tree cleanup. A stale or
        // missing journal cannot be promoted by the exit witness.
        let _ = bounded(move || {
            if self.journal(&session).ok().and_then(|j| j.seal) != Some(seal) {
                return;
            }
            let Ok(mut temporary) = tempfile::NamedTempFile::new_in(&self.home) else {
                return;
            };
            use std::io::Write;
            if temporary.write_all(&seal).is_ok() && temporary.as_file().sync_all().is_ok() {
                let _ = temporary.persist_noclobber(self.home.join(CLEAN));
            }
        })
        .await;
    }

    pub(super) fn journal(&self, session: &str) -> Result<Journal> {
        if !native_id(session) {
            return Err(Refusal::Stale);
        }
        let location = self.agent().join("sessions");
        let mut found = None;
        directory(&location).map_err(io_refusal)?;
        for (i, project) in fs::read_dir(&location).map_err(io_refusal)?.enumerate() {
            if i >= 16 {
                return Err(Refusal::Unverified);
            }
            let project = project.map_err(io_refusal)?.path();
            directory(&project).map_err(io_refusal)?;
            for (i, entry) in fs::read_dir(&project).map_err(io_refusal)?.enumerate() {
                if i >= 64 {
                    return Err(Refusal::Unverified);
                }
                let path = entry.map_err(io_refusal)?.path();
                if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                    continue;
                }
                if found.is_some()
                    || !path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|name| name.ends_with(&format!("_{session}")))
                {
                    return Err(Refusal::Unverified);
                }
                found = Some(path);
            }
        }
        let path = found.ok_or(Refusal::Stale)?;
        let (bytes, identity) = read_file(&path, FILE_LIMIT)?;
        let scope = hash(&json!([self.fingerprint, path, identity]))?;
        Journal::parse(bytes, &self.cwd, session, scope)
    }
}

fn profile_config(endpoint: &str) -> [(&'static str, Value); 2] {
    [
        (
            "models.yml",
            json!({"providers":{"probe":{
                "baseUrl":format!("{endpoint}/v1"),"apiKey":"e-agent-omp-loopback",
                "api":"openai-completions","models":[{
                    "id":"localtest", "name":"localtest", "contextWindow":128000,
                    "maxTokens":4096, "input":["text"], "reasoning":false
                }]
            }}}),
        ),
        (
            "config.yml",
            json!({"modelRoles":{"default":MODEL_ID},"enabledModels":[MODEL_ID],
            "mcp":{"namespaceThreshold":0,"evalNamespaces":false},"tools":{"commands":false}}),
        ),
    ]
}

fn profile_id(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !is_link(&meta) {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

fn open_file(path: &Path, write: bool) -> io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_link(&meta) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = File::options();
    options.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || is_link(&meta) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn native_path(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize().map_err(io_refusal)?;
    let path = e_agent_adapter::path::native(&path).into_owned();
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(Refusal::Unverified);
    }
    Ok(path)
}

fn read_file(path: &Path, limit: u64) -> Result<(Vec<u8>, [u64; 2])> {
    let file = open_file(path, false).map_err(io_refusal)?;
    let before = file.metadata().map_err(io_refusal)?;
    let identity = file_identity(&file).map_err(io_refusal)?;
    if before.len() > limit {
        return Err(Refusal::Unverified);
    }
    let mut bytes = Vec::new();
    (&file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_refusal)?;
    let current = open_file(path, false).map_err(|_| Refusal::Unverified)?;
    let after = current.metadata().map_err(io_refusal)?;
    if before.len() != bytes.len() as u64
        || after.len() != before.len()
        || before.modified().map_err(io_refusal)? != after.modified().map_err(io_refusal)?
        || identity != file_identity(&current).map_err(io_refusal)?
    {
        return Err(Refusal::Unverified);
    }
    Ok((bytes, identity))
}

#[cfg(unix)]
fn file_identity(file: &File) -> io::Result<[u64; 2]> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.nlink() != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok([meta.dev(), meta.ino()])
}

#[cfg(windows)]
fn file_identity(file: &File) -> io::Result<[u64; 2]> {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[repr(C)]
    #[derive(Default)]
    struct ByHandleFileInformation {
        attributes: u32,
        times: [u32; 6],
        volume_serial: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(file: RawHandle, output: *mut ByHandleFileInformation)
            -> i32;
    }
    let mut info = ByHandleFileInformation::default();
    // SAFETY: the open File owns the handle; this call writes the C layout above.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.index_high) << 32) | u64::from(info.index_low);
    if info.links != 1 || index == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok([info.volume_serial.into(), index])
}

fn hash(value: &Value) -> Result<Seal> {
    Ok(ParentContinuity::digest(
        &serde_json::to_vec(value).map_err(|_| Refusal::Unverified)?,
    ))
}

fn timestamp(time: SystemTime) -> Result<[u64; 2]> {
    let time = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| Refusal::Unverified)?;
    Ok([time.as_secs(), time.subsec_nanos().into()])
}

fn io_refusal(e: io::Error) -> Refusal {
    if e.kind() == io::ErrorKind::NotFound {
        Refusal::Stale
    } else {
        Refusal::Unverified
    }
}
