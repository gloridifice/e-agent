//! Spinner, settle, and reveal-adjacent animation state helpers.

#[cfg(test)]
use super::{AgentStatus, Msg, ThinkState, ToolState, SETTLE_TRANSITION_MS};
use super::{DisplayItem, RuntimeState, TranscriptFormat, ACTIVITY_SPINNER_FRAMES};
#[cfg(test)]
use ratatui::style::Color;

fn display_item_animation_active(item: &DisplayItem) -> bool {
    match item {
        DisplayItem::Activity(row) => row.animating(),
        DisplayItem::Block(block) => block.streaming && block.format != TranscriptFormat::Reasoning,
        DisplayItem::Composite { activity, .. } => activity.state.is_active(),
        DisplayItem::Thinking(node) => node.row.state.is_active(),
        DisplayItem::Card(_) => false,
    }
}
/// Whether an animation deadline is needed. This is separate from advancing
/// the clock so the event-driven main loop can remain asleep when idle.
pub fn animation_active(state: &RuntimeState, _now: std::time::Instant) -> bool {
    if state.history_page.is_some() {
        return false;
    }
    if state.side_session_opening {
        return true;
    }
    if let Some(draft) = &state.session.new_conversation {
        return draft.pending_input.is_some();
    }
    #[cfg(test)]
    if state.transcript.is_empty() && !state.msgs.is_empty() {
        return legacy_animation_active(state);
    }
    state.working_indicator_active()
        || (state.interaction.scroll.follow && state.response_indicator_key().is_some())
        || state
            .transcript
            .nodes()
            .iter()
            .any(|node| display_item_animation_active(&node.item))
}

/// Advance live spinners and mark only active public display ranges.
pub fn tick_spinners(state: &mut RuntimeState, now: std::time::Instant) -> bool {
    if let Some(draft) = &state.session.new_conversation {
        if draft.pending_input.is_some() || state.side_session_opening {
            state.session.activity_epoch.get_or_insert(now);
            if state.side_session_opening {
                state.render.activity_frame =
                    (state.render.activity_frame + 1) % ACTIVITY_SPINNER_FRAMES.len();
            }
            return true;
        }
        return false;
    }
    #[cfg(test)]
    if state.transcript.is_empty() && !state.msgs.is_empty() {
        return tick_legacy_spinners(state, now);
    }

    let mut any_pending = state.side_session_opening
        || state.working_indicator_active()
        || (state.interaction.scroll.follow && state.response_indicator_key().is_some());
    let mut dirty = Vec::new();
    let mut retry_pending = false;
    for (index, node) in state.transcript.nodes().iter().enumerate() {
        if display_item_animation_active(&node.item) {
            any_pending = true;
            retry_pending |=
                matches!(&node.item, DisplayItem::Activity(row) if row.retry.is_some());
            dirty.push(index);
        }
    }
    state.render.retry_frame = if retry_pending {
        (state.render.retry_frame + 1) % crate::app_task_strip::RETRY_FRAMES.len()
    } else {
        0
    };

    if any_pending {
        state.session.activity_epoch.get_or_insert(now);
        state.render.activity_frame =
            (state.render.activity_frame + 1) % ACTIVITY_SPINNER_FRAMES.len();
    } else {
        state.session.activity_epoch = None;
        state.render.activity_frame = 0;
    }
    dirty.sort_unstable();
    dirty.dedup();
    let animation_changed = !dirty.is_empty();
    for index in dirty {
        state.render.transcript_cache.mark_message_dirty(index);
    }
    any_pending || animation_changed
}

