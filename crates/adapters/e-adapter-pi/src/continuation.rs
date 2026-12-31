use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    path::Path,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{checkpoint, framing::DEFAULT_MAX_RECORD_BYTES, session_index};

type Hash = [u8; 32];

pub struct Advance {
    pub prior: Option<Hash>,
    pub user: Option<Hash>,
    pub steering: Vec<Hash>,
    pub callback: Option<Hash>,
    pub compaction: Option<Hash>,
}

pub struct Seal {
    pub digest: Hash,
    pub projection: Option<Hash>,
}

pub fn callback_digest(task: &str, receipt: &str, content: &str) -> Hash {
    Sha256::digest(serde_json::to_vec(&(task, receipt, content)).unwrap()).into()
}

fn message_digest(message: &Value) -> Option<Hash> {
    Some(Sha256::digest(serde_json::to_vec(message).ok()?).into())
}

pub(crate) fn loaded_projection(messages: &[Value]) -> Option<Hash> {
    let mut digest = Sha256::new();
    for message in messages {
        let fingerprint = match message["role"].as_str()? {
            "compactionSummary" => summary_digest(message)?,
            "custom" => custom_digest(message)?,
            _ => message_digest(message)?,
        };
        digest.update(fingerprint);
    }
    Some(digest.finalize().into())
}

fn summary_digest(entry: &Value) -> Option<Hash> {
    message_digest(&serde_json::json!([
        "compactionSummary",
        entry["summary"].as_str()?
    ]))
}

fn custom_digest(entry: &Value) -> Option<Hash> {
    message_digest(&serde_json::json!([
        "custom",
        entry["customType"],
        entry["content"],
        entry["display"],
        entry["details"]
    ]))
}

fn user_digest(content: &Value) -> Option<Hash> {
    let mut input = Sha256::new();
    if let Some(text) = content.as_str() {
        input.update(text);
    } else {
        for block in content.as_array()? {
            if block["type"] != "text" {
                return None;
            }
            input.update(block["text"].as_str()?);
        }
    }
    Some(input.finalize().into())
}

// Pi projects only the latest summary, followed by the retained range and later messages.
// Keep fingerprints rather than copying tool output into the launch plan.
#[derive(Default)]
struct Projection {
    offsets: HashMap<String, usize>,
    parent: Option<String>,
    messages: Vec<(usize, Hash, bool)>,
    cut: Option<(Sha256, usize, usize)>,
}

impl Projection {
    fn push(&mut self, entry: &Value, loading: bool) -> Option<()> {
        let id = entry["id"].as_str()?;
        let offset = self.offsets.len();
        if id.is_empty()
            || entry["parentId"].as_str() != self.parent.as_deref()
            || (!entry["parentId"].is_null() && !entry["parentId"].is_string())
            || self.offsets.insert(id.to_owned(), offset).is_some()
        {
            return None;
        }
        self.parent = Some(id.to_owned());
        match entry["type"].as_str()? {
            "compaction" => {
                let start = *self.offsets.get(entry["firstKeptEntryId"].as_str()?)?;
                // Hook summaries can round-trip inside Pi without qualifying for export.
                if entry["summary"].as_str()?.trim().is_empty()
                    || self
                        .cut
                        .as_ref()
                        .is_some_and(|(_, previous, _)| start < *previous)
                {
                    return None;
                }
                let mut digest = Sha256::new();
                if !entry["systemMessage"].is_null() {
                    if entry["systemMessage"]["role"] != "system" {
                        return None;
                    }
                    digest.update(message_digest(&entry["systemMessage"])?);
                }
                digest.update(summary_digest(entry)?);
                self.cut = Some((digest, start, offset));
            }
            "message" | "custom_message" if !loading => (),
            "message" => {
                let message = &entry["message"];
                self.messages.push((
                    offset,
                    message_digest(message)?,
                    message["role"] == "system",
                ));
            }
            "custom_message" => self.messages.push((offset, custom_digest(entry)?, false)),
            "model_change" | "thinking_level_change" | "session_info" | "custom" | "label" => (),
            _ => return None,
        }
        Some(())
    }

