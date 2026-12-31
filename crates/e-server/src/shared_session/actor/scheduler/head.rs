use super::*;
use SubmissionPhase as Phase;

pub(in crate::shared_session::actor) type State = Box<dyn Head>;
pub(in crate::shared_session::actor) trait Head:
    Send + Sync + 'static
{
    fn phase(&self) -> Phase;
    fn editable(&self) -> bool {
        false
    }
    fn schedulable(&self) -> bool {
        false
    }
    fn preparing(&self) -> bool {
        false
    }
    fn cancelling(&self) -> bool {
        false
    }
    fn consumable(&self) -> bool {
        false
    }
    fn blocked(&self) -> bool {
        false
    }
    fn uncertain(&self) -> bool {
        false
    }
    fn retain_on_stop(&self) -> bool {
        false
    }
    fn cancel(&self) -> anyhow::Result<Cancellation> {
        anyhow::bail!("No matching cancellable submission")
    }
    fn transition(&mut self, _: Change) -> Option<State> {
        None
    }
    fn decide(&self, head: &Submission, conditions: Conditions) -> anyhow::Result<Decision> {
        if self.schedulable() {
            schedule(head, conditions)
        } else {
            Ok(Decision::Hold)
        }
    }
}

pub(in crate::shared_session::actor) enum Change {
    Wait,
    Requeue,
    Prepare,
    Interrupt,
    Configure,
    Steer,
    Dispatch,
    Withdraw,
    Refused,
    NonRecallable,
    Deferred,
}
use Change::*;
struct Waiting {
    queued: bool,
}
struct Preparing;
struct Interrupting;
struct Configuring;
struct Steering;
struct Cancelling {
    prior: State,
}
struct Dispatched;
struct Failed;
struct Uncertain;

pub(super) fn promote(row: &Submission) -> State {
    debug_assert!(matches!(row.phase, Phase::Queued | Phase::Waiting));
    Box::new(Waiting {
        queued: row.phase == Phase::Queued,
    })
}
pub(super) fn failure(uncertain: bool) -> State {
    if uncertain {
        Box::new(Uncertain)
    } else {
        Box::new(Failed)
    }
}
fn advance(change: Change) -> Option<State> {
    Some(match change {
        Prepare => Box::new(Preparing),
        Interrupt => Box::new(Interrupting),
        Configure => Box::new(Configuring),
        Dispatch => Box::new(Dispatched),
        Requeue | Deferred => Box::new(Waiting { queued: false }),
        _ => return None,
    })
}
impl Head for Waiting {
    fn editable(&self) -> bool {
        true
    }
    fn phase(&self) -> Phase {
        if self.queued {
            Phase::Queued
        } else {
            Phase::Waiting
        }
    }
    fn schedulable(&self) -> bool {
        true
    }
    fn cancel(&self) -> anyhow::Result<Cancellation> {
        Ok(Cancellation::Waiting)
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        match change {
            Wait if self.queued => advance(Requeue),
            Wait | Requeue if !self.queued => None,
            Steer => Some(Box::new(Steering)),
            _ => advance(change),
        }
    }
}
impl Head for Preparing {
    fn phase(&self) -> Phase {
        Phase::Preparing
    }
    fn preparing(&self) -> bool {
        true
    }
    fn schedulable(&self) -> bool {
        true
    }
    fn cancel(&self) -> anyhow::Result<Cancellation> {
        Ok(Cancellation::Head)
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        advance(change)
    }
}
impl Head for Interrupting {
    fn phase(&self) -> Phase {
        Phase::Interrupting
    }
    fn schedulable(&self) -> bool {
        true
    }
    fn cancel(&self) -> anyhow::Result<Cancellation> {
        Ok(Cancellation::Head)
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        advance(change)
    }
}
impl Head for Configuring {
    fn phase(&self) -> Phase {
        Phase::Configuring
    }
    fn schedulable(&self) -> bool {
        true
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        advance(change)
    }
}
impl Head for Steering {
    fn phase(&self) -> Phase {
        Phase::Steering
    }
    fn retain_on_stop(&self) -> bool {
        true
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        match change {
            Withdraw => Some(Box::new(Cancelling {
                prior: Box::new(Steering),
            })),
            NonRecallable | Dispatch => Some(Box::new(Dispatched)),
            Deferred => advance(Deferred),
            _ => None,
        }
    }
}
impl Head for Cancelling {
    fn phase(&self) -> Phase {
        Phase::CancellingSteer
    }
    fn retain_on_stop(&self) -> bool {
        true
    }
    fn cancelling(&self) -> bool {
        true
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        match change {
            NonRecallable => {
                self.prior = Box::new(Dispatched);
                None
            }
            Refused => Some(std::mem::replace(&mut self.prior, Box::new(Dispatched))),
            Dispatch | Deferred => advance(change),
            _ => None,
        }
    }
}
impl Head for Dispatched {
    fn phase(&self) -> Phase {
        Phase::Dispatched
    }
    fn retain_on_stop(&self) -> bool {
        true
    }
    fn consumable(&self) -> bool {
        true
    }
    fn transition(&mut self, change: Change) -> Option<State> {
        match change {
            Withdraw => Some(Box::new(Cancelling {
                prior: Box::new(Dispatched),
            })),
            Deferred => advance(Deferred),
            _ => None,
        }
    }
}
impl Head for Failed {
    fn phase(&self) -> Phase {
        Phase::Failed
    }
    fn blocked(&self) -> bool {
        true
    }
    fn cancel(&self) -> anyhow::Result<Cancellation> {
        Ok(Cancellation::Head)
    }
}
impl Head for Uncertain {
    fn phase(&self) -> Phase {
        Phase::Uncertain
    }
    fn blocked(&self) -> bool {
        true
    }
    fn uncertain(&self) -> bool {
        true
    }
    fn retain_on_stop(&self) -> bool {
        true
    }
}

fn schedule(head: &Submission, conditions: Conditions) -> anyhow::Result<Decision> {
    use Decision::*;
    if !conditions.dispatch {
        return Ok(Wait);
    }
    if head.record.is_some() {
        return Ok(if conditions.idle { Record } else { Wait });
    }
    let Some(source) = conditions.bound else {
        return Ok(Activate);
    };
    let switch = source != head.route.backend;
    if switch {
        ensure!(
            !conditions.collaboration_unconfirmed,
            "Cannot verify that native collaboration is settled"
        );
        if conditions.child_decision {
            return Ok(Wait);
        }
    }
    if conditions.idle {
        return Ok(if switch {
            Switch
        } else if conditions.route_matches {
            Send
        } else {
            Configure
        });
    }
    if head.delivery == PromptDelivery::Asap && conditions.running {
        if switch && conditions.can_interrupt {
            return Ok(Interrupt);
        }
        if head.display.is_none() && conditions.can_steer && conditions.route_matches {
            return Ok(Steer);
        }
    }
    Ok(Wait)
}
