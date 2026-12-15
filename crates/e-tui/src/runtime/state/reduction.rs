//! Timeline/snapshot/history reduction and assistant/tool/activity mutation application.

use crate::agent::tool::ToolPreviewExt;

#[cfg(test)]
use super::{
    breathing_color, exit_marker, legacy_file_action, settle_group, DisplayTone, FileGroup,
    FileItem, Msg, ThinkingCard, ToolCard, ToolState,
};
use super::{
    host_event_time, is_surface_node, mutation_id, relativize_tool_preview, tool_preview_result,
    ActivityMutation, ActivityRow, ActivityState, AgentStatus, AssistantMutation, CardRole,
    CommandProjection, DisplayId, DisplayItem, LifecycleProjection, PendingActivityEnrichment,
    PendingActivityResult, PendingToolResult, PreviewContent, PreviewKey, PreviewRef,
    PreviewRevision, RuntimeState, ThinkingNode, TimelineFact, TimelineRecord, ToolMetrics,
    ToolMutation, TranscriptBlock, WorkflowProjection,
};
use crate::{
    execution_history::ObservedOutputLines,
    projection::{command, lifecycle, retry, workflow},
};

impl RuntimeState {
    pub(super) fn allocate_copy_unit(&mut self, source: &str) -> u64 {
        let unit = self.render.next_unit;
        self.render.next_unit += 1;
        self.render.units.insert(unit, source.to_owned());
        unit
    }

    pub(super) fn insert_transcript_item(
        &mut self,
        item: DisplayItem,
        surface_seq: Option<u64>,
        preferred: Option<usize>,
    ) -> usize {
        if let Some(index) = self.pending_transcript_insert.take().or(preferred) {
            self.transcript.insert(index, item, surface_seq)
        } else {
            self.transcript.append(item, surface_seq)
        }
    }

    pub(super) fn upsert_activity(&mut self, mut row: crate::display::ActivityRow) {
        let id = row.id.clone();
        if let Some(pending) = self.projector.take_activity_result(&id) {
            row.state = pending.state;
            if let Some(label) = pending.label {
                row.label = label;
            }
            if let Some(summary) = pending.summary {
                row.summary = summary;
            }
        }
        if !self.replaying {
            self.session.response_wait.observe_progress(&row);
        }
        let retry_index = row
            .retry
            .as_ref()
            .and_then(|_| self.transcript.position(&id));
        if let Some(node) = self.transcript.get_mut(&id) {
            let wait_only_changed = match (&mut node.item, &row.retry) {
                (DisplayItem::Activity(previous), Some(retry)) if previous.retry.is_some() => {
                    previous.retry.as_mut().expect("retry activity").wait = retry.wait;
                    previous == &row
                }
                _ => false,
            };
            if !wait_only_changed {
                node.item = DisplayItem::Activity(row.clone());
                self.transcript.touch(&id);
            }
        } else {
            self.insert_transcript_item(DisplayItem::Activity(row.clone()), None, None);
        }
        #[cfg(test)]
        {
            if let Some(existing) = self.msgs.iter_mut().find_map(|msg| match msg {
                Msg::Activity(existing) if existing.id == id => Some(existing),
                _ => None,
            }) {
                *existing = row.clone();
            } else {
                self.msgs.push(Msg::Activity(row.clone()));
            }
        }
        if let Some(index) = retry_index {
            self.render.transcript_cache.mark_message_dirty(index);
        } else {
            self.render.transcript_cache.invalidate();
        }
    }

    pub(super) fn apply_pending_activity_enrichments(&mut self) {
        for (id, enrichment) in self.projector.take_activity_enrichments() {
            #[cfg(test)]
            if let Some(row) = self.msgs.iter_mut().find_map(|msg| match msg {
                Msg::Activity(row) if row.id == id => Some(row),
                _ => None,
            }) {
                row.summary = enrichment.summary.clone();
                if enrichment.start_ms.is_some() {
                    row.start_ms = enrichment.start_ms;
                }
                self.render.transcript_cache.invalidate();
            }
            if let Some(node) = self.transcript.get_mut(&id) {
                if let DisplayItem::Activity(row) = &mut node.item {
                    row.summary = enrichment.summary;
                    if enrichment.start_ms.is_some() {
                        row.start_ms = enrichment.start_ms;
                    }
                }
                self.transcript.touch(&id);
            }
        }
    }

    pub(super) fn settle_activity_state(
        &mut self,
        id: &DisplayId,
        state: ActivityState,
        label: Option<&str>,
        summary: Option<&str>,
    ) -> bool {
        let mut settled = false;
        #[cfg(test)]
        if let Some(row) = self.msgs.iter_mut().find_map(|msg| match msg {
            Msg::Activity(row) if &row.id == id => Some(row),
            _ => None,
        }) {
            row.state = state;
            if let Some(label) = label {
                row.label = label.to_owned();
            }
            if let Some(summary) = summary {
                row.summary = summary.to_owned();
            }
            settled = true;
        }
        if let Some(node) = self.transcript.get_mut(id) {
            if let DisplayItem::Activity(row) = &mut node.item {
                row.state = state;
                if let Some(label) = label {
                    row.label = label.to_owned();
                }
                if let Some(summary) = summary {
                    row.summary = summary.to_owned();
                }
                settled = true;
            }
            self.transcript.touch(id);
        }
        if settled {
            if !self.replaying && !state.is_active() {
                self.session.response_wait.settle_progress(id);
            }
            self.render.transcript_cache.invalidate();
        }
        settled
    }

    pub(super) fn settle_activity(
        &mut self,
        id: &DisplayId,
        success: bool,
        summary: Option<&str>,
    ) -> bool {
        self.settle_activity_state(
            id,
            if success {
                ActivityState::Success
            } else {
                ActivityState::Failure
            },
            None,
            summary,
        )
    }

    pub(super) fn settle_activity_state_or_remember(
        &mut self,
        id: DisplayId,
        state: ActivityState,
        label: Option<String>,
        summary: Option<String>,
    ) {
        if !self.settle_activity_state(&id, state, label.as_deref(), summary.as_deref()) {
            self.projector.remember_activity_result(
                id,
                PendingActivityResult {
                    state,
                    label,
                    summary,
                },
            );
        }
    }

