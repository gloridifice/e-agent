//! Session attach, deferred `/new` draft, and queued-prompt state.

use super::{
    is_surface_node, AccessoryStateEffect, AgentRequest, DisplayId, DisplayItem,
    NewConversationDraft, PageStateEffect, ProjectionEffect, RuntimeState, SurfaceOperation,
    TimelineRecord, FRONTEND_REPLAY_EVENT_CAP,
};
#[cfg(test)]
use super::{Msg, ThinkingCard};
use crate::action::PromptDisplay;
use crate::projection::assistant;

#[cfg(test)]
#[path = "submission_tests.rs"]
mod tests;

pub(super) fn observation(
    language: crate::i18n::Language,
    status: e_runtime::shared_session::ObservationStatus,
) -> Option<String> {
    use crate::i18n::{tr, tr_args};
    use e_runtime::shared_session::{ObservationReason::*, ObservationStatus::*};
    Some(match status {
        Clear => return None,
        Degraded { reason, count } => {
            let key = match reason {
                Compatibility | InvalidRecord | OversizedRecord => "observation.compatibility",
                UnsupportedRequest => "observation.request",
                Projection | Capacity => "observation.projection",
                Preview => "observation.preview",
                Storage => "observation.storage",
                MissingEvidence => "observation.evidence",
            };
            format!("{} ×{count}", tr(language, key))
        }
        Reconnecting { attempt, max } => tr_args(
            language,
            "observation.reconnecting",
            &[("attempt", attempt.to_string()), ("max", max.to_string())],
        ),
        Restored { omitted: 0 } => tr(language, "observation.restored"),
        Restored { omitted } => tr_args(
            language,
            "observation.omitted",
            &[("count", omitted.to_string())],
        ),
        Stopped => tr(language, "observation.stopped"),
        CleanupUnverified => tr(language, "observation.cleanup_unverified"),
    })
}

impl RuntimeState {
    fn submission_card(&mut self, prompt: &crate::PromptInput) -> crate::display::ContentCard {
        use crate::display::{CardRole, ContentCard, DisplayId, DisplayTone};
        let id = DisplayId::correlated("submission", &self.next_local_display_id.to_string());
        self.next_local_display_id = self.next_local_display_id.wrapping_add(1);
        let displayed = prompt.display_text_in(self.config.language, self.config.images_enabled());
        ContentCard {
            id,
            unit: None,
            header: None,
            content: prompt
                .skill_name()
                .map_or_else(|| displayed.clone(), str::to_owned),
            role: if prompt.skill_name().is_some() {
                CardRole::Skill
            } else if prompt.has_images() {
                CardRole::Attachment
            } else {
                CardRole::User
            },
            tone: DisplayTone::Normal,
            horizontal_padding: self.config.user_input_padding,
            copy_source: displayed,
        }
    }

    pub(crate) fn submission_message_card(
        prompt: &crate::PromptInput,
        skill_card: &crate::display::ContentCard,
    ) -> Option<crate::display::ContentCard> {
        let (_, message) = prompt.skill_invocation()?;
        if message.is_empty() {
            return None;
        }
        let mut card = skill_card.clone();
        card.id = crate::display::DisplayId(format!("{}:message", card.id.0));
        card.content = message.to_owned();
        card.copy_source = message.to_owned();
        card.role = crate::display::CardRole::User;
        card.unit = None;
        Some(card)
    }

    pub fn admit_submission(&mut self, prompt: &crate::PromptInput, start_work: bool) {
        self.fold_shell_output();
        let card = self.submission_card(prompt);
        let message_card = Self::submission_message_card(prompt, &card);
        for mut card in std::iter::once(card).chain(message_card) {
            card.unit = Some(self.allocate_copy_unit(&card.copy_source));
            self.pending_submissions.push(card.id.clone());
            self.insert_transcript_item(DisplayItem::Card(card), None, None);
        }
        self.refresh_link_copy();
        self.projector.tool_family.close_group();
        self.render.transcript_cache.invalidate();
        if start_work {
            self.session.response_wait.begin();
            self.session
                .activity_epoch
                .get_or_insert_with(std::time::Instant::now);
            self.start_thinking();
        }
    }

    fn routed_id(&self, kind: &str, submission: u64) -> DisplayId {
        self.identity.as_ref().map_or_else(
            || DisplayId::correlated(kind, &submission.to_string()),
            |identity| {
                crate::projection::identity::display(kind, identity.scope.submission(submission))
            },
        )
    }