#[cfg(test)]
fn legacy_animation_active(state: &RuntimeState) -> bool {
    let any_pending = state.msgs.iter().any(|message| match message {
        Msg::Tool(card) => card.state == ToolState::Running,
        Msg::FileGroup(group) => group.pending(),
        Msg::Thinking(card) => card.state == ThinkState::Running,
        Msg::Activity(row) => row.state.is_active(),
        Msg::Block(block) => block.streaming && block.format != TranscriptFormat::Reasoning,
        _ => false,
    }) || matches!(state.msgs.last(), Some(Msg::Streaming { .. }))
        || state.session.working
        || state.session.status == AgentStatus::Running;
    let transitioning = state.msgs.iter().any(|message| match message {
        Msg::Tool(card) => card.done_since.is_some() && card.done_from.is_some(),
        Msg::FileGroup(group) => group.done_since.is_some() && group.done_from.is_some(),
        Msg::Thinking(card) => card.done_since.is_some() && card.done_from.is_some(),
        _ => false,
    });
    any_pending || transitioning
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegacyTransitionTick {
    None,
    Active,
    Finalize,
}

#[cfg(test)]
fn advance_legacy_transition(
    done_since: &mut Option<std::time::Instant>,
    done_from: &mut Option<Color>,
    now: std::time::Instant,
) -> LegacyTransitionTick {
    let (Some(at), Some(_)) = (*done_since, *done_from) else {
        return LegacyTransitionTick::None;
    };
    if now.saturating_duration_since(at).as_millis() < SETTLE_TRANSITION_MS {
        LegacyTransitionTick::Active
    } else {
        *done_from = None;
        LegacyTransitionTick::Finalize
    }
}

#[cfg(test)]
fn tick_legacy_spinners(state: &mut RuntimeState, now: std::time::Instant) -> bool {
    let mut any_pending = state.session.working || state.session.status == AgentStatus::Running;
    let mut animation_changed = false;
    let msg_len = state.msgs.len();
    let mut dirty = Vec::new();
    for (index, message) in state.msgs.iter_mut().enumerate() {
        let (pending, transition) = match message {
            Msg::Tool(card) => (
                card.state == ToolState::Running,
                advance_legacy_transition(&mut card.done_since, &mut card.done_from, now),
            ),
            Msg::FileGroup(group) => (
                group.pending(),
                advance_legacy_transition(&mut group.done_since, &mut group.done_from, now),
            ),
            Msg::Thinking(card) => (
                card.state == ThinkState::Running,
                advance_legacy_transition(&mut card.done_since, &mut card.done_from, now),
            ),
            Msg::Activity(row) => (row.state.is_active(), LegacyTransitionTick::None),
            Msg::Block(block) => (
                block.streaming && block.format != TranscriptFormat::Reasoning,
                LegacyTransitionTick::None,
            ),
            Msg::Streaming { .. } if index + 1 == msg_len => (true, LegacyTransitionTick::None),
            _ => (false, LegacyTransitionTick::None),
        };
        any_pending |= pending;
        if pending || transition != LegacyTransitionTick::None {
            dirty.push(index);
            animation_changed = true;
        }
    }
    if any_pending {
        state.session.activity_epoch.get_or_insert(now);
        state.render.activity_frame =
            (state.render.activity_frame + 1) % ACTIVITY_SPINNER_FRAMES.len();
    } else {
        state.session.activity_epoch = None;
        state.render.activity_frame = 0;
    }
    for index in dirty {
        state.render.transcript_cache.mark_message_dirty(index);
    }
    any_pending || animation_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{ActivityRow, DisplayId};

    #[test]
    fn tick_advances_and_wraps_the_activity_frame() {
        let mut state = RuntimeState::default();
        state.transcript.append(
            DisplayItem::Activity(ActivityRow::root(
                DisplayId::correlated("spinner", "test"),
                "test",
            )),
            None,
        );
        state.render.activity_frame = ACTIVITY_SPINNER_FRAMES.len() - 1;

        assert!(tick_spinners(&mut state, std::time::Instant::now()));
        assert_eq!(state.render.activity_frame, 0);
        assert_eq!(state.activity_spinner_frame(), ACTIVITY_SPINNER_FRAMES[0]);
    }
}
