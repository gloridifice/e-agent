//! Private proof of a settled, version-qualified local paginated thread.
mod scope;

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
    tail: Vec<OwnedTurn>,
    bytes: usize,
    route: [u8; 32],
}

// Witnesses are bounded and private. Never emit replayed content as runtime facts.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OwnedTurn {
    pub turn: String,
    pub input_id: String,
    pub client_id: String,
    pub input: [u8; 32],
    pub answer_id: String,
    pub answer: [u8; 32],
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

fn owned(turn: &Value, bytes: &mut usize) -> Option<OwnedTurn> {
    let [user, reply] = turn["items"].as_array()?.as_slice() else {
        // Steering, tools, reasoning and native compaction have not been qualified.
        return None;
    };
    if user["type"] != "userMessage"
        || !item_fields(user, &["clientId", "content"])
        || !item_fields(
            reply,
            &[
                "text",
                "phase",
                "memoryCitation",
                "questions",
                "delivery",
                "moderation",
            ],
        )
        || !(reply["phase"].is_null() || reply["phase"] == "final_answer")
    {
        return None;
    }
    let parts = user["content"].as_array()?;
    if parts.is_empty() || parts.len() > 64 {
        return None;
    }
    let mut texts = Vec::with_capacity(parts.len());
    for part in parts {
        let text = part["text"].as_str()?;
        if part["type"] != "text"
            || part.as_object().is_none_or(|part| part.len() != 3)
            || !part["text_elements"].as_array().is_some_and(Vec::is_empty)
        {
            return None;
        }
        *bytes = bytes.saturating_add(text.len());
        texts.push(text);
    }
    *bytes = bytes.saturating_add(reply["text"].as_str()?.len());
    if *bytes > MAX_HISTORY {
        return None;
    }
    let (answer_id, answer) = answer(reply)?;
    let input_id = id(user, "id")?.to_owned();
    if input_id == answer_id {
        return None;
    }
    Some(OwnedTurn {
        turn: id(turn, "id")?.to_owned(),
        input_id,
        client_id: id(user, "clientId")?.to_owned(),
        input: hash(json!(texts)),
        answer_id,
        answer,
    })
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
    turns: Vec<[u8; 32]>,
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
            if turn["itemsView"] != view || !identifiers.insert(header.0.to_owned()) {
                return Ok(None);
            }
            result.headers.push(hash(json!(header)));
            if view == "notLoaded" {
                if !turn["items"].as_array().is_some_and(Vec::is_empty) {
                    return Ok(None);
                }
                continue;
            }
            if view == "summary"
                && (!turn["metadata"]["data"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                    || !turn["metadata"]["nextCursor"].is_null())
            {
                return Ok(None);
            }
            let Some(settled) = owned(turn, &mut result.bytes) else {
                return Ok(None);
            };
            result.turns.push(hash(json!([header, turn["items"]])));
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
                && full.turns == after.turns =>
        {
            Some(Head {
                revision,
                turns: full.turns,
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
        || after.turns != expected.turns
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
