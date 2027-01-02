use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use super::{Remote, Scope};
use crate::shared_session::local_frontend::LocalFrontend;
use anyhow::{ensure, Context};
use e_runtime::{
    agent::InteractionEvent,
    shared_session::{
        ChildDecision, ChildReview, Control, Cursor, FrontendPresence, ServerMessage, SvgPalette,
        Update,
    },
    AgentEvent, ApprovalKey,
};
use tokio::{
    sync::{mpsc, watch},
    time::{Duration, Instant},
};

const RECOVERY: Duration = Duration::from_secs(30);

struct Reservation {
    client: u64,
    link: watch::Receiver<()>,
    until: Instant,
}

use super::{measure, Watermark, Wire};

const REPLAY_EVENTS: usize = 2048;
const REPLAY_BYTES: usize = 8 * 1024 * 1024;

struct Peer {
    svg: Option<SvgPalette>,
    remote: Option<Remote>,
    frontend: Option<LocalFrontend>,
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
    pub replay_through: u64,
    pub control: Control,
    pub start: Start,
}

pub(super) struct SubscriptionSet {
    controller: Option<u64>,
    previous_local: Option<u64>,
    controller_loss: Option<&'static str>,
    overflow: usize,
    reservation: Option<Reservation>,
    generation: u64,
    peers: HashMap<u64, Peer>,
    stream: String,
    sequence: u64,
    replay: VecDeque<(Replay, usize)>,
    replay_bytes: usize,
    transition: Option<Vec<(Option<u64>, Wire)>>,
    initial: Option<(Wire, Option<Watermark>)>,
}

impl SubscriptionSet {
    pub(super) fn new(
        stream: String,
        initial_history: Wire,
        initial_before: Option<Watermark>,
    ) -> Self {
        Self {
            controller: None,
            previous_local: None,
            controller_loss: None,
            overflow: 0,
            reservation: None,
            generation: 0,
            peers: HashMap::new(),
            stream,
            sequence: 0,
            replay: VecDeque::new(),
            replay_bytes: 0,
            transition: None,
            initial: Some((initial_history, initial_before)),
        }
    }

    pub(super) fn require_snapshot(&mut self) {
        self.initial = None;
    }

    pub(super) fn stream(&self) -> &str {
        &self.stream
    }

    pub(super) fn can_retire(&self) -> bool {
        self.peers.is_empty() && self.reservation.is_none()
    }

    pub(super) fn reserved(&self) -> bool {
        self.reservation.is_some()
    }

    pub(super) async fn reservation_end(&self) {
        let Some(reservation) = &self.reservation else {
            return std::future::pending().await;
        };
        let mut link = reservation.link.clone();
        tokio::select! {
            _ = tokio::time::sleep_until(reservation.until) => (),
            _ = link.changed() => (),
        }
    }

    pub(super) fn expire(&mut self) {
        if self
            .reservation
            .as_ref()
            .is_some_and(|r| r.until <= Instant::now() || r.link.has_changed().is_err())
        {
            self.restore_local();
        }
    }

    pub(super) fn remote(&self, client: u64) -> bool {
        self.peers
            .get(&client)
            .is_some_and(|peer| peer.remote.is_some())
    }

    pub(super) fn scope(&self, client: u64) -> Option<Arc<Scope>> {
        Some(self.peers.get(&client)?.remote.as_ref()?.scope.clone())
    }

    pub(super) fn workspace_changed(&mut self) {
        self.retain(|_, peer| peer.remote.is_none());
        if self.reservation.is_some() {
            self.restore_local();
        }
    }

    pub(super) fn presence(&self) -> FrontendPresence {
        if self.controller.is_some() {
            FrontendPresence::Controller
        } else if self.peers.is_empty() {
            FrontendPresence::Unattached
        } else {
            FrontendPresence::ObserversOnly
        }
    }

