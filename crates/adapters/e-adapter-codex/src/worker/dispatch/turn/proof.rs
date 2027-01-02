use std::{path::PathBuf, sync::Mutex};

use tokio::sync::{mpsc, oneshot, watch};

use super::*;
use crate::wire::{Exchange, ProofWriter};

const BUDGET: Duration = Duration::from_secs(2);
const PREFIX: &str = "e-proof-";

pub(super) struct Run {
    epoch: u64,
    input: [u8; 32],
    pub input_id: Option<String>,
    answer: Option<(String, [u8; 32])>,
    steer_attempt: Option<Attempt>,
    pub disqualified: bool,
}

impl Run {
    fn new(parts: &[Value], epoch: u64) -> Self {
        let texts: Vec<_> = parts.iter().map(|part| &part["text"]).collect();
        Self {
            epoch,
            input: continuation::hash(json!(texts)),
            input_id: None,
            answer: None,
            steer_attempt: None,
            disqualified: false,
        }
    }

    pub(super) fn terminal(&mut self, turn: &Turn) {
        if turn.status != TurnStatus::Completed || turn.error.is_some() {
            self.disqualified = true;
        }
        let mut answers = turn
            .items
            .iter()
            .filter(|item| item["type"] == "agentMessage");
        self.answer = answers.next().and_then(continuation::answer);
        if answers.next().is_some() {
            self.disqualified = true;
        }
    }

    pub(super) fn start_steer(&mut self, key: Attempt) {
        if self.steer_attempt.replace(key).is_some() {
            self.disqualified = true;
        }
    }

    fn witness(
        &self,
        run: &Foreground,
        steer: Option<&Steering>,
    ) -> Option<continuation::OwnedTurn> {
        if self.disqualified || run.collaboration_reported || run.items_omitted {
            return None;
        }
        let turn = run.native.clone()?;
        let steer = match (self.steer_attempt, steer) {
            (None, None) => None,
            (Some(key), Some(steer))
                if key == steer.key
                    && turn == steer.native
                    && steer.replied
                    && continuation::qualified_steer_text(&steer.text) =>
            {
                let SteerEvidence::Echoed(item) = &steer.evidence else {
                    return None;
                };
                Some(continuation::OwnedInput {
                    item: item.clone(),
                    client: client_id(key),
                    text: continuation::hash(json!([steer.text])),
                })
            }
            _ => return None,
        };
        let (answer_id, answer) = self.answer.clone()?;
        Some(continuation::OwnedTurn {
            turn,
            input: continuation::OwnedInput {
                item: self.input_id.clone()?,
                client: client_id(run.key),
                text: self.input,
            },
            steer,
            answer_id,
            answer,
        })
    }
}

struct Epoch {
    id: u64,
    live: Option<continuation::Live>,
    pending: Vec<continuation::OwnedTurn>,
}

#[derive(Clone)]
pub(in crate::worker::dispatch) struct Queue {
    epoch: Arc<watch::Sender<Epoch>>,
    jobs: mpsc::Sender<Job>,
}

struct Job {
    epoch: u64,
    key: Attempt,
    thread: Arc<str>,
    cwd: PathBuf,
    live: continuation::Live,
    expected: Vec<continuation::OwnedTurn>,
    permissions: Option<(crate::CodexPermissions, e_runtime::PermissionLevel)>,
    deadline: Instant,
}

impl Job {
    fn policy_matches(&self) -> bool {
        self.permissions
            .as_ref()
            .is_none_or(|(policy, expected)| policy.level() == *expected)
    }
}

pub(in crate::worker::dispatch) struct Verifier {
    epochs: watch::Receiver<Epoch>,
    epoch: Arc<watch::Sender<Epoch>>,
    jobs: mpsc::Receiver<Job>,
}

pub(in crate::worker::dispatch) fn channel(live: continuation::Live) -> (Queue, Verifier) {
    let (epoch, epochs) = watch::channel(Epoch {
        id: 0,
        live: Some(live),
        pending: Vec::new(),
    });
    let epoch = Arc::new(epoch);
    let (jobs, rx) = mpsc::channel(1);
    (
        Queue {
            epoch: epoch.clone(),
            jobs,
        },
        Verifier {
            epochs,
            epoch,
            jobs: rx,
        },
    )
}

impl Queue {
    pub(super) fn begin(&self, parts: &[Value]) -> Option<Run> {
        let mut started = None;
        self.epoch.send_modify(|slot| {
            // Cancel the RPC, not its settled witnesses. A later read must
            // account for every intervening owned turn in exact order.
            slot.id += 1;
            started = slot.live.as_ref().map(|_| slot.id);
        });
        started.map(|epoch| Run::new(parts, epoch))
    }

    pub(in crate::worker::dispatch) fn invalidate(&self) {
        self.epoch.send_modify(|slot| {
            slot.id += 1;
            slot.live = None;
        });
    }

    pub(super) fn settle(
        &self,
        session: &Session,
        run: &Foreground,
        eligible: bool,
        steer: Option<&Steering>,
    ) {
        let Some(proof) = &run.proof else {
            return;
        };
        let eligible = eligible && session.turn_level() == run.level;
        let witness = eligible.then(|| proof.witness(run, steer)).flatten();
        self.epoch.send_if_modified(|slot| {
            if proof.epoch != slot.id || slot.live.is_none() {
                return false;
            }
            let Some(witness) = witness.filter(|_| slot.pending.len() < continuation::MAX_PENDING)
            else {
                slot.live = None;
                slot.pending.clear();
                return true;
            };
            slot.pending.push(witness);
            let _ = self.jobs.try_send(Job {
                epoch: proof.epoch,
                key: run.key,
                thread: session.thread.clone(),
                cwd: session.cwd.as_str().into(),
                live: slot.live.clone().expect("verified prefix"),
                expected: slot.pending.clone(),
                permissions: session.permissions.clone().zip(run.level),
                deadline: Instant::now() + BUDGET,
            });
            true
        });
    }
}