    fn finish(self) -> Option<Hash> {
        let (mut digest, start, end) = self.cut.unwrap_or_default();
        for (i, message, system) in self.messages {
            if i >= start && (!system || i >= end) {
                digest.update(message);
            }
        }
        Some(digest.finalize().into())
    }
}

pub fn verify(
    directory: &Path,
    cwd: &Path,
    reference: &str,
    session: &str,
    advance: Option<Advance>,
) -> Option<Seal> {
    let verified = session_index::verify_local_session(directory, cwd, reference)?;
    if verified.id != session {
        return None;
    }
    let file = std::fs::File::open(verified.path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > DEFAULT_MAX_RECORD_BYTES as u64 {
        return None;
    }
    let mut reader = BufReader::new(file.take(size));
    let mut hash = Sha256::new();
    let mut line = Vec::new();
    let mut read = 0u64;
    let mut has_user = false;
    let mut answered = false;
    let prior = advance.as_ref().and_then(|a| a.prior);
    let mut at_prior = prior.is_none();
    let mut user = None;
    let mut steering = 0;
    let mut callback = None;
    let mut compaction = None;
    let loading = advance.is_none();
    let mut projection = Projection::default();
    while reader.read_until(b'\n', &mut line).ok()? != 0 {
        read += line.len() as u64;
        if line.last() != Some(&b'\n') {
            return None;
        }
        let entry: Value = serde_json::from_slice(&line).ok()?;
        let kind = entry["type"].as_str()?;
        if read != line.len() as u64 {
            projection.push(&entry, loading)?;
        } else if kind != "session" || entry["id"] != session {
            return None;
        }
        let new = advance.is_some() && at_prior;
        match kind {
            "branch_summary" => return None,
            "compaction" => {
                if new {
                    let identity = checkpoint::identity(session, &entry)?;
                    if compaction.replace(identity).is_some() {
                        return None;
                    }
                }
            }
            "message" => match entry["message"]["role"].as_str()? {
                "user" => {
                    has_user = true;
                    answered = false;
                    if new
                        && user
                            .replace(user_digest(&entry["message"]["content"])?)
                            .is_some()
                    {
                        return None;
                    }
                }
                "assistant" => answered = true,
                _ => (),
            },
            "custom_message" if entry["customType"] == "pie-shared-steer" && new => {
                if user.is_none()
                    || entry["display"] != false
                    || entry["details"]["withdrawn"] == true
                    || advance.as_ref()?.steering.get(steering)? != &user_digest(&entry["content"])?
                {
                    return None;
                }
                steering += 1;
                answered = false;
            }
            "custom_message" if entry["customType"] == "pie-app-task-result" && new => {
                let details = &entry["details"];
                if details["session"] != session
                    || callback
                        .replace(callback_digest(
                            details["task_id"].as_str()?,
                            details["receipt"].as_str()?,
                            entry["content"].as_str()?,
                        ))
                        .is_some()
                {
                    return None;
                }
                answered = false;
            }
            _ => (),
        }
        if !matches!(
            kind,
            "model_change" | "thinking_level_change" | "session_info"
        ) {
            hash.update(&line);
        }
        if !at_prior {
            at_prior = Some(Hash::from(hash.clone().finalize())) == prior;
        }
        line.clear();
    }
    if let Some(a) = advance {
        if !at_prior
            || user != a.user
            || steering != a.steering.len()
            || callback != a.callback
            || compaction != a.compaction
            || (user.is_none() && (prior.is_none() || (callback.is_none() && compaction.is_none())))
        {
            return None;
        }
    }
    if !answered
        || !has_user
        || size != read
        || reader.get_ref().get_ref().metadata().ok()?.len() != size
    {
        return None;
    }
    Some(Seal {
        digest: hash.finalize().into(),
        projection: if loading {
            Some(projection.finish()?)
        } else {
            None
        },
    })
}
