use super::*;
use e_agent_kernel::recovery::{LinkRecovery, LINK_ATTEMPTS};
use e_runtime::{Binding, ObservationLink};
use std::{io, time::Duration};

pub(super) type Exit = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;

/// Private to a transport that can lose and regain a live attachment without
/// replacing its framed reader. Never construct these signals from display data.
pub struct TransportLink {
    signals: mpsc::Sender<Signal>,
    probes: mpsc::Receiver<LinkProbe>,
}

pub(super) enum Signal {
    Lost,
    Failed(LinkProbe),
    Verified(LinkProbe, Binding, Option<Attempt>),
}

impl TransportLink {
    pub async fn disconnected(&self) -> Result<()> {
        self.signals
            .send(Signal::Lost)
            .await
            .map_err(|_| uncertain())
    }
    pub async fn next_probe(&mut self) -> Option<LinkProbe> {
        self.probes.recv().await
    }
    pub async fn unavailable(&self, probe: LinkProbe) -> Result<()> {
        self.signals
            .send(Signal::Failed(probe))
            .await
            .map_err(|_| uncertain())
    }
    /// The codec must verify a usable original connection, native session and
    /// current work (or its exact terminal receipt). A local Ping is insufficient.
    pub async fn verified(
        &self,
        probe: LinkProbe,
        binding: Binding,
        work: Option<Attempt>,
    ) -> Result<()> {
        self.signals
            .send(Signal::Verified(probe, binding, work))
            .await
            .map_err(|_| uncertain())
    }
}

pub(super) struct Link {
    recovery: LinkRecovery,
    pub signals: Option<mpsc::Receiver<Signal>>,
    probes: Option<mpsc::Sender<LinkProbe>>,
    active: Option<(LinkProbe, Instant)>,
    exhausted: Option<LinkProbe>,
    pub exit: Exit,
    pub exited: Option<Instant>,
    pub eof: bool,
}

impl Link {
    pub fn new(binding: Binding) -> Self {
        Self {
            recovery: LinkRecovery::new(binding),
            signals: None,
            probes: None,
            active: None,
            exhausted: None,
            exit: Box::pin(std::future::pending()),
            exited: None,
            eof: false,
        }
    }
    pub fn transport(&mut self) -> TransportLink {
        let (tx, rx) = mpsc::channel(4);
        let (probes, receiver) = mpsc::channel(1);
        self.signals = Some(rx);
        self.probes = Some(probes);
        TransportLink {
            signals: tx,
            probes: receiver,
        }
    }
    pub async fn signal(signals: &mut Option<mpsc::Receiver<Signal>>) -> Signal {
        if let Some(rx) = signals {
            if let Some(signal) = rx.recv().await {
                return signal;
            }
            *signals = None;
        }
        std::future::pending().await
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.active
            .map(|(_, d)| d)
            .or_else(|| self.recovery.deadline().map(Into::into))
    }
    fn publish<P: Protocol>(ctx: &Context<P>, probe: LinkProbe) {
        ctx.0.events.report_link(ObservationLink::Recovering {
            episode: probe.episode,
            attempt: probe.attempt,
            limit: LINK_ATTEMPTS,
        });
    }
    pub fn ingress<P: Protocol>(&mut self, ctx: &Context<P>, incoming: Incoming<P>) {
        let Ok(Some(ended)) = ctx.reduce(incoming) else {
            return;
        };
        if self.eof || self.exited.is_some() {
            return;
        }
        let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if l.writer_closed
            || l.quarantined
            || l.committed_foreground.is_some()
            || !self.recovery.ended(ended)
        {
            return;
        }
        self.active = None;
        self.exhausted = None;
        l.lost = false;
        let idle = l.idle();
        drop(l);
        ctx.0.events.report_idle(idle);
        ctx.0.events.report_link(ObservationLink::Restored);
    }
    pub fn receive<P: Protocol>(&mut self, ctx: &Context<P>, signal: Signal) {
        if self.exited.is_some() {
            return;
        }
        match signal {
            Signal::Lost => {
                let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
                let Some(probe) = self
                    .recovery
                    .lost(Instant::now().into_std(), l.committed_foreground)
                else {
                    return;
                };
                l.lost = true;
                drop(l);
                ctx.0.events.report_idle(false);
                Self::publish(ctx, probe);
            }
            Signal::Failed(probe) => {
                if self.active.map(|(p, _)| p) != Some(probe) {
                    return;
                }
                self.active = None;
                if let Some(next) = self.recovery.failed(probe, Instant::now().into_std()) {
                    Self::publish(ctx, next);
                } else {
                    self.exhausted = Some(probe);
                }
            }
            Signal::Verified(probe, binding, work) if !self.eof => {
                let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
                if l.writer_closed
                    || l.quarantined
                    || l.committed_foreground != work
                    || !self.recovery.restored(probe, binding, work)
                {
                    return;
                }
                self.active = None;
                self.exhausted = None;
                l.lost = false;
                let idle = l.idle();
                drop(l);
                ctx.0.events.report_idle(idle);
                ctx.0.events.report_link(ObservationLink::Restored);
            }
            Signal::Verified(..) => {}
        }
    }
    pub fn tick<P: Protocol>(&mut self, ctx: &Context<P>, budget: Duration) {
        if let Some((probe, _)) = self.active {
            self.receive(ctx, Signal::Failed(probe));
            return;
        }
        let now = Instant::now();
        let Some(probe) = self.recovery.start(now.into_std()) else {
            return;
        };
        self.active = Some((probe, now + budget));
        // EOF closes the sole physical decoder. Neither a saved native session
        // nor a local snapshot can reattach that pipe.
        if self.eof
            || self
                .probes
                .as_ref()
                .is_none_or(|tx| tx.try_send(probe).is_err())
        {
            self.receive(ctx, Signal::Failed(probe));
        }
    }
    pub fn exhausted(&self) -> bool {
        self.exhausted.is_some()
    }
    pub fn claim<P: Protocol>(&mut self, ctx: &Context<P>) -> bool {
        let Some(probe) = self.exhausted.take() else {
            return false;
        };
        let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if !self.recovery.claim_stop(
            probe,
            ctx.0.binding,
            l.committed_foreground,
            l.lost && self.exited.is_none(),
        ) {
            return false;
        }
        l.gate.fence();
        true
    }
    pub fn retire(&mut self) {
        self.recovery.retire();
        self.active = None;
        self.exhausted = None;
        self.probes = None;
        self.signals = None;
    }
}
