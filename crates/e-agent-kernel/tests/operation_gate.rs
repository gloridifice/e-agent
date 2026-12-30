use e_agent_kernel::{
    gate::{Class, Fault, OperationGate},
    turn::Settlement,
};
use e_runtime::{
    operation::{Condition, DecisionKey, DecisionKind, HoldReason, Target},
    Binding, OperationId as Id,
};
fn gate() -> OperationGate {
    OperationGate::new(Binding {
        instance: 1,
        epoch: 1,
    })
}
#[test]
fn a_partial_route_never_releases_the_next_prompt_or_permission() {
    let mut g = gate();
    let binding = Target::BindingOnly;
    let owner = g.reserve(Id(1), binding, Class::Mutation).unwrap();
    g.restoration(owner, true).unwrap();
    let setter = g.queue(owner).unwrap();
    g.commit(setter).unwrap();
    g.prove(setter).unwrap();
    let readback = g.queue(owner).unwrap();
    let snapshot = g.reserve(Id(6), binding, Class::Snapshot).unwrap();
    assert!(g.queue(snapshot).is_err());
    g.release(snapshot, true).unwrap();
    assert_eq!(
        g.reserve(Id(7), binding, Class::Query),
        Err(Fault::Conflict(HoldReason::RouteBusy))
    );
    assert_eq!(
        g.reserve(Id(2), binding, Class::Foreground),
        Err(Fault::Conflict(HoldReason::RouteBusy))
    );
    let d = DecisionKey {
        owner: owner.key,
        kind: DecisionKind::Tool,
        request: "approval".into(),
    };
    g.open_decision(d.clone()).unwrap();
    let grant = g.reserve(Id(3), binding, Class::Answer(d.clone())).unwrap();
    assert!(g.reserve(Id(4), binding, Class::Answer(d.clone())).is_err());
    let answer = g.queue(grant).unwrap();
    g.close_decision(&d);
    assert!(g.commit(answer).is_err());
    g.release(grant, true).unwrap();
    assert!(g.release(owner, true).is_err());
    assert!(g.release(owner, false).is_err());
    g.commit(readback).unwrap();
    let next = g.transfer(owner).unwrap();
    assert!(g.prove(setter).is_err());
    g.prove(readback).unwrap();
    assert!(g.restoration(owner, false).is_err());
    g.restoration(next, false).unwrap();
    g.release(next, false).unwrap();
    assert!(g.reserve(Id(5), binding, Class::Foreground).is_ok());
}
#[test]
fn stop_only_permits_the_saved_route_owner_after_its_selection_drains() {
    let mut g = gate();
    let parent = g
        .reserve(Id(1), Target::BindingOnly, Class::Compaction)
        .unwrap();
    let run = Target::Run(parent.key.run.unwrap());
    g.restoration(parent, true).unwrap();
    assert!(g.queue_recovery(parent).is_err());
    let override_step = g.queue(parent).unwrap();
    g.commit(override_step).unwrap();
    g.prove(override_step).unwrap();
    g.selection_window(parent, true).unwrap();
    let child = g.reserve(Id(2), run, Class::Selection(Id(1))).unwrap();
    let selection = g.queue(child).unwrap();
    g.commit(selection).unwrap();
    let stop = g.reserve(Id(3), run, Class::Stop).unwrap();
    assert!(g.selection_window(parent, true).is_err());
    assert!(g.queue_recovery(stop).is_err());
    assert!(g.queue_recovery(parent).is_err());
    g.prove(selection).unwrap();
    g.release(child, false).unwrap();
    g.candidate(parent, Settlement::Run, &[]).unwrap();
    assert!(g.queue(parent).is_err());
    assert!(g.recovery_ready(parent).unwrap());
    let restore = g.queue_recovery(parent).unwrap();
    g.commit(restore).unwrap();
    g.prove(restore).unwrap();
    assert!(g.release(parent, false).is_err());
    g.restoration(parent, false).unwrap();
    assert!(g.queue_recovery(parent).is_err());
    g.release(parent, false).unwrap();
    assert!(g.queue(stop).is_err());
}
#[test]
fn stop_fences_queued_writes_and_waits_for_linked_receipts() {
    let mut g = gate();
    let prompt = g
        .reserve(Id(1), Target::BindingOnly, Class::Foreground)
        .unwrap();
    let run = Target::Run(prompt.key.run.unwrap());
    assert!(g.reserve(Id(2), run, Class::Steer).is_err());
    let p = g.queue(prompt).unwrap();
    g.commit(p).unwrap();
    g.prove(p).unwrap();
    g.admit(prompt.key).unwrap();
    assert_eq!(
        g.readiness(prompt.key, Condition::Steering, true).unwrap(),
        Some(1)
    );
    assert_eq!(
        g.readiness(prompt.key, Condition::Steering, true).unwrap(),
        None
    );
    let steer = g.reserve(Id(3), run, Class::Steer).unwrap();
    let s = g.queue(steer).unwrap();
    g.commit(s).unwrap();
    let withdraw = g.reserve(Id(4), run, Class::Withdraw(Id(3))).unwrap();
    let w = g.queue(withdraw).unwrap();
    let decision = |request: &str| DecisionKey {
        owner: prompt.key,
        kind: DecisionKind::Tool,
        request: request.into(),
    };
    let mut answers = ["committed", "queued"]
        .into_iter()
        .enumerate()
        .map(|(i, request)| {
            let d = decision(request);
            g.open_decision(d.clone()).unwrap();
            let owner = g.reserve(Id(8 + i as u64), run, Class::Answer(d)).unwrap();
            (owner, g.queue(owner).unwrap())
        });
    let (_, written) = answers.next().unwrap();
    let (unwritten, queued) = answers.next().unwrap();
    g.commit(written).unwrap();
    let stop = g
        .reserve(Id(5), Target::Prompt(Id(1)), Class::Stop)
        .unwrap();
    assert!(g.commit(queued).is_err());
    g.release(unwritten, true).unwrap();
    assert!(g.commit(w).is_err());
    g.release(withdraw, true).unwrap();
    let t = g.queue(stop).unwrap();
    g.commit(t).unwrap();
    g.candidate(prompt, Settlement::Run, &[s, t, written])
        .unwrap();
    g.prove(t).unwrap();
    g.release(stop, false).unwrap();
    assert!(g.release(prompt, false).is_err());
    assert!(
        g.abandon_steer(steer, s).is_err(),
        "a required receipt cannot be abandoned"
    );
    g.prove(s).unwrap();
    g.release(steer, false).unwrap();
    assert!(g.release(prompt, false).is_err());
    g.reply_written(written).unwrap();
    assert!(g.reply_written(written).is_err());
    g.release(prompt, false).unwrap();
    let successor = g
        .reserve(Id(6), Target::BindingOnly, Class::Foreground)
        .unwrap();
    assert_ne!(successor.key.run, prompt.key.run);
    assert!(g.reserve(Id(7), run, Class::Stop).is_err());
    assert!(g.commit(w).is_err());
}
