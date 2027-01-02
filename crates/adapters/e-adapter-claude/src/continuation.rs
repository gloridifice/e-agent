use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{self, Read},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    time::Duration,
};

use e_runtime::{BackendId, NativeContinuation, ParentContinuity};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::transport::text;

pub(super) const VERSION: &str = "2.1.185";
const MAX_LOG: usize = 8 * 1024 * 1024;
const MAX_TURNS: usize = 1024;
const MAX_PEERS: usize = 4096;
const FLUSH: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy)]
pub(super) enum Refusal {
    Stale,
    Unverified,
}
use Refusal::{Stale, Unverified};

type Result<T> = std::result::Result<T, Refusal>;

pub(super) fn reference(session: &str) -> NativeContinuation {
    NativeContinuation {
        backend: BackendId::Claude,
        resume_ref: session.into(),
        source_id: session.into(),
    }
}

pub(super) fn valid_reference(candidate: &NativeContinuation) -> bool {
    uuid(&candidate.source_id) && *candidate == reference(&candidate.source_id)
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

#[derive(Clone)]
pub(super) struct Layout {
    root: PathBuf,
    cwd: PathBuf,
    cwd_wire: String,
    session: String,
    transcript: PathBuf,
}

impl Layout {
    pub(super) fn resolve(cwd: &Path, session: &str) -> Option<Self> {
        let root = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".claude")))?;
        if !root.is_absolute() || !uuid(session) {
            return None;
        }
        root.to_str()?;
        let cwd_wire = cwd.to_str()?;
        #[cfg(windows)]
        let cwd_wire = cwd_wire.strip_prefix(r"\\?\").unwrap_or(cwd_wire);
        #[cfg(windows)]
        if !cwd_wire.as_bytes().get(1..3).is_some_and(|b| b == b":\\") {
            return None;
        }
        // This release slugs UTF-16 code units, with a separate long-path scheme.
        let slug: String = cwd_wire
            .encode_utf16()
            .take(201)
            .map(|unit| match u8::try_from(unit) {
                Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
                _ => '-',
            })
            .collect();
        if slug.len() > 200 {
            return None;
        }
        let transcript = root
            .join("projects")
            .join(slug)
            .join(format!("{session}.jsonl"));
        Some(Self {
            root,
            cwd: cwd.into(),
            cwd_wire: cwd_wire.into(),
            session: session.into(),
            transcript,
        })
    }

    pub(super) async fn before_resume(&self) -> Result<Head> {
        let layout = self.clone();
        tokio::task::spawn_blocking(move || {
            layout.peers(None)?;
            let snapshot = layout.snapshot();
            layout.peers(None)?;
            Ok(snapshot?.head)
        })
        .await
        .map_err(|_| Unverified)?
    }

    pub(super) async fn await_registration(&self, pid: u32, expected: Option<Head>) -> Result<()> {
        // SDK initialize can finish before the CLI has registered its process.
        let until = tokio::time::Instant::now() + Duration::from_secs(2);
        tokio::time::timeout_at(until, async {
            loop {
                match self.confirm(pid, expected).await {
                    Err(Unverified) => tokio::time::sleep(Duration::from_millis(25)).await,
                    result => return result,
                }
            }
        })
        .await
        .unwrap_or(Err(Unverified))
    }

    async fn confirm(&self, pid: u32, expected: Option<Head>) -> Result<()> {
        let layout = self.clone();
        tokio::task::spawn_blocking(move || {
            layout.peers(Some(pid))?;
            if let Some(expected) = expected {
                let snapshot = layout.snapshot();
                layout.peers(Some(pid))?;
                if snapshot?.head != expected {
                    return Err(Stale);
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| Unverified)?
    }

    fn peers(&self, owner: Option<u32>) -> Result<()> {
        let directory = self.root.join("sessions");
        let entries = match directory_entries(&directory) {
            Ok(entries) => entries,
            Err(_) => return Err(Unverified),
        };
        let mut confirmed = false;
        for (index, entry) in entries.enumerate() {
            if index >= MAX_PEERS {
                return Err(Unverified);
            }
            let entry = entry.map_err(|_| Unverified)?;
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|p| *p > 0 && *p <= i32::MAX as u32)
            else {
                continue;
            };
            // Registry records, never transcript files belonging to other sessions.
            let (bytes, _) = match file(&entry.path(), 32 * 1024) {
                Ok(record) => record,
                Err(_) if !alive(pid)? => continue,
                Err(_) => return Err(Unverified),
            };
            let record: Value = serde_json::from_slice(&bytes).map_err(|_| Unverified)?;
            if owner != Some(pid) && text(&record, "sessionId") != Some(&self.session) {
                continue;
            }
            if !alive(pid)? {
                continue;
            }
            if record["pid"].as_u64() != Some(pid.into()) {
                return Err(Unverified);
            }
            if owner == Some(pid) {
                confirmed = text(&record, "sessionId") == Some(&self.session)
                    && text(&record, "version") == Some(VERSION)
                    && text(&record, "entrypoint") == Some("sdk-cli")
                    && text(&record, "kind") == Some("interactive")
                    && text(&record, "cwd")
                        .and_then(|cwd| Path::new(cwd).canonicalize().ok())
                        .as_ref()
                        == Some(&self.cwd);
                if !confirmed {
                    return Err(Unverified);
                }
            } else if text(&record, "sessionId") == Some(&self.session) {
                // A writer with the same UUID is not known idle even if its file is unchanged.
                return Err(Unverified);
            }
        }
        if owner.is_some() && !confirmed {
            return Err(Unverified);
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<Snapshot> {
        for path in [
            self.transcript.with_extension(""),
            self.root.join("tasks").join(&self.session),
        ] {
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(Unverified), // no qualified subagent or task state
            }
        }
        let (bytes, metadata) = file(&self.transcript, MAX_LOG).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::FileTooLarge => Stale,
            _ => Unverified,
        })?;
        let bytes = bytes.strip_suffix(b"\n").ok_or(Stale)?;
        let identity = identity(&metadata).ok_or(Unverified)?;
        let mut hash = Sha256::new();
        let mut previous = None;
        let mut last: Option<Turn> = None;
        let mut ids = HashSet::new();
        let mut leaf = None;
        let mut phase = 0;
        let mut turns = 0;
        let mut prompt = [0; 32];
        let mut user = String::new();
        for line in bytes.split(|b| *b == b'\n') {
            let row: Value = serde_json::from_slice(line).map_err(|_| Stale)?;
            if text(&row, "sessionId") != Some(&self.session) {
                return Err(Stale);
            }
            let kind = text(&row, "type").ok_or(Stale)?;
            match (phase, kind) {
                // The native exit path writes picker metadata after idle. It is not context.
                (0, "mode")
                    if row == json!({"type":"mode", "mode":"normal", "sessionId":self.session}) =>
                {
                    continue;
                }
                (0, "last-prompt")
                    if last.as_ref().is_some_and(|turn| {
                        text(&row, "leafUuid") == Some(&turn.assistant)
                            && text(&row, "lastPrompt").is_some()
                            && row.as_object().is_some_and(|fields| fields.len() == 4)
                    }) =>
                {
                    continue;
                }
                (0, "queue-operation") if text(&row, "operation") == Some("enqueue") => {
                    prompt = digest_text(text(&row, "content").ok_or(Stale)?);
                    phase = 1;
                }
                (1, "queue-operation") if text(&row, "operation") == Some("dequeue") => phase = 2,
                (2, "user") | (3, "attachment" | "assistant") => {
                    let id = text(&row, "uuid").filter(|id| uuid(id)).ok_or(Stale)?;
                    if row["parentUuid"] != json!(leaf)
                        || row["isSidechain"] != false
                        || text(&row, "version") != Some(VERSION)
                        || text(&row, "entrypoint") != Some("sdk-cli")
                        || text(&row, "cwd") != Some(&self.cwd_wire)
                        || !ids.insert(id.to_owned())
                    {
                        return Err(Stale);
                    }
                    leaf = Some(id.to_owned());
                    let message = &row["message"];
                    match kind {
                        "user"
                            if text(&row, "promptSource") == Some("sdk")
                                && text(message, "role") == Some("user")
                                && text(message, "content").map(digest_text) == Some(prompt) =>
                        {
                            user = id.into();
                            phase = 3;
                        }
                        "attachment"
                            if matches!(
                                text(&row["attachment"], "type"),
                                Some("agent_listing_delta" | "skill_listing")
                            ) => {}
                        "assistant"
                            if text(message, "role") == Some("assistant")
                                && text(message, "stop_reason") == Some("end_turn") =>
                        {
                            last = Some(Turn {
                                user: std::mem::take(&mut user),
                                prompt,
                                assistant: id.into(),
                                message: text(message, "id")
                                    .filter(|id| crate::valid_id(id))
                                    .ok_or(Stale)?
                                    .into(),
                                answer: digest_text(single_text(message).ok_or(Stale)?),
                            });
                            turns += 1;
                            if turns > MAX_TURNS {
                                return Err(Stale);
                            }
                            phase = 0;
                        }
                        _ => return Err(Stale),
                    }
                }
                _ => return Err(Stale),
            }
            hash.update(line);
            hash.update(b"\n");
            if phase == 0 {
                let head = Head {
                    digest: hash.clone().finalize().into(),
                    identity,
                    turns,
                };
                previous = Some((previous.map(|(_, head)| head), head));
            }
        }
        let (previous, head) = previous.filter(|_| phase == 0).ok_or(Stale)?;
        Ok(Snapshot {
            previous,
            head,
            last: last.ok_or(Stale)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Head {
    digest: [u8; 32],
    identity: [u64; 2],
    turns: usize,
}

#[derive(Clone)]
pub(super) struct Scope {
    layout: Layout,
    pid: u32,
    scope: [u8; 32],
}

pub(super) fn account(init: &Value) -> Option<Value> {
    let account = &init["account"];
    if text(account, "apiProvider") != Some("firstParty") {
        return None;
    }
    let endpoint = std::env::var("ANTHROPIC_BASE_URL").ok();
    match endpoint.as_deref() {
        Some(url) if url != "https://api.anthropic.com" => {
            let address: SocketAddrV4 = url.strip_prefix("http://")?.parse().ok()?;
            if !address.ip().is_loopback()
                || text(account, "tokenSource") != Some("none")
                || text(account, "apiKeySource") != Some("ANTHROPIC_API_KEY")
            {
                return None;
            }
            Some(json!({"loopback":url}))
        }
        _ => {
            let email = text(account, "email").filter(|v| !v.is_empty() && v.len() <= 512)?;
            let organization =
                text(account, "organization").filter(|v| !v.is_empty() && v.len() <= 512)?;
            let source = text(account, "tokenSource").filter(|v| *v == "claude.ai")?;
            if text(account, "apiKeySource").is_some_and(|s| s != "none") {
                return None;
            }
            Some(json!({"email":email,"organization":organization,"tokenSource":source}))
        }
    }
}

impl Scope {
    pub(super) fn new(
        layout: Layout,
        pid: u32,
        profile: &Value,
        account: &Value,
        guidance: &str,
    ) -> Self {
        let scope = ParentContinuity::digest(
            &serde_json::to_vec(&json!([
                "claude-sdk-text-v1",
                VERSION,
                layout.root,
                layout.cwd_wire,
                layout.session,
                profile,
                account,
                guidance
            ]))
            .expect("serializable Claude proof scope"),
        );
        Self { layout, pid, scope }
    }

    pub(super) fn seal(&self, head: Head) -> [u8; 32] {
        let mut bytes = Vec::with_capacity(88);
        bytes.extend(self.scope);
        bytes.extend(head.digest);
        bytes.extend((head.turns as u64).to_le_bytes());
        for id in head.identity {
            bytes.extend(id.to_le_bytes());
        }
        ParentContinuity::digest(&bytes)
    }

    pub(super) async fn check(&self, head: Head) -> Result<()> {
        self.layout.confirm(self.pid, Some(head)).await
    }
}

struct Snapshot {
    previous: Option<Head>,
    head: Head,
    last: Turn,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Turn {
    user: String,
    prompt: [u8; 32],
    assistant: String,
    message: String,
    answer: [u8; 32],
}

#[derive(Clone)]
pub(super) struct Answer {
    assistant: String,
    message: String,
    text: [u8; 32],
}

impl Answer {
    pub(super) fn read(frame: &Value) -> Option<Self> {
        if !frame["parent_tool_use_id"].is_null() {
            return None;
        }
        let message = &frame["message"];
        Some(Self {
            assistant: text(frame, "uuid").filter(|id| uuid(id))?.into(),
            message: text(message, "id").filter(|id| crate::valid_id(id))?.into(),
            text: digest_text(single_text(message)?),
        })
    }

    pub(super) fn finish(&self, input_id: &str, input: &str, result: &Value) -> Option<Turn> {
        (text(result, "stop_reason") == Some("end_turn")
            && result["num_turns"] == 1
            && text(result, "result").map(digest_text) == Some(self.text))
        .then(|| Turn {
            user: input_id.into(),
            prompt: digest_text(input),
            assistant: self.assistant.clone(),
            message: self.message.clone(),
            answer: self.text,
        })
    }
}

#[derive(Clone)]
pub(super) struct Advance {
    pub scope: Scope,
    pub base: Option<Head>,
    pub turn: Turn,
}

impl Advance {
    pub(super) async fn persisted(self) -> Option<(Head, [u8; 32])> {
        let deadline = tokio::time::Instant::now() + FLUSH;
        tokio::time::timeout_at(deadline, async move {
            loop {
                let Self { scope, base, turn } = self.clone();
                let proof = tokio::task::spawn_blocking(move || {
                    let snapshot = scope.layout.snapshot().ok()?;
                    if snapshot.previous != base || snapshot.last != turn {
                        return None;
                    }
                    scope.layout.peers(Some(scope.pid)).ok()?;
                    Some((snapshot.head, scope.seal(snapshot.head)))
                })
                .await
                .ok()
                .flatten();
                if proof.is_some() {
                    return proof;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .ok()
        .flatten()
    }
}

fn single_text(message: &Value) -> Option<&str> {
    let [block] = message["content"].as_array()?.as_slice() else {
        return None;
    };
    (text(block, "type") == Some("text"))
        .then(|| text(block, "text"))
        .flatten()
}

fn digest_text(text: &str) -> [u8; 32] {
    ParentContinuity::digest(text.as_bytes())
}

fn invalid_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unverified Claude native file")
}

fn directory_entries(path: &Path) -> io::Result<fs::ReadDir> {
    directory(path)?;
    fs::read_dir(path)
}

fn directory(path: &Path) -> io::Result<()> {
    // Check each directory component; symlinks/junctions must not redirect proof reads.
    for path in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if path.as_os_str().is_empty() {
            return Err(invalid_file());
        }
        if path.parent().is_none() {
            continue;
        }
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_dir() || redirected(&meta) {
            return Err(invalid_file());
        }
    }
    Ok(())
}

fn file(path: &Path, limit: usize) -> io::Result<(Vec<u8>, Metadata)> {
    directory(path.parent().ok_or_else(invalid_file)?)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || redirected(&meta) {
        return Err(invalid_file());
    }
    if meta.len() > limit as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let file = File::open(path)?;
    let same = |other: &Metadata| {
        other.is_file()
            && !redirected(other)
            && meta.len() == other.len()
            && identity(&meta).is_some_and(|id| identity(other) == Some(id))
            && meta
                .modified()
                .ok()
                .is_some_and(|t| other.modified().ok() == Some(t))
    };
    if !same(&file.metadata()?) {
        return Err(invalid_file());
    }
    let mut bytes = Vec::new();
    (&file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len()
        || !same(&file.metadata()?)
        || !same(&fs::symlink_metadata(path)?)
    {
        return Err(invalid_file());
    }
    Ok((bytes, meta))
}

fn redirected(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        } // FILE_ATTRIBUTE_REPARSE_POINT
    }
    meta.file_type().is_symlink()
}

#[cfg(unix)]
fn identity(meta: &Metadata) -> Option<[u64; 2]> {
    use std::os::unix::fs::MetadataExt;
    Some([meta.dev(), meta.ino()])
}

#[cfg(windows)]
fn identity(meta: &Metadata) -> Option<[u64; 2]> {
    use std::os::windows::fs::MetadataExt;
    let created = meta.creation_time();
    (created != 0).then_some([created, 0])
}

#[cfg(unix)]
fn alive(pid: u32) -> Result<bool> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // Signal zero only checks existence; it never delivers a signal.
    if unsafe { kill(pid as i32, 0) } == 0 {
        return Ok(true);
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(3) => Ok(false), // ESRCH
        _ => Err(Unverified),
    }
}

#[cfg(windows)]
fn alive(pid: u32) -> Result<bool> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, ms: u32) -> u32;
    }
    // SYNCHRONIZE is sufficient for a read-only exit test.
    let raw = unsafe { OpenProcess(0x00100000, 0, pid) };
    if raw.is_null() {
        return match io::Error::last_os_error().raw_os_error() {
            Some(87) => Ok(false), // ERROR_INVALID_PARAMETER: PID no longer exists
            _ => Err(Unverified),
        };
    }
    let result = unsafe { WaitForSingleObject(raw, 0) };
    drop(unsafe { OwnedHandle::from_raw_handle(raw) });
    match result {
        0 => Ok(false),  // WAIT_OBJECT_0
        258 => Ok(true), // WAIT_TIMEOUT
        _ => Err(Unverified),
    }
}
