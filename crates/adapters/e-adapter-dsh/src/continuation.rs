//! Private native proof for the qualified stock DSH ACP loopback fixture.
use std::{
    collections::{HashMap, HashSet},
    env,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use e_agent_adapter::process::OwnedProcess;
use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

mod file;
#[cfg(test)]
mod tests;

const VERSION: &[u8] = b"0.2.2-rc.5";
const READ_LIMIT: Duration = Duration::from_secs(2);
// rc.5 may acknowledge creation or a prompt before its 200 ms disk batch.
const FLUSH_GRACE: Duration = Duration::from_millis(250);
const MAX_RESIDENT_BYTES: usize = 256 * 1024;
pub const MAX_COMBINED_BYTES: usize = MAX_RESIDENT_BYTES + crate::MAX_TEXT;
const MAX_EVENTS: usize = 16_384;
const MAX_TURNS: u64 = 256;

pub type Seal = [u8; 32];

#[derive(Clone)]
pub struct Scope(Arc<Profile>);

struct Profile {
    cwd: PathBuf,
    home: PathBuf,
    executable: PathBuf,
    endpoint: String,
    compatibility: String,
}

#[derive(Clone)]
pub struct Candidate {
    pub session: String,
    pub seal: Seal,
}

#[derive(Clone, Copy)]
pub(crate) struct Head {
    pub digest: Seal,
    pub turns: u64,
    pub resident: usize,
}

pub(crate) struct Advance {
    pub id: u64,
    pub prior: Head,
    pub input: Seal,
}

#[derive(Clone, Copy)]
pub(crate) struct ResumePrefix {
    bytes: usize,
    digest: Seal,
    ends_in_seed: bool,
}

impl ResumePrefix {
    fn matches(self, artifact: &[u8], ends_in_seed: bool) -> bool {
        let Some(prior) = artifact.get(..self.bytes) else {
            return false;
        };
        let suffix = &artifact[self.bytes..];
        let digest: Seal = Sha256::digest(prior).into();
        digest == self.digest
            && ends_in_seed
            && if self.ends_in_seed {
                suffix.is_empty()
            } else {
                suffix.iter().filter(|&&b| b == b'\n').count() == 1
            }
    }
}

#[derive(Clone)]
pub(crate) struct Settled {
    pub head: Head,
    pub tools: HashMap<String, ReadTool>,
    pub output: Seal,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReadTool {
    pub input: Seal,
    pub result: Seal,
}

pub(crate) fn read_input(args: &Value) -> Option<Seal> {
    let path = args["file_path"].as_str()?;
    if path.is_empty() || path.len() > 64 * 1024 {
        return None;
    }
    let number = |key| {
        args.get(key).map_or(Some(None), |value| {
            value.as_u64().filter(|&n| n > 0).map(Some)
        })
    };
    if !args
        .as_object()?
        .keys()
        .all(|key| matches!(key.as_str(), "file_path" | "offset" | "limit"))
    {
        return None;
    }
    Some(
        Sha256::digest(serde_json::to_vec(&(path, number("offset")?, number("limit")?)).ok()?)
            .into(),
    )
}

pub(crate) fn read_output<'a>(blocks: impl Iterator<Item = Option<&'a str>>) -> Option<Seal> {
    let mut size = 0usize;
    let mut digest = Sha256::new();
    for block in blocks {
        let text = block?.as_bytes();
        size = size.checked_add(text.len())?;
        if text.is_empty() || size > MAX_RESIDENT_BYTES {
            return None;
        }
        digest.update((text.len() as u64).to_le_bytes());
        digest.update(text);
    }
    (size > 0).then(|| digest.finalize().into())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A positively absent, obsolete or damaged context; retry only after cleanup.
    Stale,
    /// The file or owner cannot be verified; not permission to start elsewhere.
    Unverified,
}

impl Scope {
    pub async fn qualify(
        executable: &Path,
        cwd: &Path,
        application_scope: String,
    ) -> Result<Option<Self>, RuntimeError> {
        let cwd = cwd.to_owned();
        let executable = executable.to_owned();
        let profile = bounded(move || Profile::inspect(executable, cwd, application_scope)).await;
        let Some(Some(profile)) = profile else {
            return Ok(None);
        };
        let mut cmd = e_runtime::background_process::async_command(&profile.executable);
        cmd.arg("--version")
            .current_dir(&profile.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = match OwnedProcess::spawn(cmd) {
            Ok(process) => process,
            Err(e_agent_adapter::process::ProcessError::Spawn(_)) => return Ok(None),
            Err(e_agent_adapter::process::ProcessError::Own(_)) => {
                return Err(RuntimeError::new(
                    RuntimeErrorKind::CleanupUnconfirmed,
                    "DSH version check ownership unverified",
                ))
            }
        };
        let mut pipe = process.take_stdout().expect("piped stdout").take(128);
        let mut bytes = Vec::new();
        let tested = tokio::time::timeout(Duration::from_secs(5), async {
            pipe.read_to_end(&mut bytes).await.is_ok()
                && bytes
                    .strip_suffix(b"\r\n")
                    .or_else(|| bytes.strip_suffix(b"\n"))
                    == Some(VERSION)
                && process.wait_success().await.unwrap_or(false)
        })
        .await;
        drop(pipe);
        process.close().await.map_err(|_| {
            RuntimeError::new(
                RuntimeErrorKind::CleanupUnconfirmed,
                "DSH version check cleanup unverified",
            )
        })?;
        Ok(matches!(tested, Ok(true)).then(|| Self(Arc::new(profile))))
    }

    pub fn compatibility(&self) -> &str {
        &self.0.compatibility
    }

    pub fn valid_id(id: &str) -> bool {
        uuid(id)
    }

    /// Recheck an attached candidate and return its verified resident context bytes.
    pub async fn confirm(&self, candidate: &Candidate) -> Result<usize, Refusal> {
        self.restore(candidate).await.map(|head| head.resident)
    }

    pub(crate) async fn preflight(&self, candidate: &Candidate) -> Result<ResumePrefix, Refusal> {
        let profile = self.0.clone();
        let candidate = candidate.clone();
        bounded(move || {
            let artifact = profile.artifact(&candidate.session, file::Writer::Inactive)?;
            let read = profile.project(&candidate.session, &artifact)?;
            read.confirm(&candidate)?;
            Ok(ResumePrefix {
                bytes: artifact.bytes.len(),
                digest: Sha256::digest(&artifact.bytes).into(),
                ends_in_seed: read.ends_in_seed,
            })
        })
        .await
        .unwrap_or(Err(Refusal::Unverified))
    }

    pub(crate) async fn resumed(&self, candidate: &Candidate, prefix: ResumePrefix) -> Option<()> {
        let profile = self.0.clone();
        let candidate = candidate.clone();
        bounded(move || {
            let artifact = profile
                .artifact(&candidate.session, file::Writer::Active)
                .ok()?;
            let head = profile.project(&candidate.session, &artifact).ok()?;
            head.confirm(&candidate).ok()?;
            prefix
                .matches(&artifact.bytes, head.ends_in_seed)
                .then_some(())
        })
        .await
        .flatten()
    }

    pub(crate) async fn restore(&self, candidate: &Candidate) -> Result<Head, Refusal> {
        self.read_owned(&candidate.session)
            .await
            .ok_or(Refusal::Unverified)??
            .confirm(candidate)
    }

    pub(crate) async fn empty(&self, session: &str) -> Option<Head> {
        tokio::time::timeout(READ_LIMIT, async {
            let read = match self.read_owned(session).await? {
                Ok(read) => read,
                Err(_) => {
                    tokio::time::sleep(FLUSH_GRACE).await;
                    self.read_owned(session).await?.ok()?
                }
            };
            (read.head.turns == 0).then_some(read.head)
        })
        .await
        .ok()
        .flatten()
    }

    async fn read_owned(&self, session: &str) -> Option<Result<ReadHead, Refusal>> {
        let profile = self.0.clone();
        let session = session.to_owned();
        bounded(move || {
            let artifact = profile.artifact(&session, file::Writer::Active)?;
            profile.project(&session, &artifact)
        })
        .await
    }

    pub(crate) async fn settle(&self, session: &str, advance: Advance) -> Option<Settled> {
        tokio::time::timeout(READ_LIMIT, async {
            let first = self.read_owned(session).await?;
            // Never retry a preflight, a conflicting complete head or a send.
            let persisted = match first {
                Ok(head)
                    if head.head.turns != advance.prior.turns
                        || head.head.digest != advance.prior.digest =>
                {
                    head
                }
                _ => {
                    tokio::time::sleep(FLUSH_GRACE).await;
                    self.read_owned(session).await?.ok()?
                }
            };
            (persisted.head.turns == advance.prior.turns.checked_add(1)?
                && persisted.previous == Some(advance.prior.digest)
                && persisted.input == Some(advance.input))
            .then_some(Settled {
                head: persisted.head,
                tools: persisted.tools,
                output: persisted.output?,
            })
        })
        .await
        .ok()
        .flatten()
    }

    pub(crate) fn fits(head: Head, input_bytes: usize) -> bool {
        // Qualified routes expose a 1M-token request window. Even accounting for
        // one token per retained UTF-8 byte, this leaves room for the live envelope.
        head.resident.saturating_add(input_bytes) <= MAX_COMBINED_BYTES
    }
}

pub(crate) fn qualified_route(route: &e_runtime::agent::ModelSelection) -> bool {
    route.provider == "deepseek-official"
        && matches!(
            route.model.as_str(),
            "deepseek-v4-flash" | "deepseek-v4-pro"
        )
}

pub(crate) fn input_hash(text: &str) -> Seal {
    Sha256::digest(text.as_bytes()).into()
}

pub(crate) async fn same_cwd(cwd: &Path, reported: &str) -> Option<bool> {
    let cwd = cwd.to_owned();
    let reported = PathBuf::from(reported);
    bounded(move || same_local_cwd(&cwd, &reported))
        .await
        .flatten()
}

fn same_local_cwd(cwd: &Path, reported: &Path) -> Option<bool> {
    let reported = e_agent_adapter::path::native(reported);
    if !file::local(&reported) {
        return None;
    }
    let actual = reported.canonicalize().ok()?;
    let expected = cwd.canonicalize().ok()?;
    (file::local(&actual) && file::local(&expected)).then_some(actual == expected)
}

async fn bounded<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = READERS.try_acquire().ok()?;
    tokio::time::timeout(
        READ_LIMIT,
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            read()
        }),
    )
    .await
    .ok()?
    .ok()
}

