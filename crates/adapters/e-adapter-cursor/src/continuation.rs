use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use e_agent_acp::{Frame, Transport};
use e_runtime::{BackendId, NativeContinuation, ParentContinuity, RuntimeError, RuntimeErrorKind};
use serde_json::{json, Value};

use super::{close, error, spawn, wire, Launcher, Profile};

const MAX_TRACE: usize = 8 * 1024 * 1024;
const MAX_CHUNKS: usize = 4096;
const MAX_META: usize = 16 * 1024;
const MAX_DB: usize = 16 * 1024 * 1024;
const VERIFY: Duration = Duration::from_secs(12);
const FILES: [&str; 3] = ["meta.json", "store.db", "store.db-wal"];
const FORMAT: &[u8] = b"e-cursor-acp-head-v1\0";
type Seal = [u8; 32];

pub(super) fn reference(id: &str) -> NativeContinuation {
    NativeContinuation {
        backend: BackendId::Cursor,
        source_id: id.into(),
        resume_ref: id.into(),
    }
}

fn native_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

pub(super) fn advertised(init: &Value) -> bool {
    init["agentCapabilities"]["loadSession"] == true
        && init["agentCapabilities"]["sessionCapabilities"]["list"].is_object()
}

fn unverified() -> RuntimeError {
    error(
        RuntimeErrorKind::Uncertain,
        "Cursor could not verify the retained native session; no input was sent",
    )
}

#[derive(Clone)]
pub(super) struct Store {
    root: PathBuf,
    cwd: PathBuf,
    workspace: String,
    scope: Seal,
    launcher: Launcher,
}

impl Store {
    pub fn new(
        root: PathBuf,
        launcher: Launcher,
        cwd: PathBuf,
        workspace: String,
        scope: Seal,
    ) -> Self {
        Self {
            root,
            cwd,
            workspace,
            scope,
            launcher,
        }
    }

    fn file(&self, id: &str) -> PathBuf {
        debug_assert!(native_id(id));
        self.root.join(id)
    }

    fn native_params(&self, id: &str, servers: Vec<Value>) -> Value {
        json!({"sessionId":id,"cwd":self.workspace,"mcpServers":servers})
    }

    fn seal(&self, id: &str, archive: &[u8]) -> Seal {
        let mut bytes =
            Vec::with_capacity(FORMAT.len() + self.scope.len() + id.len() + archive.len());
        bytes.extend_from_slice(FORMAT);
        bytes.extend_from_slice(&self.scope);
        bytes.extend_from_slice(id.as_bytes());
        bytes.extend_from_slice(archive);
        ParentContinuity::digest(&bytes)
    }

