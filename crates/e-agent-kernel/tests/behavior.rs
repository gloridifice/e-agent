use std::time::{Duration, Instant};

use e_agent_kernel::{
    progress::{Activity, Update},
    timing::{startup_budget, startup_stage, PromptClock, Readiness, StartupStage, StopClock},
    turn::{DetachedTurn, Settlement},
};
use e_runtime::{
    agent::{
        progress::{Phase, Progress},
        AgentStatus, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
    },
    AgentEvent, BackendId, Binding, OperationId, RuntimeEvent, RuntimeEventKind,
};

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn slow_acp_initialize_has_room_without_refilling_later_stages_or_human_review() {
    let now = Instant::now();
    for backend in [BackendId::Cursor, BackendId::Dsh] {
        let budget = startup_budget(backend, now);
        assert!(startup_stage(backend, StartupStage::Initialize, budget, now) > secs(32));
        assert!(budget.remaining(now + secs(32)) > secs(20));
        assert_eq!(
            startup_stage(
                backend,
                StartupStage::Session,
                budget,
                budget.deadline() - secs(1)
            ),
            secs(1)
        );
        assert_eq!(
            startup_stage(backend, StartupStage::Control, budget, budget.deadline()),
            Duration::ZERO
        );
    }
    let mut readiness = Readiness::new(BackendId::Cursor, now);
    assert!(readiness.request_review(now + secs(32)));
    assert!(!readiness.is_live(now + secs(300)));
    assert_eq!(readiness.deadline(), None);
    let approved = now + secs(400);
    assert!(readiness.resume_after_review(BackendId::Cursor, approved));
    assert!(readiness.is_live(approved + secs(60)));
    assert!(!readiness.request_review(approved + secs(1)));
    let end = readiness.deadline().unwrap();
    assert!(!readiness.is_live(end));
}

#[test]
fn stop_uses_an_independent_bounded_fence_without_extending_existing_deadlines() {
    let now = Instant::now();
    let mut cursor = PromptClock::new(BackendId::Cursor, now);
    cursor.expedite_settlement(BackendId::Cursor, now + secs(1));
    assert!(cursor.request_stop(BackendId::Cursor, now + secs(6)));
    assert!(!cursor.request_stop(BackendId::Cursor, now + secs(12)));
    assert_eq!(cursor.deadline(), Some(now + secs(16)));

    let mut codex = StopClock::start(BackendId::Codex, now);
    codex.acknowledge(now + secs(25));
    let settlement = codex.deadline();
    assert!(settlement > now + secs(30) && settlement <= now + secs(60));
    codex.acknowledge(now + secs(40));
    assert_eq!(codex.deadline(), settlement);
    let mut late = StopClock::start(BackendId::Codex, now);
    late.acknowledge(late.deadline());
    assert_eq!(late.deadline(), now + secs(30));
}

#[test]
fn detached_receipts_cannot_settle_another_binding_operation_or_native_dispatch() {
    let binding = Binding {
        instance: 7,
        epoch: 4,
    };
    let retired = Binding {
        epoch: 3,
        ..binding
    };
    let operation = OperationId(2);
    let event = |binding, operation, interaction| RuntimeEvent {
        binding,
        operation: Some(operation),
        kind: RuntimeEventKind::Agent(AgentEvent::Interaction(interaction)),
    };
    let receipt = |request: &str, confirmed| InteractionEvent::PromptSettlement {
        request_id: request.into(),
        session_id: "session".into(),
        confirmed,
    };
    for backend in BackendId::ALL
        .into_iter()
        .filter(|backend| *backend != BackendId::Pi)
    {
        let mut turn = DetachedTurn::new(binding, operation, backend);
        let dispatch = event(
            binding,
            operation,
            InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: "native".into(),
                session_id: "session".into(),
            },
        );
        assert_eq!(turn.observe(&dispatch, false), Settlement::Pending);
        let idle = RuntimeEvent {
            binding,
            operation: None,
            kind: RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(
                AgentStatus::Idle,
            ))),
        };
        assert_eq!(turn.observe(&idle, false), Settlement::Pending);
        assert_eq!(
            turn.observe(&event(binding, operation, receipt("native", true)), false),
            Settlement::Held
        );
        let admission = event(
            binding,
            operation,
            InteractionEvent::PromptAdmission {
                request_id: "native".into(),
                session_id: "session".into(),
                expects_run: true,
            },
        );
        assert_eq!(turn.observe(&admission, false), Settlement::Pending);
        for stale in [
            event(retired, operation, receipt("native", true)),
            event(binding, OperationId(1), receipt("native", true)),
            event(binding, operation, receipt("old-request", true)),
        ] {
            assert_eq!(turn.observe(&stale, false), Settlement::Pending);
        }
        assert_eq!(
            turn.observe(&event(binding, operation, receipt("native", false)), false),
            Settlement::Held
        );
        let settled = event(binding, operation, receipt("native", true));
        assert_eq!(turn.observe(&settled, false), Settlement::Run);
        assert_eq!(turn.observe(&settled, false), Settlement::Pending);
    }
}

#[test]
fn pi_detached_settlement_requires_a_run_finish_followed_by_owned_idle() {
    let binding = Binding {
        instance: 5,
        epoch: 3,
    };
    let mut turn = DetachedTurn::new(binding, OperationId(1), BackendId::Pi);
    let event = |binding, kind| RuntimeEvent {
        binding,
        operation: None,
        kind: RuntimeEventKind::Agent(kind),
    };
    let dispatch = event(
        binding,
        AgentEvent::Interaction(InteractionEvent::PromptDispatched {
            record_id: None,
            request_id: "native".into(),
            session_id: "session".into(),
        }),
    );
    let fact = |fact| {
        event(
            binding,
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: Vec::new(),
                fact,
            })),
        )
    };
    let idle = |binding| {
        event(
            binding,
            AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)),
        )
    };
    assert_eq!(turn.observe(&dispatch, true), Settlement::Pending);
    assert_eq!(
        turn.observe(&fact(TimelineFact::RunStarted), false),
        Settlement::Pending
    );
    assert_eq!(turn.observe(&idle(binding), false), Settlement::Pending);
    assert_eq!(
        turn.observe(&fact(TimelineFact::RunFinished), false),
        Settlement::Pending
    );
    assert_eq!(
        turn.observe(
            &idle(Binding {
                epoch: 2,
                ..binding
            }),
            false
        ),
        Settlement::Pending
    );
    assert_eq!(turn.observe(&idle(binding), false), Settlement::Run);
    assert_eq!(turn.observe(&idle(binding), false), Settlement::Pending);
}

#[test]
fn quiet_counts_from_last_observation_and_never_times_out_an_approval() {
    let now = Instant::now();
    let mut activity = Activity::new(now);
    activity.observe(now, Some(Phase::Thinking));
    activity.observe(now + secs(45), Some(Phase::Thinking));
    assert!(matches!(
        activity.update(now + secs(46), true),
        Update::Publish(Some(Progress {
            phase: Phase::Thinking,
            seconds: 46
        }))
    ));
    assert!(matches!(
        activity.update(now + secs(75), true),
        Update::Publish(Some(Progress {
            phase: Phase::Quiet,
            seconds: 30
        }))
    ));
    assert!(matches!(
        activity.update(now + secs(76), false),
        Update::Publish(None)
    ));
    assert_eq!(activity.refresh_due(), None);
    assert!(matches!(
        activity.update(now + secs(300), false),
        Update::Unchanged
    ));
}
