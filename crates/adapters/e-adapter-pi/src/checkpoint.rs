use std::{collections::HashMap, io::Read, path::PathBuf};

use e_runtime::{NativeCompaction, NativeCompactionSummary, NativeCompactionText};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{framing::DEFAULT_MAX_RECORD_BYTES, protocol::RpcRecord, session_index};

pub(super) struct Location {
    pub directory: PathBuf,
    pub cwd: PathBuf,
    pub file: String,
    pub session: String,
}

pub(super) async fn completed(
    record: &RpcRecord,
    location: Option<Location>,
) -> Option<Completion> {
    if record.kind != "compaction_end"
        || record.bool("aborted") != Some(false)
        || record.string("errorMessage").is_some()
    {
        return None;
    }
    let result = record.field("result")?.as_object()?;
    let matching = result
        .get("summary")
        .and_then(Value::as_str)
        .zip(result.get("firstKeptEntryId").and_then(Value::as_str));
    if let Some(((summary, kept), location)) = matching.zip(location) {
        let (summary, kept) = (summary.to_owned(), kept.to_owned());
        if let Ok(Some(evidence)) =
            tokio::task::spawn_blocking(move || inspect(location, &kept, &summary)).await
        {
            return Some(evidence);
        }
    }
    Some(Completion::Current(NativeCompaction {
        identity: Some(Sha256::digest(serde_json::to_vec(result).ok()?).into()),
        reusable: None,
    }))
}

pub(super) enum Completion {
    Current(NativeCompaction),
    Superseded,
}

fn inspect(location: Location, kept: &str, summary: &str) -> Option<Completion> {
    let file =
        session_index::verify_local_session(&location.directory, &location.cwd, &location.file)?;
    if file.id != location.session {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file.path)
        .ok()?
        .take(DEFAULT_MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > DEFAULT_MAX_RECORD_BYTES {
        return None;
    }
    // A writer may already be appending the next unrelated entry.
    let end = bytes.iter().rposition(|byte| *byte == b'\n')?;
    let mut lines = bytes[..end].split(|byte| *byte == b'\n');
    lines.next()?;
    let mut entries = HashMap::new();
    let mut target = None;
    let mut leaf = None;
    for line in lines {
        let entry: Value = serde_json::from_slice(line).ok()?;
        let id = entry["id"].as_str()?.to_owned();
        if entry["type"] == "compaction"
            && entry["firstKeptEntryId"] == kept
            && entry["summary"] == summary
            && target.replace(id.clone()).is_some()
        {
            return None;
        }
        leaf = Some(id.clone());
        if entries.insert(id, entry).is_some() {
            return None;
        }
    }
    let id = target?;
    let mut cursor = entries.get(&leaf?)?;
    for _ in 0..entries.len() {
        if cursor["type"] == "compaction" {
            if cursor["id"] != id {
                return Some(Completion::Superseded);
            }
            let identity = Some(identity(&file.id, cursor)?);
            let reusable = qualify(&entries, &file.id, &id, kept, summary);
            return Some(Completion::Current(NativeCompaction { identity, reusable }));
        }
        if cursor["parentId"].is_null() {
            return Some(Completion::Superseded);
        }
        cursor = entries.get(cursor["parentId"].as_str()?)?;
    }
    None
}

pub(super) fn identity(session: &str, entry: &Value) -> Option<[u8; 32]> {
    let key = (
        "pi",
        session,
        entry["id"].as_str()?,
        entry["firstKeptEntryId"].as_str()?,
        entry["summary"].as_str()?,
    );
    Some(Sha256::digest(serde_json::to_vec(&key).ok()?).into())
}

fn qualify(
    entries: &HashMap<String, Value>,
    session: &str,
    id: &str,
    kept: &str,
    summary: &str,
) -> Option<NativeCompactionSummary> {
    let entry = entries.get(id)?;
    if entry.get("fromHook").is_some_and(|value| value != false) || summary.trim().is_empty() {
        return None;
    }
    let mut branch = Vec::new();
    let mut cursor = entry;
    while !cursor["parentId"].is_null() {
        cursor = entries.get(cursor["parentId"].as_str()?)?;
        if branch.len() == entries.len() {
            return None;
        }
        branch.push(cursor);
    }
    branch.reverse();
    let cut = branch.iter().position(|entry| entry["id"] == kept)?;
    let retained_user = branch[cut..]
        .iter()
        .copied()
        .find(|entry| !metadata(entry))?;
    if retained_user["type"] != "message" || retained_user["message"]["role"] != "user" {
        return None;
    }
    let retained_user = format!("pi:{}", retained_user["message"]["timestamp"].as_u64()?);
    let prior = branch
        .iter()
        .rposition(|entry| entry["type"] == "compaction");
    let (start, prior) = if let Some(prior) = prior {
        let previous = branch[prior];
        let previous_kept = previous["firstKeptEntryId"].as_str()?;
        let start = branch
            .iter()
            .position(|entry| entry["id"] == previous_kept)?;
        (
            start,
            Some((
                identity(session, previous)?,
                previous["summary"].as_str()?.to_owned(),
            )),
        )
    } else {
        (0, None)
    };
    // Edits can change the projected contribution of entries on either side of the raw cut.
    if branch.iter().any(|entry| {
        matches!(
            entry["type"].as_str(),
            Some("context_edit" | "branch_summary")
        )
    }) {
        return None;
    }
    let mut prefix = Vec::new();
    for entry in branch.get(start..cut)? {
        // Pi excludes persisted system prompt state from its compaction inference.
        if metadata(entry)
            || entry["type"] == "compaction"
            || (entry["type"] == "message" && entry["message"]["role"] == "system")
        {
            continue;
        }
        if entry["type"] != "message" {
            return None;
        }
        let message = &entry["message"];
        let user = match message["role"].as_str()? {
            "user" => true,
            "assistant" if message["stopReason"] == "stop" => false,
            _ => return None,
        };
        let text = if let Some(text) = message["content"].as_str() {
            text.to_owned()
        } else {
            let mut text = String::new();
            for block in message["content"].as_array()? {
                if block["type"] != "text" {
                    return None;
                }
                text.push_str(block["text"].as_str()?);
            }
            text
        };
        if text.is_empty() {
            return None;
        }
        prefix.push(NativeCompactionText { user, text });
    }
    (!prefix.is_empty()).then(|| NativeCompactionSummary {
        text: summary.to_owned(),
        retained_user,
        prior,
        prefix,
    })
}

fn metadata(entry: &Value) -> bool {
    matches!(
        entry["type"].as_str(),
        Some("model_change" | "thinking_level_change" | "session_info" | "label")
    )
}