    pub fn show_routed_submission(&mut self, submission: u64, text: &str) {
        let id = self.routed_id("routed-user", submission);
        if self.transcript.get(&id).is_some() {
            return;
        }
        self.fold_shell_output();
        let prompt =
            crate::PromptInput::text(e_runtime::reply_citations::visible_text(text).into_owned());
        let mut card = self.submission_card(&prompt);
        card.id = id;
        let message = Self::submission_message_card(&prompt, &card);
        for mut card in std::iter::once(card).chain(message) {
            card.unit = Some(self.allocate_copy_unit(&card.copy_source));
            self.insert_transcript_item(DisplayItem::Card(card), None, None);
        }
        self.refresh_link_copy();
        self.projector.tool_family.close_group();
        self.render.transcript_cache.invalidate();
    }

    pub fn routed_echo(&mut self, submission: u64, record: TimelineRecord) {
        use crate::preview::{PreviewContent, PreviewKey, PreviewRef, PreviewRevision};
        let crate::agent::TimelineFact::UserMessage {
            text, source_kind, ..
        } = record.fact
        else {
            return;
        };
        if source_kind.as_deref() != Some("skill-invocation") {
            self.show_routed_submission(submission, &text);
            return;
        }
        let id = self.routed_id("routed-user", submission);
        let Some(DisplayItem::Card(card)) = self.transcript.get_mut(&id).map(|node| &mut node.item)
        else {
            return;
        };
        card.copy_source.clone_from(&text);
        if let Some(unit) = card.unit {
            self.render.units.insert(unit, text.clone());
        }
        self.transcript.touch(&id);
        let revision = PreviewRevision(self.transcript.generation());
        self.preview_refs.insert(
            id.clone(),
            PreviewRef::Inline {
                key: PreviewKey(format!("context:{}", id.0)),
                revision,
                content: PreviewContent::MutedMarkdown(text),
            },
        );
        self.render.transcript_cache.invalidate();
    }

    pub fn set_routed_submission_notice(
        &mut self,
        submission: u64,
        delivery_error: bool,
        text: Option<String>,
    ) {
        use crate::display::{DisplayTone, TranscriptBlock, TranscriptFormat};
        let user = self.routed_id("routed-user", submission);
        let notice = self.routed_id("routed-notice", submission);
        let id = if delivery_error {
            self.routed_id("routed-delivery-error", submission)
        } else {
            notice.clone()
        };
        let Some(user_position) = self.transcript.position(&user) else {
            return;
        };
        if let Some(text) = text {
            if self.transcript.get(&id).is_some_and(
                |node| matches!(&node.item, DisplayItem::Block(block) if block.content == text),
            ) {
                return;
            }
            let item = DisplayItem::Block(TranscriptBlock {
                id: id.clone(),
                unit: None,
                content: text.clone(),
                format: TranscriptFormat::CenteredNotice,
                tone: DisplayTone::Dim,
                copy_source: text,
                streaming: false,
            });
            if self.transcript.replace(&id, item.clone(), None).is_none() {
                let after = if delivery_error {
                    self.transcript.position(&notice).unwrap_or(user_position)
                } else {
                    user_position
                };
                self.transcript.insert(after + 1, item, None);
            }
        } else if let Some(index) = self.transcript.position(&id) {
            self.transcript.remove(index);
        } else {
            return;
        }
        self.render.transcript_cache.invalidate();
    }

    pub fn begin_new_conversation(&mut self, mode: impl Into<String>) {
        self.session.response_wait = Default::default();
        self.session.macro_admissions.clear();
        self.session.macro_draft_input = None;
        self.clear_shell();
        self.render.transcript_cache.invalidate();
        self.session.new_conversation = Some(NewConversationDraft {
            mode: mode.into(),
            pending_input: None,
            pending_card: None,
            attached: false,
            notice: None,
        });
        // The `/new` page starts empty: the previous session's preview must
        // not carry over into the draft page.
        self.preview.clear();
        self.refresh_link_copy();
    }

    /// Retain the first prompt and return the atomic materialization payload.
    /// A second submission while creation is in flight is rejected by the
    /// controller rather than entering the retained old session's queue.
    pub fn materialize_new_conversation(
        &mut self,
        prompt: crate::PromptInput,
    ) -> Option<AgentRequest> {
        let language = self.config.language;
        let card = self.submission_card(&prompt);
        let draft = self.session.new_conversation.as_mut()?;
        if draft.pending_input.is_some() {
            return None;
        }
        draft.pending_input = Some(prompt.clone());
        draft.pending_card = Some(card);
        draft.attached = false;
        draft.notice = Some(crate::i18n::tr(language, "lifecycle.creating_conversation"));
        Some(AgentRequest::NewInput {
            mode: draft.mode.clone(),
            prompt,
        })
    }

