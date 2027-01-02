use std::{collections::HashSet, path::Path};

use e_runtime::ParentContinuity;
use serde_json::Value;

use super::{Refusal, Result, Seal, MODEL_ID, TEXT_LIMIT, VERSION};

#[derive(Clone)]
pub(super) struct Stamp {
    length: usize,
    digest: Seal,
    scope: Seal,
    pub(super) messages: usize,
    pub(super) text_bytes: usize,
}

pub(in crate::acp) struct Journal {
    body: Vec<u8>,
    pub(super) stamp: Stamp,
    pub(super) replay: Vec<(bool, String)>,
    pub(super) rows: usize,
    pub(super) activation: bool,
    pub(super) seal: Option<Seal>,
}

impl Journal {
    pub(super) fn parse(bytes: Vec<u8>, cwd: &Path, session: &str, scope: Seal) -> Result<Self> {
        let invalid = Refusal::Unverified;
        if !bytes.ends_with(b"\n") {
            return Err(invalid);
        }
        let mut rows = bytes.split_inclusive(|&b| b == b'\n');
        let first = rows.next().ok_or(invalid)?;
        let front = parse(first)?;
        let (header, start) = if front["type"] == "title" && front["v"] == 1 {
            (rows.next().ok_or(invalid)?, first.len())
        } else {
            (first, 0)
        };
        let h = parse(header)?;
        if h["type"] != "session"
            || h["version"] != 3
            || h["id"] != session
            || h["timestamp"].as_str().is_none()
            || !h.as_object().is_some_and(|o| {
                o.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "type" | "version" | "id" | "timestamp" | "cwd" | "title" | "titleSource"
                    )
                })
            })
        {
            return Err(invalid);
        }
        let reported = Path::new(h["cwd"].as_str().ok_or(invalid)?);
        if !e_agent_adapter::path::same_workspace(cwd, reported) {
            return Err(Refusal::Stale);
        }
        let mut parent = Value::Null;
        let mut ids = HashSet::new();
        let mut replay = Vec::new();
        let mut text_bytes = 0;
        let mut end = start + header.len();
        let mut settled_end = 0;
        let mut row_count = 0;
        let mut activation = false;
        for raw in rows {
            row_count += 1;
            if row_count > 2048 {
                return Err(invalid);
            }
            let row = parse(raw)?;
            let id = row["id"]
                .as_str()
                .filter(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or(invalid)?;
            if !ids.insert(id.to_owned())
                || row.get("parentId") != Some(&parent)
                || row["runtime"]["version"] != VERSION
                || row["timestamp"].as_str().is_none()
            {
                return Err(invalid);
            }
            parent = row["id"].clone();
            end += raw.len();
            let waiting_for_answer = replay.len() % 2 != 0;
            activation = row["type"] == "custom" && row["customType"] == "session_activation";
            match row["type"].as_str() {
                Some("model_change")
                    if !waiting_for_answer
                        && row["model"] == MODEL_ID
                        && row["resolvedModelIsFallback"] == false => {}
                Some("thinking_level_change")
                    if !waiting_for_answer
                        && row["thinkingLevel"].is_null()
                        && row["configured"].is_null() => {}
                Some("custom") if !waiting_for_answer => match row["customType"].as_str() {
                    Some("session_activation") if row.get("data").is_none() => {}
                    Some("session_exit")
                        if row["data"]["kind"] == "normal"
                            && row["data"]["reason"] == "manual"
                            && row["data"]["recordedAt"].is_string() => {}
                    Some("date-cwd-reminder") if row["data"]["reminder"].is_string() => {}
                    Some("committed-head")
                        if row["data"]["version"] == VERSION
                            && row["data"]["modelKey"] == "probe\0localtest\0" => {}
                    _ => return Err(invalid),
                },
                Some("message") => {
                    let message = &row["message"];
                    let user = message["role"] == "user";
                    if user == waiting_for_answer
                        || if user {
                            message["attribution"] != "user"
                        } else {
                            message["role"] != "assistant"
                                || message["stopReason"] != "stop"
                                || message["api"] != "openai-completions"
                                || message["provider"] != "probe"
                                || message["model"] != "localtest"
                                || message["errorMessage"].is_string()
                        }
                    {
                        return Err(invalid);
                    }
                    let blocks = message["content"].as_array().ok_or(invalid)?;
                    if user && blocks.len() != 1 {
                        return Err(invalid);
                    }
                    let mut text = String::new();
                    for block in blocks {
                        text.push_str(text_block(block).ok_or(invalid)?);
                    }
                    text_bytes += text.len();
                    if text.trim().is_empty() || text_bytes > TEXT_LIMIT {
                        return Err(invalid);
                    }
                    replay.push((user, text));
                    if !user {
                        settled_end = end;
                    }
                }
                _ => return Err(invalid),
            }
        }
        if replay.len() % 2 != 0 {
            return Err(invalid);
        }
        // Only activation/exit may trail the last assistant. In particular a
        // committed provider request or a route change is not a settled suffix.
        if settled_end != 0
            && bytes[settled_end..]
                .split_inclusive(|&b| b == b'\n')
                .any(|row| {
                    !parse(row).is_ok_and(|row| {
                        matches!(
                            row["customType"].as_str(),
                            Some("session_activation" | "session_exit")
                        )
                    })
                })
        {
            return Err(invalid);
        }
        let seal = (settled_end > 0).then(|| {
            let mut input = scope.to_vec();
            input.extend_from_slice(&bytes[start..settled_end]);
            ParentContinuity::digest(&input)
        });
        let body = bytes[start..].to_vec();
        Ok(Self {
            stamp: Stamp {
                length: body.len(),
                digest: ParentContinuity::digest(&body),
                scope,
                messages: replay.len(),
                text_bytes,
            },
            body,
            replay,
            rows: row_count,
            activation,
            seal,
        })
    }

    pub(super) fn extends(&self, prior: &Stamp) -> bool {
        self.stamp.scope == prior.scope
            && self
                .body
                .get(..prior.length)
                .is_some_and(|prefix| ParentContinuity::digest(prefix) == prior.digest)
    }
}

pub(super) fn text_block(value: &Value) -> Option<&str> {
    let block = value.as_object()?;
    (block.get("type")?.as_str()? == "text" && block.len() == 2)
        .then(|| block.get("text")?.as_str())
        .flatten()
}

fn parse(raw: &[u8]) -> Result<Value> {
    serde_json::from_slice(raw).map_err(|_| Refusal::Unverified)
}