    #[cfg(test)]
    pub(super) fn apply_tool_result_to_display(
        &mut self,
        call_id: &str,
        output: &str,
        is_error: bool,
        output_truncated: bool,
        now_ms: u64,
    ) -> bool {
        let index = self.msgs.iter().rposition(|msg| match msg {
            Msg::Tool(card) => card.call_id == call_id,
            Msg::FileGroup(group) => group.items.iter().any(|item| item.call_id == call_id),
            _ => false,
        });
        let breath_now = breathing_color(&self.config.theme(), self.breath_phase());
        let Some(msg) = index.and_then(|index| self.msgs.get_mut(index)) else {
            return false;
        };
        let ok = exit_marker(output) == 0 && !is_error;
        match msg {
            Msg::FileGroup(group) => {
                let Some(item) = group.items.iter_mut().find(|item| item.call_id == call_id) else {
                    return false;
                };
                item.ok = Some(ok);
                settle_group(group, breath_now);
            }
            Msg::Tool(card) if card.call_id == call_id && card.state == ToolState::Running => {
                card.state = ToolState::Done {
                    ok,
                    lines: ObservedOutputLines::from_output(output, output_truncated).count,
                    lines_truncated: output_truncated,
                    duration_ms: now_ms.saturating_sub(card.start_ms),
                };
                card.done_since = Some(std::time::Instant::now());
                card.done_from = Some(breath_now);
            }
            _ => return false,
        }
        self.render.transcript_cache.invalidate();
        true
    }

    pub(super) fn reduce_assistant_event(
        &mut self,
        event: &TimelineRecord,
        mutations: Vec<AssistantMutation>,
    ) {
        match &event.fact {
            TimelineFact::UserMessage { .. } => {
                if !self.replaying {
                    self.fold_shell_output();
                }
                self.projector.tool_family.close_group();
                self.render.transcript_cache.invalidate();
                if self.session.status == AgentStatus::Idle && self.pending_submissions.is_empty() {
                    self.stop_thinking();
                }
            }
            TimelineFact::AssistantChunk {
                text,
                turn,
                step,
                usage,
                ..
            } => {
                self.record_usage(*turn, *step, *usage);
                if !text.is_empty() {
                    self.projector.tool_family.close_group();
                    self.stop_thinking();
                }
            }
            TimelineFact::AssistantMessage {
                text,
                turn,
                step,
                usage,
                ..
            } => {
                self.record_usage(*turn, *step, *usage);
                if !text.is_empty() {
                    self.projector.tool_family.close_group();
                }
                self.stop_thinking();
                self.resolve_step_retry(*turn, *step);
            }
            _ => return,
        }

        for mutation in mutations {
            match mutation {
                AssistantMutation::Append(item) => {
                    self.append_assistant_item(event, item);
                    self.render.transcript_cache.invalidate();
                }
                AssistantMutation::UpsertReasoning(mut block) => {
                    let (turn, step, live) = match &event.fact {
                        TimelineFact::AssistantChunk {
                            turn, step, text, ..
                        } => (*turn, *step, text.is_empty()),
                        TimelineFact::AssistantMessage { turn, step, .. } => (*turn, *step, false),
                        _ => unreachable!("reasoning projects from assistant output"),
                    };
                    if let Some(identity) = &mut self.identity {
                        block.id = identity.assistant(turn, step, true, block.streaming);
                    }
                    self.upsert_reasoning_store(block, turn, live && !self.replaying);
                }
                AssistantMutation::UpsertAnswer(mut block) => {
                    if let Some(identity) = &mut self.identity {
                        let (TimelineFact::AssistantChunk { turn, step, .. }
                        | TimelineFact::AssistantMessage { turn, step, .. }) = &event.fact
                        else {
                            unreachable!()
                        };
                        block.id = identity.assistant(*turn, *step, false, block.streaming);
                    }
                    let surface_seq = event.sequence.filter(|_| is_surface_node(&event.fact));
                    self.upsert_answer_store(surface_seq, block);
                }
            }
        }
    }

    fn remove_submission_card(&mut self, id: &DisplayId) -> Option<usize> {
        let position = self
            .transcript
            .nodes()
            .iter()
            .position(|node| node.id() == id)?;
        if let Some(node) = self.transcript.remove(position) {
            if let DisplayItem::Card(card) = node.item {
                self.render.markdown_layout.remove(&card.id);
                if let Some(unit) = card.unit {
                    self.render.units.remove(&unit);
                }
            }
        }
        Some(position)
    }

