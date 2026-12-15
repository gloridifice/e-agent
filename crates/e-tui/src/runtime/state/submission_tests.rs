use super::*;
use crate::{
    agent::timeline::{MessageSource, TimelineFact},
    display::CardRole,
    PromptInput,
};

fn echo(sequence: u64, text: &str, skill: Option<&str>) -> TimelineRecord {
    TimelineRecord {
        sequence: Some(sequence),
        time_ms: None,
        surface: Some(SurfaceOperation::Append),
        source_sequences: Vec::new(),
        fact: TimelineFact::UserMessage {
            text: text.into(),
            source_kind: Some(
                if skill.is_some() {
                    "skill-invocation"
                } else {
                    "user"
                }
                .into(),
            ),
            content: Vec::new(),
            source: MessageSource {
                summary: skill.map(str::to_owned),
                ..Default::default()
            },
        },
    }
}

#[test]
fn submission_is_visible_and_working_before_echo_then_reconciles_once() {
    let mut state = RuntimeState::default();
    for sequence in 1..=2 {
        state.admit_submission(&PromptInput::text("hello"), true);
        assert!(state.session.working);
        assert!(state.session.activity_epoch.is_some());
        let cards = state
            .transcript
            .nodes()
            .iter()
            .filter(|node| matches!(node.item, DisplayItem::Card(_)))
            .count();
        assert_eq!(cards, sequence as usize);
        state.apply_host_event(&echo(sequence, "hello", None));
        assert!(state.pending_submissions.is_empty());
        assert!(
            state.session.working,
            "an idle-status echo must not end pending work"
        );
        let cards = state
            .transcript
            .nodes()
            .iter()
            .filter(|node| matches!(node.item, DisplayItem::Card(_)))
            .count();
        assert_eq!(cards, sequence as usize);
        state.stop_thinking();
    }
}

#[test]
fn routed_skill_instructions_belong_only_to_the_echoed_submission() {
    let mut state = RuntimeState::default();
    state.attach_projection("chat", "stream", None);
    let line = "/skill:review check";
    state.show_routed_submission(1, line);
    state.show_routed_submission(2, line);
    state.routed_echo(2, echo(1, "full instructions", Some("review")));
    state.routed_echo(2, echo(2, line, None));
    let sources: Vec<_> = state
        .transcript
        .nodes()
        .iter()
        .map(|node| {
            let DisplayItem::Card(card) = &node.item else {
                panic!("expected skill or message")
            };
            card.copy_source.as_str()
        })
        .collect();
    assert_eq!(sources, [line, "check", "full instructions", "check"]);
}

#[test]
fn skill_echo_replaces_local_card_and_keeps_full_copy_source_without_thinking() {
    let mut state = RuntimeState::default();
    state.admit_submission(&PromptInput::text("/skill:review"), true);
    assert_eq!(state.transcript.len(), 1);
    assert!(
        matches!(&state.transcript.nodes()[0].item, DisplayItem::Card(card)
        if card.role == CardRole::Skill && card.content == "review")
    );
    state.apply_host_event(&echo(1, "full skill instructions", Some("review")));
    assert_eq!(state.transcript.len(), 1);
    let DisplayItem::Card(card) = &state.transcript.nodes()[0].item else {
        panic!("skill first")
    };
    assert_eq!(card.copy_source, "full skill instructions");
    assert_eq!(
        state
            .render
            .units
            .get(&card.unit.unwrap())
            .map(String::as_str),
        Some("full skill instructions")
    );
    assert!(state.pending_submissions.is_empty());
    assert!(state.preview_refs.contains_key(&card.id));
}

#[test]
fn surface_replacement_drops_only_the_superseded_skill_preview() {
    let mut state = RuntimeState::default();
    state.apply_host_event(&echo(1, "first instructions", Some("review")));
    state.apply_host_event(&echo(2, "second instructions", Some("audit")));
    let first = state.transcript.nodes()[0].id().clone();
    let second = state.transcript.nodes()[1].id().clone();
    assert!(state.preview_refs.contains_key(&first));

    let mut replacement = echo(3, "plain text", None);
    replacement.surface = Some(SurfaceOperation::Replace { start: 1, end: 1 });
    state.apply_host_event(&replacement);
    assert!(!state.preview_refs.contains_key(&first));
    assert!(state.preview_refs.contains_key(&second));
}

#[test]
fn late_skill_echo_is_inserted_before_streamed_reasoning() {
    let mut state = RuntimeState::default();
    state.session.status = crate::SessionStatus::Running;
    state.apply_host_event(&TimelineRecord {
        sequence: Some(1),
        time_ms: None,
        surface: None,
        source_sequences: Vec::new(),
        fact: TimelineFact::AssistantChunk {
            text: String::new(),
            reasoning: "Checking the scope".into(),
            turn: Some(1),
            step: Some(0),
            usage: None,
        },
    });
    state.apply_host_event(&echo(2, "instructions", Some("review")));
    let [first, second] = state.transcript.nodes() else {
        panic!("expected a skill card and a reasoning row");
    };
    assert!(matches!(&first.item, DisplayItem::Card(card) if card.role == CardRole::Skill));
    assert!(matches!(
        &second.item,
        DisplayItem::Thinking(node) if node.content == "Checking the scope"
    ));
}

#[test]
fn first_skill_in_draft_has_immediate_card_and_can_be_restored_on_failure() {
    let mut state = RuntimeState::default();
    state.begin_new_conversation("standard");
    let prompt = PromptInput::text("/skill:review");
    assert!(matches!(
        state.materialize_new_conversation(prompt.clone()),
        Some(AgentRequest::NewInput { .. })
    ));
    let draft = state.session.new_conversation.as_ref().unwrap();
    assert_eq!(draft.pending_card.as_ref().unwrap().role, CardRole::Skill);
    assert!(crate::runtime::state::animation_active(
        &state,
        std::time::Instant::now()
    ));
    assert!(state
        .materialize_new_conversation(PromptInput::text("second"))
        .is_none());
    assert_eq!(state.restore_new_conversation_input(), Some(prompt));
    assert!(state
        .session
        .new_conversation
        .as_ref()
        .unwrap()
        .pending_card
        .is_none());
    assert!(!crate::runtime::state::animation_active(
        &state,
        std::time::Instant::now()
    ));
}