impl Verifier {
    fn disqualify(&self, epoch: u64) {
        self.epoch.send_if_modified(|slot| {
            if slot.id != epoch {
                return false;
            }
            slot.live = None;
            slot.pending.clear();
            true
        });
    }

    pub(in crate::worker::dispatch) async fn run(
        mut self,
        writer: ProofWriter,
        responses: Arc<Responses>,
        events: RuntimeEventSender,
        mut idle: watch::Receiver<bool>,
    ) {
        while let Some(job) = self.jobs.recv().await {
            if !job.policy_matches() {
                self.disqualify(job.epoch);
                continue;
            }
            let mut client = Client {
                writer: &writer,
                responses: &responses,
                thread: &job.thread,
                deadline: job.deadline,
            };
            let result = tokio::select! {
                biased;
                _ = self.epochs.wait_for(|epoch| epoch.id != job.epoch) => continue,
                result = timeout_at(job.deadline, async {
                    idle.wait_for(|idle| *idle).await
                        .map_err(|_| fault("Codex runtime ended before continuation read"))?;
                    settled(&mut client, &job).await
                }) => result,
            };
            let Ok(Ok(Some(head))) = result else {
                self.disqualify(job.epoch);
                continue;
            };
            if Instant::now() >= job.deadline || !job.policy_matches() {
                self.disqualify(job.epoch);
                continue;
            }
            // The SDK publishes settlement before it reports idle. This separate
            // receipt is optional and carries only the settled operation and seal.
            let seal = head.seal(&job.live.profile, &job.thread);
            let sent = tokio::select! {
                biased;
                _ = self.epochs.wait_for(|epoch| epoch.id != job.epoch) => continue,
                sent = timeout_at(job.deadline, events.send(
                    Some(job.key.operation), RuntimeEventKind::NativeContextSeal(seal),
                )) => sent,
            };
            if matches!(sent, Ok(Ok(()))) {
                self.epoch.send_if_modified(|slot| {
                    if slot.id != job.epoch {
                        return false;
                    }
                    slot.pending.clear();
                    slot.live = Some(continuation::Live {
                        profile: job.live.profile,
                        head: Some(head),
                    });
                    true
                });
            } else {
                self.disqualify(job.epoch);
            }
        }
    }
}

async fn settled(client: &mut impl Exchange, job: &Job) -> Result<Option<continuation::Head>> {
    let id = &job.thread;
    let cwd = &job.cwd;
    let profile = &job.live.profile;
    let thread = continuation::read_thread(client, id).await?;
    if thread["status"]["type"] != "idle" {
        return Ok(None);
    }
    let Some(route) = profile.thread(&thread, id, cwd, true).await else {
        return Ok(None);
    };
    let Some(head) = continuation::sample(client, id, route).await? else {
        return Ok(None);
    };
    if !head.extends(job.live.head.as_ref(), &job.expected)
        || !profile.still_in_workspace(cwd).await
    {
        return Ok(None);
    }
    let thread = continuation::read_thread(client, id).await?;
    if thread["status"]["type"] != "idle"
        || profile.thread(&thread, id, cwd, true).await != Some(route)
    {
        return Ok(None);
    }
    Ok(Some(head))
}

/// Private RPC IDs never enter the dispatch ledger. Recognize issued IDs even
/// after timeout, so a late or duplicate read reply cannot taint a later turn.
#[derive(Default)]
pub(in crate::worker::dispatch) struct Responses(Mutex<Pending>);

#[derive(Default)]
struct Pending {
    issued: u64,
    reply: Option<oneshot::Sender<ValueOrError>>,
}

impl Responses {
    pub(in crate::worker::dispatch) fn receive(
        &self,
        id: &Id,
        reply: ValueOrError,
    ) -> Option<ValueOrError> {
        let Id::Text(id) = id else { return Some(reply) };
        let Some(number) = id
            .strip_prefix(PREFIX)
            .and_then(|id| id.parse::<u64>().ok())
        else {
            return Some(reply);
        };
        let mut pending = self.0.lock().expect("Codex proof response lock");
        if number == 0 || number > pending.issued || *id != format!("{PREFIX}{number}") {
            return Some(reply);
        }
        if number == pending.issued {
            if let Some(send) = pending.reply.take() {
                let _ = send.send(reply);
            }
        }
        None
    }
}

struct Client<'a> {
    writer: &'a ProofWriter,
    responses: &'a Responses,
    thread: &'a str,
    deadline: Instant,
}

impl Exchange for Client<'_> {
    async fn exchange(&mut self, method: &'static str, params: Value) -> Result<Value> {
        let (id, reply) = {
            let mut pending = self.responses.0.lock().expect("Codex proof response lock");
            pending.issued += 1;
            let (send, reply) = oneshot::channel();
            pending.reply = Some(send);
            (format!("{PREFIX}{}", pending.issued), reply)
        };
        self.writer
            .try_send(
                json!({"id":id,"method":method,"params":params}),
                self.deadline,
            )
            .await?;
        let value = reply
            .await
            .map_err(|_| fault("Codex continuation read reply unavailable"))?
            .map_err(|code| rejection(method, code))?;
        if value.get("threadId").is_some_and(|id| id != self.thread) {
            return Err(fault("Codex continuation read returned a different thread"));
        }
        Ok(value)
    }
}