    pub async fn install(
        &self,
        profile: &Profile,
        selected: &(NativeContinuation, Seal),
    ) -> Result<Option<(String, Seal)>, RuntimeError> {
        let (reference, wanted) = selected;
        if reference.backend != BackendId::Cursor
            || reference.resume_ref != reference.source_id
            || !native_id(&reference.source_id)
        {
            return Ok(None);
        }
        let (id, wanted, this, profile) = (
            reference.source_id.clone(),
            *wanted,
            self.clone(),
            profile.path().to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            let bytes = match read(&this.file(&id), MAX_META + 2 * MAX_DB + 64) {
                Ok(bytes) => bytes,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
                {
                    return Ok(None)
                }
                Err(_) => return Err(unverified()),
            };
            if this.seal(&id, &bytes) != wanted {
                return Ok(None);
            }
            let Some((digest, files)) = unpack(&bytes) else {
                return Ok(None);
            };
            if !bound_workspace(files[0], &this.workspace) {
                return Ok(None);
            }
            materialize(&profile, &id, files).map_err(|_| unverified())?;
            Ok(Some((id, digest)))
        })
        .await
        .map_err(|_| unverified())?
    }

    pub async fn load(
        &self,
        transport: &mut Transport,
        id: &str,
        digest: Seal,
        servers: Vec<Value>,
    ) -> Result<Option<(Value, Replay)>, RuntimeError> {
        if !listed(transport, id, &self.workspace).await? {
            return Ok(None);
        }
        let mut replay = Replay::default();
        let mut complete = true;
        let result = exchange(
            transport,
            "session/load",
            self.native_params(id, servers),
            VERIFY,
            |params| {
                complete &= replay.observe(params, id, true);
                Ok(())
            },
        )
        .await?;
        let result = match result {
            Ok(result) => result,
            Err(rpc)
                if rpc.code == -32601
                    || (rpc.code == -32602
                        && rpc.message.as_str().is_some_and(|s| {
                            s.ends_with(&format!("Session \"{id}\" not found"))
                        })) =>
            {
                return Ok(None)
            }
            Err(rpc) => return Err(wire::setup_error(rpc)),
        };
        if !result.is_object()
            || result.get("sessionId").is_some_and(|v| v != id)
            || !complete
            || replay.digest() != digest
        {
            return Ok(None);
        }
        if !listed(transport, id, &self.workspace).await? {
            return Ok(None);
        }
        Ok(Some((result, replay)))
    }

    async fn seal_turn(&self, profile: &Path, id: &str, replay: &Replay) -> Option<Seal> {
        let digest = replay.digest();
        let origin = native_dir(profile, id);
        let (archive, seal) = tokio::task::spawn_blocking({
            let (this, id, origin) = (self.clone(), id.to_owned(), origin.clone());
            move || {
                let files = snapshot(&origin, &this.workspace).ok()?;
                let archive = pack(digest, &files);
                let seal = this.seal(&id, &archive);
                Some((archive, seal))
            }
        })
        .await
        .ok()??;

        // A prompt reply alone is not a persistent/idle fence. Do not qualify
        // effectful turns, and require a second process to read exactly the
        // owned text history out of the frozen native database before sealing.
        let observer = Profile::prepare().await.ok()?;
        let (_, files) = unpack(&archive)?;
        let (path, id_owned, files) = (
            observer.path().to_owned(),
            id.to_owned(),
            files.map(|f| f.to_vec()),
        );
        tokio::task::spawn_blocking(move || {
            materialize(&path, &id_owned, files.each_ref().map(Vec::as_slice))
        })
        .await
        .ok()?
        .ok()?;
        let mut transport = spawn(self.launcher.command(&self.cwd, false, &observer)).ok()?;
        let restored = tokio::time::timeout(VERIFY, async {
            let init = initialize(&mut transport, VERIFY).await.ok()?;
            if !advertised(&init) {
                return None;
            }
            self.load(&mut transport, id, digest, vec![]).await.ok()??;
            Some(())
        })
        .await;
        close(transport).await.ok()?;
        restored.ok()??;
        let (root, file, cwd) = (self.root.clone(), self.file(id), self.workspace.clone());
        tokio::task::spawn_blocking(move || {
            let files = snapshot(&origin, &cwd)?;
            let (_, frozen) = unpack(&archive).ok_or_else(corrupt)?;
            if files.each_ref().map(Vec::as_slice) != frozen {
                return Err(corrupt());
            }
            publish(&root, &file, &archive)
        })
        .await
        .ok()?
        .ok()?;
        Some(seal)
    }
}

async fn exchange(
    transport: &mut Transport,
    method: &str,
    request: Value,
    limit: Duration,
    mut update: impl FnMut(&Value) -> Result<(), RuntimeError>,
) -> Result<Result<Value, e_agent_acp::RpcError>, RuntimeError> {
    tokio::time::timeout(limit, async {
        let expected = transport.request(method, request).await?;
        // Cap even the benign control notifications and foreign frames.
        for _ in 0..(2 * MAX_CHUNKS) {
            match transport.recv().await? {
                Frame::Reply { id, result } if id == expected => return Ok(result),
                Frame::Notification { method, params } if method == "session/update" => {
                    update(&params)?
                }
                Frame::Call { id, method, params } => {
                    transport.send(&wire::refuse(id, &method, params)).await?;
                    return Err(unverified());
                }
                _ => return Err(unverified()),
            }
        }
        Err(unverified())
    })
    .await
    .map_err(|_| unverified())?
}

pub(super) async fn initialize(
    transport: &mut Transport,
    limit: Duration,
) -> Result<Value, RuntimeError> {
    let result = exchange(
        transport,
        "initialize",
        wire::initialize_params(),
        limit,
        |_| Err(unverified()),
    )
    .await?
    .map_err(wire::setup_error)?;
    wire::validate_initialize(result)
}

