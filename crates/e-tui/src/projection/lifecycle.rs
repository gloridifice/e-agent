use crate::{
    agent::timeline::{TimelineFact, TimelineRecord},
    display::{DisplayId, DisplayItem, DisplayTone, TranscriptBlock, TranscriptFormat},
    i18n::Language,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleProjection {
    TurnStart,
    TurnEnd {
        cancelled: bool,
        outcome: Option<DisplayItem>,
    },
    Goal(Option<String>),
    Plan(Option<String>),
    Preset(String),
    SessionState(String),
    Ignore,
}

pub fn project(event: &TimelineRecord, language: Language) -> Option<LifecycleProjection> {
    match &event.fact {
        TimelineFact::TurnStart => Some(LifecycleProjection::TurnStart),
        TimelineFact::TurnEnd {
            reason,
            error_message,
            error_code,
        } => {
            use e_runtime::agent::TurnStop;
            let stop = reason.as_deref().and_then(TurnStop::from_reason);
            let outcome = match reason.as_deref() {
                Some("error") | Some("failed")
                    if reason.as_deref() == Some("error") || error_message.is_some() =>
                {
                    let text = match (error_message, error_code) {
                        (Some(message), Some(code)) => format!("{message} ({code})"),
                        (Some(message), None) => message.clone(),
                        _ => crate::i18n::tr(language, "lifecycle.turn_error"),
                    };
                    Some(block(event, &text, DisplayTone::Error))
                }
                Some("blocked") => Some(block(
                    event,
                    &crate::i18n::tr(language, "lifecycle.blocked"),
                    DisplayTone::Dim,
                )),
                _ => stop.map(|stop| {
                    let key = match stop {
                        TurnStop::Cancelled => "lifecycle.aborted",
                        TurnStop::Interrupted => "lifecycle.interrupted",
                        TurnStop::TokenLimit => "lifecycle.max_tokens",
                        TurnStop::RequestLimit => "lifecycle.request_limit",
                        TurnStop::Refused => "lifecycle.refusal",
                    };
                    let tone = if stop == TurnStop::Cancelled {
                        DisplayTone::Dim
                    } else {
                        DisplayTone::Warning
                    };
                    block(event, &crate::i18n::tr(language, key), tone)
                }),
            };
            Some(LifecycleProjection::TurnEnd {
                cancelled: matches!(stop, Some(TurnStop::Cancelled | TurnStop::Interrupted)),
                outcome,
            })
        }
        TimelineFact::GoalChanged { summary } => Some(LifecycleProjection::Goal(
            (!summary.is_empty()).then(|| summary.clone()),
        )),
        TimelineFact::ModeChanged { mode } => Some(LifecycleProjection::Plan(
            (!mode.is_empty()).then(|| mode.clone()),
        )),
        TimelineFact::PresetSelected { preset } => {
            Some(LifecycleProjection::Preset(preset.clone()))
        }
        TimelineFact::SessionState { state } => {
            Some(LifecycleProjection::SessionState(state.clone()))
        }
        TimelineFact::StepStart { .. }
        | TimelineFact::StepEnd { .. }
        | TimelineFact::Audit { .. } => Some(LifecycleProjection::Ignore),
        _ => None,
    }
}

#[test]
fn native_limits_and_refusal_are_not_cancellations_or_silent_successes() {
    for reason in [
        "max-tokens",
        "max_tokens",
        "length",
        "max_turn_requests",
        "refusal",
    ] {
        let event = TimelineRecord {
            sequence: Some(1),
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::TurnEnd {
                reason: Some(reason.into()),
                error_message: None,
                error_code: None,
            },
        };
        for language in Language::ALL {
            assert!(
                matches!(project(&event, language), Some(LifecycleProjection::TurnEnd {
                cancelled: false, outcome: Some(DisplayItem::Block(row)),
            }) if row.tone == DisplayTone::Warning && !row.content.starts_with("lifecycle."))
            );
        }
    }
}

fn block(event: &TimelineRecord, text: &str, tone: DisplayTone) -> DisplayItem {
    DisplayItem::Block(TranscriptBlock {
        id: event.sequence.map_or_else(
            || DisplayId::correlated("turn-outcome", text),
            |seq| DisplayId::event(seq, "turn-outcome"),
        ),
        unit: None,
        content: text.to_owned(),
        format: TranscriptFormat::Plain,
        tone,
        copy_source: text.to_owned(),
        streaming: false,
    })
}
