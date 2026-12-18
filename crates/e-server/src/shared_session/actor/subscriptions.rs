use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::InteractionEvent,
    shared_session::{
        ChildDecision, ChildReview, Control, Cursor, FrontendPresence, ServerMessage, Update,
    },
    AgentEvent, ApprovalKey,
};
use tokio::sync::mpsc;

use super::{measure, Watermark, Wire};

const REPLAY_EVENTS: usize = 2048;
const REPLAY_BYTES: usize = 8 * 1024 * 1024;

struct Peer {
    frontend: Option<crate::prompts::Registration>,
    out: mpsc::Sender<Wire>,
    last_id: u64,
    before: Option<Watermark>,
}

enum Replay {
    Shared(Wire),
    Control,
    Approval(ApprovalKey),
    Children(Vec<(String, DecisionId)>),
}

#[derive(PartialEq)]
enum DecisionId {
    Approval(ApprovalKey),
    Question(String),
}

impl DecisionId {
    fn of(child: &ChildDecision) -> Self {
        match &child.review {
            ChildReview::Approval { review, .. } => Self::Approval(review.key.clone()),
            ChildReview::Questions { request_id, .. } => Self::Question(request_id.clone()),
        }
    }
}

pub(super) enum Start {
    Resume {
        before: Option<u64>,
    },
    Initial {
        history: Wire,
        before: Option<Watermark>,
    },
    Snapshot,
}

pub(super) struct Join {
    pub stream: String,
    pub sequence: u64,
    pub control: Control,
    pub start: Start,
}

pub(super) struct SubscriptionSet {
    controller: Option<u64>,
    generation: u64,
    peers: HashMap<u64, Peer>,
    stream: String,
    sequence: u64,
    replay: VecDeque<(Replay, usize)>,
    replay_bytes: usize,
    initial_history: Wire,
    initial_before: Option<Watermark>,
}

impl SubscriptionSet {
    pub(super) fn new(
        stream: String,
        initial_history: Wire,
        initial_before: Option<Watermark>,
    ) -> Self {
        Self {
            controller: None,
            generation: 0,
            peers: HashMap::new(),
            stream,
            sequence: 0,
            replay: VecDeque::new(),
            replay_bytes: 0,
            initial_history,
            initial_before,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    pub(super) fn presence(&self) -> FrontendPresence {
        if self.controller.is_some() {
            FrontendPresence::Controller
        } else if self.is_empty() {
            FrontendPresence::Unattached
        } else {
            FrontendPresence::ObserversOnly
        }
    }

    pub(super) fn owner(&self) -> Option<(u64, u64)> {
        self.controller.map(|client| (client, self.generation))
    }

    pub(super) fn live_owner(&self) -> Option<(u64, u64)> {
        self.owner().filter(|(client, _)| {
            self.peers
                .get(client)
                .is_some_and(|peer| !peer.out.is_closed())
        })
    }

    pub(super) fn owns(&self, client: u64, generation: u64) -> bool {
        self.owner() == Some((client, generation))
    }

    pub(super) fn owns_live(&self, client: u64, generation: u64) -> bool {
        self.owns(client, generation)
            && self
                .peers
                .get(&client)
                .is_some_and(|peer| !peer.out.is_closed())
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn frontend(&self) -> Option<e_runtime::prompt::Frontend> {
        self.controller
            .and_then(|client| self.peers.get(&client))
            .filter(|peer| !peer.out.is_closed())
            .and_then(|peer| peer.frontend.as_ref().map(|r| r.kind))
    }

    pub(super) fn registration(&self, client: u64) -> Option<&crate::prompts::Registration> {
        self.peers.get(&client)?.frontend.as_ref()
    }

    fn control(&self, client: u64) -> Control {
        Control {
            generation: self.generation,
            controller: self.controller == Some(client),
        }
    }

    fn replay_base(&self) -> u64 {
        self.sequence - self.replay.len() as u64
    }

    pub(super) fn prepare(&mut self, client: u64, cursor: Option<&Cursor>) -> anyhow::Result<Join> {
        self.peers.retain(|_, peer| !peer.out.is_closed());
        self.clear_abandoned_control();
        if self.peers.is_empty() {
            self.advance_control(Some(client))?;
        }
        let base = self.replay_base();
        let (sequence, start) = match cursor {
            Some(c) if c.stream == self.stream && (base..=self.sequence).contains(&c.sequence) => {
                (c.sequence, Start::Resume { before: c.before })
            }
            None if base == 0 => (
                0,
                Start::Initial {
                    history: self.initial_history.clone(),
                    before: self.initial_before,
                },
            ),
            _ => (self.sequence, Start::Snapshot),
        };
        Ok(Join {
            stream: self.stream.clone(),
            sequence,
            control: self.control(client),
            start,
        })
    }

    pub(super) fn replay(
        &self,
        client: u64,
        sequence: u64,
        approval: Option<&AgentEvent>,
        children: &[ChildDecision],
        initial: &mut Vec<Wire>,
    ) {
        let base = self.replay_base();
        let control = self.control(client);
        for (index, (item, _)) in self
            .replay
            .iter()
            .enumerate()
            .skip((sequence - base) as usize)
        {
            let update = match item {
                Replay::Shared(wire) => {
                    initial.push(wire.clone());
                    continue;
                }
                Replay::Approval(key) => match approval {
                    Some(
                        event @ AgentEvent::Interaction(InteractionEvent::Approval {
                            review: Some(review),
                            ..
                        }),
                    ) if review.key == *key => Update::Agent(event.clone()),
                    // Preserve the sequence with the same current role as the attachment.
                    _ => Update::Control(control),
                },
                Replay::Children(ids) => Update::ChildDecisions(
                    children
                        .iter()
                        .filter(|child| {
                            ids.iter().any(|(task, id)| {
                                *task == child.task && *id == DecisionId::of(child)
                            })
                        })
                        .cloned()
                        .collect(),
                ),
                Replay::Control => Update::Control(control),
            };
            initial.push(Arc::new(ServerMessage::Update {
                sequence: base + index as u64 + 1,
                update,
            }));
        }
    }

    pub(super) fn register(
        &mut self,
        client: u64,
        frontend: Option<crate::prompts::Registration>,
        out: mpsc::Sender<Wire>,
        before: Option<Watermark>,
    ) {
        self.peers.insert(
            client,
            Peer {
                frontend,
                out,
                last_id: 0,
                before,
            },
        );
    }

    pub(super) fn leave(&mut self, client: u64) {
        self.peers.remove(&client);
        self.clear_abandoned_control();
    }

    fn clear_abandoned_control(&mut self) {
        if self
            .controller
            .is_some_and(|client| !self.peers.contains_key(&client))
            && self.advance_control(None).is_err()
        {
            self.controller = None;
        }
    }

    pub(super) fn take_control(&mut self, client: u64) -> anyhow::Result<()> {
        self.advance_control(Some(client))?;
        self.clear_abandoned_control();
        Ok(())
    }

    fn advance_control(&mut self, controller: Option<u64>) -> anyhow::Result<()> {
        let generation = self
            .generation
            .checked_add(1)
            .context("Control generations exhausted")?;
        let sequence = self.next_sequence()?;
        self.generation = generation;
        self.controller = controller;
        self.remember(sequence, Replay::Control, 128);
        self.peers.retain(|id, peer| {
            peer.out
                .try_send(Arc::new(ServerMessage::Update {
                    sequence,
                    update: Update::Control(Control {
                        generation,
                        controller: Some(*id) == controller,
                    }),
                }))
                .is_ok()
        });
        Ok(())
    }

    fn next_sequence(&self) -> anyhow::Result<u64> {
        self.sequence
            .checked_add(1)
            .context("Session event sequence exhausted")
    }

    fn remember(&mut self, sequence: u64, replay: Replay, size: usize) {
        self.sequence = sequence;
        self.replay_bytes += size;
        self.replay.push_back((replay, size));
        while self.replay_bytes > REPLAY_BYTES || self.replay.len() > REPLAY_EVENTS {
            self.replay_bytes -= self.replay.pop_front().expect("nonempty replay window").1;
        }
    }

    pub(super) fn broadcast(&mut self, update: Update) -> anyhow::Result<(Wire, usize)> {
        let sequence = self.next_sequence()?;
        let pending = match &update {
            Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                review: Some(review),
                ..
            })) => Some(Replay::Approval(review.key.clone())),
            Update::ChildDecisions(decisions) => Some(Replay::Children(
                decisions
                    .iter()
                    .map(|child| (child.task.clone(), DecisionId::of(child)))
                    .collect(),
            )),
            _ => None,
        };
        let wire = Arc::new(ServerMessage::Update { sequence, update });
        let size = measure(&wire)?;
        self.remember(
            sequence,
            pending.unwrap_or_else(|| Replay::Shared(wire.clone())),
            size,
        );
        self.peers
            .retain(|_, peer| peer.out.try_send(wire.clone()).is_ok());
        self.clear_abandoned_control();
        Ok((wire, size))
    }

