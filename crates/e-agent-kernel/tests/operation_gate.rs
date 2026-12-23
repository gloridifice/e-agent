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
fn a_stop_fences_unwritten_grants_and_settlement_waits_for_both_receipts() {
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
    let stop = g
        .reserve(Id(5), Target::Prompt(Id(1)), Class::Stop)
        .unwrap();
    assert!(g.commit(w).is_err());
    g.release(withdraw, true).unwrap();
    let t = g.queue(stop).unwrap();
    g.commit(t).unwrap();
    g.candidate(prompt, Settlement::Run, &[s, t]).unwrap();
    g.prove(t).unwrap();
    g.release(stop, false).unwrap();
    assert!(g.release(prompt, false).is_err());
    g.prove(s).unwrap();
    g.release(steer, false).unwrap();
    g.release(prompt, false).unwrap();
    let successor = g
        .reserve(Id(6), Target::BindingOnly, Class::Foreground)
        .unwrap();
    assert_ne!(successor.key.run, prompt.key.run);
    assert!(g.reserve(Id(7), run, Class::Stop).is_err());
    assert!(g.commit(w).is_err());
}