    pub(super) fn take_controller_loss(&mut self) -> Option<&'static str> {
        self.controller_loss.take()
    }

    pub(super) fn take_overflow(&mut self) -> usize {
        std::mem::take(&mut self.overflow)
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

    pub(super) fn set_svg_palette(&mut self, client: u64, palette: SvgPalette) {
        if let Some(peer) = self.peers.get_mut(&client) {
            peer.svg = palette
                .colors
                .iter()
                .all(|(role, &rgb)| {
                    rgb <= 0xffffff
                        && matches!(
                            role.as_str(),
                            "background"
                                | "surface"
                                | "border"
                                | "text"
                                | "text-secondary"
                                | "accent"
                                | "link"
                                | "success"
                                | "warning"
                                | "error"
                        )
                })
                .then_some(palette);
        }
    }

    pub(super) fn svg_palette(&self) -> Option<&SvgPalette> {
        self.peers.get(&self.live_owner()?.0)?.svg.as_ref()
    }

    pub(super) fn local_controller_channel(&self) -> Option<mpsc::WeakSender<Wire>> {
        let (id, _) = self.live_owner()?;
        let peer = self.peers.get(&id)?;
        peer.remote.is_none().then(|| peer.out.downgrade())
    }

    pub(super) fn owns(&self, client: u64, generation: u64) -> bool {
        self.owner() == Some((client, generation))
    }

    pub(super) fn owns_live(&self, client: u64, generation: u64) -> bool {
        self.owns(client, generation)
            && self.peers.get(&client).is_some_and(|peer| {
                !peer.out.is_closed()
                    && peer
                        .remote
                        .as_ref()
                        .is_none_or(|remote| remote.link.has_changed().is_ok())
            })
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn frontend(&self) -> Option<e_runtime::prompt::Frontend> {
        self.controller
            .and_then(|client| self.peers.get(&client))
            .filter(|peer| !peer.out.is_closed())
            .and_then(|peer| peer.frontend.as_ref().map(|r| r.registration.kind))
    }

    pub(super) fn registration(&self, client: u64) -> Option<&crate::prompts::Registration> {
        Some(&self.local_frontend(client)?.registration)
    }

    pub(super) fn local_frontend(&self, client: u64) -> Option<&LocalFrontend> {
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

    pub(super) fn prepare(
        &mut self,
        client: u64,
        cursor: Option<&Cursor>,
        remote: Option<&Remote>,
        returning_controller: bool,
    ) -> anyhow::Result<Join> {
        self.expire();
        self.retain(|_, peer| !peer.out.is_closed());
        self.clear_abandoned_control();
        let grant = if let Some(remote) = remote {
            ensure!(remote.link.has_changed().is_ok(), "Remote link closed");
            let same = |peer: &Peer| {
                peer.remote
                    .as_ref()
                    .is_some_and(|r| r.link.same_channel(&remote.link))
            };
            ensure!(
                !self
                    .peers
                    .iter()
                    .any(|(&id, peer)| id > client && same(peer)),
                "Superseded subscription"
            );
            self.retain(|_, peer| !same(peer));
            self.clear_abandoned_control();
            remote.creating
                || self
                    .reservation
                    .as_ref()
                    .is_some_and(|r| r.client < client && r.link.same_channel(&remote.link))
        } else {
            self.controller.is_none()
                && !self.reserved()
                && (returning_controller || self.peers.values().all(|p| p.remote.is_some()))
        };
        if grant {
            self.reservation = None;
            self.advance_control(Some(client))?;
        }
        let base = self.replay_base();
        let (sequence, start) = match (cursor, &self.initial) {
            (Some(c), _)
                if c.stream == self.stream && (base..=self.sequence).contains(&c.sequence) =>
            {
                (c.sequence, Start::Resume { before: c.before })
            }
            (None, Some((history, before))) if base == 0 => (
                0,
                Start::Initial {
                    history: history.clone(),
                    before: *before,
                },
            ),
            _ => (self.sequence, Start::Snapshot),
        };
        Ok(Join {
            stream: self.stream.clone(),
            sequence,
            replay_through: self.sequence,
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
        remote: Option<Remote>,
        frontend: Option<LocalFrontend>,
        out: mpsc::Sender<Wire>,
        before: Option<Watermark>,
    ) {
        self.peers.insert(
            client,
            Peer {
                svg: None,
                remote,
                frontend,
                out,
                last_id: 0,
                before,
            },
        );
    }

    fn retain(&mut self, mut keep: impl FnMut(u64, &Peer) -> bool) {
        self.peers.retain(|&id, peer| {
            if keep(id, peer) {
                return true;
            }
            if let Some(remote) = &peer.remote {
                remote.evict.notify_one();
                if self.controller == Some(id) {
                    self.reservation = Some(Reservation {
                        client: id,
                        link: remote.link.clone(),
                        until: Instant::now() + RECOVERY,
                    });
                }
            }
            false
        });
    }

    pub(super) fn leave(&mut self, client: u64, explicit: bool) {
        self.retain(|id, _| id != client);
        if explicit
            && self
                .reservation
                .as_ref()
                .is_some_and(|r| r.client == client)
        {
            self.restore_local();
        } else {
            self.clear_abandoned_control();
        }
    }

    #[cfg(any(feature = "lan", test))]
    pub(super) fn release(&mut self, link: &watch::Receiver<()>) {
        self.retain(|_, peer| {
            !peer
                .remote
                .as_ref()
                .is_some_and(|r| r.link.same_channel(link))
        });
        if self
            .reservation
            .as_ref()
            .is_some_and(|r| r.link.same_channel(link))
        {
            self.restore_local();
        }
    }

    pub(super) fn require_local_control(&mut self) {
        if self.reserved() || self.controller.is_some_and(|id| self.remote(id)) {
            self.restore_local();
        }
    }

    fn restore_local(&mut self) {
        self.reservation = None;
        loop {
            let next = self
                .peers
                .iter()
                .filter(|(_, peer)| peer.remote.is_none() && !peer.out.is_closed())
                .map(|(&id, _)| id)
                .min_by_key(|&id| (Some(id) != self.previous_local, id));
            if self.advance_control(next).is_err() {
                self.controller = None;
                break;
            }
            if next.is_none_or(|id| self.peers.contains_key(&id)) {
                break;
            }
        }
        self.previous_local = None;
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
        if self.remote(client) {
            ensure!(!self.reserved(), "Control reserved for reconnect");
            if let Some(local) = self.controller.filter(|&id| !self.remote(id)) {
                self.previous_local = Some(local);
            }
            self.advance_control(Some(client))?;
            self.clear_abandoned_control();
            return Ok(());
        }
        self.take_local_control(Some(client))
    }

    // A local coordinator transfers to unattended control, never to a fabricated subscriber.
    pub(super) fn take_local_control(&mut self, client: Option<u64>) -> anyhow::Result<()> {
        self.reservation = None;
        self.previous_local = None;
        self.advance_control(client)?;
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
        let mut overflow = 0;
        self.retain(|id, peer| {
            peer.out
                .try_send(Arc::new(ServerMessage::Update {
                    sequence,
                    update: Update::Control(Control {
                        generation,
                        controller: Some(id) == controller,
                    }),
                }))
                .inspect_err(|error| {
                    if matches!(error, mpsc::error::TrySendError::Full(_)) {
                        overflow += 1;
                    }
                })
                .is_ok()
        });
        self.overflow += overflow;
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

    pub(super) fn check_queue_frame(&self, update: Update) -> anyhow::Result<()> {
        measure(&ServerMessage::Update {
            sequence: self.next_sequence()?,
            update,
        })?;
        Ok(())
    }

    #[cfg(feature = "lan")]
    pub(super) fn permits_content(&self, client: u64, request: Option<u64>) -> bool {
        self.peers.get(&client).is_some_and(|peer| {
            !peer.out.is_closed()
                && peer
                    .remote
                    .as_ref()
                    .is_some_and(|r| matches!(r.link.has_changed(), Ok(false)))
                && request.is_none_or(|id| id > peer.last_id)
        })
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
        self.deliver(None, wire.clone());
        Ok((wire, size))
    }

    pub(super) fn begin_transition(&mut self) {
        debug_assert!(self.transition.is_none());
        self.transition = Some(Vec::new());
    }

    pub(super) fn flush_transition(&mut self) {
        for (client, message) in self.transition.take().expect("active transition") {
            self.deliver(client, message);
        }
    }

    pub(super) fn direct(&mut self, client: u64, message: Wire) {
        self.deliver(Some(client), message);
    }

    fn deliver(&mut self, client: Option<u64>, message: Wire) {
        if let Some(queue) = &mut self.transition {
            queue.push((client, message));
            return;
        }
        let controller = self.controller;
        let mut loss = None;
        let mut overflow = 0;
        let mut deliver = |id, peer: &Peer| match peer.out.try_send(message.clone()) {
            Ok(()) => true,
            Err(error) => {
                if matches!(error, mpsc::error::TrySendError::Full(_)) {
                    overflow += 1;
                }
                if Some(id) == controller {
                    loss = Some(match error {
                        mpsc::error::TrySendError::Full(_) => "controller_queue_full",
                        mpsc::error::TrySendError::Closed(_) => "controller_channel_closed",
                    });
                }
                false
            }
        };
        if let Some(client) = client {
            if self
                .peers
                .get(&client)
                .is_some_and(|peer| !deliver(client, peer))
            {
                self.leave(client, false);
            }
        } else {
            self.retain(deliver);
            self.clear_abandoned_control();
        }
        self.overflow += overflow;
        if loss.is_some() {
            self.controller_loss = loss;
        }
    }

    pub(super) fn fence(&mut self, client: u64, id: u64, generation: u64) -> anyhow::Result<()> {
        let peer = self.peers.get_mut(&client).context("Not subscribed")?;
        if let Some(remote) = &peer.remote {
            ensure!(
                remote.link.has_changed().is_ok() && !peer.out.is_closed(),
                "Remote link closed"
            );
        }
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
        peers.prepare(client, None, None, false).unwrap();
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
        let local = LocalFrontend {
            registration,
            pid: None,
            continuity: None,
        };
        peers.register(client, None, Some(local), out, None);
        assert_eq!(peers.frontend(), Some(Tui));
    }
    let palette = |rgb| SvgPalette {
        light: false,
        colors: [("accent".into(), rgb)].into(),
    };
    peers.set_svg_palette(2, palette(0x123456));
    assert!(peers.svg_palette().is_none());
    peers.take_control(2).unwrap();
    assert_eq!(peers.frontend(), Some(Desktop));
    assert_eq!(peers.svg_palette().unwrap().colors["accent"], 0x123456);
    peers.set_svg_palette(2, palette(0x654321));
    assert_eq!(peers.svg_palette().unwrap().colors["accent"], 0x654321);
    peers.take_control(1).unwrap();
    assert_eq!(peers.frontend(), Some(Tui));
    peers.take_control(2).unwrap();
    drop(desktop_rx);
    assert!(peers.svg_palette().is_none());
    assert_eq!(peers.frontend(), None);
}
