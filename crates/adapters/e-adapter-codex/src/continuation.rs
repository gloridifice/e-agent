//! Private proof of a settled, version-qualified local paginated thread.
mod scope;
#[cfg(test)]
mod tests;

use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, OnceLock},
};

use e_runtime::{agent::ModelSelection, RuntimeError, RuntimeErrorKind};
use serde_json::{json, Value};

use crate::{protocol::valid_id, wire::Exchange};

pub(crate) use scope::Profile;
pub(crate) const VERSION: &str = "0.178.0";
const PAGE: usize = 8;
const PAGES: usize = 32;
pub const MAX_HISTORY: usize = 64 * 1024;
pub(crate) const MAX_PENDING: usize = 4;

#[derive(Clone, Debug)]
pub(crate) enum StartError {
    Stale,
    Failed(RuntimeError),
}

impl From<RuntimeError> for StartError {
    fn from(error: RuntimeError) -> Self {
        Self::Failed(error)
    }
}

#[derive(Clone)]
pub(crate) struct Head {
    revision: String,
    turns: Vec<[u8; 32]>,
    summaries: Vec<[u8; 32]>,
    tail: Vec<OwnedTurn>,
    bytes: usize,
    route: [u8; 32],
}

// Witnesses are bounded and private. Never emit replayed content as runtime facts.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OwnedTurn {
    pub turn: String,
    pub input: OwnedInput,
    pub steer: Option<OwnedInput>,
    pub answer_id: String,
    pub answer: [u8; 32],
}

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OwnedInput {
    pub item: String,
    pub client: String,
    pub text: [u8; 32],
}

impl Head {
    pub(crate) fn seal(&self, profile: &Profile, id: &str) -> [u8; 32] {
        let mut seal = hash(json!([
            "codex-paginated-text-v1",
            profile.scope,
            id,
            self.route,
            self.revision,
            self.turns
        ]));
        // The first half can be checked before loading the thread; the second
        // binds it to the actual tool inventory of the replacement bridge.
        if let Some(tools) = profile.tools {
            seal[16..].copy_from_slice(&tools);
        }
        seal
    }

    pub(crate) fn extends(&self, previous: Option<&Head>, expected: &[OwnedTurn]) -> bool {
        !expected.is_empty()
            && self.tail.ends_with(expected)
            && match previous {
                None => self.turns.len() == expected.len(),
                Some(before) => {
                    self.route == before.route
                        && self.revision != before.revision
                        && self.turns.len() == before.turns.len() + expected.len()
                        && self.turns.starts_with(&before.turns)
                }
            }
    }

    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}

pub(crate) fn hash(mut value: Value) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    value.sort_all_objects();
    Sha256::digest(serde_json::to_vec(&value).expect("serializable JSON value")).into()
}

pub(crate) fn answer(item: &Value) -> Option<(String, [u8; 32])> {
    let text = item["text"].as_str().filter(|text| !text.is_empty())?;
    if item["type"] != "agentMessage"
        || text.len() > MAX_HISTORY
        || ["memoryCitation", "questions", "delivery", "moderation"]
            .iter()
            .any(|k| !item[*k].is_null())
    {
        return None;
    }
    Some((id(item, "id")?.to_owned(), hash(json!(text))))
}

fn id<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value[field].as_str().filter(|id| valid_id(id))
}

fn turn_header(turn: &Value) -> Option<(&str, i64, i64)> {
    let turn_id = id(turn, "id")?;
    let started = turn["startedAt"].as_i64()?;
    let completed = turn["completedAt"].as_i64()?;
    (turn["status"] == "completed"
        && turn["rootTurnId"] == turn_id
        && turn["error"].is_null()
        && turn["clientTurnId"].is_null()
        && turn["durationMs"].as_u64().is_some()
        && completed >= started)
        .then_some((turn_id, started, completed))
}

