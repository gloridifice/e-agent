//! The admitted profile is stock OMP 19.9.2 with a managed, isolated loopback
//! model. ACP list reports live sessions too, and load can silently open a
//! different file under the same ACP thread ID. Neither is an ownership fence.
use std::sync::{Arc, Mutex};

use super::*;

mod journal;
mod profile;

pub(super) use journal::Journal;
use journal::{text_block, Stamp};
pub(super) use profile::Scope;

const VERSION: &str = "19.9.2";
const TEXT_LIMIT: usize = 64 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(2);
const MODEL_ID: &str = "probe/localtest";
type Seal = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Stale,
    Unverified,
}

type Result<T> = std::result::Result<T, Refusal>;

pub(super) fn unverified() -> RuntimeError {
    route_uncertain("OMP could not verify the native continuation; no input was sent")
}

pub(super) fn capable(initialized: &Value) -> bool {
    initialized["agentInfo"]["version"] == VERSION
        && initialized["agentCapabilities"]["loadSession"] == true
}

pub(super) fn qualified_route(route: &ModelSelection) -> bool {
    route.provider == "probe"
        && route.model == "localtest"
        && matches!(route.reasoning_effort.as_deref(), None | Some("off"))
}

pub(super) async fn load(
    io: &mut Transport,
    params: Value,
    session: &str,
    journal: &Journal,
    limit: Duration,
) -> std::result::Result<Value, RuntimeError> {
    tokio::time::timeout(limit, async {
        let id = io.request("session/load", params).await?;
        let mut replay = journal.replay.iter();
        for _ in 0..2048 {
            match io.recv().await? {
                Frame::Reply {
                    id: reply,
                    result: Ok(body),
                } if id == reply
                    && replay.next().is_none()
                    && body.is_object()
                    && body.get("sessionId").is_none_or(|s| s == session) =>
                {
                    return Ok(body)
                }
                Frame::Notification { method, params }
                    if method == acp::UPDATE && params["sessionId"] == session =>
                {
                    let update = &params["update"];
                    match update["sessionUpdate"].as_str() {
                        Some("user_message_chunk" | "agent_message_chunk") => {
                            let (user, expected) = replay.next().ok_or_else(unverified)?;
                            if *user != (update["sessionUpdate"] == "user_message_chunk")
                                || text_block(&update["content"]) != Some(expected)
                            {
                                return Err(unverified());
                            }
                        }
                        Some("available_commands_update" | "session_info_update") => {}
                        _ => return Err(unverified()),
                    }
                }
                _ => return Err(unverified()),
            }
        }
        Err(unverified())
    })
    .await
    .map_err(|_| unverified())?
    .map_err(|_| unverified())
}

pub(super) struct Live {
    scope: Arc<Scope>,
    state: Mutex<Witness>,
}

struct Witness {
    last: Option<(Stamp, Option<Seal>)>,
    advance: Option<Advance>,
    reply: Option<u64>,
}

pub(super) struct Verified {
    id: u64,
    stamp: Stamp,
    seal: Seal,
}

struct Advance {
    id: u64,
    prior: Stamp,
    input: String,
    output: String,
}

impl Live {
    pub(super) fn new(scope: Arc<Scope>, journal: Journal) -> Arc<Self> {
        Arc::new(Self {
            scope,
            state: Mutex::new(Witness {
                last: Some((journal.stamp, journal.seal)),
                advance: None,
                reply: None,
            }),
        })
    }

    pub(super) fn begin(&self, id: u64, input: String, route: Option<&ModelSelection>) {
        let mut state = self.state.lock().expect("OMP continuity witness");
        state.reply = None;
        state.advance = state.last.take().and_then(|(prior, _)| {
            (route.is_some_and(qualified_route) && prior.text_bytes + input.len() <= TEXT_LIMIT)
                .then_some(Advance {
                    id,
                    prior,
                    input,
                    output: String::new(),
                })
        });
    }

    pub(super) fn observe(&self, frame: &Frame) {
        let mut state = self.state.lock().expect("OMP continuity witness");
        match frame {
            Frame::Notification { method, params } if method == acp::UPDATE => {
                match params["update"]["sessionUpdate"].as_str() {
                    Some("agent_message_chunk") => {
                        let text = text_block(&params["update"]["content"]);
                        if let (Some(text), Some(turn)) = (text, state.advance.as_mut()) {
                            if turn.output.len() + text.len() <= TEXT_LIMIT {
                                turn.output.push_str(text);
                                return;
                            }
                        }
                    }
                    Some(
                        "available_commands_update"
                        | "session_info_update"
                        | "usage_update"
                        | "config_option_update",
                    ) => return,
                    _ => {}
                }
            }
            Frame::Reply { .. } => return,
            _ => {}
        }
        state.last = None;
        state.advance = None;
        state.reply = None;
    }

    pub(super) async fn settle(
        &self,
        session: &str,
        id: u64,
        response: &Value,
    ) -> Option<Verified> {
        let advance = {
            let mut state = self.state.lock().expect("OMP continuity witness");
            if state.advance.as_ref()?.id != id {
                return None;
            }
            state.reply = Some(id);
            state.advance.take()?
        };
        if response["stopReason"] != "end_turn" || advance.output.trim().is_empty() {
            return None;
        }
        let scope = self.scope.clone();
        let session = session.to_owned();
        bounded(move || {
            let journal = scope.journal(&session).ok()?;
            let [user, assistant] = journal.replay.get(advance.prior.messages..)? else {
                return None;
            };
            (journal.extends(&advance.prior)
                && user == &(true, advance.input)
                && assistant == &(false, advance.output))
                .then_some(Verified {
                    id,
                    stamp: journal.stamp,
                    seal: journal.seal?,
                })
        })
        .await
        .ok()?
    }

    pub(super) fn confirm(&self, proof: &Verified) -> Option<Seal> {
        let mut state = self.state.lock().expect("OMP continuity witness");
        if state.reply.take() != Some(proof.id) {
            return None;
        }
        state.last = Some((proof.stamp.clone(), Some(proof.seal)));
        Some(proof.seal)
    }

    pub(super) async fn closed(&self, session: String) {
        let seal = self
            .state
            .lock()
            .expect("OMP continuity witness")
            .last
            .as_ref()
            .and_then(|(_, seal)| *seal);
        if let Some(seal) = seal {
            self.scope.clone().close(session, seal).await;
        }
    }
}

fn native_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

async fn bounded<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = READERS.try_acquire().map_err(|_| Refusal::Unverified)?;
    tokio::time::timeout(
        READ_LIMIT,
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        }),
    )
    .await
    .map_err(|_| Refusal::Unverified)?
    .map_err(|_| Refusal::Unverified)
}
