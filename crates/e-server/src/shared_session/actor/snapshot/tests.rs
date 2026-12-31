use super::*;
use crate::shared_session::remote::project;
use e_runtime::composer::{ComposerFacts, ComposerMode::*};

#[test]
fn visitor_and_local_input_agree_across_tool_steps_and_resnapshot() {
    let row = |fact| {
        AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            sequence: None,
            time_ms: None,
            source_sequences: vec![],
            surface: None,
            fact,
        }))
    };
    let status = |status| AgentEvent::Session(SessionEvent::Status(status));
    let mut live = LiveState::default();
    let mut local = ComposerFacts::default();
    let mut visitor = ComposerFacts::default();
    for (index, (event, expected)) in [
        (
            AgentEvent::Session(SessionEvent::ControlPending(true)),
            Ordinary,
        ),
        (status(AgentStatus::Running), FollowUp),
        (row(TimelineFact::TurnStart), FollowUp),
        (
            row(TimelineFact::TurnEnd {
                reason: Some("toolUse".into()),
                error_message: None,
                error_code: None,
            }),
            FollowUp,
        ),
        (
            row(TimelineFact::AutoCompactionStarted {
                id: "current".into(),
            }),
            AfterTurn,
        ),
        (
            row(TimelineFact::AutoCompactionFinished {
                id: "old".into(),
                error: None,
            }),
            AfterTurn,
        ),
        (
            row(TimelineFact::AutoCompactionFinished {
                id: "current".into(),
                error: None,
            }),
            FollowUp,
        ),
        (status(AgentStatus::Idle), Ordinary),
    ]
    .into_iter()
    .enumerate()
    {
        local.observe_live(&event);
        let update = Update::Agent(event);
        live.observe(BackendId::Pi, &update, 128);
        let message = project(
            Arc::new(ServerMessage::Update {
                sequence: index as u64 + 1,
                update,
            }),
            None,
        )
        .unwrap();
        let ServerMessage::Update {
            update: Update::Agent(event),
            ..
        } = message.as_ref()
        else {
            panic!("missing visitor event")
        };
        visitor.observe_live(event);
        let mut attached = ComposerFacts::default();
        for wire in live.events(false, false) {
            let wire = project(wire, None).unwrap();
            let ServerMessage::SnapshotEvent { event } = wire.as_ref() else {
                panic!("missing snapshot event")
            };
            attached.observe_live(event);
        }
        assert_eq!(
            [local.mode(), visitor.mode(), attached.mode()],
            [expected; 3],
            "event {index}"
        );
    }
}