    pub fn restore_new_conversation_input(&mut self) -> Option<crate::PromptInput> {
        let draft = self.session.new_conversation.as_mut()?;
        draft.notice = None;
        draft.pending_card = None;
        draft.pending_input.take()
    }

    pub fn set_new_conversation_notice(&mut self, notice: impl Into<String>) {
        if let Some(draft) = self.session.new_conversation.as_mut() {
            draft.notice = Some(notice.into());
        }
    }

    pub fn is_new_conversation(&self) -> bool {
        self.session.new_conversation.is_some()
    }

    /// Restore an application-owned page without converting local entries to agent events.
    pub fn restore_local_transcript(&mut self, entries: &[super::LocalTranscriptEntry]) {
        self.replaying = true;
        for entry in entries {
            self.apply_local_transcript_entry(entry);
        }
        self.replaying = false;
        self.session.history_loading = false;
    }

    /// Apply a typed replay window. The client replay budget is generated
    /// from the canonical wire contract and protects the local render cache.
    pub fn apply_snapshot(&mut self, events: &[TimelineRecord], bridge_truncated: bool) {
        let mut surface: Vec<&TimelineRecord> = events
            .iter()
            .filter(|event| event.is_replay_relevant())
            .collect();
        let truncated = bridge_truncated || surface.len() > FRONTEND_REPLAY_EVENT_CAP;
        if truncated {
            surface = surface.split_off(surface.len().saturating_sub(FRONTEND_REPLAY_EVENT_CAP));
            self.session.snapshot_truncated = true;
            self.push_system_message(crate::i18n::tr(
                self.config.language,
                "history.snapshot_truncated",
            ));
        }
        self.replaying = true;
        for event in surface {
            self.apply_host_event(event);
        }
        self.replaying = false;
        self.session.history_exhausted = !truncated;
        self.session.history_loading = false;
    }