impl Profile {
    fn inspect(executable: PathBuf, cwd: PathBuf, application_scope: String) -> Option<Self> {
        let endpoint = env::var("DEEPSEEK_BASE_URL").ok()?;
        let port = endpoint.strip_prefix("http://127.0.0.1:")?;
        if !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().ok()? == 0
            || !file::local(&cwd)
        {
            return None;
        }
        let home = file::root(&crate::native_home(&cwd)?)?;
        let identity = executable.canonicalize().ok()?;
        let fingerprint = serde_json::to_vec(&json!([
            identity,
            cwd,
            home,
            endpoint,
            "workspace-write",
            application_scope,
        ]))
        .ok()?;
        let digest: Seal = Sha256::digest(fingerprint).into();
        let profile = Self {
            cwd,
            home,
            executable,
            endpoint,
            compatibility: format!("dsh-acp-rc5-v4-2:{digest:02x?}"),
        };
        profile.stock().then_some(profile)
    }

    fn stock(&self) -> bool {
        const BUNDLES: [&str; 2] = ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app"];
        // ACP has no hosted account attestation. Do not qualify a real key even
        // behind a loopback proxy; only the disposable Messages fixture is tested.
        if env::var("DEEPSEEK_BASE_URL").as_deref() != Ok(self.endpoint.as_str())
            || env::var("DEEPSEEK_API_KEY").as_deref() != Ok("sk-local-acp-probe")
            || env::var_os("DSH_AGENTS_HOME").is_some()
            || env::var_os("NODE_OPTIONS").is_some()
            || !matches!(
                env::var("DSH_PERMISSION_MODE").as_deref(),
                Ok("workspace-write") | Err(env::VarError::NotPresent)
            )
            || crate::native_home(&self.cwd)
                .and_then(|p| file::root(&p))
                .as_ref()
                != Some(&self.home)
        {
            return false;
        }
        let dir = self.home.join("profiles/acp");
        if !file::trusted_directory(&dir)
            || [
                ".credentials.yaml",
                ".env",
                "settings.yml",
                "settings.yaml",
                "node_modules",
            ]
            .iter()
            .any(|name| !file::absent(&self.home.join(name)))
            || !file::absent(&self.cwd.join(".env"))
        {
            return false;
        }
        if !file::absent(&dir.join("node_modules"))
            || !file::absent(&dir.join("compatibility.json"))
        {
            return false;
        }
        for path in [
            self.home.join("cordis.patch.yml"),
            dir.join("cordis.patch.yml"),
            dir.join("cordis.yml"),
        ] {
            if file::absent(&path) {
                continue;
            }
            if !file::small_text(&path).is_some_and(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with('#'))
                    .eq(["[]"])
            }) {
                return false;
            }
        }
        let path = dir.join("package.json");
        file::absent(&dir)
            || file::small_text(&path)
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .is_some_and(|v| {
                    v == json!({"name":"dsh-profile-acp", "private":true, "dependencies":{},
                        "dsh":{"profile":{"bundles": BUNDLES}}})
                })
    }

    fn artifact(&self, id: &str, writer: file::Writer) -> Result<file::Artifact, Refusal> {
        if !uuid(id) || !self.stock() {
            return Err(Refusal::Unverified);
        }
        let project = project_key(self.cwd.to_str().ok_or(Refusal::Unverified)?);
        let dir = self.home.join("sessions").join(project).join(id);
        file::read(&dir, writer)
    }

    fn project(&self, id: &str, artifact: &file::Artifact) -> Result<ReadHead, Refusal> {
        read_head(&artifact.bytes, artifact.identity, &self.cwd, id).ok_or(Refusal::Unverified)
    }
}