pub(super) async fn control_call(
    transport: &mut Transport,
    id: &str,
    method: &str,
    request: Value,
    limit: Duration,
    mut handle: impl FnMut(&Value) -> Result<(), RuntimeError>,
) -> Result<Value, RuntimeError> {
    exchange(transport, method, request, limit, |params| {
        control_update(params, id)?;
        handle(params)
    })
    .await?
    .map_err(|rpc| {
        if rpc.code == -32601 {
            error(
                RuntimeErrorKind::Unsupported,
                "Cursor did not provide the requested ACP control",
            )
        } else {
            wire::setup_error(rpc)
        }
    })
}

pub(super) fn control(kind: &str) -> bool {
    matches!(
        kind,
        "available_commands_update"
            | "current_mode_update"
            | "config_option_update"
            | "session_info_update"
            | "usage_update"
    )
}

async fn listed(transport: &mut Transport, id: &str, cwd: &str) -> Result<bool, RuntimeError> {
    let result = exchange(
        transport,
        "session/list",
        json!({"cwd":cwd}),
        VERIFY,
        |params| control_update(params, id),
    )
    .await?;
    let result = match result {
        Ok(result) => result,
        Err(rpc) if rpc.code == -32601 => return Ok(false),
        Err(rpc) => return Err(wire::setup_error(rpc)),
    };
    let rows = result["sessions"].as_array().ok_or_else(unverified)?;
    if result
        .get("nextCursor")
        .is_some_and(|value| !value.is_null())
        || rows.len() > 1
    {
        return Err(unverified());
    }
    Ok(matches!(&rows[..], [row] if row["sessionId"] == id && row["cwd"] == cwd))
}

fn control_update(params: &Value, id: &str) -> Result<(), RuntimeError> {
    if params["sessionId"] == id
        && params["update"]["sessionUpdate"]
            .as_str()
            .is_some_and(control)
    {
        Ok(())
    } else {
        Err(unverified())
    }
}

fn corrupt() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}
fn native_dir(profile: &Path, id: &str) -> PathBuf {
    profile.join("acp-sessions").join(id)
}

fn read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(corrupt());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() != meta.len() as usize {
        return Err(corrupt());
    }
    Ok(bytes)
}

fn bound_workspace(meta: &[u8], cwd: &str) -> bool {
    serde_json::from_slice::<Value>(meta)
        .is_ok_and(|value| value["schemaVersion"] == 1 && value["cwd"] == cwd)
}

fn snapshot(path: &Path, cwd: &str) -> io::Result<[Vec<u8>; 3]> {
    for entry in path.read_dir()? {
        let name = entry?.file_name();
        if !FILES.iter().any(|known| name == *known) && name != "store.db-shm" {
            return Err(corrupt());
        }
    }
    let capture = || {
        let files = [
            read(&path.join(FILES[0]), MAX_META)?,
            read(&path.join(FILES[1]), MAX_DB)?,
            match read(&path.join(FILES[2]), MAX_DB) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
                value => value?,
            },
        ];
        if !bound_workspace(&files[0], cwd) || files[1].is_empty() {
            return Err(corrupt());
        }
        Ok(files)
    };
    let files = capture()?;
    if capture()? != files {
        return Err(corrupt());
    }
    Ok(files)
}

fn pack(digest: Seal, files: &[Vec<u8>; 3]) -> Vec<u8> {
    let mut out = digest.to_vec();
    for file in files {
        out.extend_from_slice(&(file.len() as u32).to_be_bytes());
        out.extend_from_slice(file);
    }
    out
}

fn unpack(mut bytes: &[u8]) -> Option<(Seal, [&[u8]; 3])> {
    let (digest, rest) = bytes.split_at_checked(32)?;
    bytes = rest;
    let mut data = [b"".as_slice(); 3];
    for (slot, max) in data.iter_mut().zip([MAX_META, MAX_DB, MAX_DB]) {
        let (len, rest) = bytes.split_at_checked(4)?;
        let len = u32::from_be_bytes(len.try_into().ok()?) as usize;
        if len > max {
            return None;
        }
        (*slot, bytes) = rest.split_at_checked(len)?;
    }
    (bytes.is_empty() && !data[1].is_empty())
        .then(|| (digest.try_into().expect("fixed digest"), data))
}