    pub(super) fn append_assistant_item(&mut self, event: &TimelineRecord, mut item: DisplayItem) {
        if let Some(identity) = &mut self.identity {
            let id = crate::projection::identity::display("incoming", identity.scope.local());
            match &mut item {
                DisplayItem::Block(block) => block.id = id,
                DisplayItem::Card(card) => card.id = id,
                _ => (),
            }
        }
        match &mut item {
            DisplayItem::Block(block) if block.unit.is_none() => {
                block.unit = Some(self.allocate_copy_unit(&block.copy_source));
            }
            DisplayItem::Card(card) if card.unit.is_none() => {
                card.unit = Some(self.allocate_copy_unit(&card.copy_source));
            }
            DisplayItem::Thinking(node) if node.unit.is_none() && !node.copy_source.is_empty() => {
                node.unit = Some(self.allocate_copy_unit(&node.copy_source));
            }
            _ => {}
        }
        let surface_seq = event.sequence.filter(|_| is_surface_node(&event.fact));
        let echoed = if self.replaying || self.identity.is_some() {
            None
        } else if let DisplayItem::Card(card) = &item {
            self.pending_submissions.iter().position(|id| {
                self.transcript.get(id).is_some_and(|node| {
                    matches!(&node.item, DisplayItem::Card(pending)
                        if (pending.role == card.role && pending.content == card.content)
                            || (pending.role == CardRole::User && card.role == CardRole::User
                                && pending.id.0.ends_with(":message")
                                && pending.content.trim() == card.content.trim())
                            || (pending.role == CardRole::Attachment && card.role == CardRole::Attachment)
                            || (pending.role == CardRole::Skill && card.role == CardRole::User
                                && pending.copy_source == card.content))
                })
            })
        } else {
            None
        };
        let echoed_position = echoed.and_then(|index| {
            let id = self.pending_submissions.remove(index);
            let raw_skill_echo = matches!(&item, DisplayItem::Card(card) if card.role == CardRole::User)
                && self.transcript.get(&id).is_some_and(|node| {
                    matches!(&node.item, DisplayItem::Card(card) if card.role == CardRole::Skill)
                });
            if raw_skill_echo {
                let message_id = DisplayId(format!("{}:message", id.0));
                self.pending_submissions.retain(|id| id != &message_id);
                self.remove_submission_card(&message_id);
            }
            self.remove_submission_card(&id)
        });
        let preferred = echoed_position.or_else(|| {
            matches!(&item, DisplayItem::Card(card)
                if matches!(card.role, CardRole::User | CardRole::Skill | CardRole::Attachment))
            .then(|| {
                self.transcript.nodes().last().and_then(|node| {
                    matches!(&node.item, DisplayItem::Thinking(node)
                        if node.row.id.0.starts_with("thinking:")
                            && node.row.state.is_active())
                    .then(|| self.transcript.len().saturating_sub(1))
                })
            })
            .flatten()
        });
        self.insert_transcript_item(item.clone(), surface_seq, preferred);

        // Injected context previews as complete muted Markdown, including the
        // full instructions hidden behind a compact skill invocation row.
        if let DisplayItem::Card(card) = &item {
            if matches!(card.role, CardRole::Skill | CardRole::Context) {
                let id = card.id.clone();
                let generation = self.transcript.generation();
                self.preview_refs.insert(
                    id.clone(),
                    PreviewRef::Inline {
                        key: PreviewKey(format!("context:{}", id.0)),
                        revision: PreviewRevision(generation),
                        content: PreviewContent::MutedMarkdown(card.copy_source.clone()),
                    },
                );
            }
        }

        #[cfg(test)]
        match item {
            DisplayItem::Card(card) if card.role == CardRole::User => {
                let trailing_thinking = match self.msgs.last() {
                    Some(Msg::Thinking(_)) => self.msgs.pop(),
                    _ => None,
                };
                self.msgs.push(Msg::User { text: card.content });
                if let Some(thinking) = trailing_thinking {
                    self.msgs.push(thinking);
                }
            }
            DisplayItem::Card(card) => self.msgs.push(Msg::Card(card)),
            DisplayItem::Block(block) if block.id.0.ends_with(":context-fallback") => {
                self.msgs.push(Msg::System {
                    text: block.content,
                });
            }
            DisplayItem::Block(block) => self.msgs.push(Msg::Block(block)),
            DisplayItem::Activity(row) => self.msgs.push(Msg::Activity(row)),
            DisplayItem::Thinking(node) => self
                .msgs
                .push(Msg::Thinking(ThinkingCard::from_node(&node))),
            DisplayItem::Composite { activity, detail } => {
                self.msgs.push(Msg::Activity(activity));
                self.msgs.push(Msg::Card(detail));
            }
        }
    }

    fn upsert_reasoning_store(&mut self, incoming: TranscriptBlock, turn: Option<u64>, live: bool) {
        let state = if live {
            ActivityState::Running
        } else {
            ActivityState::Success
        };
        let matching_id = if self.identity.is_some() {
            self.transcript
                .get(&incoming.id)
                .map(|node| node.id().clone())
        } else {
            self.transcript.nodes().iter().rev().find_map(|node| {
                matches!(&node.item, DisplayItem::Thinking(node) if node.turn == turn)
                    .then(|| node.id().clone())
            })
        };
        let Some(id) = matching_id else {
            let mut row = ActivityRow::root(
                if self.identity.is_some() {
                    incoming.id
                } else {
                    DisplayId::correlated("thinking", &self.next_thinking_id.to_string())
                },
                crate::i18n::tr(self.config.language, "transcript.thinking"),
            );
            self.next_thinking_id = self.next_thinking_id.wrapping_add(1);
            row.state = state;
            let node = ThinkingNode {
                row,
                unit: Some(self.allocate_copy_unit(&incoming.copy_source)),
                content: incoming.content,
                copy_source: incoming.copy_source,
                streaming: live,
                turn,
            };
            #[cfg(test)]
            self.msgs
                .push(Msg::Thinking(ThinkingCard::from_node(&node)));
            self.insert_transcript_item(DisplayItem::Thinking(node), None, None);
            self.render.transcript_cache.invalidate();
            return;
        };
        let Some(DisplayItem::Thinking(thinking)) = self
            .tui
            .timeline
            .transcript
            .get_mut(&id)
            .map(|node| &mut node.item)
        else {
            return;
        };
        let state_changed = thinking.row.state != state;
        thinking.row.state = state;
        thinking.streaming = live;
        if incoming.streaming {
            thinking.content.push_str(&incoming.content);
            thinking.copy_source.push_str(&incoming.copy_source);
        } else {
            thinking.content = incoming.content;
            thinking.copy_source = incoming.copy_source;
        }
        if let Some(unit) = thinking.unit {
            self.tui
                .render
                .units
                .insert(unit, thinking.copy_source.clone());
            #[cfg(test)]
            if let Some(Msg::Thinking(card)) = self
                .msgs
                .iter_mut()
                .rev()
                .find(|msg| matches!(msg, Msg::Thinking(card) if card.unit == Some(unit)))
            {
                *card = ThinkingCard::from_node(thinking);
            }
        }
        self.transcript.touch(&id);
        if !self.replaying
            && (state_changed || self.config.thinking_display_mode().shows_reasoning())
        {
            if self.transcript.position(&id) == self.transcript.len().checked_sub(1) {
                self.render.transcript_cache.mark_tail_dirty();
            } else {
                self.render.transcript_cache.invalidate();
            }
        }
    }