fn project_key(cwd: &str) -> String {
    let mut slug = String::new();
    let mut separator = true;
    for ch in cwd.encode_utf16() {
        match ch {
            47 | 92 | 58 => {
                if !separator {
                    slug.push('-')
                }
                separator = true;
            }
            45 | 46 | 48..=57 | 65..=90 | 95 | 97..=122 => {
                slug.push(char::from_u32(u32::from(ch)).expect("ASCII project character"));
                separator = false;
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut slug, "~{ch:04X}");
                separator = false;
            }
        }
        if slug.trim_start_matches('-').len() >= 251 {
            break;
        }
    }
    let slug = slug.trim_start_matches('-');
    format!(
        "--{}--",
        if slug.is_empty() {
            "root"
        } else {
            &slug[..slug.len().min(251)]
        }
    )
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, ch)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch)
            }
        })
}

struct ReadHead {
    head: Head,
    previous: Option<Seal>,
    input: Option<Seal>,
    tools: HashMap<String, ReadTool>,
    output: Option<Seal>,
    ends_in_seed: bool,
}

impl ReadHead {
    fn confirm(&self, candidate: &Candidate) -> Result<Head, Refusal> {
        if self.head.turns == 0 || self.head.digest != candidate.seal {
            return Err(Refusal::Stale);
        }
        Ok(self.head)
    }
}

