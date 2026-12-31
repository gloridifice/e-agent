//! Provider-neutral runtime state and normalized timeline reduction.
//!
//! Agent adapters provide typed timeline records. This module folds those
//! records into the frontend's display model without retaining provider wire
//! names or transport values.

#[cfg(test)]
use ratatui::style::Color;

const FRONTEND_REPLAY_EVENT_CAP: usize = 2_000;

use crate::{
    input_page::{InputPage, InputPageSession, ModelPicker},
    model_picker::{ModelDiscovery, ModelRouteIntent, ModelRouteTarget},
    AgentRequest,
};
use e_runtime::BackendId;
mod animation;
mod reduction;
mod retry;
mod session;

pub use crate::app::{
    breathing_color, lerp_color, settle_color, ACTIVITY_SPINNER_FRAMES, BREATH_CYCLE_MS,
    SETTLE_TRANSITION_MS,
};
use crate::display::{
    ActivityRow, ActivityState, CardRole, DisplayId, DisplayItem, DisplayTone, ThinkingNode,
    TranscriptBlock, TranscriptFormat,
};
use crate::projection::{
    assistant::{self, AssistantMutation},
    command::CommandProjection,
    is_surface_node,
    lifecycle::LifecycleProjection,
    tool::ToolMutation,
    workflow::WorkflowProjection,
    AccessoryStateEffect, ActivityMutation, EventProjector, PageStateEffect,
    PendingActivityEnrichment, PendingActivityResult, PendingToolResult, ProjectionEffect,
};
#[cfg(test)]
use crate::render::RenderLine;
use crate::{
    agent::timeline::{SurfaceOperation, TimelineFact, TimelineRecord, TokenUsage},
    preview::{
        MutationDiff, MutationHunk, ToolMetrics, ToolPreview, ToolPreviewPrimary,
        ToolPreviewSecondary,
    },
    PreviewContent, PreviewKey, PreviewRef, PreviewRevision, TuiApp,
};

#[cfg(test)]
mod legacy;
#[cfg(test)]
use legacy::*;

pub use crate::{
    interaction::ApprovalCard, question::QuestionBatch, NewConversationDraft,
    SessionStatus as AgentStatus,
};

pub enum AppTaskAction {
    List,
    Resume,
    Show(String),
    Discard(String),
    Dismiss(String),
    Cancel(String),
    Delegate { agent: String, prompt: String },
}

pub enum LocalTranscriptEntry {
    Btw {
        sequence: u64,
        exchange: e_runtime::shared_session::BtwExchange,
    },
    User {
        sequence: u64,
        text: String,
    },
    Assistant {
        sequence: u64,
        text: String,
    },
    Tool {
        sequence: u64,
        label: String,
        summary: String,
        state: ActivityState,
        snapshot: Option<ToolSnapshot>,
    },
    CenteredNotice {
        sequence: u64,
        text: String,
    },
    CallbackBatch(Vec<e_runtime::shared_session::TaskReturn>),
    CallbackSilent(u64),
}

pub use e_runtime::tool_snapshot::ToolSnapshot;

const TOOL_SNAPSHOT_PREVIEW: &str = "tool-snapshot:";

/// Deferred Preview key naming one server-owned tool snapshot.
pub fn tool_snapshot_preview_key(snapshot: &ToolSnapshot) -> PreviewKey {
    PreviewKey(format!(
        "{TOOL_SNAPSHOT_PREVIEW}{}:{}:{}",
        snapshot.conversation,
        snapshot.call.as_deref().unwrap_or_default(),
        snapshot.result.as_deref().unwrap_or_default()
    ))
}

pub fn parse_tool_snapshot_preview_key(key: &PreviewKey) -> Option<ToolSnapshot> {
    let mut parts = key.0.strip_prefix(TOOL_SNAPSHOT_PREVIEW)?.splitn(3, ':');
    let conversation = parts.next()?.to_owned();
    let id = |part: &str| (!part.is_empty()).then(|| part.to_owned());
    let call = id(parts.next()?);
    let result = id(parts.next()?);
    (!conversation.is_empty() && (call.is_some() || result.is_some())).then_some(ToolSnapshot {
        conversation,
        call,
        result,
        raw_call: None,
    })
}

/// Build the tool Preview from facts loaded from one snapshot. Intended to run
/// off the frame path; the loaded facts are dropped after projection.
pub fn tool_snapshot_preview(
    facts: &[TimelineFact],
    workspace: Option<&str>,
) -> Result<PreviewContent, String> {
    let mut seed = None;
    let mut content = None;
    for fact in facts {
        match fact {
            TimelineFact::ToolCall(activity) => {
                content = tool_call_preview(activity, workspace);
                seed = match &content {
                    Some(PreviewContent::Tool(preview)) => Some(preview.clone()),
                    _ => None,
                };
            }
            TimelineFact::ToolResult {
                output,
                output_truncated,
                execution_metrics,
                mutation_diff,
                mutation_hunks,
                ..
            } => {
                let lines = crate::execution_history::ObservedOutputLines::from_output(
                    output,
                    *output_truncated,
                );
                let metrics = ToolMetrics {
                    output_lines: execution_metrics
                        .and_then(|metrics| metrics.output_lines)
                        .unwrap_or(lines.count),
                    truncated: lines.truncated
                        || execution_metrics.is_some_and(|metrics| metrics.output_lines_truncated),
                    duration_ms: execution_metrics.and_then(|metrics| metrics.duration_ms),
                };
                if let Some(result) = tool_preview_result(
                    seed.as_ref(),
                    Some((
                        output,
                        *output_truncated,
                        mutation_diff.as_ref(),
                        mutation_hunks,
                    )),
                    Some(metrics),
                    workspace,
                ) {
                    content = Some(result);
                } else if !output.is_empty()
                    && !matches!(
                        content,
                        Some(PreviewContent::Diff { .. } | PreviewContent::Hunks(_))
                    )
                {
                    content = Some(PreviewContent::PlainText(output.clone()));
                }
            }
            _ => {}
        }
    }
    content
        .or_else(|| match facts.first()? {
            TimelineFact::ToolCall(activity) if !activity.label.trim().is_empty() => {
                Some(PreviewContent::PlainText(activity.label.clone()))
            }
            _ => None,
        })
        .ok_or_else(|| "tool snapshot has no previewable content".into())
}

pub struct RuntimeState {
    /// Kernel-neutral application root. Existing field-style callers are
    /// temporarily forwarded through `Deref` while lifecycle owners move.
    pub tui: TuiApp,
    pub application_conversation: bool,
    pub first_send: Option<e_runtime::PromptInput>,
    pub btw_question: Option<(String, e_runtime::PromptInput)>,
    pub first_record: Option<e_runtime::prompt_queue::Record>,
    pub awaiting_first_admission: bool,
    pub open_new_conversation: bool,
    pub resume_conversation: Option<String>,
    pub app_task_action: Option<AppTaskAction>,
    pub worktree_command: Option<String>,
    pub workspace_unavailable: bool,
    model_discovery: std::collections::HashMap<BackendId, ModelDiscovery>,
    model_route_intent: Option<ModelRouteIntent>,
    pub side_sessions_available: bool,
    pub side_commands: std::collections::VecDeque<super::sessions::SideSessionCommand>,
    #[cfg(test)]
    pub msgs: Vec<Msg>,
}

impl std::ops::Deref for RuntimeState {
    type Target = TuiApp;

    fn deref(&self) -> &Self::Target {
        &self.tui
    }
}

impl std::ops::DerefMut for RuntimeState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.tui
    }
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            tui: TuiApp::default(),
            application_conversation: false,
            first_send: None,
            btw_question: None,
            first_record: None,
            awaiting_first_admission: false,
            open_new_conversation: false,
            resume_conversation: None,
            app_task_action: None,
            worktree_command: None,
            workspace_unavailable: false,
            model_discovery: Default::default(),
            model_route_intent: None,
            side_sessions_available: false,
            side_commands: Default::default(),
            #[cfg(test)]
            msgs: Vec::new(),
        }
    }
}