    pub(super) fn upsert_answer_store(
        &mut self,
        surface_seq: Option<u64>,
        incoming: TranscriptBlock,
    ) {
        let id = incoming.id.clone();
        if !self.replaying && !self.render.transcript_reveals.contains_key(&id) {
            self.resume_answer_reveal(&id);
        }
        let mut existed = false;
        if let Some(node) = self.transcript.get_mut(&id) {
            if let DisplayItem::Block(block) = &mut node.item {
                existed = true;
                if incoming.streaming {
                    block.content.push_str(&incoming.content);
                    block.copy_source.push_str(&incoming.copy_source);
                } else {
                    block.content = incoming.content.clone();
                    block.copy_source = incoming.copy_source.clone();
                    block.streaming = false;
                }
            }
        }
        if existed {
            self.transcript.touch(&id);
        } else {
            self.insert_transcript_item(DisplayItem::Block(incoming.clone()), surface_seq, None);
        }
        if !self.replaying {
            self.render
                .transcript_reveals
                .entry(id.clone())
                .or_default();
        }

        if incoming.streaming {
            let is_tail = self.transcript.position(&id) == self.transcript.len().checked_sub(1);
            #[cfg(test)]
            match self.msgs.last_mut() {
                Some(Msg::Streaming { text }) => text.push_str(&incoming.content),
                _ => self.msgs.push(Msg::Streaming {
                    text: incoming.content,
                }),
            }
            if existed {
                if self.render.transcript_reveals.contains_key(&id) {
                    if let Some(index) = self.transcript.position(&id) {
                        self.render.transcript_cache.mark_reveal_dirty(index);
                    }
                } else if is_tail {
                    self.render.transcript_cache.mark_tail_dirty();
                } else {
                    self.render.transcript_cache.invalidate();
                }
            } else {
                self.render.transcript_cache.invalidate();
            }
            return;
        }

        #[cfg(test)]
        if matches!(self.msgs.last(), Some(Msg::Streaming { .. })) {
            self.msgs.pop();
        }
        let source = self
            .transcript
            .get(&id)
            .and_then(|node| match &node.item {
                DisplayItem::Block(block) => Some(block.content.clone()),
                _ => None,
            })
            .unwrap_or_else(|| incoming.content.clone());
        let theme = self.config.theme();
        let options =
            crate::render::transcript_options(&self.config, self.render.transcript_cache.width);
        let lines = {
            let render = &mut self.render;
            render
                .markdown_layout
                .materialize(
                    &id,
                    &source,
                    &theme,
                    &mut render.next_unit,
                    &options,
                    &mut render.units,
                )
                .to_vec()
        };
        #[cfg(test)]
        let unit_start = self
            .render
            .markdown_layout
            .unit_start(&id)
            .unwrap_or(self.render.next_unit);
        if let Some(primary) = lines.first().map(|line| line.unit) {
            if let Some(node) = self.transcript.get_mut(&id) {
                if let DisplayItem::Block(block) = &mut node.item {
                    block.unit = Some(primary);
                }
            }
        }
        #[cfg(test)]
        self.msgs.push(Msg::Assistant {
            text: source,
            lines,
            unit_start,
        });
        if existed && self.render.transcript_reveals.contains_key(&id) {
            if let Some(index) = self.transcript.position(&id) {
                self.render.transcript_cache.mark_reveal_dirty(index);
            }
        } else {
            self.render.transcript_cache.invalidate();
        }
    }

    pub(super) fn project_tool_family(&mut self, event: &TimelineRecord) -> Option<ToolMutation> {
        let now_ms = host_event_time(event);
        match &event.fact {
            TimelineFact::ToolPreparation { .. } | TimelineFact::ToolCall(_) => {
                let session_cwd = self.session.session_cwd.clone();
                let read_merge = self.config.read_merge;
                let live = !self.replaying;
                let timeline = &mut self.tui.timeline;
                timeline.projector.tool_family.project_call(
                    timeline.identity.as_ref(),
                    event,
                    session_cwd.as_deref(),
                    read_merge,
                    now_ms,
                    live,
                )
            }
            TimelineFact::ToolResult {
                activity_id,
                starts_thinking,
                mutation_hunks,
                ..
            } => {
                if *starts_thinking {
                    self.start_thinking();
                }
                if !mutation_hunks.is_empty() {
                    let paths = super::mutation_targets(
                        mutation_hunks,
                        self.session.session_cwd.as_deref(),
                    );
                    if paths.len() > 1 {
                        let targets = e_runtime::tool_data::ToolPreviewPrimary::Locations {
                            paths,
                            omitted: false,
                        };
                        if let Some(summary) = targets.activity_operand() {
                            self.projector
                                .tool_family
                                .enrich_group_targets(activity_id, summary);
                        }
                    }
                }
                self.projector.tool_family.project_result(event, now_ms)
            }
            TimelineFact::UserMessage { .. }
            | TimelineFact::AssistantChunk { .. }
            | TimelineFact::AssistantMessage { .. } => None,
            _ => {
                self.projector.tool_family.close_group();
                None
            }
        }
    }

    /// Stage a result that arrived before its call: keep it in the projector
    /// until the matching call event replays, so history pages can reorder.
    fn remember_missing_tool_result(&mut self, event: &TimelineRecord, now_ms: u64) {
        if let TimelineFact::ToolResult {
            activity_id,
            output,
            state,
            output_truncated,
            execution_metrics,
            mutation_diff,
            mutation_hunks,
            ..
        } = &event.fact
        {
            if let Some(seq) = event.sequence {
                self.projector.record_surface_seq(seq);
            }
            self.projector.remember_tool_result(
                activity_id.clone(),
                PendingToolResult {
                    output: output.clone(),
                    is_error: !matches!(state, crate::agent::ActivityState::Success),
                    output_truncated: *output_truncated,
                    execution_metrics: *execution_metrics,
                    time_ms: now_ms,
                    surface_seq: event.sequence,
                    mutation_diff: mutation_diff.clone(),
                    mutation_hunks: mutation_hunks.clone(),
                },
            );
        }
    }