    pub(super) fn direct(&mut self, client: u64, message: Wire) {
        if self
            .peers
            .get(&client)
            .is_some_and(|peer| peer.out.try_send(message).is_err())
        {
            self.leave(client);
        }
    }

    pub(super) fn fence(&mut self, client: u64, id: u64, generation: u64) -> anyhow::Result<()> {
        let peer = self.peers.get_mut(&client).context("Not subscribed")?;
        ensure!(id > peer.last_id, "Stale or duplicate request ID");
        peer.last_id = id;
        ensure!(generation == self.generation, "Stale control generation");
        Ok(())
    }

    pub(super) fn older(&self, client: u64, before: u64) -> Option<Watermark> {
        self.peers
            .get(&client)?
            .before
            .filter(|cursor| cursor.sequence() == before)
    }

    pub(super) fn deliver_page(&mut self, client: u64, message: Wire, next: Option<Watermark>) {
        if let Some(peer) = self.peers.get_mut(&client) {
            peer.before = next;
            self.direct(client, message);
        }
    }
}

#[test]
fn desktop_guidance_follows_only_the_live_controller() {
    let history = Arc::new(ServerMessage::History {
        before: None,
        entries: vec![],
    });
    let mut peers = SubscriptionSet::new("test".into(), history, None);
    let (terminal, _terminal_rx) = mpsc::channel(8);
    let (desktop, desktop_rx) = mpsc::channel(8);
    use e_runtime::prompt::Frontend::{Desktop, Tui};
    for (client, frontend, out) in [(1, Tui, terminal), (2, Desktop, desktop)] {
        peers.prepare(client, None).unwrap();
        let sections = if frontend == Desktop {
            ["desktop.image", "desktop.chart"]
                .map(|id| e_runtime::prompt::Section {
                    id: id.into(),
                    text: id.into(),
                })
                .to_vec()
        } else {
            vec![]
        };
        let registration =
            crate::prompts::Registration::new(frontend, 0, &Default::default(), sections).unwrap();
        peers.register(client, Some(registration), out, None);
        assert_eq!(peers.frontend(), Some(Tui));
    }
    peers.take_control(2).unwrap();
    assert_eq!(peers.frontend(), Some(Desktop));
    peers.take_control(1).unwrap();
    assert_eq!(peers.frontend(), Some(Tui));
    peers.take_control(2).unwrap();
    drop(desktop_rx);
    assert_eq!(peers.frontend(), None);
}