fn owned(turn: &Value, summary: bool, bytes: &mut usize) -> Option<(OwnedTurn, [u8; 32])> {
    let (user, steer, reply) = match turn["items"].as_array()?.as_slice() {
        [user, reply] => (user, None, reply),
        [user, steer, reply] if !summary => (user, Some(steer), reply),
        // Tools, reasoning and native compaction are not qualified.
        _ => return None,
    };
    if !item_fields(
        reply,
        &[
            "text",
            "phase",
            "memoryCitation",
            "questions",
            "delivery",
            "moderation",
        ],
    ) || !(reply["phase"].is_null() || reply["phase"] == "final_answer")
    {
        return None;
    }
    let input = user_input(user, bytes)?;
    let turn_id = id(turn, "id")?;
    let steer = if summary {
        let metadata = &turn["metadata"];
        if !metadata["nextCursor"].is_null()
            || !metadata
                .as_object()?
                .keys()
                .all(|key| matches!(key.as_str(), "data" | "nextCursor"))
        {
            return None;
        }
        match metadata["data"].as_array()?.as_slice() {
            [] => None,
            [entry] => Some(summary_steer(entry, turn_id, bytes)?),
            _ => return None,
        }
    } else {
        match steer {
            Some(item) => {
                let [part] = item["content"].as_array()?.as_slice() else {
                    return None;
                };
                if !qualified_steer_text(part["text"].as_str()?) {
                    return None;
                }
                Some(user_input(item, bytes)?)
            }
            None => None,
        }
    };
    *bytes = bytes.saturating_add(reply["text"].as_str()?.len());
    let (answer_id, answer) = answer(reply)?;
    if *bytes > MAX_HISTORY
        || input.item == answer_id
        || steer.as_ref().is_some_and(|steer| {
            steer.item == input.item || steer.item == answer_id || steer.client == input.client
        })
    {
        return None;
    }
    let projection = hash(json!([user, steer, reply]));
    Some((
        OwnedTurn {
            turn: turn_id.into(),
            input,
            steer,
            answer_id,
            answer,
        },
        projection,
    ))
}

fn user_input(item: &Value, bytes: &mut usize) -> Option<OwnedInput> {
    if item["type"] != "userMessage" || !item_fields(item, &["clientId", "content"]) {
        return None;
    }
    let parts = item["content"].as_array()?;
    if parts.is_empty() || parts.len() > 64 {
        return None;
    }
    let texts = parts
        .iter()
        .map(|part| text_part(part, bytes))
        .collect::<Option<Vec<_>>>()?;
    Some(OwnedInput {
        item: id(item, "id")?.into(),
        client: id(item, "clientId")?.into(),
        text: hash(json!(texts)),
    })
}

// On 0.178.0 summary pages put a consumed steer in metadata rather than items.
fn summary_steer(entry: &Value, turn: &str, bytes: &mut usize) -> Option<OwnedInput> {
    let record = &entry["record"];
    if entry.as_object()?.len() != 4
        || entry["turnId"] != turn
        || entry["firstSeenOrdinal"].as_u64().is_none()
        || record.as_object()?.len() != 4
        || record["type"] != "steer"
        || record["contentIndex"].as_u64() != Some(0)
    {
        return None;
    }
    let text = text_part(&record["input"], bytes)?;
    if !qualified_steer_text(text) {
        return None;
    }
    Some(OwnedInput {
        item: id(entry, "sourceItemId")?.into(),
        client: id(record, "clientId")?.into(),
        text: hash(json!([text])),
    })
}

pub(crate) fn qualified_steer_text(text: &str) -> bool {
    // Application callback envelopes contain multiple lines and have not been qualified.
    !text.contains(['\r', '\n'])
}

fn text_part<'a>(part: &'a Value, bytes: &mut usize) -> Option<&'a str> {
    let text = part["text"].as_str()?;
    if part["type"] != "text"
        || part.as_object()?.len() != 3
        || !part["text_elements"].as_array().is_some_and(Vec::is_empty)
    {
        return None;
    }
    *bytes = bytes.saturating_add(text.len());
    (*bytes <= MAX_HISTORY).then_some(text)
}

fn item_fields(item: &Value, known: &[&str]) -> bool {
    item.as_object().is_some_and(|object| {
        object.keys().all(|key| {
            matches!(
                key.as_str(),
                "type" | "id" | "startedAtMs" | "completedAtMs"
            ) || known.contains(&key.as_str())
        })
    }) && item["startedAtMs"]
        .as_i64()
        .zip(item["completedAtMs"].as_i64())
        .is_some_and(|(start, end)| end >= start)
}

#[derive(Default)]
struct Pages {
    revision: Option<String>,
    headers: Vec<[u8; 32]>,
    turns: Vec<([u8; 32], bool)>,
    projections: Vec<[u8; 32]>,
    tail: Vec<OwnedTurn>,
    bytes: usize,
}