impl RuntimeState {
    /// Publish one independent discovery result to this pane and its open picker.
    /// The runner schedules the redraw and supplies only safe diagnostics.
    pub fn publish_model_discovery(&mut self, backend: BackendId, discovery: ModelDiscovery) {
        self.model_discovery.insert(backend, discovery.clone());
        if let Some(InputPageSession {
            page: InputPage::ModelPicker(picker),
            ..
        }) = &mut self.interaction.input_page
        {
            picker.publish(backend, discovery);
        }
    }

    pub fn update_agents(&mut self, agents: e_runtime::AgentRegistry) {
        self.model_discovery
            .retain(|backend, _| agents.contains(*backend));
        self.tui.config.agents = agents;
        if matches!(
            &self.interaction.input_page,
            Some(InputPageSession {
                page: InputPage::ModelPicker(_),
                ..
            })
        ) {
            self.interaction.input_page = Some(self.open_model_picker());
        }
    }

    pub fn take_model_route_intent(&mut self) -> Option<ModelRouteIntent> {
        self.model_route_intent.take()
    }

    /// Update the private composer selection without affecting the live binding.
    pub fn set_pending_model_route(&mut self, route: Option<ModelRouteIntent>) {
        self.pending_model_route = route;
    }

    pub(crate) fn request_model_route(&mut self, route: ModelRouteIntent) {
        if self.session.macro_execution.is_some() {
            self.push_error_message("Wait for the prompt macro route to be restored");
        } else {
            self.model_route_intent = Some(route);
        }
    }

    pub(crate) fn supports_error_recovery(&self) -> bool {
        !self.application_conversation && self.frontend == crate::FrontendKind::Pi
    }

    pub(crate) fn open_settings(&self, themes: &[crate::ThemeFile]) -> InputPageSession {
        InputPageSession::settings(crate::settings::SettingsState {
            themes: themes.iter().map(|theme| theme.name.clone()).collect(),
            error_recovery_available: self.supports_error_recovery(),
            ..Default::default()
        })
    }

    pub(crate) fn open_model_picker(&self) -> InputPageSession {
        let live_backend = (self.pending_backend.is_none()).then(|| self.frontend.backend());
        let backend = self.pending_model_route.as_ref().map_or_else(
            || {
                self.pending_backend
                    .unwrap_or_else(|| self.frontend.backend())
            },
            |route| route.backend,
        );
        let target = self.pending_model_target().cloned().or_else(|| {
            self.catalogs
                .current_model
                .clone()
                .map(ModelRouteTarget::Exact)
        });
        let providers = if live_backend.is_some() {
            self.catalogs.model_providers.clone()
        } else {
            Vec::new()
        };
        InputPageSession::model_picker(ModelPicker::new(
            &self.config.agents,
            self.model_discovery.clone(),
            backend,
            target,
            live_backend,
            providers,
        ))
    }

    pub(crate) fn discovered_model(
        &self,
        backend: BackendId,
        provider_id: &str,
        model_id: &str,
    ) -> Option<&crate::agent::ModelDescriptor> {
        self.model_discovery
            .get(&backend)?
            .providers()
            .iter()
            .find(|provider| provider.id == provider_id)?
            .models
            .iter()
            .find(|model| model.id == model_id)
    }

    pub(crate) fn open_effort_picker(&mut self) -> Option<InputPageSession> {
        match self.effort_route() {
            Ok((backend, route, reasoning)) => {
                Some(InputPageSession::effort_for(backend, route, reasoning))
            }
            Err(key) => {
                self.push_error_message(crate::i18n::tr(self.config.language, key));
                None
            }
        }
    }

    pub(crate) fn effort_route(
        &self,
    ) -> Result<
        (
            BackendId,
            &crate::agent::ModelSelection,
            &crate::agent::ModelReasoning,
        ),
        &'static str,
    > {
        let (backend, route, reasoning) = if let Some(selection) = &self.pending_model_route {
            let ModelRouteTarget::Exact(route) = &selection.target else {
                return Err("command.effort.choose_model_first");
            };
            let backend = selection.backend;
            let discovered = self.discovered_model(backend, &route.provider, &route.model);
            let live = (self.pending_backend.is_none() && self.frontend.backend() == backend)
                .then(|| {
                    self.catalogs
                        .model_providers
                        .iter()
                        .find(|p| p.id == route.provider)
                })
                .flatten()
                .and_then(|provider| provider.models.iter().find(|m| m.id == route.model));
            if live.is_none()
                && discovered.is_none()
                && matches!(
                    self.model_discovery.get(&backend),
                    None | Some(ModelDiscovery::Checking)
                )
            {
                return Err("input_page.effort.loading");
            }
            (
                backend,
                route,
                live.or(discovered)
                    .and_then(|model| model.reasoning.as_ref()),
            )
        } else {
            (
                self.frontend.backend(),
                self.catalogs
                    .current_model
                    .as_ref()
                    .ok_or("command.effort.choose_model_first")?,
                self.catalogs.current_model_reasoning(),
            )
        };
        reasoning
            .filter(|reasoning| !reasoning.efforts.is_empty())
            .map(|reasoning| (backend, route, reasoning))
            .ok_or("input_page.effort.unavailable")
    }

    pub(crate) fn request_effort_route(
        &mut self,
        backend: BackendId,
        route: crate::agent::ModelSelection,
    ) {
        let Ok((current_backend, current, reasoning)) = self.effort_route() else {
            self.push_error_message(crate::i18n::tr(
                self.config.language,
                "command.effort.stale",
            ));
            return;
        };
        if backend != current_backend
            || route.provider != current.provider
            || route.model != current.model
            || !reasoning
                .efforts
                .iter()
                .any(|level| Some(&level.id) == route.reasoning_effort.as_ref())
        {
            self.push_error_message(crate::i18n::tr(
                self.config.language,
                "command.effort.stale",
            ));
        } else if route.reasoning_effort != current.reasoning_effort {
            self.request_model_route(ModelRouteIntent {
                backend,
                target: ModelRouteTarget::Exact(route),
            });
        }
    }

    pub fn theme(&self) -> crate::config::Theme {
        self.config.theme()
    }

    pub fn cache_hit_rate(&self) -> Option<u64> {
        self.session.cache_hit_rate()
    }

    fn record_usage(&mut self, turn: Option<u64>, step: Option<u64>, usage: Option<TokenUsage>) {
        self.session.record_usage(turn, step, usage);
    }

    /// Mark the session busy; only received reasoning creates a Thinking row.
    pub fn start_thinking(&mut self) {
        self.session.working = true;
    }

    /// The thinking phase ended (visible activity took over, the turn
    /// ended, or the agent went idle): settle the running Thinking row.
    pub fn stop_thinking(&mut self) {
        self.session.working = false;
        if self.replaying {
            return;
        }
        let running_id = self.transcript.nodes().iter().rev().find_map(|node| {
            matches!(&node.item, DisplayItem::Thinking(node)
                if node.row.id.0.starts_with("thinking:")
                    && node.row.state == ActivityState::Running)
            .then(|| node.id().clone())
        });
        if let Some(id) = running_id {
            if let Some(node) = self.transcript.get_mut(&id) {
                if let DisplayItem::Thinking(thinking) = &mut node.item {
                    thinking.row.state = ActivityState::Success;
                    thinking.streaming = false;
                }
            }
            self.transcript.touch(&id);
            if let Some(index) = self.transcript.position(&id) {
                self.render.transcript_cache.mark_message_dirty(index);
            }
        }
        #[cfg(test)]
        {
            let breath_now = breathing_color(&self.config.theme(), self.breath_phase());
            if let Some(Msg::Thinking(card)) =
                self.msgs.iter_mut().rev().find(
                    |msg| matches!(msg, Msg::Thinking(card) if card.state == ThinkState::Running),
                )
            {
                card.state = ThinkState::Done;
                card.done_since = Some(std::time::Instant::now());
                card.done_from = Some(breath_now);
                self.render.transcript_cache.valid = false;
            }
        }
    }

