//! Immutable, bounded on-disk snapshots of tool call/result facts.
//!
//! Layout: `<root>/snapshots/<conversation>/<id>.blob`, where every path
//! component is a server-generated 32-character lowercase hex ID. Only
//! `TimelineFact::ToolCall` and `TimelineFact::ToolResult` may be stored.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::agent::TimelineFact;

/// Upper bound for a single snapshot blob.
pub const MAX_BLOB_BYTES: u64 = 32 * 1024 * 1024;
const PUBLICATION_GRACE: Duration = Duration::from_millis(500);
const CHUNK: usize = 64 * 1024;
const SNAPSHOTS_DIR: &str = "snapshots";
const BLOB_EXT: &str = "blob";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolSnapshot {
    pub conversation: String,
    pub call: Option<String>,
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_call: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Captured<T = TimelineFact> {
    fact: T,
    payload: serde_json::Value,
}

impl ToolSnapshot {
    /// Loads the referenced call, then the result when present. Use a blocking
    /// worker: live descriptors can arrive just before atomic publication.
    pub fn load(&self, state_root: &Path, conversation: &str) -> io::Result<Vec<TimelineFact>> {
        validate_id(conversation)?;
        if self.conversation != conversation {
            return Err(invalid("snapshot belongs to another conversation"));
        }
        let deadline = Instant::now() + PUBLICATION_GRACE;
        let mut facts = Vec::with_capacity(2);
        let mut call_id = None;
        if let Some(id) = &self.call {
            let (fact, _) = read(state_root, conversation, id, deadline)?;
            match &fact {
                TimelineFact::ToolCall(activity) => call_id = Some(activity.id.clone()),
                _ => return Err(invalid("call snapshot is not a tool call")),
            }
            facts.push(fact);
        }
        if let Some(id) = &self.result {
            let (fact, _) = read(state_root, conversation, id, deadline)?;
            match &fact {
                TimelineFact::ToolResult { activity_id, .. } => {
                    if call_id.as_ref().is_some_and(|call| call != activity_id) {
                        return Err(invalid("result snapshot does not match its call"));
                    }
                }
                _ => return Err(invalid("result snapshot is not a tool result")),
            }
            facts.push(fact);
        }
        Ok(facts)
    }

    /// Read a private field without waiting for publication (history and service requests).
    pub fn load_field(
        &self,
        root: &Path,
        conversation: &str,
        result: bool,
    ) -> io::Result<(TimelineFact, Option<serde_json::Value>)> {
        self.field(root, conversation, result, Instant::now())
    }

    /// For a live client on a blocking worker, allow a brief publication race.
    pub fn load_live_field(
        &self,
        root: &Path,
        conversation: &str,
        result: bool,
    ) -> io::Result<(TimelineFact, Option<serde_json::Value>)> {
        self.field(
            root,
            conversation,
            result,
            Instant::now() + PUBLICATION_GRACE,
        )
    }

    fn field(
        &self,
        root: &Path,
        conversation: &str,
        result: bool,
        deadline: Instant,
    ) -> io::Result<(TimelineFact, Option<serde_json::Value>)> {
        validate_id(conversation)?;
        if self.conversation != conversation {
            return Err(invalid("snapshot belongs to another conversation"));
        }
        let id = if result {
            self.result.as_ref()
        } else {
            self.raw_call.as_ref().or(self.call.as_ref())
        };
        let field = read(
            root,
            conversation,
            id.ok_or_else(|| not_found("snapshot field missing"))?,
            deadline,
        )?;
        if result != matches!(&field.0, TimelineFact::ToolResult { .. }) {
            return Err(invalid("snapshot field has the wrong fact kind"));
        }
        Ok(field)
    }
}

/// Atomically publishes an immutable blob. Re-writing identical bytes is a
/// no-op; differing content fails with `AlreadyExists`.
pub fn write(root: &Path, conversation: &str, id: &str, fact: &TimelineFact) -> io::Result<()> {
    write_capture(root, conversation, id, fact, None)
}

pub fn write_capture(
    root: &Path,
    conversation: &str,
    id: &str,
    fact: &TimelineFact,
    payload: Option<serde_json::Value>,
) -> io::Result<()> {
    validate_id(conversation)?;
    validate_id(id)?;
    if !storable(fact) {
        return Err(invalid(
            "only tool call and tool result facts may be stored",
        ));
    }
    let bytes = match payload {
        Some(payload) => serde_json::to_vec(&Captured { fact, payload }),
        None => serde_json::to_vec(fact),
    }
    .map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_BLOB_BYTES {
        return Err(invalid("snapshot exceeds size limit"));
    }
    let dir = ensure_dir(&ensure_dir(root, SNAPSHOTS_DIR)?, conversation)?;
    let target = dir.join(format!("{id}.{BLOB_EXT}"));
    if let Some(meta) = probe(&target)? {
        ensure_regular(&meta)?;
        return if read_bounded(&target)? == bytes {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "snapshot already exists",
            ))
        };
    }

    let tmp = dir.join(format!(".{id}.{}.tmp", unique_suffix()));
    let result = (|| {
        let mut file = create_private(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        // hard_link fails if the target exists, so publication never overwrites.
        match fs::hard_link(&tmp, &target) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if read_bounded(&target)? == bytes {
                    Ok(())
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    })();
    let _ = fs::remove_file(&tmp);
    result?;
    sync_dir(&dir);
    Ok(())
}

/// Removes every snapshot of a conversation. Missing directories succeed.
pub fn remove_conversation(root: &Path, conversation: &str) -> io::Result<()> {
    validate_id(conversation)?;
    let Some(snapshots) = checked_dir(root, SNAPSHOTS_DIR)? else {
        return Ok(());
    };
    let Some(dir) = checked_dir(&snapshots, conversation)? else {
        return Ok(());
    };
    // Entries are removed individually without following links; a link inside
    // the directory is unlinked, never traversed.
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.is_dir() && !is_link(&meta) {
            return Err(invalid("unexpected directory in snapshot store"));
        }
        remove_entry(&entry.path(), &meta)?;
    }
    fs::remove_dir(&dir)
}