#[derive(Default)]
struct Turn {
    id: u64,
    step: u64,
    in_step: bool,
    claimed: bool,
    input: Option<Seal>,
    final_text: bool,
    output: Sha256,
    calls: HashMap<String, ReadCall>,
    tools: HashMap<String, ReadTool>,
}

struct ReadCall {
    args: String,
    seq: Option<usize>,
}

fn read_head(bytes: &[u8], identity: [u64; 2], cwd: &Path, session: &str) -> Option<ReadHead> {
    let bytes = bytes.strip_suffix(b"\n")?;
    let mut rows = bytes.split(|&b| b == b'\n');
    let header = rows.next()?;
    let h: Value = serde_json::from_slice(header).ok()?;
    if !h.as_object()?.keys().all(|k| {
        matches!(
            k.as_str(),
            "type" | "version" | "id" | "cwd" | "createdAt" | "isSeeded" | "delegationDepth"
        )
    }) || h["type"] != "session"
        || h["version"] != 4
        || h["id"] != session
        || h["isSeeded"] != false
        || h["delegationDepth"] != 0
        || h["createdAt"].as_u64()? == 0
        || !same_local_cwd(cwd, Path::new(h["cwd"].as_str()?))?
    {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"dsh-v4-envelope-v2\0");
    for part in identity {
        hash.update(part.to_le_bytes());
    }
    hash.update(header);
    hash.update(b"\n");
    let mut head = Head {
        digest: hash.clone().finalize().into(),
        turns: 0,
        resident: 0,
    };
    let mut previous = None;
    let mut input = None;
    let mut tools = HashMap::new();
    let mut output = None;
    let mut qualified_window = false;
    let mut queued: Option<Value> = None;
    let mut turn: Option<Turn> = None;
    let mut last_was_seed = false;
    let mut config = HashSet::new();
    let mut resident = 0usize;
    for (i, raw) in rows.enumerate() {
        if i >= MAX_EVENTS || raw.len() > 2 * 1024 * 1024 {
            return None;
        }
        let row: Value = serde_json::from_slice(raw).ok()?;
        if row["seq"].as_u64()? != i as u64
            || row["time"].as_u64()? == 0
            || !row.as_object()?.keys().all(|k| {
                matches!(k.as_str(), "type" | "seq" | "time" | "data" | "surfaceOp")
                    || (k == "sourceEventSeqs" && row["type"] == "tool/result")
            })
        {
            return None;
        }
        let kind = row["type"].as_str()?;
        let data = &row["data"];
        let append = matches!(
            kind,
            "user/message"
                | "system/message"
                | "developer/message"
                | "assistant/message"
                | "tool/result"
        );
        if (append && row["surfaceOp"] != "append") || (!append && row.get("surfaceOp").is_some()) {
            return None;
        }
        hash.update(raw);
        hash.update(b"\n");
        match kind {
            "permission/preset" | "sandbox/mode" | "approval/policy"
                if i < 3 && head.turns == 0 && turn.is_none() && queued.is_none() =>
            {
                let (key, value) = match kind {
                    "permission/preset" => ("preset", "workspace-write"),
                    "sandbox/mode" => ("mode", "workspace-write"),
                    _ => ("policy", "ask"),
                };
                if data != &json!({key: value}) || !config.insert(kind.to_owned()) {
                    return None;
                }
            }
            "session/end-seed"
                if head.turns > 0
                    && turn.is_none()
                    && queued.is_none()
                    && !last_was_seed
                    && data == &json!({}) => {}
            "model/selection" if turn.is_none() && queued.is_none() => {
                if data["provider"] != "deepseek-official"
                    || data["model"].as_str()?.is_empty()
                    || !data
                        .as_object()?
                        .keys()
                        .all(|k| matches!(k.as_str(), "provider" | "model" | "reasoningEffort"))
                {
                    return None;
                }
            }
            "agent/inbox/spliced" if turn.is_none() && queued.is_none() => {
                let [message] = data["inserted"].as_array()?.as_slice() else {
                    return None;
                };
                if data != &json!({"target":"next-turn", "start":0, "inserted":[message]}) {
                    return None;
                }
                user(message)?;
                queued = Some(message.clone());
            }
            "turn/start" if turn.is_none() && queued.is_some() => {
                let id = head.turns.checked_add(1)?;
                if id > MAX_TURNS || data != &json!({"turn":id}) {
                    return None;
                }
                turn = Some(Turn {
                    id,
                    ..Turn::default()
                });
            }
            "agent/inbox/spliced" => {
                let t = turn.as_mut()?;
                if t.claimed
                    || t.in_step
                    || queued.is_none()
                    || data
                        != &json!({"target":"next-turn", "start":0, "removedCount":1, "inserted":[]})
                {
                    return None;
                }
                t.claimed = true;
            }
            "turn/end" => {
                let t = turn.take()?;
                if t.in_step
                    || !t.final_text
                    || !t.calls.is_empty()
                    || queued.is_some()
                    || data != &json!({"turn":t.id, "reason":{"kind":"completed"}})
                {
                    return None;
                }
                if !qualified_window {
                    return None;
                }
                input = Some(t.input?);
                output = Some(t.output.finalize().into());
                tools = t.tools;
                previous = Some(head.digest);
                head = Head {
                    digest: hash.clone().finalize().into(),
                    turns: t.id,
                    resident,
                };
            }
            "session/title" if turn.as_ref().is_some_and(|t| t.in_step) => {
                if data["source"]["kind"] != "fallback" || data["title"].as_str()?.len() > 256 {
                    return None;
                }
            }
            "session-log-deepseek/delivery-accepted"
                if turn.as_ref().is_some_and(|t| t.in_step) =>
            {
                if data["sessionId"] != session
                    || data["sessionFormatVersion"] != 4
                    || data["throughSeq"].as_u64()? >= i as u64
                {
                    return None;
                }
            }
            _ => {
                let t = turn.as_mut().filter(|t| t.claimed)?;
                match kind {
                    "step/start"
                        if !t.in_step && data == &json!({"turn":t.id,"step":t.step + 1}) =>
                    {
                        t.step += 1;
                        t.in_step = true;
                        t.final_text = false;
                    }
                    "step/end"
                        if t.in_step
                            && t.calls.is_empty()
                            && data == &json!({"turn":t.id, "step":t.step}) =>
                    {
                        t.in_step = false
                    }
                    _ if !t.in_step => return None,
                    "user/message" if data["source"]["kind"] == "user" => {
                        let message = queued.take()?;
                        if data != &message || t.input.is_some() {
                            return None;
                        }
                        let text = user(data)?;
                        t.input = Some(input_hash(text));
                        resident = resident.checked_add(text.len())?;
                    }
                    "user/message"
                        if data["role"] == "user"
                            && matches!(
                                data["source"]["kind"].as_str()?,
                                "runtime-context" | "skill-catalog"
                            ) =>
                    {
                        let [text] = data["content"].as_array()?.as_slice() else {
                            return None;
                        };
                        if text["type"] != "text" {
                            return None;
                        }
                        resident = resident.checked_add(text["text"].as_str()?.len())?;
                    }
                    "system/message" | "developer/message" if position(t, data) => {
                        let message = &data["message"];
                        if message["role"] != kind.split_once('/')?.0
                            || !uuid(message["id"].as_str()?)
                        {
                            return None;
                        }
                        if kind == "developer/message"
                            && message["source"]["kind"] != "tool-registry"
                        {
                            return None;
                        }
                        resident = resident.checked_add(raw.len())?;
                    }
                    "request/header"
                        if data["header"]["config"]["provider"] == "deepseek-official" =>
                    {
                        if data["header"]["config"]["model"].as_str()?.is_empty() {
                            return None;
                        }
                    }
                    "request/context" if data["provider"] == "deepseek-official" => {
                        if data["contextWindow"].as_u64()? < 1_000_000 {
                            return None;
                        }
                        qualified_window = true;
                    }
                    "assistant/message"
                        if position(t, data) && t.input.is_some() && t.calls.is_empty() =>
                    {
                        let msg = &data["message"];
                        if msg["role"] != "assistant"
                            || msg["source"]["kind"] != "model"
                            || !uuid(msg["id"].as_str()?)
                        {
                            return None;
                        }
                        for block in msg["content"].as_array()? {
                            match block["type"].as_str()? {
                                "text" => {
                                    let text = block["text"].as_str()?;
                                    t.final_text |= !text.trim().is_empty();
                                    t.output.update(text.as_bytes());
                                }
                                "thinking" => {
                                    block["thinking"].as_str()?;
                                }
                                "tool-call" if block["name"] == "read" => {
                                    let id = block["id"].as_str()?;
                                    if id.is_empty()
                                        || id.len() > 256
                                        || t.calls
                                            .insert(
                                                id.into(),
                                                ReadCall {
                                                    args: block["arguments"].as_str()?.into(),
                                                    seq: None,
                                                },
                                            )
                                            .is_some()
                                        || t.tools.contains_key(id)
                                    {
                                        return None;
                                    }
                                }
                                _ => return None,
                            }
                        }
                        resident = resident.checked_add(serde_json::to_vec(msg).ok()?.len())?;
                        if !t.calls.is_empty() {
                            t.final_text = false;
                        }
                    }
                    "tool/call" if position(t, data) && data["name"] == "read" => {
                        let call = t.calls.get_mut(data["callId"].as_str()?)?;
                        if call.seq.is_some() || call.args != data["arguments"].as_str()? {
                            return None;
                        }
                        call.seq = Some(i);
                    }
                    "tool/result" if position(t, data) => {
                        let msg = &data["message"];
                        let id = msg["toolCallId"].as_str()?;
                        let call = t.calls.remove(id)?;
                        if msg["role"] != "tool"
                            || msg["source"]["kind"] != "tool"
                            || msg["source"]["callId"] != id
                            || row["sourceEventSeqs"] != json!([call.seq?])
                            || msg["isError"] != false
                            || !uuid(msg["id"].as_str()?)
                        {
                            return None;
                        }
                        let input = read_input(&serde_json::from_str(&call.args).ok()?)?;
                        let result = read_output(msg["content"].as_array()?.iter().map(|block| {
                            (block["type"] == "text")
                                .then(|| block["text"].as_str())
                                .flatten()
                        }))?;
                        t.tools.insert(id.into(), ReadTool { input, result });
                        resident = resident.checked_add(serde_json::to_vec(msg).ok()?.len())?;
                    }
                    _ => return None,
                }
            }
        }
        // rc.5 appends an empty marker at resume unless the last row was itself
        // a marker. A pre-input route change can therefore leave multiple markers.
        last_was_seed = kind == "session/end-seed";
        if resident > MAX_RESIDENT_BYTES {
            return None;
        }
    }
    (turn.is_none() && queued.is_none()).then_some(ReadHead {
        head,
        previous,
        input,
        tools,
        output,
        ends_in_seed: last_was_seed,
    })
}

fn position(t: &Turn, data: &Value) -> bool {
    data["turn"] == t.id && data["step"] == t.step
}

fn user(message: &Value) -> Option<&str> {
    let [block] = message["content"].as_array()?.as_slice() else {
        return None;
    };
    if message["role"] != "user"
        || message["source"] != json!({"kind":"user"})
        || !uuid(message["id"].as_str()?)
        || block["type"] != "text"
    {
        return None;
    }
    block["text"]
        .as_str()
        .filter(|s| s.len() <= crate::MAX_TEXT && !s.trim().is_empty())
}