    pub fn push_system_message(&mut self, text: impl Into<String>) {
        self.push_local_block(text.into(), DisplayTone::Info, "system");
    }

    pub fn push_centered_notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        let id = DisplayId::correlated("centered-notice", &self.next_local_display_id.to_string());
        self.next_local_display_id = self.next_local_display_id.wrapping_add(1);
        self.centered_notice(id, text);
    }

    fn centered_notice(&mut self, id: DisplayId, text: String) {
        self.transcript.append(
            DisplayItem::Block(TranscriptBlock {
                id,
                unit: None,
                content: text.clone(),
                format: TranscriptFormat::CenteredNotice,
                tone: DisplayTone::Dim,
                copy_source: text,
                streaming: false,
            }),
            None,
        );
        self.render.transcript_cache.invalidate();
    }

    pub fn push_callback_batch(&mut self, rows: &[e_runtime::shared_session::TaskReturn]) {
        for row in rows {
            let id = DisplayId::correlated("task-return", &row.task);
            if self.transcript.get(&id).is_some() {
                continue;
            }
            let slot = self.session.app_task_slot(&row.task).unwrap_or_default();
            let first_line = row
                .first_line
                .clone()
                .filter(|line| !line.trim().is_empty())
                .unwrap_or_else(|| {
                    crate::i18n::tr(
                        self.config.language,
                        if row.succeeded {
                            "callback.completed"
                        } else {
                            "callback.unsuccessful"
                        },
                    )
                });
            let label = if self.session.is_session_watch(&row.task) {
                format!("◉ {}", row.label)
            } else {
                row.label.clone()
            };
            let copy_source = format!("↩︎ {label} {first_line}");
            self.transcript.append(
                DisplayItem::Block(TranscriptBlock {
                    id,
                    unit: None,
                    content: first_line,
                    format: TranscriptFormat::TaskReturn {
                        batch: row.batch.clone(),
                        label,
                        slot,
                        succeeded: row.succeeded,
                    },
                    tone: DisplayTone::Dim,
                    copy_source,
                    streaming: false,
                }),
                None,
            );
        }
        self.render.transcript_cache.invalidate();
    }

    pub fn callback_silence(&mut self, remove: Option<u64>, add: Option<u64>) {
        if let Some(sequence) = remove {
            let id = self.history_display(sequence);
            if let Some(index) = self.transcript.position(&id) {
                self.transcript.remove(index);
                self.projector.remove_display_index(index);
                self.render.transcript_cache.invalidate();
            }
        }
        if let Some(sequence) = add {
            self.centered_notice(
                self.history_display(sequence),
                crate::i18n::tr(self.config.language, "callback.silent"),
            );
        }
    }

    fn history_display(&self, sequence: u64) -> DisplayId {
        self.identity.as_ref().map_or_else(
            || DisplayId::correlated("local-history", &sequence.to_string()),
            |identity| {
                crate::projection::identity::display(
                    "local-history",
                    identity.scope.history(sequence),
                )
            },
        )
    }

    fn apply_local_transcript_entry(&mut self, entry: &LocalTranscriptEntry) {
        match entry {
            LocalTranscriptEntry::Btw { sequence, exchange } => {
                self.update_btw_exchange(*sequence, exchange)
            }
            LocalTranscriptEntry::User { sequence, text } => {
                let id = self.history_display(*sequence);
                let mut card = assistant::user_card(id, text, self.config.user_input_padding);
                card.unit = Some(self.allocate_copy_unit(text));
                self.insert_transcript_item(DisplayItem::Card(card), None, None);
            }
            LocalTranscriptEntry::Assistant { sequence, text } => {
                let id =
                    DisplayId::correlated("assistant-answer", &self.history_display(*sequence).0);
                self.upsert_answer_store(None, assistant::answer_block(id, text, false));
            }
            LocalTranscriptEntry::Tool {
                sequence,
                label,
                summary,
                state,
                snapshot,
            } => {
                let id = self.history_display(*sequence);
                let mut row = ActivityRow::tool(id.clone(), label.clone());
                row.summary = summary.clone();
                row.state = *state;
                self.upsert_activity(row);
                if let Some(snapshot) = snapshot {
                    self.preview_refs.insert(
                        id,
                        PreviewRef::Deferred {
                            key: tool_snapshot_preview_key(snapshot),
                            revision: PreviewRevision(*sequence),
                        },
                    );
                }
            }
            LocalTranscriptEntry::CallbackBatch(rows) => self.push_callback_batch(rows),
            LocalTranscriptEntry::CallbackSilent(sequence) => {
                self.callback_silence(None, Some(*sequence))
            }
            LocalTranscriptEntry::CenteredNotice { sequence, text } => {
                self.centered_notice(self.history_display(*sequence), text.clone());
            }
        }
    }

    /// Replace the row's inline Preview with a lazy reference to the
    /// server-owned snapshot; no original tool payload is retained.
    pub(super) fn attach_tool_snapshot(&mut self, fact: &TimelineFact, snapshot: &ToolSnapshot) {
        let row = match fact {
            TimelineFact::ToolCall(activity) => self.projector.tool_calls.get(&activity.id),
            TimelineFact::ToolResult { activity_id, .. } => {
                self.projector.tool_calls.get(activity_id)
            }
            TimelineFact::SubagentStarted { activity, .. } => {
                self.projector.nested_calls.get(&activity.id)
            }
            TimelineFact::SubagentFinished { id, .. } => self.projector.nested_calls.get(id),
            _ => return,
        };
        let Some(row_id) = row.cloned() else {
            return;
        };
        let Some(node) = self.transcript.get(&row_id) else {
            return;
        };
        let revision = node.revision();
        self.preview_refs.insert(
            row_id,
            PreviewRef::Deferred {
                key: tool_snapshot_preview_key(snapshot),
                revision: PreviewRevision(revision),
            },
        );
    }

    pub(crate) fn push_dim_message(&mut self, text: String) {
        self.push_local_block(text, DisplayTone::Dim, "system");
    }

    /// Append complete frontend-only Markdown without creating an agent event.
    pub fn push_local_markdown(&mut self, text: impl Into<String>) {
        let text = text.into();
        let id = DisplayId::correlated("help", &format!("local:{}", self.next_local_display_id));
        self.next_local_display_id = self.next_local_display_id.wrapping_add(1);
        let block = TranscriptBlock {
            id,
            unit: None,
            content: text.clone(),
            format: TranscriptFormat::Markdown,
            tone: DisplayTone::Normal,
            copy_source: text,
            streaming: false,
        };
        self.insert_transcript_item(DisplayItem::Block(block.clone()), None, None);
        #[cfg(test)]
        self.msgs.push(Msg::Block(block));
        self.render.transcript_cache.invalidate();
    }

    pub fn update_btw_exchange(
        &mut self,
        sequence: u64,
        exchange: &e_runtime::shared_session::BtwExchange,
    ) {
        use e_runtime::shared_session::BtwState;
        let id = self.history_display(sequence);
        let question = &exchange.question;
        let lang = self.config.language;
        let body = match &exchange.state {
            BtwState::Pending => crate::i18n::tr(lang, "command.btw.pending"),
            BtwState::Answered(text) => text.clone(),
            BtwState::Interrupted => crate::i18n::tr(lang, "command.btw.interrupted"),
            BtwState::Failed(reason) => {
                crate::i18n::tr_args(lang, "command.btw.failed", &[("reason", reason.clone())])
            }
        };
        let content = format!("**[BTW]** {question}\n\n{body}");
        let block = DisplayItem::Block(TranscriptBlock {
            id: id.clone(),
            unit: None,
            copy_source: content.clone(),
            content,
            format: TranscriptFormat::Markdown,
            tone: DisplayTone::Info,
            streaming: false,
        });
        if self.replaying || exchange.state == BtwState::Pending {
            self.transcript.append(block, None);
        } else if self.transcript.replace(&id, block, None).is_none() {
            return; // The originating transcript has been cleared.
        }
        self.render.transcript_cache.invalidate();
    }

    pub fn push_error_message(&mut self, text: impl Into<String>) {
        self.push_local_block(text.into(), DisplayTone::Error, "error");
    }

    pub fn update_extension_status(&mut self, key: &str, text: Option<String>) {
        if key.is_empty() || key == "pi-effort-fast" {
            return;
        }
        use e_runtime::shared_session::{ObservationStatus, RecoveryState};
        let text = if key == RecoveryState::KEY {
            let language = self.config.language;
            match RecoveryState::from_status(text.as_deref()) {
                RecoveryState::Ready => None,
                RecoveryState::FreshSend => Some(crate::i18n::tr(language, "recovery.fresh_send")),
                RecoveryState::NeedsEnd => Some(crate::i18n::tr(language, "recovery.needs_end")),
                RecoveryState::CleanupUnconfirmed => {
                    Some(crate::i18n::tr(language, "recovery.cleanup_unconfirmed"))
                }
            }
        } else if key == ObservationStatus::KEY {
            let Some(status) = ObservationStatus::from_status(text.as_deref()) else {
                return;
            };
            if status.is_preview_omission() {
                self.push_local_block(
                    crate::i18n::tr(self.config.language, "observation.preview"),
                    DisplayTone::Dim,
                    "system",
                );
                return;
            }
            session::observation(self.config.language, status)
        } else {
            text.filter(|text| !text.trim().is_empty())
                .map(|text| format!("[{key}] {text}"))
        };
        let id = DisplayId::correlated("extension-status", key);
        let Some(text) = text else {
            if let Some(index) = self.transcript.position(&id) {
                self.transcript.remove(index);
                self.projector.remove_display_index(index);
                self.render.transcript_cache.invalidate();
            }
            self.extension_statuses.remove(key);
            return;
        };
        if self
            .transcript
            .get(&id)
            .is_some_and(|node| matches!(&node.item, DisplayItem::Block(b) if b.content == text))
        {
            return;
        }
        let block = TranscriptBlock {
            id: id.clone(),
            unit: None,
            content: text.clone(),
            format: TranscriptFormat::Plain,
            tone: DisplayTone::Dim,
            copy_source: text.clone(),
            streaming: false,
        };
        if self
            .transcript
            .replace(&id, DisplayItem::Block(block.clone()), None)
            .is_none()
        {
            self.transcript.append(DisplayItem::Block(block), None);
        }
        self.extension_statuses.insert(key.to_owned(), id);
        self.render.transcript_cache.invalidate();
    }

    fn push_local_block(&mut self, text: String, tone: DisplayTone, role: &str) {
        let id = DisplayId::correlated(role, &format!("local:{}", self.next_local_display_id));
        self.next_local_display_id = self.next_local_display_id.wrapping_add(1);
        let unit = self.allocate_copy_unit(&text);
        self.insert_transcript_item(
            DisplayItem::Block(TranscriptBlock {
                id,
                unit: Some(unit),
                content: text.clone(),
                format: TranscriptFormat::Plain,
                tone,
                copy_source: text.clone(),
                streaming: false,
            }),
            None,
            None,
        );
        #[cfg(test)]
        if tone == DisplayTone::Error {
            self.msgs.push(Msg::Error { text });
        } else {
            self.msgs.push(Msg::System { text });
        }
        self.render.transcript_cache.invalidate();
    }

    pub fn begin_command_execution(&mut self) {
        self.session.active_commands = self.session.active_commands.saturating_add(1);
    }

    pub fn finish_command_execution(&mut self) {
        self.session.active_commands = self.session.active_commands.saturating_sub(1);
    }

    pub fn has_active_command(&self) -> bool {
        self.session.active_commands > 0 || self.session.native_control_pending
    }

    /// Apply the direct command acknowledgment without duplicating the
    /// durable command/run↔command/done activity already seen on the log.
    pub fn apply_command_result(&mut self, command_id: &str, kind: &str, text: Option<&str>) {
        if let Some(id) = self.projector.commands.get(command_id).cloned() {
            if self.settle_activity(&id, kind != "error", text) {
                self.reconcile_latest_preview();
            }
            return;
        }
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            if kind == "error" {
                self.push_error_message(text);
            } else {
                self.push_system_message(text);
            }
        }
    }

    pub fn ordinary_input(&self) -> bool {
        self.is_new_conversation() || !self.session.composer.mode().working_keys()
    }
    pub fn is_compacting(&self) -> bool {
        self.session.composer.mode().compacting()
    }

    pub fn is_agent_idle(&self) -> bool {
        self.session.status == AgentStatus::Idle
            && !self.session.working
            && !self.session.interrupt_pending
            && !self.is_compacting()
    }

    pub fn is_fully_idle(&self) -> bool {
        self.is_agent_idle() && !self.has_active_command()
    }

    fn has_active_turn(&self) -> bool {
        self.session.status == AgentStatus::Running
    }

    /// Queue a prompt typed while work is active. As-soon-as-possible prompts
    /// are eligible for steering during the current turn; after-turn prompts
    /// remain local until the agent and any command are fully idle.
    pub fn enqueue_or_immediate(
        &mut self,
        prompt: crate::PromptInput,
        delivery: crate::interaction::PromptDelivery,
        queue: &mut crate::interaction::PendingPromptQueue,
    ) -> bool {
        if queue.is_empty()
            && self.session.temporary_model.is_none()
            && (self.is_fully_idle()
                || (delivery == crate::interaction::PromptDelivery::Asap && self.is_agent_idle()))
        {
            true
        } else {
            queue.push(prompt, delivery);
            false
        }
    }

    /// Claim one queued prompt. Steering prompts always outrank after-turn
    /// prompts; the latter are eligible only after all work has settled.
    pub fn take_next_queued(&mut self) -> Option<crate::interaction::PendingPrompt> {
        let active_turn = self.has_active_turn();
        if self.session.interrupt_pending
            || self.interaction.queue.is_empty()
            || (!active_turn && !self.is_agent_idle())
        {
            return None;
        }
        let asap_only = !self.is_fully_idle();
        self.interaction.queue.take_next(asap_only)
    }

    /// Settle everything still running when a turn ends: interrupted turns
    /// leave tool cards, file-group items, and Thinking rows without their
    /// result events — without this their Braille spinners would run forever
    /// (the Esc-interrupt bug). A dangling streaming tail is finalized into a
    /// regular assistant message so its spinner also stops.
    pub fn settle_turn(&mut self, now_ms: u64, cancelled: bool) {
        if let Some(identity) = &mut self.identity {
            identity.settle();
        }
        if !self.replaying {
            self.session.response_wait.end();
        }
        let active_ids = self
            .transcript
            .nodes()
            .iter()
            .filter_map(|node| match &node.item {
                DisplayItem::Activity(row) if row.state.is_active() && row.retry.is_none() => {
                    Some(row.id.clone())
                }
                DisplayItem::Block(block) if block.streaming => Some(block.id.clone()),
                DisplayItem::Thinking(node) if node.row.state.is_active() || node.streaming => {
                    Some(node.row.id.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for id in active_ids {
            if !self.replaying {
                self.session.response_wait.settle_progress(&id);
            }
            if let Some(node) = self.transcript.get_mut(&id) {
                match &mut node.item {
                    DisplayItem::Activity(row) if row.id.0.starts_with("thinking:") => {
                        row.state = ActivityState::Success;
                    }
                    DisplayItem::Activity(row) => {
                        row.state = if cancelled {
                            ActivityState::Cancelled
                        } else {
                            ActivityState::Failure
                        };
                        row.duration_ms = row.start_ms.map(|start| now_ms.saturating_sub(start));
                    }
                    DisplayItem::Thinking(thinking) => {
                        thinking.row.state = ActivityState::Success;
                        thinking.streaming = false;
                    }
                    DisplayItem::Block(block) => block.streaming = false,
                    _ => {}
                }
            }
            self.transcript.touch(&id);
        }
        #[cfg(test)]
        {
            let breath_now = breathing_color(&self.config.theme(), self.breath_phase());
            for msg in self.msgs.iter_mut() {
                match msg {
                    Msg::Tool(card) => {
                        if card.state == ToolState::Running {
                            let duration_ms = now_ms.saturating_sub(card.start_ms);
                            card.state = ToolState::Done {
                                ok: false,
                                lines: 0,
                                lines_truncated: false,
                                duration_ms,
                            };
                            card.done_since = Some(std::time::Instant::now());
                            card.done_from = Some(breath_now);
                        }
                    }
                    Msg::FileGroup(group) => {
                        for item in &mut group.items {
                            if item.ok.is_none() {
                                item.ok = Some(false);
                            }
                        }
                        settle_group(group, breath_now);
                    }
                    Msg::Thinking(card) => {
                        if card.state == ThinkState::Running {
                            card.state = ThinkState::Done;
                            card.done_since = Some(std::time::Instant::now());
                            card.done_from = Some(breath_now);
                        }
                    }
                    Msg::Activity(row) if row.state.is_active() && row.retry.is_none() => {
                        row.state = if cancelled {
                            ActivityState::Cancelled
                        } else {
                            ActivityState::Failure
                        };
                        row.duration_ms = row.start_ms.map(|start| now_ms.saturating_sub(start));
                    }
                    Msg::Block(block) if block.streaming => block.streaming = false,
                    _ => {}
                }
            }
            if let Some(Msg::Streaming { text }) = self.msgs.last() {
                let text = text.clone();
                self.msgs.pop();
                if !text.is_empty() {
                    self.msgs.push(Msg::Assistant {
                        text,
                        lines: Vec::new(),
                        unit_start: self.render.next_unit,
                    });
                }
            }
        }
        self.session.working = false;
        self.render.transcript_cache.valid = false;
    }
}

impl RuntimeState {
    pub fn attach_projection(
        &mut self,
        conversation: &str,
        stream: &str,
        binding: Option<e_runtime::Binding>,
    ) {
        self.identity = Some(crate::projection::identity::Identity::new(
            conversation,
            stream,
            binding,
        ));
    }

    pub fn rebind_projection(&mut self, binding: Option<e_runtime::Binding>) {
        self.update_extension_status(e_runtime::shared_session::ObservationStatus::KEY, None);
        if let Some(identity) = &mut self.identity {
            let previous = identity.scope.bind(binding);
            if previous == binding {
                return;
            }
            self.session.composer = Default::default();
            if previous.is_none() {
                return;
            }
        }
        self.transcript.retire_surfaces();
        self.projector = EventProjector::default();
        self.settle_turn(wall_time_ms(), false);
        self.stop_retry_activities();
        self.session.session_id = None;
        self.session.status = AgentStatus::Idle;
        self.session.response_wait = Default::default();
        self.session.interrupt_pending = false;
        self.session.composer = Default::default();
        self.session.active_commands = 0;
        self.session.activity_epoch = None;
        self.sending_submission = false;
        self.extension_statuses.clear();
    }

    /// Drop the whole transcript (used when attaching to another session).
    pub fn reset_for_replacement(&mut self) {
        let anchor = self
            .render
            .transcript_cache
            .anchor(self.interaction.scroll.offset, true);
        let mut reading = self.reading.take();
        let preserve = reading.as_mut().is_some_and(|reading| {
            reading.keep_for_replacement(&self.reading_document, &self.transcript)
        });
        self.reset_transcript();
        if preserve {
            self.reading = reading;
            self.preview.policy = crate::preview::PreviewPolicy::FollowReadingCursor;
        }
        self.render.transcript_cache.replacement_anchor = anchor;
    }

    pub fn reset_transcript(&mut self) {
        self.render.tips = Default::default();
        self.tips.clear_capabilities();
        self.clear_shell();
        self.transcript.clear();
        self.preview_refs.clear();
        self.tool_items.clear();
        self.render.markdown_layout.clear();
        self.render.activity_transitions.clear();
        self.render.transcript_reveals.clear();
        self.render.activity_frame = 0;
        self.render.retry_frame = 0;
        self.preview.clear();
        self.preview.policy = crate::preview::PreviewPolicy::FollowLatestBlock;
        self.clear_reading_layout_anchor();
        self.reading = None;
        self.reading_document = crate::ReadingDocument::default();
        self.reading_layout = crate::ReadingLayout::default();
        #[cfg(test)]
        self.msgs.clear();
        self.projector = EventProjector::default();
        self.identity = None;
        self.todos.clear();
        self.goal = None;
        self.plan_mode = None;
        self.session.current_mode = None;
        self.session.token_usage = TokenUsage::default();
        self.session.cost_usd = None;
        self.session.extension_fast = false;
        self.session.delegation = None;
        self.session.clear_app_tasks();
        self.extension_statuses.clear();
        self.session.last_usage_sample = None;
        self.session.context_usage_unknown = false;
        self.link_copy.clear();
        self.cancel_file_link_gesture();
        self.session_state_events.clear();
        self.render.units.clear();
        self.render.next_unit = 0;
        self.next_thinking_id = 0;
        self.next_local_display_id = 0;
        self.pending_transcript_insert = None;
        self.pending_submissions.clear();
        self.replay_newer_display_ids.clear();
        self.session.snapshot_truncated = false;
        self.render.transcript_cache.reset();
        self.session.min_seq = None;
        self.session.history_loading = false;
        self.session.history_exhausted = false;
        self.session.working = false;
        self.session.response_wait = Default::default();
        self.session.interrupt_pending = false;
        self.session.active_commands = 0;
        self.session.native_control_pending = false;
        self.session.composer = Default::default();
        self.session.activity_epoch = None;
        // The title belongs to the session being left (welcome sets the
        // new one right after the switch).
        self.session.session_title = None;
        self.session.session_cwd = None;
        // Queued prompts belong to the session they were typed for.
        self.interaction.queue.clear();
    }
}

fn mutation_id(mutation: &ActivityMutation) -> DisplayId {
    match mutation {
        ActivityMutation::Upsert(row) => row.id.clone(),
        ActivityMutation::Settle { id, .. } | ActivityMutation::Enrich { id, .. } => id.clone(),
    }
}

#[cfg(test)]
fn legacy_file_action(label: &str) -> FileAction {
    match label {
        "read" => FileAction::Read,
        "view" => FileAction::View,
        "edit" => FileAction::Edit,
        "replace" => FileAction::Replace,
        "insert" => FileAction::Insert,
        "create" => FileAction::Create,
        _ => FileAction::Read,
    }
}

pub use animation::{animation_active, tick_spinners};

fn host_event_time(event: &TimelineRecord) -> u64 {
    event.time_ms.unwrap_or_else(wall_time_ms)
}

fn wall_time_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn tool_call_preview(
    activity: &e_runtime::agent::ToolActivity,
    workspace: Option<&str>,
) -> Option<PreviewContent> {
    use crate::agent::tool::ToolPreviewExt;
    if let Some(preview) = &activity.preview {
        Some(PreviewContent::Tool(relativize_tool_preview(
            preview, workspace,
        )))
    } else if let Some(reference) = &activity.reference {
        reference.relativized(workspace).preview_content()
    } else {
        activity
            .operand_notice(false)
            .map(|notice| PreviewContent::PlainText(notice.into()))
    }
}

/// Rewrite path-bearing primaries to their workspace-relative display form.
fn relativize_tool_preview(preview: &ToolPreview, workspace: Option<&str>) -> ToolPreview {
    let mut out = preview.clone();
    match &mut out.primary {
        ToolPreviewPrimary::Location { path, .. } => {
            *path = crate::agent::tool::workspace_relative_path(path, workspace);
        }
        ToolPreviewPrimary::Locations { paths, .. } => {
            for path in paths {
                *path = crate::agent::tool::workspace_relative_path(path, workspace);
            }
        }
        ToolPreviewPrimary::Search { path, .. } => {
            if let Some(path) = path.as_mut() {
                *path = crate::agent::tool::workspace_relative_path(path, workspace);
            }
        }
        _ => {}
    }
    out
}

/// Enrich a stored preview seed with settled result facts. `None` keeps the
/// existing call-time preview: primary-only tools (read/view/create/search/
/// generic) never grow a secondary, and a mutation tool without result data
/// retains its call-time fragment.
fn tool_preview_result(
    seed: Option<&ToolPreview>,
    result: Option<(&str, bool, Option<&MutationDiff>, &[MutationHunk])>,
    metrics: Option<ToolMetrics>,
    workspace: Option<&str>,
) -> Option<PreviewContent> {
    match seed {
        Some(seed) => match &seed.primary {
            ToolPreviewPrimary::Command { command, .. } => {
                let (output, truncated, _, _) = result?;
                let metrics = metrics?;
                Some(PreviewContent::Tool(ToolPreview {
                    name: seed.name.clone(),
                    primary: ToolPreviewPrimary::Command {
                        command: command.clone(),
                        metrics,
                    },
                    secondary: Some(ToolPreviewSecondary::Terminal {
                        output: output.to_owned(),
                        truncated,
                    }),
                }))
            }
            _ => None,
        },
        None => {
            let (_, _, diff, hunks) = result?;
            if let Some(diff) = diff {
                Some(PreviewContent::Diff {
                    path: diff
                        .path
                        .as_deref()
                        .map(|path| crate::agent::tool::workspace_relative_path(path, workspace)),
                    source: diff.source.clone(),
                })
            } else if hunks.is_empty() {
                None
            } else if hunks
                .iter()
                .all(|hunk| hunk.old.is_none() && hunk.new.is_none())
            {
                let paths = mutation_targets(hunks, workspace);
                (!paths.is_empty()).then_some(PreviewContent::Tool(ToolPreview {
                    name: "edit".into(),
                    primary: ToolPreviewPrimary::Locations {
                        paths,
                        omitted: false,
                    },
                    secondary: None,
                }))
            } else {
                Some(PreviewContent::Hunks(
                    hunks
                        .iter()
                        .map(|hunk| MutationHunk {
                            path: hunk.path.as_deref().map(|path| {
                                crate::agent::tool::workspace_relative_path(path, workspace)
                            }),
                            ..hunk.clone()
                        })
                        .collect(),
                ))
            }
        }
    }
}

fn mutation_targets(hunks: &[MutationHunk], workspace: Option<&str>) -> Vec<String> {
    let mut paths = Vec::new();
    for path in hunks
        .iter()
        .filter_map(|hunk| hunk.path.as_deref())
        .take(32)
    {
        let path = crate::agent::tool::workspace_relative_path(path, workspace);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use crate::agent::{
        timeline::{TimelineFact, TimelineRecord},
        tool::{ActivityState as AgentActivityState, ToolActivity, ToolCapability, ToolReference},
    };

    use super::*;

    fn record(sequence: u64, fact: TimelineFact) -> TimelineRecord {
        TimelineRecord {
            sequence: Some(sequence),
            time_ms: Some(sequence * 10),
            surface: None,
            source_sequences: Vec::new(),
            fact,
        }
    }

    #[test]
    fn compaction_feedback_waits_for_fresh_usage_and_survives_history() {
        let mut state = RuntimeState::default();
        let usage = TokenUsage {
            input_tokens: 400,
            ..Default::default()
        };
        state.session.record_usage(Some(2), Some(1), Some(usage));
        let start = record(
            10,
            TimelineFact::CompactionStarted {
                id: "c".into(),
                model_name: Some("Small".into()),
            },
        );
        let finish = record(
            11,
            TimelineFact::CompactionFinished {
                id: "c".into(),
                model_name: Some("Small".into()),
                error: None,
            },
        );
        state.apply_host_event(&start);
        let id = DisplayId::correlated("compaction", "c");
        let DisplayItem::Activity(running) = &state.transcript.get(&id).unwrap().item else {
            panic!("activity")
        };
        assert_eq!(running.label, "compacting with Small");
        state.apply_host_event(&finish);
        let DisplayItem::Activity(row) = &state.transcript.get(&id).unwrap().item else {
            panic!("activity")
        };
        assert_eq!(row.label, "compacting complete with Small");
        assert_eq!(row.state, ActivityState::Success);
        assert!(state.session.context_usage_unknown);
        assert_eq!(state.session.token_usage, usage);
        state.session.record_usage(Some(3), Some(1), None);
        state
            .session
            .record_usage(Some(3), Some(1), Some(TokenUsage::default()));
        assert!(state.session.context_usage_unknown);
        state.prepend_host_events(&[record(
            1,
            TimelineFact::AssistantMessage {
                saved_sequence: None,
                text: "old".into(),
                reasoning: String::new(),
                content: Vec::new(),
                turn: Some(1),
                step: Some(1),
                usage: Some(usage),
            },
        )]);
        assert!(state.session.context_usage_unknown);
        state.session.record_usage(
            Some(3),
            Some(1),
            Some(TokenUsage {
                input_tokens: 60,
                ..Default::default()
            }),
        );
        assert!(!state.session.context_usage_unknown);
        assert_eq!(state.session.context_usage_percent(1_000), 6);
        state.apply_host_event(&record(
            12,
            TimelineFact::CompactionFinished {
                id: "failed".into(),
                model_name: None,
                error: Some("failed".into()),
            },
        ));
        assert!(!state.session.context_usage_unknown);
    }

    #[test]
    fn compaction_feedback_settlement_before_start_preserves_completed_label() {
        let mut state = RuntimeState::default();
        state.apply_host_event(&record(
            2,
            TimelineFact::CompactionFinished {
                id: "c".into(),
                model_name: Some("Small".into()),
                error: None,
            },
        ));
        state.prepend_host_events(&[record(
            1,
            TimelineFact::CompactionStarted {
                id: "c".into(),
                model_name: Some("Small".into()),
            },
        )]);
        let DisplayItem::Activity(row) = &state
            .transcript
            .get(&DisplayId::correlated("compaction", "c"))
            .unwrap()
            .item
        else {
            panic!("activity")
        };
        assert_eq!(row.label, "compacting complete with Small");
        assert_eq!(row.state, ActivityState::Success);
        assert!(state.session.context_usage_unknown);
    }

    fn edit_call() -> ToolActivity {
        ToolActivity {
            metadata: None,
            id: "edit-1".into(),
            capability: ToolCapability::Edit,
            label: "edit".into(),
            summary: r"G:\repo\src\lib.rs".into(),
            state: AgentActivityState::Running,
            reference: Some(ToolReference::Hunks(vec![MutationHunk {
                path: Some(r"G:\repo\src\lib.rs".into()),
                old: Some("old".into()),
                new: Some("new".into()),
                anchor_line: None,
            }])),
            items: Vec::new(),
            preview: None,
        }
    }

    #[test]
    fn session_reset_clears_preview_identity_and_freshness() {
        let mut state = RuntimeState::default();
        let target = crate::preview::PreviewTarget {
            id: "shared-id".into(),
            reference: PreviewRef::Deferred {
                key: PreviewKey("shared-key".into()),
                revision: PreviewRevision(1),
            },
        };
        let request = state.preview.select(Some(target.clone())).unwrap();
        state.preview.complete(
            request.request_id,
            request.key,
            request.revision,
            Ok(PreviewContent::Reasoning("old session".into())),
        );
        assert_eq!(
            state.preview.reveal_intent,
            crate::PreviewRevealIntent::FreshLive
        );

        state.reset_transcript();

        assert!(state.preview.target.is_none());
        assert_eq!(state.preview.state, crate::PreviewState::Empty);
        assert!(state.preview.select(Some(target)).is_some());
        assert_eq!(
            state.preview.reveal_intent,
            crate::PreviewRevealIntent::FreshLive
        );
    }

    #[test]
    fn replacement_history_does_not_inherit_the_retired_tool_snapshot() {
        let mut state = RuntimeState::default();
        let entry = |snapshot| LocalTranscriptEntry::Tool {
            sequence: 17,
            label: "Command".into(),
            summary: "Synthetic tool result".into(),
            state: ActivityState::Success,
            snapshot,
        };
        let snapshot = ToolSnapshot {
            conversation: "room".into(),
            call: Some("retired-call".into()),
            result: None,
            raw_call: None,
        };
        state.attach_projection("room", "s", None);
        state.prepend_local_transcript(&[entry(Some(snapshot.clone()))]);
        state.reconcile_latest_preview();
        assert_eq!(
            state.preview.target.as_ref().unwrap().reference.key(),
            &tool_snapshot_preview_key(&snapshot)
        );
        state.reset_for_replacement();
        state.attach_projection("room", "r", None);
        state.prepend_local_transcript(&[entry(None)]);
        state.reconcile_latest_preview();
        assert!(
            matches!(&state.preview.state, crate::PreviewState::Ready(PreviewContent::PlainText(text)) if text.contains("Synthetic tool result"))
        );
    }

    #[test]
    fn unified_mutation_diff_takes_priority_over_result_hunks() {
        let diff = MutationDiff {
            path: Some(r"G:\repo\src\lib.rs".into()),
            source: "--- src/lib.rs\n+++ src/lib.rs\n-old\n+new\n".into(),
        };
        let hunks = [MutationHunk {
            path: Some(r"G:\repo\src\lib.rs".into()),
            old: Some("requested old".into()),
            new: Some("requested new".into()),
            anchor_line: None,
        }];
        assert!(matches!(
            tool_preview_result(
                None,
                Some(("ok", false, Some(&diff), &hunks)),
                None,
                Some(r"G:\repo")
            ),
            Some(PreviewContent::Diff { path: Some(path), source })
                if path == "src/lib.rs" && source == diff.source
        ));
        assert!(tool_preview_result(None, Some(("ok", false, None, &[])), None, None).is_none());
    }

    #[test]
    fn skill_read_path_survives_settlement_and_reordered_results() {
        for (path, cwd, expected) in [
            (
                r"G:\repo\skills\review\SKILL.md",
                r"G:\repo",
                "skills/review/SKILL.md",
            ),
            (
                r"C:\skills\review\SKILL.md",
                r"G:\repo",
                "C:/skills/review/SKILL.md",
            ),
            ("SKILL.md", "/skills/review", "SKILL.md"),
        ] {
            for result_first in [false, true] {
                let mut state = RuntimeState::default();
                state.session.session_cwd = Some(cwd.into());
                let mut activity = edit_call();
                activity.capability = crate::agent::tool::ToolCapability::SkillRead;
                activity.summary = "review".into();
                activity.reference =
                    Some(crate::agent::tool::ToolReference::Path { path: path.into() });
                let call = record(1, TimelineFact::ToolCall(activity));
                let result = record(
                    2,
                    TimelineFact::ToolResult {
                        activity_id: "edit-1".into(),
                        output: "unavailable".into(),
                        state: AgentActivityState::Failure,
                        output_truncated: false,
                        execution_metrics: None,
                        starts_thinking: false,
                        mutation_diff: None,
                        mutation_hunks: Vec::new(),
                    },
                );
                for event in if result_first {
                    [&result, &call]
                } else {
                    [&call, &result]
                } {
                    state.apply_host_event(event);
                }
                let node = state
                    .transcript
                    .get(&crate::display::DisplayId::correlated(
                        "tool-call",
                        "edit-1",
                    ))
                    .unwrap();
                let crate::display::DisplayItem::Activity(row) = &node.item else {
                    panic!()
                };
                assert_eq!(row.kind, crate::display::ActivityKind::Skill);
                assert_eq!(row.state, crate::display::ActivityState::Failure);
                assert_eq!(row.label, "read");
                assert_eq!(row.summary, "review");
                assert_eq!(row.continuations.len(), 1);
                assert_eq!(row.continuations[0].label, "at");
                assert_eq!(row.continuations[0].summary, expected);
            }
        }
    }

    #[test]
    fn shared_prepend_and_binding_reuse_preserve_distinct_surface_owners() {
        let mut state = RuntimeState::default();
        let binding = |epoch| Some(e_runtime::Binding { instance: 1, epoch });
        state.attach_projection("conversation", "stream", binding(1));
        let chunk = |text: &str| {
            record(
                1,
                TimelineFact::AssistantChunk {
                    text: text.into(),
                    reasoning: String::new(),
                    turn: Some(1),
                    step: Some(1),
                    usage: None,
                },
            )
        };
        let answer = |turn| {
            record(
                2,
                TimelineFact::AssistantMessage {
                    saved_sequence: None,
                    text: "same".into(),
                    reasoning: String::new(),
                    content: vec![],
                    turn,
                    step: Some(1),
                    usage: None,
                },
            )
        };
        state.apply_host_event(&chunk("sa"));
        let id = state.transcript.nodes()[0].id().clone();
        state.apply_host_event(&answer(Some(1)));
        assert_eq!(state.transcript.len(), 1);
        let revision = state.transcript.get(&id).unwrap().revision();
        state.apply_host_event(&record(3, TimelineFact::ToolCall(edit_call())));
        let tool = state.projector.tool_calls["edit-1"].clone();
        state.prepend_local_transcript(&[1, 2].map(|sequence| LocalTranscriptEntry::Assistant {
            sequence,
            text: "same".into(),
        }));
        assert_eq!(state.transcript.get(&id).unwrap().revision(), revision);
        assert_eq!(state.transcript.position(&id), Some(2));
        state.rebind_projection(binding(2));
        state.apply_host_event(&chunk("again"));
        state.apply_host_event(&record(3, TimelineFact::ToolCall(edit_call())));
        assert_ne!(state.projector.tool_calls["edit-1"], tool);
        assert!(state.transcript.get(&tool).is_some());
        state.apply_host_event(&answer(None));
        state.apply_host_event(&answer(None));
        assert_eq!(state.transcript.len(), 8);
        assert!(
            matches!(&state.transcript.get(&id).unwrap().item, DisplayItem::Block(block) if block.copy_source == "same")
        );
    }

    #[test]
    fn sparse_tool_snapshot_explains_missing_operands_unless_output_is_available() {
        use e_runtime::tool_observation::{Operand, Shell, ToolCall, ToolResult};

        for (command, output, expected) in [
            (Operand::Unavailable, None, "Tool details unavailable"),
            (
                Operand::Withheld,
                None,
                "Tool details withheld from Preview",
            ),
            (Operand::Withheld, Some("not permitted"), "not permitted"),
        ] {
            let call = ToolCall::Command {
                shell: Shell::Pwsh,
                command,
                cwd: None,
            }
            .invoke("review", AgentActivityState::Waiting)
            .fact();
            let result = ToolResult {
                output: output.map(str::to_owned),
                ..Default::default()
            }
            .project("review".into(), AgentActivityState::Failure, false);
            assert_eq!(
                tool_snapshot_preview(&[call, result], None).unwrap(),
                PreviewContent::PlainText(expected.into())
            );
        }
    }

    #[test]
    fn tool_snapshot_facts_keep_only_a_lazy_preview_reference() {
        let mut state = RuntimeState::default();
        let snapshot = |result: Option<&str>| ToolSnapshot {
            conversation: "c".repeat(32),
            call: Some("a".repeat(32)),
            result: result.map(str::to_owned),
            raw_call: None,
        };
        let wrap = |fact, snapshot| TimelineFact::ToolSnapshot {
            fact: Box::new(fact),
            snapshot,
        };
        state.apply_host_event(&record(
            1,
            wrap(TimelineFact::ToolCall(edit_call()), snapshot(None)),
        ));
        let settled = snapshot(Some(&"b".repeat(32)));
        state.apply_host_event(&record(
            2,
            wrap(
                TimelineFact::ToolResult {
                    activity_id: "edit-1".into(),
                    output: String::new(),
                    state: AgentActivityState::Success,
                    output_truncated: false,
                    execution_metrics: None,
                    starts_thinking: false,
                    mutation_diff: None,
                    mutation_hunks: Vec::new(),
                },
                settled.clone(),
            ),
        ));
        let id = state.projector.tool_calls["edit-1"].clone();
        let crate::display::DisplayItem::Activity(row) = &state.transcript.get(&id).unwrap().item
        else {
            panic!()
        };
        assert_eq!(row.state, crate::display::ActivityState::Success);
        let Some(PreviewRef::Deferred { key, .. }) = state.preview_refs.get(&id) else {
            panic!("snapshot row must preview lazily");
        };
        assert_eq!(parse_tool_snapshot_preview_key(key), Some(settled));
    }

    #[test]
    fn result_before_call_settles_to_the_same_unified_mutation_diff() {
        let patch = "--- src/lib.rs\n+++ src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let mut state = RuntimeState::default();
        state.session.session_cwd = Some(r"G:\repo".into());
        state.apply_host_event(&record(
            1,
            TimelineFact::ToolResult {
                activity_id: "edit-1".into(),
                output: "ok".into(),
                state: AgentActivityState::Success,
                output_truncated: false,
                execution_metrics: None,
                starts_thinking: true,
                mutation_diff: Some(MutationDiff {
                    path: None,
                    source: patch.into(),
                }),
                mutation_hunks: Vec::new(),
            },
        ));
        state.apply_host_event(&record(2, TimelineFact::ToolCall(edit_call())));

        assert!(state.timeline.preview_refs.values().any(|preview| matches!(
            preview,
            PreviewRef::Inline {
                key: PreviewKey(key),
                content: PreviewContent::Diff { source, .. },
                ..
            } if key == "tool:edit-1" && source == patch
        )));
    }

    #[test]
    fn direct_command_result_refreshes_the_same_preview_target() {
        let mut state = RuntimeState::default();
        state.apply_host_event(&record(
            1,
            TimelineFact::CommandStarted {
                id: "build-1".into(),
                name: "build".into(),
                args: Some("--release".into()),
            },
        ));
        let before = state
            .preview
            .target
            .clone()
            .expect("command preview target");
        let before_revision = before.reference.revision();

        state.apply_command_result("build-1", "success", Some("completed"));

        let after = state
            .preview
            .target
            .as_ref()
            .expect("settled preview target");
        assert_eq!(after.id, before.id);
        assert_eq!(after.reference.key(), before.reference.key());
        assert_ne!(after.reference.revision(), before_revision);
        assert!(matches!(
            &state.preview.state,
            crate::PreviewState::Ready(PreviewContent::PlainText(text))
                if text == "/build completed"
        ));
    }

    #[test]
    fn historical_tool_metrics_do_not_derive_duration_from_replay_time() {
        let mut state = RuntimeState::default();
        state.config.read_merge = false;
        state.apply_host_event(&record(1, TimelineFact::ToolCall(edit_call())));
        state.apply_host_event(&record(
            2,
            TimelineFact::ToolResult {
                activity_id: "edit-1".into(),
                output: "native output is not a metric source".into(),
                state: AgentActivityState::Success,
                output_truncated: false,
                execution_metrics: Some(crate::agent::timeline::ToolExecutionMetrics {
                    exit_code: None,
                    duration_ms: Some(777),
                    output_lines: Some(9),
                    output_lines_truncated: true,
                    started_unix_ms: Some(100),
                    ended_unix_ms: Some(877),
                }),
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: Vec::new(),
            },
        ));
        let row = state
            .transcript
            .nodes()
            .iter()
            .find_map(|node| match &node.item {
                DisplayItem::Activity(row) => Some(row),
                _ => None,
            })
            .unwrap();
        assert_eq!(row.duration_ms, Some(777));
        assert_eq!(row.output_lines, Some(9));
        assert!(row.output_lines_truncated);

        let mut missing = RuntimeState::default();
        missing.config.read_merge = false;
        missing.apply_host_event(&record(1, TimelineFact::ToolCall(edit_call())));
        missing.apply_host_event(&record(
            2,
            TimelineFact::ToolResult {
                activity_id: "edit-1".into(),
                output: "one\ntwo".into(),
                state: AgentActivityState::Success,
                output_truncated: false,
                execution_metrics: Some(crate::agent::timeline::ToolExecutionMetrics {
                    exit_code: None,
                    duration_ms: None,
                    output_lines: Some(2),
                    output_lines_truncated: false,
                    started_unix_ms: None,
                    ended_unix_ms: None,
                }),
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: Vec::new(),
            },
        ));
        let row = missing
            .transcript
            .nodes()
            .iter()
            .find_map(|node| match &node.item {
                DisplayItem::Activity(row) => Some(row),
                _ => None,
            })
            .unwrap();
        assert_eq!(row.duration_ms, None);
        assert_eq!(row.output_lines, Some(2));

        let mut split = RuntimeState::default();
        split.config.read_merge = false;
        split.apply_host_event(&record(
            2,
            TimelineFact::ToolResult {
                activity_id: "edit-1".into(),
                output: "ignored".into(),
                state: AgentActivityState::Success,
                output_truncated: false,
                execution_metrics: Some(crate::agent::timeline::ToolExecutionMetrics {
                    exit_code: None,
                    duration_ms: Some(333),
                    output_lines: Some(4),
                    output_lines_truncated: false,
                    started_unix_ms: Some(100),
                    ended_unix_ms: Some(433),
                }),
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: Vec::new(),
            },
        ));
        split.apply_host_event(&record(1, TimelineFact::ToolCall(edit_call())));
        let row = split
            .transcript
            .nodes()
            .iter()
            .find_map(|node| match &node.item {
                DisplayItem::Activity(row) => Some(row),
                _ => None,
            })
            .unwrap();
        assert_eq!(row.duration_ms, Some(333));
        assert_eq!(row.output_lines, Some(4));
    }

    #[test]
    fn thinking_starts_on_reasoning_not_on_tool_result_or_turn_start() {
        let mut state = RuntimeState::default();
        state.apply_host_event(&record(1, TimelineFact::ToolCall(edit_call())));
        state.apply_host_event(&record(
            2,
            TimelineFact::ToolResult {
                activity_id: "edit-1".into(),
                output: "ok".into(),
                state: AgentActivityState::Success,
                output_truncated: false,
                execution_metrics: None,
                starts_thinking: true,
                mutation_diff: None,
                mutation_hunks: Vec::new(),
            },
        ));
        state.apply_host_event(&record(3, TimelineFact::TurnStart));
        assert!(state
            .transcript
            .nodes()
            .iter()
            .all(|node| !matches!(node.item, DisplayItem::Thinking(_))));

        state.apply_host_event(&record(
            4,
            TimelineFact::AssistantChunk {
                text: String::new(),
                reasoning: "Reviewing the tool result".into(),
                turn: Some(2),
                step: Some(0),
                usage: None,
            },
        ));
        let thinking = state
            .transcript
            .nodes()
            .iter()
            .find_map(|node| match &node.item {
                DisplayItem::Thinking(node) => Some(node),
                _ => None,
            })
            .expect("a live reasoning chunk creates a Thinking row");
        assert_eq!(thinking.content, "Reviewing the tool result");
        assert_eq!(thinking.row.state, ActivityState::Running);
    }
}
