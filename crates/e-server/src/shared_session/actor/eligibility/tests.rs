use super::*;

#[test]
fn a_runtime_advertisement_cannot_expand_shared_operations() {
    let available = || Support::Available {
        constraints: vec![],
    };
    let mut caps = Capabilities {
        approvals: available(),
        questions: available(),
        steering: available(),
        prompt_settlement: available(),
        ..Capabilities::default()
    };
    let mut socket = Evidence::ready(BackendId::Dsh, false, &caps);
    socket.set_steering(true);
    assert_eq!(socket.steering(), Err(Hold::Unsupported));
    assert_eq!(socket.review, Err(Hold::Unsupported));
    assert_eq!(socket.questions, Err(Hold::Unsupported));
    assert!(!socket.dsh_admission && !socket.dsh_settlement);
    assert!(!implements(BackendId::Dsh, false, &Action::Interrupt));
    assert!(implements(BackendId::Dsh, true, &Action::Interrupt));
    caps.prompt_admission = available();
    let acp = Evidence::ready(BackendId::Dsh, true, &caps);
    assert!(acp.dsh_admission && acp.dsh_settlement && acp.review.is_ok());

    let mut codex = Evidence::ready(BackendId::Codex, false, &caps);
    assert_eq!(codex.steering(), Err(Hold::Unavailable));
    codex.set_steering(true);
    assert!(codex.steering().is_ok());
    caps.steering = Support::Unavailable("disabled by this worker".into());
    caps.approvals = Support::Unavailable("incomplete context".into());
    let mut replacement = Evidence::ready(BackendId::Codex, false, &caps);
    replacement.set_steering(true);
    assert_eq!(replacement.steering(), Err(Hold::Unavailable));
    assert_eq!(replacement.review, Err(Hold::Unavailable));
    assert_eq!(
        Evidence::ready(BackendId::Antigravity, false, &caps).questions,
        Err(Hold::Unsupported)
    );
}

#[test]
fn a_record_can_reconcile_itself_but_not_release_unrelated_work() {
    let source = Binding {
        instance: 1,
        epoch: 2,
    };
    let mut facts = Facts {
        backend: BackendId::Pi,
        routed: true,
        binding: Some(source),
        worker: true,
        starting: false,
        routing: false,
        interrupting: false,
        shell: false,
        queued: true,
        prompt: true,
        steer: false,
        control: false,
        record: true,
        mcp: false,
        compacting: false,
        decision: false,
        idle: true,
        confirmed: false,
        worker_fence: false,
        cleanup_unconfirmed: false,
        collaboration: false,
        child_decision: false,
        delivery: false,
        task_work: false,
    };
    use Operation::*;
    assert_eq!(facts.check(AdvanceRecord), Err(Hold::Unconfirmed));
    facts.worker_fence = true;
    assert!(facts.check(AdvanceRecord).is_ok());
    assert!(facts.check(Enqueue).is_ok());
    for op in [Dispatch, Handoff(source), OfferResult] {
        assert_eq!(facts.check(op), Err(Hold::Record));
    }
    assert_eq!(facts.check(Shutdown), Err(Hold::Queue));
    facts.queued = false;
    facts.prompt = false;
    facts.record = false;
    facts.confirmed = true;
    facts.task_work = true;
    assert_eq!(facts.check(AdvanceRecord), Err(Hold::Stale));
    assert!(facts.check(Handoff(source)).is_ok());
    assert_eq!(
        facts.check(Handoff(Binding { epoch: 1, ..source })),
        Err(Hold::Stale)
    );
    assert_eq!(
        facts.check(Worktree { unsettled: true }),
        Err(Hold::Workspace)
    );
    assert_eq!(facts.check(Reload { unsettled: true }), Err(Hold::Tasks));
    assert_eq!(facts.check(Shutdown), Err(Hold::Tasks));
    assert!(facts.check(OfferResult).is_ok());
    facts.queued = true;
    assert_eq!(facts.check(OfferResult), Err(Hold::Queue));
    facts.queued = false;
    facts.delivery = true;
    assert_eq!(facts.check(Handoff(source)), Err(Hold::Delivery));
}