fn read(
    root: &Path,
    conversation: &str,
    id: &str,
    deadline: Instant,
) -> io::Result<(TimelineFact, Option<serde_json::Value>)> {
    let mut delay = Duration::from_millis(2);
    loop {
        match read_capture(root, conversation, id) {
            Err(err) if err.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                std::thread::sleep(delay.min(deadline.saturating_duration_since(Instant::now())));
                delay = (delay * 2).min(Duration::from_millis(64));
            }
            result => return result,
        }
    }
}

fn read_capture(
    root: &Path,
    conversation: &str,
    id: &str,
) -> io::Result<(TimelineFact, Option<serde_json::Value>)> {
    validate_id(id)?;
    let snapshots =
        checked_dir(root, SNAPSHOTS_DIR)?.ok_or_else(|| not_found("snapshot store missing"))?;
    let dir =
        checked_dir(&snapshots, conversation)?.ok_or_else(|| not_found("conversation missing"))?;
    let path = dir.join(format!("{id}.{BLOB_EXT}"));
    let bytes = read_bounded(&path)?;
    let (fact, payload) = match serde_json::from_slice::<Captured>(&bytes) {
        Ok(captured) => (captured.fact, Some(captured.payload)),
        Err(_) => (serde_json::from_slice(&bytes).map_err(invalid_from)?, None),
    };
    if !storable(&fact) {
        return Err(invalid("stored snapshot has a forbidden fact kind"));
    }
    Ok((fact, payload))
}

fn storable(fact: &TimelineFact) -> bool {
    matches!(
        fact,
        TimelineFact::ToolCall(_) | TimelineFact::ToolResult { .. }
    )
}

/// Reads a regular, non-link file in chunks, refusing anything over the cap.
fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = open_nofollow(path)?;
    let meta = file.metadata()?;
    ensure_regular(&meta)?;
    if meta.len() > MAX_BLOB_BYTES {
        return Err(invalid("snapshot exceeds size limit"));
    }
    let mut out = Vec::with_capacity(meta.len() as usize);
    let mut limited = file.take(MAX_BLOB_BYTES + 1);
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = limited.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > MAX_BLOB_BYTES {
            return Err(invalid("snapshot exceeds size limit"));
        }
    }
    Ok(out)
}

fn validate_id(id: &str) -> io::Result<()> {
    if id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(invalid("snapshot IDs must be 32 lowercase hex characters"))
    }
}