    /// Maintain projector indexes and structured Preview seeds for one tool
    /// call/result and stage inline preview refs for the row.
    fn project_tool_indexes_and_preview(&mut self, event: &TimelineRecord, row: &ActivityRow) {
        let row_id = row.id.clone();
        match &event.fact {
            TimelineFact::ToolCall(activity) => {
                self.projector
                    .tool_calls
                    .insert(activity.id.clone(), row_id.clone());
                // File paths are displayed relative to the workspace
                // (absolute when outside); normalize once here so the stored
                // tool items, Reading items, and previews all agree.
                let workspace = self.session.session_cwd.clone();
                let items = activity
                    .items
                    .iter()
                    .map(|item| crate::agent::tool::ToolItem {
                        label: match &item.reference {
                            crate::agent::tool::ToolReference::Path { path }
                            | crate::agent::tool::ToolReference::Diff {
                                path: Some(path), ..
                            } if &item.label == path => {
                                crate::agent::tool::workspace_relative_path(
                                    path,
                                    workspace.as_deref(),
                                )
                            }
                            _ => item.label.clone(),
                        },
                        reference: item.reference.relativized(workspace.as_deref()),
                        ..item.clone()
                    })
                    .collect::<Vec<_>>();
                self.tool_items.insert(row_id.clone(), items);
                let revision = PreviewRevision(event.sequence.unwrap_or_default());
                let key = PreviewKey(format!("tool:{}", activity.id));
                // Common-format tools carry a structured seed; mutation tools
                // carry their preview through `reference` instead.
                let content = if let Some(preview) = activity.preview.as_ref() {
                    let preview = relativize_tool_preview(preview, workspace.as_deref());
                    self.projector
                        .tool_preview_seeds
                        .insert(activity.id.clone(), preview.clone());
                    Some(PreviewContent::Tool(preview))
                } else {
                    activity.reference.as_ref().and_then(|reference| {
                        reference
                            .relativized(workspace.as_deref())
                            .preview_content()
                    })
                };
                if let Some(content) = content {
                    self.preview_refs.insert(
                        row_id.clone(),
                        PreviewRef::Inline {
                            key,
                            revision,
                            content,
                        },
                    );
                }
            }
            TimelineFact::ToolResult {
                activity_id,
                output,
                output_truncated,
                mutation_diff,
                mutation_hunks,
                ..
            } => {
                let seed = self.projector.tool_preview_seeds.get(activity_id).cloned();
                let lines = ObservedOutputLines::from_output(output, *output_truncated);
                let metrics = ToolMetrics {
                    output_lines: row.output_lines.unwrap_or(lines.count),
                    truncated: lines.truncated || row.output_lines_truncated,
                    duration_ms: row.duration_ms,
                };
                let content = tool_preview_result(
                    seed.as_ref(),
                    Some((
                        output,
                        *output_truncated,
                        mutation_diff.as_ref(),
                        mutation_hunks,
                    )),
                    Some(metrics),
                    self.session.session_cwd.as_deref(),
                );
                if let Some(content) = content {
                    self.preview_refs.insert(
                        row_id.clone(),
                        PreviewRef::Inline {
                            key: PreviewKey(format!("tool:{activity_id}")),
                            revision: PreviewRevision(event.sequence.unwrap_or_default()),
                            content,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    /// Merge a staged result-before-call into the live row: settle state,
    /// metrics, and the finalized structured preview from the same facts.
    fn settle_staged_tool_result(
        &mut self,
        event: &TimelineRecord,
        row: &mut ActivityRow,
        row_id: &DisplayId,
    ) -> Option<PendingToolResult> {
        let pending_result = match &event.fact {
            TimelineFact::ToolCall(activity) => self.projector.take_tool_result(&activity.id),
            _ => None,
        };
        if let Some(pending) = &pending_result {
            if let TimelineFact::ToolCall(activity) = &event.fact {
                if !self.replaying {
                    row.read_images = self
                        .projector
                        .tool_family
                        .settle_read_images(&activity.id, !pending.is_error);
                }
            }
            row.state = if pending.is_error {
                ActivityState::Failure
            } else {
                ActivityState::Success
            };
            if row.label != "create" {
                if let Some(metrics) = pending.execution_metrics {
                    row.duration_ms = metrics.duration_ms;
                    row.output_lines = metrics.output_lines;
                    row.output_lines_truncated = metrics.output_lines_truncated;
                } else {
                    row.duration_ms =
                        Some(pending.time_ms.saturating_sub(row.start_ms.unwrap_or(0)));
                    let lines =
                        ObservedOutputLines::from_output(&pending.output, pending.output_truncated);
                    row.output_lines = Some(lines.count);
                    row.output_lines_truncated = lines.truncated;
                }
                row.live_duration_since = None;
            }
        }
        // A call that carried a staged result (result-before-call history)
        // finalizes its structured preview from the same settled facts as the
        // live result path.
        if let (TimelineFact::ToolCall(activity), Some(pending)) = (&event.fact, &pending_result) {
            let seed = self.projector.tool_preview_seeds.get(&activity.id).cloned();
            let lines = ObservedOutputLines::from_output(&pending.output, pending.output_truncated);
            let metrics = ToolMetrics {
                output_lines: row.output_lines.unwrap_or(lines.count),
                truncated: lines.truncated || row.output_lines_truncated,
                duration_ms: row.duration_ms,
            };
            let revision = pending
                .surface_seq
                .unwrap_or(event.sequence.unwrap_or_default());
            let content = tool_preview_result(
                seed.as_ref(),
                Some((
                    &pending.output,
                    pending.output_truncated,
                    pending.mutation_diff.as_ref(),
                    &pending.mutation_hunks,
                )),
                Some(metrics),
                self.session.session_cwd.as_deref(),
            );
            if let Some(content) = content {
                self.preview_refs.insert(
                    row_id.clone(),
                    PreviewRef::Inline {
                        key: PreviewKey(format!("tool:{}", activity.id)),
                        revision: PreviewRevision(revision),
                        content,
                    },
                );
            }
        }
        pending_result
    }

    /// Commit the settled activity row into the transcript and mirror the
    /// result into the legacy fixture.
    fn commit_tool_activity_row(
        &mut self,
        event: &TimelineRecord,
        row: ActivityRow,
        pending_result: Option<PendingToolResult>,
        _now_ms: u64,
    ) {
        let row_id = row.id.clone();
        let surface_seq = event.sequence.filter(|_| is_surface_node(&event.fact));
        if let Some(existing) = self.transcript.get_mut(&row_id) {
            let mut image_visibility_changed = false;
            if let DisplayItem::Activity(existing_row) = &mut existing.item {
                let keep_label = existing_row.label.clone();
                let keep_summary = existing_row.summary.clone();
                let keep_continuations = std::mem::take(&mut existing_row.continuations);
                image_visibility_changed =
                    existing_row.read_images.is_empty() != row.read_images.is_empty();
                *existing_row = row.clone();
                if matches!(event.fact, TimelineFact::ToolResult { .. }) && row.label == "tool" {
                    existing_row.label = keep_label;
                    if row.summary.is_empty() {
                        existing_row.summary = keep_summary;
                    }
                    existing_row.continuations = keep_continuations;
                }
            }
            if let Some(seq) = surface_seq {
                existing.surface_seq = Some(seq);
            }
            self.transcript.touch(&row_id);
            if image_visibility_changed {
                self.render.transcript_cache.invalidate();
            } else if let Some(index) = self.transcript.position(&row_id) {
                self.render.transcript_cache.mark_message_dirty(index);
            }
        } else {
            self.insert_transcript_item(DisplayItem::Activity(row.clone()), surface_seq, None);
        }
        #[cfg(test)]
        self.upsert_tool_legacy_mirror(event, &row);
        if let Some(pending) = &pending_result {
            if let (Some(seq), Some(index)) =
                (pending.surface_seq, self.transcript.position(&row_id))
            {
                self.projector.record_surface_owner(seq, index, false);
            }
        }

        #[cfg(test)]
        if let (TimelineFact::ToolCall(activity), Some(pending)) = (&event.fact, pending_result) {
            self.apply_tool_result_to_display(
                &activity.id,
                &pending.output,
                pending.is_error,
                pending.output_truncated,
                pending.time_ms,
            );
        }

        #[cfg(test)]
        if let TimelineFact::ToolResult {
            activity_id,
            output,
            state,
            output_truncated,
            ..
        } = &event.fact
        {
            self.apply_tool_result_to_display(
                activity_id,
                output,
                !matches!(state, crate::agent::ActivityState::Success),
                *output_truncated,
                _now_ms,
            );
        }
    }

    pub(super) fn reduce_tool_family(&mut self, event: &TimelineRecord, mutation: ToolMutation) {
        let now_ms = host_event_time(event);
        let mut row = match mutation {
            ToolMutation::Upsert(row) => row,
            ToolMutation::Ignore => return,
            ToolMutation::MissingResult => {
                self.remember_missing_tool_result(event, now_ms);
                return;
            }
        };
        match &event.fact {
            TimelineFact::ToolPreparation { .. } => self.stop_thinking(),
            TimelineFact::ToolCall(activity) => {
                let preparing_id =
                    crate::projection::identity::activity(self.identity.as_ref(), &activity.id);
                if preparing_id != row.id {
                    if let Some(index) = self.transcript.position(&preparing_id) {
                        self.transcript.remove(index);
                        self.projector.remove_display_index(index);
                    }
                }
                self.render.transcript_cache.invalidate();
                self.stop_thinking();
            }
            TimelineFact::ToolResult { mutation_hunks, .. }
                if !mutation_hunks.is_empty()
                    && !self.projector.tool_family.is_group_row(&row.id) =>
            {
                let paths =
                    super::mutation_targets(mutation_hunks, self.session.session_cwd.as_deref());
                let missing = self.transcript.get(&row.id).is_some_and(|node| {
                    matches!(&node.item, DisplayItem::Activity(existing) if existing.summary.is_empty())
                });
                if missing || paths.len() > 1 {
                    row.summary = e_runtime::tool_data::ToolPreviewPrimary::Locations {
                        paths,
                        omitted: false,
                    }
                    .activity_operand()
                    .unwrap_or_default();
                }
            }
            _ => {}
        }

        let row_id = row.id.clone();
        self.project_tool_indexes_and_preview(event, &row);
        let pending_result = self.settle_staged_tool_result(event, &mut row, &row_id);
        if self.replaying {
            row.read_images.clear();
        }
        self.commit_tool_activity_row(event, row, pending_result, now_ms);
    }

    #[cfg(test)]
    pub(super) fn upsert_tool_legacy_mirror(&mut self, event: &TimelineRecord, row: &ActivityRow) {
        let TimelineFact::ToolCall(activity) = &event.fact else {
            return;
        };
        let call_id = &activity.id;
        let msg = if row.id.0.starts_with("file-group:") {
            let items = self
                .projector
                .tool_family
                .group_items(&row.id)
                .unwrap_or_default()
                .into_iter()
                .map(|item| FileItem {
                    action: legacy_file_action(item.action.label()),
                    call_id: item.call_id,
                    file: item.file,
                    ok: item.ok,
                })
                .collect();
            Msg::FileGroup(FileGroup {
                items,
                frame: 0,
                done_since: None,
                done_from: None,
            })
        } else {
            Msg::Tool(ToolCard {
                call_id: call_id.clone(),
                name: row.label.clone(),
                summary: row.summary.clone(),
                state: ToolState::Running,
                frame: 0,
                start_ms: row.start_ms.unwrap_or(0),
                done_since: None,
                done_from: None,
            })
        };

        if let Msg::FileGroup(new_group) = &msg {
            let index = self
                .msgs
                .iter()
                .position(|msg| matches!(msg, Msg::FileGroup(group) if group.items.first().is_some_and(|item| row.id == DisplayId::correlated("file-group", &item.call_id))))
                .or_else(|| {
                    self.msgs
                        .iter()
                        .rposition(|msg| !matches!(msg, Msg::Thinking(_)))
                        .filter(|index| matches!(self.msgs[*index], Msg::FileGroup(_)))
                });
            if let Some(index) = index {
                if let Some(Msg::FileGroup(existing)) = self.msgs.get_mut(index) {
                    let old_done = existing.done_since.zip(existing.done_from);
                    *existing = new_group.clone();
                    if let Some((since, from)) = old_done {
                        existing.done_since = Some(since);
                        existing.done_from = Some(from);
                    }
                    self.render.transcript_cache.invalidate();
                    return;
                }
            }
        }
        self.msgs.push(msg);
        self.render.transcript_cache.invalidate();
    }

    pub(super) fn reduce_activity_families(&mut self, event: &TimelineRecord) -> bool {
        if self.reduce_retry(&event.fact) {
            return true;
        }
        if let TimelineFact::StepStart {
            turn: Some(turn),
            step: Some(step),
        } = event.fact
        {
            self.begin_retry_step(Some(crate::agent::timeline::RetryStep { turn, step }));
        }
        if let Some(projection) = lifecycle::project(event, self.config.language) {
            self.apply_lifecycle_projection(event, projection);
            return true;
        }

        let (parent_id, parent_depth) = match &event.fact {
            TimelineFact::SubagentStarted {
                root_id, parent_id, ..
            } => {
                let parent_key = if parent_id.is_empty() {
                    root_id
                } else {
                    parent_id
                };
                let id = self
                    .projector
                    .nested_calls
                    .get(parent_key)
                    .or_else(|| self.projector.tool_calls.get(parent_key))
                    .cloned();
                let depth = id
                    .as_ref()
                    .and_then(|id| self.transcript.get(id))
                    .and_then(|node| match &node.item {
                        DisplayItem::Activity(row) => Some(row.depth),
                        _ => None,
                    })
                    .unwrap_or(0);
                (id, depth)
            }
            _ => (None, 0),
        };
        if let Some(projection) = command::project(event, parent_id, parent_depth) {
            match projection {
                CommandProjection::Command { key, mutation } => {
                    self.projector.commands.insert(key, mutation_id(&mutation));
                    self.apply_activity_mutation(mutation);
                }
                CommandProjection::Nested { key, mut mutation } => {
                    let id = mutation_id(&mutation);
                    match &event.fact {
                        TimelineFact::SubagentStarted { activity, .. } => {
                            if let ActivityMutation::Upsert(row) = &mutation {
                                let call = TimelineRecord {
                                    fact: TimelineFact::ToolCall(activity.clone()),
                                    ..event.clone()
                                };
                                self.project_tool_indexes_and_preview(&call, row);
                            }
                            self.projector.nested_calls.insert(key, id);
                        }
                        TimelineFact::SubagentFinished {
                            failed,
                            output,
                            output_truncated,
                            update,
                            ..
                        } => {
                            if let Some(DisplayItem::Activity(mut row)) =
                                self.transcript.get(&id).map(|node| node.item.clone())
                            {
                                if let Some(activity) = update.as_deref().filter(|activity| {
                                    row.summary.is_empty()
                                        && (!activity.summary.is_empty()
                                            || (row.label == "tool" && activity.label != "tool"))
                                }) {
                                    let call = TimelineRecord {
                                        fact: TimelineFact::ToolCall(activity.clone()),
                                        ..event.clone()
                                    };
                                    self.project_tool_indexes_and_preview(&call, &row);
                                    if let ActivityMutation::Settle { label, summary, .. } =
                                        &mut mutation
                                    {
                                        *label = Some(activity.label.clone());
                                        *summary = Some(activity.summary.clone());
                                    }
                                }
                                row.duration_ms = row
                                    .start_ms
                                    .map(|start| host_event_time(event).saturating_sub(start));
                                let result = TimelineRecord {
                                    fact: TimelineFact::ToolResult {
                                        activity_id: key,
                                        output: output.clone(),
                                        state: if *failed {
                                            crate::agent::ActivityState::Failure
                                        } else {
                                            crate::agent::ActivityState::Success
                                        },
                                        output_truncated: *output_truncated,
                                        execution_metrics: None,
                                        starts_thinking: false,
                                        mutation_diff: None,
                                        mutation_hunks: Vec::new(),
                                    },
                                    ..event.clone()
                                };
                                self.project_tool_indexes_and_preview(&result, &row);
                            }
                        }
                        _ => {}
                    }
                    self.apply_activity_mutation(mutation);
                }
            }
            return true;
        }

        if let Some(projection) = workflow::project(event) {
            match projection {
                WorkflowProjection::Workflow { key, mutation } => {
                    if matches!(event.fact, TimelineFact::WorkflowStarted { .. }) {
                        self.projector.workflows.insert(key, mutation_id(&mutation));
                    }
                    self.apply_activity_mutation(mutation);
                }
                WorkflowProjection::Compaction { key, mutation } => {
                    if !self.replaying {
                        match &event.fact {
                            TimelineFact::CompactionStarted { id, .. }
                            | TimelineFact::AutoCompactionStarted { id } => {
                                self.session.active_compaction = Some(id.clone());
                            }
                            TimelineFact::CompactionFinished { id, error, .. }
                            | TimelineFact::AutoCompactionFinished { id, error }
                                if self.session.active_compaction.as_ref() == Some(id) =>
                            {
                                self.session.active_compaction = None;
                                if error.is_some() {
                                    self.session.response_wait.end();
                                }
                            }
                            _ => {}
                        }
                    }
                    if matches!(
                        event.fact,
                        TimelineFact::CompactionFinished { error: None, .. }
                            | TimelineFact::AutoCompactionFinished { error: None, .. }
                    ) {
                        self.session.context_usage_unknown = true;
                    }
                    self.projector
                        .compactions
                        .insert(key, mutation_id(&mutation));
                    self.apply_activity_mutation(mutation);
                }
            }
            return true;
        }
        false
    }

    pub(super) fn apply_activity_mutation(&mut self, mutation: ActivityMutation) {
        match mutation {
            ActivityMutation::Upsert(row) => {
                if self.replaying
                    && row.state == ActivityState::Waiting
                    && self.replay_newer_display_ids.contains(&row.id)
                {
                    self.projector.remember_activity_enrichment(
                        row.id,
                        PendingActivityEnrichment {
                            summary: row.summary,
                            start_ms: row.start_ms,
                        },
                    );
                    return;
                }
                self.upsert_activity(row);
            }
            ActivityMutation::Settle {
                id,
                state,
                label,
                summary,
            } => {
                self.settle_activity_state_or_remember(id, state, label, summary);
            }
            ActivityMutation::Enrich {
                id,
                summary,
                start_ms,
            } => {
                let mut applied = false;
                if let Some(node) = self.transcript.get_mut(&id) {
                    if let DisplayItem::Activity(row) = &mut node.item {
                        row.summary = summary.clone();
                        if start_ms.is_some() {
                            row.start_ms = start_ms;
                        }
                        applied = true;
                    }
                    self.transcript.touch(&id);
                }
                #[cfg(test)]
                if let Some(row) = self.msgs.iter_mut().find_map(|msg| match msg {
                    Msg::Activity(row) if row.id == id => Some(row),
                    _ => None,
                }) {
                    row.summary = summary.clone();
                    if start_ms.is_some() {
                        row.start_ms = start_ms;
                    }
                    applied = true;
                }
                if applied {
                    self.render.transcript_cache.invalidate();
                } else {
                    self.projector.remember_activity_enrichment(
                        id,
                        PendingActivityEnrichment { summary, start_ms },
                    );
                }
            }
        }
    }

    pub(super) fn apply_lifecycle_projection(
        &mut self,
        event: &TimelineRecord,
        projection: LifecycleProjection,
    ) {
        match projection {
            LifecycleProjection::TurnStart => {
                self.begin_retry_step(None);
                self.start_thinking();
                self.session
                    .activity_epoch
                    .get_or_insert_with(std::time::Instant::now);
            }
            LifecycleProjection::TurnEnd { cancelled, outcome } => {
                if !self.replaying {
                    self.fold_shell_output();
                }
                let retry_owns_error = self.resolve_step_retry_at_turn_end(&event.fact);
                self.settle_turn(host_event_time(event), cancelled);
                if let Some(mut item) = outcome.filter(|_| !retry_owns_error) {
                    if let DisplayItem::Block(block) = &mut item {
                        if block.unit.is_none() {
                            block.unit = Some(self.allocate_copy_unit(&block.copy_source));
                        }
                    }
                    self.insert_transcript_item(item.clone(), None, None);
                    #[cfg(test)]
                    if let DisplayItem::Block(block) = item {
                        let max_tokens = matches!(
                            &event.fact,
                            TimelineFact::TurnEnd { reason, .. }
                                if reason.as_deref() == Some("max-tokens")
                        );
                        if block.tone == DisplayTone::Error {
                            self.msgs.push(Msg::Error {
                                text: block.content,
                            });
                        } else if max_tokens {
                            self.msgs.push(Msg::Block(block));
                        } else {
                            self.msgs.push(Msg::System {
                                text: block.content,
                            });
                        }
                    }
                    self.render.transcript_cache.invalidate();
                }
            }
            LifecycleProjection::Goal(goal) => self.goal = goal,
            LifecycleProjection::Plan(plan) => self.plan_mode = plan,
            LifecycleProjection::Preset(preset) => {
                let is_newest = match (event.sequence, self.session.current_mode_seq) {
                    (Some(incoming), Some(current)) => incoming >= current,
                    (Some(_), None) | (None, None) => true,
                    (None, Some(_)) => false,
                };
                if is_newest && !preset.is_empty() {
                    self.session.current_mode = Some(preset);
                    self.session.current_mode_seq = event.sequence;
                }
            }
            LifecycleProjection::SessionState(event_type) => {
                self.session_state_events.insert(event_type);
            }
            LifecycleProjection::Ignore => {}
        }
    }

    /// Prepend one typed history page while preserving the current viewport anchor.
    pub fn prepend_host_events(&mut self, events: &[TimelineRecord]) -> usize {
        self.prepend_transcript(|state| {
            for event in events {
                state.apply_host_event(event);
            }
        })
    }

    pub fn prepend_local_transcript(&mut self, entries: &[super::LocalTranscriptEntry]) {
        if entries.is_empty() {
            return;
        }
        let start = self.transcript.len();
        let owners = self.projector.owned_seqs();
        let previous = std::mem::replace(&mut self.replaying, true);
        #[cfg(test)]
        let previous_messages = self.msgs.len();
        for entry in entries {
            self.apply_local_transcript_entry(entry);
        }
        self.replaying = previous;
        let added = self.transcript.prepend_appended_page(start);
        #[cfg(test)]
        self.msgs.rotate_left(previous_messages);
        self.projector.shift_selected_owners(&owners, added);
        let cache = &mut self.render.transcript_cache;
        cache.invalidate();
        cache.tail_dirty = false;
        cache.prepend_anchor = Some(cache.display_len());
    }

    fn prepend_transcript(&mut self, replay: impl FnOnce(&mut Self)) -> usize {
        let existing_owners = self.projector.owned_seqs();
        // Token totals should absorb older pages, but replacement bookkeeping
        // must keep pointing at the newest loaded request.
        let newest_usage_sample = self.session.last_usage_sample;
        let context_usage_unknown = self.session.context_usage_unknown;
        #[cfg(test)]
        let saved = std::mem::take(&mut self.msgs);
        let saved_transcript = std::mem::take(&mut self.transcript);
        let saved_transcript_len = saved_transcript.len();
        self.replay_newer_display_ids = saved_transcript
            .nodes()
            .iter()
            .map(|node| node.id().clone())
            .collect();
        self.replaying = true;
        replay(self);
        self.replaying = false;
        if newest_usage_sample.is_some() {
            self.session.last_usage_sample = newest_usage_sample;
        }
        self.session.context_usage_unknown = context_usage_unknown;
        #[cfg(test)]
        let legacy_added = {
            let mut added = self.msgs.len();
            let dangling = matches!(self.msgs.last(), Some(Msg::Streaming { .. }))
                && matches!(saved.first(), Some(Msg::Assistant { .. }));
            if dangling {
                self.msgs.pop();
                added -= 1;
            }
            self.msgs.extend(saved);
            added
        };
        for node in saved_transcript.nodes() {
            if node
                .surface_seq
                .is_some_and(|seq| self.projector.is_shadowed(seq))
            {
                continue;
            }
            let mut item = node.item.clone();
            if let DisplayItem::Activity(newer) = &mut item {
                if newer.retry.is_some() {
                    if let Some(older) = self.transcript.get_mut(&newer.id) {
                        if let DisplayItem::Activity(older_row) = &mut older.item {
                            retry::merge_history(older_row, newer);
                            *older_row = newer.clone();
                            self.transcript.touch(&newer.id);
                            continue;
                        }
                    }
                }
            }
            self.transcript.append(item, node.surface_seq);
        }
        let added = self.transcript.len().saturating_sub(saved_transcript_len);
        self.projector
            .shift_selected_owners(&existing_owners, added);
        self.replay_newer_display_ids.clear();
        self.reconcile_retry_errors();
        self.apply_pending_activity_enrichments();
        self.render.transcript_cache.invalidate();
        self.render.transcript_cache.tail_dirty = false;
        self.render.transcript_cache.prepend_anchor =
            Some(self.render.transcript_cache.display_len());
        #[cfg(test)]
        return legacy_added;
        #[cfg(not(test))]
        self.transcript.len().saturating_sub(saved_transcript_len)
    }
}