async fn pages(
    wire: &mut impl Exchange,
    thread: &str,
    view: &str,
) -> Result<Option<Pages>, RuntimeError> {
    let mut seen = HashSet::new();
    let mut identifiers = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut result = Pages::default();
    for _ in 0..PAGES {
        let page = wire
            .exchange(
                "thread/turns/list",
                json!({
                    "threadId":thread, "limit":PAGE, "cursor":cursor, "sortDirection":"asc",
                    "itemsView":view, "deferImages":false
                }),
            )
            .await?;
        if page.get("threadId").is_some_and(|id| id != thread) {
            return Err(crate::protocol::fault(
                "Codex history page returned a different thread",
            ));
        }
        if view != "full" {
            let Some(revision) = id(&page, "itemsRevision") else {
                return Ok(None);
            };
            if result.revision.as_deref().is_some_and(|r| r != revision) {
                return Ok(None);
            }
            result.revision.get_or_insert_with(|| revision.to_owned());
        }
        let Some(turns) = page["data"].as_array().filter(|data| data.len() <= PAGE) else {
            return Ok(None);
        };
        for turn in turns {
            let Some(header) = turn_header(turn) else {
                return Ok(None);
            };
            if turn["itemsView"] != view
                || (view != "summary" && !turn["metadata"].is_null())
                || !identifiers.insert(header.0.to_owned())
            {
                return Ok(None);
            }
            result.headers.push(hash(json!(header)));
            if view == "notLoaded" {
                if !turn["items"].as_array().is_some_and(Vec::is_empty) {
                    return Ok(None);
                }
                continue;
            }
            let summary = view == "summary";
            let Some((settled, projection)) = owned(turn, summary, &mut result.bytes) else {
                return Ok(None);
            };
            let steered = settled.steer.is_some();
            let digest = if summary && steered {
                hash(json!([header, turn["items"], turn["metadata"]]))
            } else {
                hash(json!([header, turn["items"]]))
            };
            result.turns.push((digest, steered));
            result.projections.push(projection);
            if view == "full" {
                if result.tail.len() == MAX_PENDING {
                    result.tail.remove(0);
                }
                result.tail.push(settled);
            }
        }
        match page.get("nextCursor") {
            Some(Value::Null) | None => return Ok(Some(result)),
            Some(Value::String(next))
                if !turns.is_empty()
                    && !next.is_empty()
                    && next.len() <= 2048
                    && seen.insert(next.clone()) =>
            {
                cursor = Some(next.clone());
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

pub(crate) async fn read_thread(wire: &mut impl Exchange, id: &str) -> Result<Value, RuntimeError> {
    let reply = wire
        .exchange("thread/read", json!({"threadId":id,"includeTurns":false}))
        .await?;
    if reply["thread"]["id"] != id {
        return Err(crate::protocol::fault(
            "Codex read returned a different thread",
        ));
    }
    Ok(reply.get("thread").cloned().unwrap_or_default())
}

pub(crate) async fn preflight(
    wire: &mut impl Exchange,
    profile: &Profile,
    id: &str,
    cwd: &Path,
    expected: &[u8; 32],
    requested: Option<&ModelSelection>,
) -> Result<Head, StartError> {
    let thread = match read_thread(wire, id).await {
        Ok(thread) => thread,
        Err(error) if error.kind == RuntimeErrorKind::Rejected => {
            // Generic RPC rejection is not proof of absence. Check only the
            // exact, version-qualified indexed ID, including archived threads.
            for archived in [false, true] {
                let page = wire
                    .exchange(
                        "thread/list",
                        json!({
                            "limit": 1, "archived":archived, "includedThreadIds":[id],
                            "modelProviders": [], "sourceKinds":["vscode", "appServer"]
                        }),
                    )
                    .await?;
                if !page["data"].as_array().is_some_and(Vec::is_empty)
                    || !page["nextCursor"].is_null()
                {
                    return Err(StartError::Failed(error));
                }
            }
            return Err(StartError::Stale);
        }
        Err(error) => return Err(error.into()),
    };
    require_idle(&thread, false)?;
    if requested.is_some_and(|route| {
        thread["modelProvider"] != route.provider
            || thread["model"] != route.model
            || route
                .reasoning_effort
                .as_ref()
                .is_some_and(|effort| thread["reasoningEffort"] != *effort)
    }) {
        return Err(StartError::Stale);
    }
    let Some(route) = profile.thread(&thread, id, cwd, false).await else {
        return Err(StartError::Stale);
    };
    let head = match sample(wire, id, route).await {
        Err(error)
            if error.kind == RuntimeErrorKind::Rejected
                && profile.missing_rollout(&thread, id).await =>
        {
            return Err(StartError::Stale)
        }
        result => result?.ok_or(StartError::Stale)?,
    };
    if head.seal(profile, id)[..16] != expected[..16] {
        return Err(StartError::Stale);
    }
    Ok(head)
}

pub(crate) async fn sample(
    wire: &mut impl Exchange,
    id: &str,
    route: [u8; 32],
) -> Result<Option<Head>, RuntimeError> {
    let Some(before) = pages(wire, id, "notLoaded").await? else {
        return Ok(None);
    };
    let Some(full) = pages(wire, id, "full").await? else {
        return Ok(None);
    };
    let Some(after) = pages(wire, id, "summary").await? else {
        return Ok(None);
    };
    Ok(match after.revision {
        Some(revision)
            if !full.tail.is_empty()
                && before.revision.as_ref() == Some(&revision)
                && before.headers == full.headers
                && full.headers == after.headers
                && full.projections == after.projections =>
        {
            Some(Head {
                revision,
                turns: full
                    .turns
                    .into_iter()
                    .zip(&after.turns)
                    .map(|((full, steered), (summary, _))| {
                        if steered {
                            hash(json!([full, summary]))
                        } else {
                            full
                        }
                    })
                    .collect(),
                summaries: after
                    .turns
                    .into_iter()
                    .map(|(summary, _)| summary)
                    .collect(),
                tail: full.tail,
                bytes: full.bytes,
                route,
            })
        }
        _ => None,
    })
}

pub(crate) async fn confirm_resume(
    wire: &mut impl Exchange,
    profile: &Profile,
    id: &str,
    cwd: &Path,
    expected: &Head,
    resume_revision: Option<&str>,
) -> Result<(), StartError> {
    if resume_revision != Some(expected.revision()) {
        return Err(StartError::Stale);
    }
    let thread = read_thread(wire, id).await?;
    require_idle(&thread, true)?;
    let Some(route) = profile.thread(&thread, id, cwd, true).await else {
        return Err(StartError::Stale);
    };
    let after = pages(wire, id, "summary").await?.ok_or(StartError::Stale)?;
    if route != expected.route
        || after.revision.as_deref() != Some(expected.revision())
        || !after
            .turns
            .iter()
            .map(|(digest, _)| digest)
            .eq(&expected.summaries)
    {
        return Err(StartError::Stale);
    }
    let final_thread = read_thread(wire, id).await?;
    require_idle(&final_thread, true)?;
    if profile.thread(&final_thread, id, cwd, true).await != Some(route)
        || !profile.still_in_workspace(cwd).await
    {
        return Err(StartError::Stale);
    }
    Ok(())
}

fn require_idle(thread: &Value, loaded: bool) -> Result<(), StartError> {
    if thread["status"]["type"] == "idle" || (!loaded && thread["status"]["type"] == "notLoaded") {
        Ok(())
    } else {
        Err(StartError::Failed(crate::protocol::uncertain(
            "Codex did not confirm candidate quiescence",
        )))
    }
}

#[derive(Clone)]
pub(crate) struct Live {
    pub profile: Arc<Profile>,
    pub head: Option<Head>,
}

#[derive(Default)]
pub(crate) struct CommitCheck {
    request: tokio::sync::Notify,
    response: tokio::sync::Notify,
    result: OnceLock<Result<Option<usize>, RuntimeError>>,
}

impl CommitCheck {
    pub(crate) async fn recheck(&self) -> Result<Option<usize>, RuntimeError> {
        self.request.notify_one();
        // Readiness can be followed by a process failure before a request can
        // be serviced. No late result permits this commit.
        tokio::time::timeout(std::time::Duration::from_secs(5), self.response.notified())
            .await
            .map_err(|_| {
                crate::protocol::uncertain("Codex candidate commit readback was not confirmed")
            })?;
        self.result
            .get()
            .expect("commit result before notification")
            .clone()
    }

    pub(crate) async fn requested(&self) {
        self.request.notified().await;
    }

    pub(crate) fn complete(&self, result: Result<Option<usize>, RuntimeError>) {
        let _ = self.result.set(result);
        self.response.notify_one();
    }
}