fn materialize(profile: &Path, id: &str, files: [&[u8]; 3]) -> io::Result<()> {
    let parent = profile.join("acp-sessions");
    fs::create_dir(&parent)?;
    let path = parent.join(id);
    fs::create_dir(&path)?;
    for (name, data) in FILES
        .into_iter()
        .zip(files)
        .filter(|(_, data)| !data.is_empty())
    {
        fs::File::create_new(path.join(name))?.write_all(data)?;
    }
    Ok(())
}

fn publish(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.recursive(true).create(root)?;
    if !root.symlink_metadata()?.is_dir() {
        return Err(corrupt());
    }
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Replay {
    chunks: Vec<(u8, String)>,
    bytes: usize,
}

impl Replay {
    fn push(&mut self, role: u8, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        self.bytes = self.bytes.saturating_add(text.len());
        if self.bytes > MAX_TRACE {
            return false;
        }
        if let Some((_, body)) = self.chunks.last_mut().filter(|(p, _)| *p == role) {
            body.push_str(text);
        } else if self.chunks.len() < MAX_CHUNKS {
            self.chunks.push((role, text.into()));
        } else {
            return false;
        }
        true
    }

    fn observe(&mut self, params: &Value, id: &str, replaying: bool) -> bool {
        if params["sessionId"] != id {
            return false;
        }
        let update = &params["update"];
        let role = match update["sessionUpdate"].as_str() {
            Some(kind) if control(kind) => return true,
            Some("user_message_chunk") if replaying => b'U',
            Some("agent_message_chunk") => b'A',
            Some("agent_thought_chunk") => b'T',
            _ => return false,
        };
        update["content"]["type"] == "text"
            && update["content"]["text"]
                .as_str()
                .is_some_and(|text| self.push(role, text))
    }

    fn digest(&self) -> Seal {
        let mut bytes = Vec::with_capacity(self.bytes + self.chunks.len() * 5);
        for (role, text) in &self.chunks {
            bytes.push(*role);
            bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
            bytes.extend_from_slice(text.as_bytes());
        }
        ParentContinuity::digest(&bytes)
    }
}

#[derive(Default, Clone)]
pub(super) struct Witness(Arc<Mutex<Option<Pending>>>);
struct Pending {
    id: u64,
    input: String,
}
impl Witness {
    pub fn start(&self, id: u64, input: String) {
        *self.0.lock().expect("Cursor replay witness") = Some(Pending { id, input });
    }
}

pub(super) struct Recorder {
    store: Store,
    profile: PathBuf,
    replay: Option<Replay>,
    witness: Witness,
    active: Option<u64>,
}
impl Recorder {
    pub fn new(
        store: Store,
        profile: &Profile,
        replay: Replay,
        witness: Witness,
        id: &str,
    ) -> Option<Self> {
        native_id(id).then(|| Self {
            store,
            profile: profile.path().to_owned(),
            replay: Some(replay),
            witness,
            active: None,
        })
    }

    pub async fn observe(&mut self, id: &str, frame: &Frame) -> Option<Seal> {
        let trace = self.replay.as_mut()?;
        let (pending, input) = {
            let mut witness = self.witness.0.lock().expect("Cursor replay witness");
            if let Some(pending) = witness.take() {
                let request = Some(pending.id);
                (request, Some(pending.input))
            } else {
                (self.active, None)
            }
        };
        self.active = pending;
        if let Some(input) = input {
            if !trace.push(b'U', &input) {
                self.replay = None;
                return None;
            }
        }
        match frame {
            Frame::Notification { method, params } if method == "session/update" => {
                let benign = params["sessionId"] == id
                    && params["update"]["sessionUpdate"]
                        .as_str()
                        .is_some_and(control);
                if !benign && (pending.is_none() || !trace.observe(params, id, false)) {
                    self.replay = None;
                }
            }
            Frame::Reply {
                id: request,
                result,
            } if pending == Some(*request) => {
                self.active = None;
                if result.as_ref().is_ok_and(|r| r["stopReason"] == "end_turn")
                    && trace
                        .chunks
                        .iter()
                        .rev()
                        .take_while(|(role, _)| *role != b'U')
                        .any(|(role, _)| *role == b'A')
                {
                    if let Some(seal) = self.store.seal_turn(&self.profile, id, trace).await {
                        return Some(seal);
                    }
                }
                self.replay = None;
            }
            Frame::Call { .. } | Frame::Gap | Frame::Notification { .. } => self.replay = None,
            Frame::Reply { .. } => (),
        }
        None
    }
}