    /// Classify one typed host event, apply semantic surface effects, then
    /// reduce the event into the compatibility message projection.
    pub fn apply_host_event(&mut self, event: &TimelineRecord) {
        if let crate::agent::timeline::TimelineFact::ToolSnapshot { fact, snapshot } = &event.fact {
            let inner = TimelineRecord {
                fact: (**fact).clone(),
                ..event.clone()
            };
            self.apply_host_event(&inner);
            self.attach_tool_snapshot(&inner.fact, snapshot);
            return;
        }
        if let Some(seq) = event.sequence {
            self.session.min_seq = Some(self.session.min_seq.map_or(seq, |m| m.min(seq)));
        }
        let effects = self.projector.effects(event);
        #[cfg(test)]
        let mut replacement_insert = None;
        for effect in effects {
            match effect {
                ProjectionEffect::SurfaceMutation {
                    mut remove_indices,
                    insert_at,
                } => {
                    if let Some(SurfaceOperation::Replace { start, end }) = event.surface {
                        self.pending_transcript_insert = self.transcript.first_surface_position(
                            &event.source_sequences,
                            start,
                            end,
                        );
                        self.transcript
                            .remove_surfaces(&event.source_sequences, start, end);
                    }
                    remove_indices.sort_unstable_by(|left, right| right.cmp(left));
                    for index in remove_indices {
                        #[cfg(test)]
                        if index < self.msgs.len() {
                            self.msgs.remove(index);
                        }
                        self.projector.remove_display_index(index);
                    }
                    #[cfg(test)]
                    {
                        replacement_insert = insert_at;
                    }
                    #[cfg(not(test))]
                    let _ = insert_at;
                    self.render.transcript_cache.invalidate();
                }
                ProjectionEffect::Reduce { insert_at } => {
                    if !self.replaying {
                        self.session.response_wait.observe(&event.fact);
                    }
                    #[cfg(not(test))]
                    let _ = insert_at;
                    #[cfg(test)]
                    let before = self.msgs.len();
                    if let Some(mutations) = assistant::project_with_language(
                        event,
                        self.config.user_input_padding,
                        self.config.language,
                        self.config.images_enabled(),
                    ) {
                        self.reduce_assistant_event(event, mutations);
                    } else if let Some(mutation) = self.project_tool_family(event) {
                        self.reduce_tool_family(event, mutation);
                    } else {
                        let handled = self.reduce_activity_families(event);
                        debug_assert!(
                            handled,
                            "unhandled typed TimelineRecord family: {:?}",
                            event.fact
                        );
                    }
                    #[cfg(test)]
                    let target = insert_at.or(replacement_insert);
                    #[cfg(test)]
                    if let Some(target) = target.filter(|target| *target < before) {
                        let appended: Vec<Msg> = self.msgs.drain(before..).collect();
                        self.msgs.splice(target..target, appended);
                    }
                    self.record_surface_owner(event);
                }
                ProjectionEffect::Display(item) => {
                    match item {
                        crate::display::DisplayItem::Block(mut block) => {
                            if block.unit.is_none() {
                                block.unit = Some(self.allocate_copy_unit(&block.copy_source));
                            }
                            let surface_seq = event
                                .sequence
                                .filter(|_| event.surface == Some(SurfaceOperation::Append));
                            self.insert_transcript_item(
                                DisplayItem::Block(block.clone()),
                                surface_seq,
                                None,
                            );
                            let index = self.transcript.len().saturating_sub(1);
                            #[cfg(test)]
                            self.msgs.push(Msg::Block(block));
                            if let Some(seq) = surface_seq {
                                self.projector.record_surface_owner(seq, index, false);
                            }
                        }
                        crate::display::DisplayItem::Card(mut card) => {
                            if card.unit.is_none() {
                                card.unit = Some(self.allocate_copy_unit(&card.copy_source));
                            }
                            self.insert_transcript_item(
                                DisplayItem::Card(card.clone()),
                                event.sequence.filter(|_| is_surface_node(&event.fact)),
                                None,
                            );
                            #[cfg(test)]
                            self.msgs.push(Msg::Card(card));
                        }
                        crate::display::DisplayItem::Activity(row) => self.upsert_activity(row),
                        crate::display::DisplayItem::Thinking(mut node) => {
                            if node.unit.is_none() && !node.copy_source.is_empty() {
                                node.unit = Some(self.allocate_copy_unit(&node.copy_source));
                            }
                            self.insert_transcript_item(
                                DisplayItem::Thinking(node.clone()),
                                event.sequence.filter(|_| is_surface_node(&event.fact)),
                                None,
                            );
                            #[cfg(test)]
                            self.msgs
                                .push(Msg::Thinking(ThinkingCard::from_node(&node)));
                        }
                        crate::display::DisplayItem::Composite {
                            activity,
                            mut detail,
                        } => {
                            if detail.unit.is_none() {
                                detail.unit = Some(self.allocate_copy_unit(&detail.copy_source));
                            }
                            self.insert_transcript_item(
                                DisplayItem::Composite {
                                    activity: activity.clone(),
                                    detail: detail.clone(),
                                },
                                event.sequence.filter(|_| is_surface_node(&event.fact)),
                                None,
                            );
                            #[cfg(test)]
                            {
                                self.msgs.push(Msg::Activity(activity));
                                self.msgs.push(Msg::Card(detail));
                            }
                        }
                    }
                    self.render.transcript_cache.invalidate();
                }
                ProjectionEffect::PageState(PageStateEffect::Title(title)) => {
                    if !self.application_conversation {
                        self.session.session_title = title;
                    }
                }
                ProjectionEffect::AccessoryState(AccessoryStateEffect::Todo(todos)) => {
                    self.todos = todos;
                }
                ProjectionEffect::AccessoryState(AccessoryStateEffect::ClearTodo) => {
                    self.todos.clear();
                }
                ProjectionEffect::CompatibilityError(message) => {
                    self.push_error_message(message);
                }
                ProjectionEffect::Ignore => {
                    if !self.replaying {
                        self.session.response_wait.observe_lifecycle(&event.fact);
                    }
                }
            }
        }
        self.pending_transcript_insert = None;
        let timeline = &mut self.timeline;
        if timeline.transcript.take_owner_invalidation() {
            let active = |id: &DisplayId| timeline.transcript.position(id).is_some();
            timeline.preview_refs.retain(|id, _| active(id));
            timeline.tool_items.retain(|id, _| active(id));
        }
        self.reconcile_latest_preview();
    }

    fn record_surface_owner(&mut self, event: &TimelineRecord) {
        let Some(seq) = event.sequence.filter(|_| is_surface_node(&event.fact)) else {
            return;
        };
        if let Some(index) = self
            .transcript
            .nodes()
            .iter()
            .position(|node| node.surface_seq == Some(seq))
        {
            self.projector.record_surface_owner(
                seq,
                index,
                matches!(event.surface, Some(SurfaceOperation::Replace { .. })),
            );
        }
    }
}