fn probe(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn checked_dir(parent: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let path = parent.join(name);
    match probe(&path)? {
        None => Ok(None),
        Some(meta) if meta.is_dir() && !is_link(&meta) => Ok(Some(path)),
        Some(_) => Err(invalid("snapshot path is not a plain directory")),
    }
}

fn ensure_dir(parent: &Path, name: &str) -> io::Result<PathBuf> {
    if let Some(path) = checked_dir(parent, name)? {
        return Ok(path);
    }
    let path = parent.join(name);
    match create_private_dir(&path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    checked_dir(parent, name)?.ok_or_else(|| not_found("snapshot directory vanished"))
}

fn ensure_regular(meta: &fs::Metadata) -> io::Result<()> {
    if meta.is_file() && !is_link(meta) {
        Ok(())
    } else {
        Err(invalid("snapshot is not a regular file"))
    }
}

#[cfg(windows)]
fn is_link(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(windows)]
fn remove_entry(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    // Directory junctions/symlinks must be removed as directories (the link only).
    if meta.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_entry(path: &Path, _meta: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

#[cfg(windows)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(unix)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_nofollow(path: &Path) -> io::Result<File> {
    if let Some(meta) = probe(path)? {
        ensure_regular(&meta)?;
    }
    File::open(path)
}

fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::DirBuilder::new().create(path)
}

#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Ok(file) = File::open(dir) {
        let _ = file.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn invalid_from(err: serde_json::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, err)
}

fn not_found(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{ActivityState, ToolActivity, ToolCapability};

    const CONV: &str = "0123456789abcdef0123456789abcdef";
    const CALL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const RESULT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn call(id: &str) -> TimelineFact {
        TimelineFact::ToolCall(ToolActivity {
            metadata: None,
            id: id.into(),
            capability: ToolCapability::Read,
            label: "read".into(),
            summary: String::new(),
            state: ActivityState::Running,
            reference: None,
            items: Vec::new(),
            preview: None,
        })
    }

    fn result(id: &str, output: &str) -> TimelineFact {
        TimelineFact::ToolResult {
            activity_id: id.into(),
            output: output.into(),
            state: ActivityState::Success,
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: None,
            mutation_hunks: Vec::new(),
        }
    }

    fn snapshot() -> ToolSnapshot {
        ToolSnapshot {
            conversation: CONV.into(),
            call: Some(CALL.into()),
            result: Some(RESULT.into()),
            raw_call: None,
        }
    }

    #[test]
    fn round_trip_is_immutable_and_removable() {
        let root = tempfile::tempdir().unwrap();
        let args = serde_json::json!({"body":"exact input"});
        write_capture(root.path(), CONV, CALL, &call("t1"), Some(args.clone())).unwrap();
        assert_eq!(
            snapshot().load_field(root.path(), CONV, false).unwrap(),
            (call("t1"), Some(args))
        );
        let changed = write_capture(
            root.path(),
            CONV,
            CALL,
            &call("t1"),
            Some(serde_json::json!({"body":"different"})),
        )
        .unwrap_err();
        assert_eq!(changed.kind(), io::ErrorKind::AlreadyExists);
        write(root.path(), CONV, RESULT, &result("t1", "ok")).unwrap();
        write(root.path(), CONV, RESULT, &result("t1", "ok")).unwrap();
        let err = write(root.path(), CONV, RESULT, &result("t1", "changed")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);

        let facts = snapshot().load(root.path(), CONV).unwrap();
        assert_eq!(facts, vec![call("t1"), result("t1", "ok")]);

        remove_conversation(root.path(), CONV).unwrap();
        remove_conversation(root.path(), CONV).unwrap();
        assert!(snapshot().load(root.path(), CONV).is_err());
    }

    #[test]
    fn rejects_bad_ids_kinds_ownership_and_mismatches() {
        let root = tempfile::tempdir().unwrap();
        for bad in ["../x", "ABCDEF0123456789abcdef0123456789", "abc", ""] {
            assert!(write(root.path(), bad, CALL, &call("t")).is_err());
            assert!(write(root.path(), CONV, bad, &call("t")).is_err());
        }
        assert!(write(root.path(), CONV, CALL, &TimelineFact::RunStarted).is_err());
        let wrapped = TimelineFact::ToolSnapshot {
            fact: Box::new(call("t")),
            snapshot: snapshot(),
        };
        assert!(write(root.path(), CONV, CALL, &wrapped).is_err());

        write(root.path(), CONV, CALL, &call("t1")).unwrap();
        write(root.path(), CONV, RESULT, &result("other", "x")).unwrap();
        assert!(snapshot().load(root.path(), CONV).is_err());
        let other = "ffffffffffffffffffffffffffffffff";
        assert!(snapshot().load(root.path(), other).is_err());
        let swapped = ToolSnapshot {
            conversation: CONV.into(),
            call: Some(RESULT.into()),
            result: None,
            raw_call: None,
        };
        assert!(swapped.load(root.path(), CONV).is_err());
    }

    #[test]
    fn rejects_oversized_and_forbidden_blobs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(SNAPSHOTS_DIR).join(CONV);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{CALL}.{BLOB_EXT}"));
        File::create(&path)
            .unwrap()
            .set_len(MAX_BLOB_BYTES + 1)
            .unwrap();
        let only_call = ToolSnapshot {
            conversation: CONV.into(),
            call: Some(CALL.into()),
            result: None,
            raw_call: None,
        };
        assert!(only_call.load(root.path(), CONV).is_err());
        fs::write(
            &path,
            serde_json::to_vec(&TimelineFact::RunStarted).unwrap(),
        )
        .unwrap();
        assert!(only_call.load(root.path(), CONV).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_directories() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join(SNAPSHOTS_DIR)).unwrap();
        assert!(write(root.path(), CONV, CALL, &call("t")).is_err());
        assert!(remove_conversation(root.path(), CONV).is_err());
    }
}
