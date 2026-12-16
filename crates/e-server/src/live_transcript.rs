use std::collections::{HashSet, VecDeque};

use crate::storage::{
    self, BindingId, Conversation, Delivery, DeliveryKind, DeliveryState, Record, RecordContent,
    RecordId, RunId, RunOutcome,
};
use e_runtime::{
    agent::{
        AgentEvent, AttachedSession, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact,
    },
    AgentRequest, BackendId, OperationId, RuntimeErrorKind,
};

#[cfg(test)]
mod tests;
mod tool_activity;

pub struct LiveTranscript {
    conversation: Conversation,
    activities: tool_activity::Activities,
    history_tools: HashSet<String>,
    binding: BindingId,
    session: String,
    backend: BackendId,
    native_input: Option<Input>,
    pending_steer: Option<SteeringInput>,
    consumed_steers: Vec<storage::OperationId>,
    dsh_observation: Option<DshObservation>,
    context: Option<ContextReference>,
    pi_inputs: VecDeque<String>,
    pi_wire_hash: Option<[u8; 32]>,
    pi_verified_head: Option<Option<[u8; 32]>>,
    pi_run: Option<RunId>,
    outcome: Option<RunOutcome>,
    failed: bool,
}

struct DshObservation {
    run: RunId,
    phase: DshCapture,
    observe_user: bool,
}

enum DshCapture {
    BeforeEcho(String),
    AfterEcho,
    Finished,
}

struct SteeringInput {
    op: OperationId,
    delivery: storage::OperationId,
    run: RunId,
    text: String,
}

struct Input {
    op: OperationId,
    record: bool,
    context_excluded: bool,
    skill_seen: bool,
    handled_locally: bool,
    delivery: storage::OperationId,
    run: RunId,
    request_id: Option<String>,
    native_anchor: Option<String>,
    text: String,
    state: DeliveryState,
    buffered: Vec<(RecordContent, Option<String>)>,
    wire_text: String,
    artifacts: Vec<storage::ArtifactId>,
    context: Option<storage::OperationId>,
}

pub struct ContextReference {
    context: crate::history::context::Context,
    prepared: Option<storage::HandoffId>,
}

impl ContextReference {
    pub(crate) fn new(context: crate::history::context::Context) -> Self {
        Self {
            context,
            prepared: None,
        }
    }

    async fn prepare(
        &self,
        conversation: &Conversation,
        binding: &BindingId,
    ) -> storage::Result<storage::HandoffId> {
        let id = storage::HandoffId::random()?;
        conversation
            .prepare_model_handoff(storage::Handoff {
                id: id.clone(),
                target: binding.clone(),
                watermark: self.context.through,
                selected: self.context.selected.clone(),
                omitted: Vec::new(),
                history_index: None,
                instruction_version: Some(2),
            })
            .await?;
        Ok(id)
    }
}

impl LiveTranscript {
    pub async fn attach(
        conversation: Conversation,
        backend: BackendId,
        attached: &AttachedSession,
        continuation: Option<e_runtime::NativeContinuation>,
        compatibility: String,
        reuse: Option<BindingId>,
        context: Option<ContextReference>,
    ) -> anyhow::Result<(Self, Option<String>)> {
        Self::attach_with_route(
            conversation,
            backend,
            attached,
            continuation,
            compatibility,
            reuse,
            context,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn attach_with_route(
        conversation: Conversation,
        backend: BackendId,
        attached: &AttachedSession,
        continuation: Option<e_runtime::NativeContinuation>,
        compatibility: String,
        reuse: Option<BindingId>,
        mut context: Option<ContextReference>,
        shared_route: Option<String>,
    ) -> anyhow::Result<(Self, Option<String>)> {
        let native = if let Some(continuation) = continuation {
            anyhow::ensure!(
                continuation.backend == backend && continuation.source_id == attached.id,
                "Native continuation does not match the attached session"
            );
            Some(storage::NativeSession {
                resume_ref: continuation.resume_ref,
                source_id: continuation.source_id,
            })
        } else {
            None
        };
        let expected = conversation.info().await?.active_binding;
        let binding = if let Some(binding) = reuse {
            binding
        } else {
            let binding = BindingId::random()?;
            conversation
                .add_binding(storage::Binding {
                    id: binding.clone(),
                    agent_instance: backend.name().into(),
                    compatibility,
                    native,
                })
                .await?;
            binding
        };
        if let Some(context) = &mut context {
            context.prepared = Some(context.prepare(&conversation, &binding).await?);
        }
        let notice = conversation
            .activate_with_route(expected, binding.clone(), RecordId::random()?, shared_route)
            .await?;
        let log = Self {
            activities: Default::default(),
            history_tools: HashSet::new(),
            conversation,
            binding,
            session: attached.id.clone(),
            backend,
            native_input: None,
            pending_steer: None,
            consumed_steers: Vec::new(),
            dsh_observation: None,
            context,
            pi_inputs: VecDeque::new(),
            pi_wire_hash: None,
            pi_verified_head: None,
            pi_run: None,
            outcome: None,
            failed: false,
        };
        Ok((log, notice))
    }

    pub async fn save_native(
        &self,
        native: storage::NativeSession,
        seal: Option<[u8; 32]>,
    ) -> storage::Result<()> {
        self.conversation
            .attach_native(self.binding.clone(), native)
            .await?;
        self.conversation
            .save_native_context_seal(self.binding.clone(), seal)
            .await
    }

    pub(crate) fn pi_seal_baseline(&mut self, head: Option<[u8; 32]>) {
        self.pi_verified_head = Some(head);
    }

    pub(crate) fn take_pi_seal_anchor(&mut self) -> Option<([u8; 32], Option<[u8; 32]>)> {
        let prior = self.pi_verified_head.take();
        self.pi_wire_hash.take().zip(prior)
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn task_parent(&self) -> (BindingId, Option<RunId>) {
        let run = self
            .native_input
            .as_ref()
            .map(|input| input.run.clone())
            .or_else(|| self.pi_run.clone());
        (self.binding.clone(), run)
    }

    pub fn has_pending_context(&self) -> bool {
        self.context.is_some()
    }

    pub fn switch_ready(&self) -> bool {
        !self.failed
            && self.native_input.is_none()
            && self.pending_steer.is_none()
            && self.consumed_steers.is_empty()
            && self.pi_inputs.is_empty()
            && self.pi_run.is_none()
    }

    pub fn admitted(&self) -> bool {
        self.native_input
            .as_ref()
            .is_some_and(|input| input.state == DeliveryState::Accepted)
    }

    pub async fn pi_rejection(&mut self, event: &AgentEvent) -> storage::Result<Option<String>> {
        let AgentEvent::Interaction(InteractionEvent::PromptRejected {
            request_id,
            session_id,
        }) = event
        else {
            return Ok(None);
        };
        let Some(op) = self.native_input.as_ref().map(|input| input.op) else {
            return Ok(None);
        };
        if !self.matches(Some(op), request_id, session_id) {
            return Ok(None);
        }
        self.rejection(Some(op), RuntimeErrorKind::Rejected).await
    }

    pub(crate) async fn pi_handled_input(
        &mut self,
        prompt: Option<OperationId>,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> storage::Result<bool> {
        let Some(input) = self.native_input.as_mut().filter(|input| {
            !input.record && Some(input.op) == prompt && operation.is_none_or(|op| op == input.op)
        }) else {
            return Ok(false);
        };
        let matches = |request: &str, session: &str| {
            input.request_id.as_deref() == Some(request) && self.session == session
        };
        match event {
            AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id,
                session_id,
                expects_run,
            }) if matches(request_id, session_id) => input.handled_locally = !expects_run,
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                session_id,
                confirmed: true,
            }) if input.handled_locally && matches(request_id, session_id) => {
                // Pi handled the input, but neither it nor its history reference entered a run.
                return Ok(self
                    .rejection(prompt, RuntimeErrorKind::Rejected)
                    .await?
                    .is_some());
            }
            _ => (),
        }
        Ok(false)
    }

    pub fn original_echo(&self, event: &mut AgentEvent) {
        let Some(input) = &self.native_input else {
            return;
        };
        if let AgentEvent::Timeline(TimelineEvent::Append(record)) = event {
            if let TimelineFact::UserMessage {
                text,
                content,
                source_kind,
                ..
            } = &mut record.fact
            {
                let prompt = e_runtime::PromptInput::text(input.wire_text.clone());
                let skill_echo = input.record
                    && input.skill_seen
                    && source_kind.as_deref() == Some("user")
                    && prompt
                        .skill_invocation()
                        .is_some_and(|(_, message)| text == message);
                if (*text == input.wire_text && *text != input.text) || skill_echo {
                    text.clone_from(&input.text);
                    content.clear();
                }
            }
        }
    }

    pub fn owns(&self, operation: Option<OperationId>) -> bool {
        self.native_input
            .as_ref()
            .is_some_and(|input| Some(input.op) == operation)
    }

    pub async fn before_send(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        artifacts: Vec<storage::ArtifactId>,
    ) -> storage::Result<Option<String>> {
        if self.failed
            && matches!(
                request.unwrapped(),
                AgentRequest::Input { .. }
                    | AgentRequest::Steer { .. }
                    | AgentRequest::NewInput { .. }
            )
        {
            return Err(storage::Error::Conflict(
                "transcript write failed; recover before submitting more input",
            ));
        }
        if self.context.is_some()
            && matches!(
                request.unwrapped(),
                AgentRequest::Input { .. }
                    | AgentRequest::Steer { .. }
                    | AgentRequest::NewInput { .. }
            )
            && !matches!(request, AgentRequest::Input { .. })
        {
            return Err(storage::Error::Conflict("Send an ordinary prompt without a temporary model route to deliver the pending history reference"));
        }
        let regular_pi = self.backend == BackendId::Pi
            && matches!(request, AgentRequest::Input { prompt } if prompt.plain_text().is_some_and(|text| !text.trim_start().starts_with('/')));
        if self.tracks_native_admission()
            || regular_pi
            || (self.backend == BackendId::Pi && matches!(request, AgentRequest::Record { .. }))
        {
            self.prepare_native_input(op, request, artifacts, false)
                .await?;
        } else if matches!(self.backend, BackendId::Pi | BackendId::Dsh) {
            // This is attribution for observed finalized messages, not admission.
            let prompt = match request.unwrapped() {
                AgentRequest::Input { prompt } | AgentRequest::Steer { prompt } => prompt,
                _ => return Ok(None),
            };
            return Ok(prompt
                .plain_text()
                .filter(|s| !s.trim_start().starts_with('/') && s.len() <= storage::MAX_TEXT_BYTES)
                .map(String::from));
        }
        Ok(None)
    }

    pub(crate) fn can_steer(&self) -> bool {
        !self.failed
            && self.admitted()
            && self.pending_steer.is_none()
            && self.consumed_steers.len() < 32
    }

    pub(crate) async fn prepare_steer(
        &mut self,
        op: OperationId,
        prompt: &e_runtime::PromptInput,
    ) -> storage::Result<()> {
        if !self.can_steer() {
            return Err(storage::Error::Conflict(
                "No steering slot on the admitted turn",
            ));
        }
        let input = SteeringInput {
            op,
            delivery: storage::OperationId::random()?,
            run: RunId::random()?,
            text: prompt
                .plain_text()
                .ok_or(storage::Error::Invalid("Steering requires text"))?
                .into(),
        };
        self.conversation
            .prepare_delivery(Delivery {
                operation: input.delivery.clone(),
                binding: self.binding.clone(),
                kind: DeliveryKind::Input {
                    run: input.run.clone(),
                },
                state: DeliveryState::Prepared,
            })
            .await?;
        self.conversation
            .transition_delivery(
                input.delivery.clone(),
                DeliveryState::Prepared,
                DeliveryState::Uncertain,
            )
            .await?;
        self.pending_steer = Some(input);
        Ok(())
    }

    pub(crate) async fn consume_steer(&mut self, op: OperationId) -> storage::Result<()> {
        let input = self
            .pending_steer
            .as_ref()
            .filter(|input| input.op == op)
            .ok_or(storage::Error::Conflict("Unowned steering consumption"))?;
        let user = self.record(
            Some(input.run.clone()),
            RecordContent::User {
                text: input.text.clone(),
            },
        )?;
        self.conversation
            .accept_input(input.delivery.clone(), user)
            .await?;
        self.consumed_steers
            .push(self.pending_steer.take().expect("owned steering").delivery);
        Ok(())
    }

    async fn prepare_native_input(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        artifacts: Vec<storage::ArtifactId>,
        context_excluded: bool,
    ) -> storage::Result<()> {
        let record = matches!(request, AgentRequest::Record { .. });
        let body = match request {
            AgentRequest::Record { request, .. } => request.as_mut(),
            request => request,
        };
        let prompt = match body {
            AgentRequest::Input { prompt } => prompt.clone(),
            AgentRequest::Command { line, images } if record && images.is_empty() => {
                e_runtime::PromptInput::text(line.clone())
            }
            _ => return Ok(()),
        };
        if self.native_input.is_some() {
            return Err(storage::Error::Conflict(
                "the previous native input is not settled; it will not be replayed",
            ));
        }
        let text = prompt
            .plain_text()
            .filter(|text| {
                !text.trim().is_empty() && (record || !text.trim_start().starts_with('/'))
            })
            .ok_or(storage::Error::Invalid(
                "This backend requires an ordinary text prompt",
            ))?;
        if text.len() > storage::MAX_TEXT_BYTES {
            return Err(storage::Error::Limit(
                "input exceeds the transcript byte limit",
            ));
        }
        let text = text.to_owned();
        let (context, wire_text) = if let Some(context) = &mut self.context {
            let wire_text = context.context.prompt(self.backend, &text)?;
            let handoff = match context.prepared.take() {
                Some(id) => id,
                None => context.prepare(&self.conversation, &self.binding).await?,
            };
            let operation = storage::OperationId::random()?;
            self.conversation
                .prepare_delivery(Delivery {
                    operation: operation.clone(),
                    binding: self.binding.clone(),
                    kind: DeliveryKind::Context { handoff },
                    state: DeliveryState::Prepared,
                })
                .await?;
            (Some(operation), wire_text)
        } else {
            (None, text.clone())
        };
        let input = Input {
            op,
            record,
            context_excluded,
            skill_seen: false,
            handled_locally: false,
            delivery: storage::OperationId::random()?,
            run: RunId::random()?,
            request_id: None,
            native_anchor: None,
            text,
            state: DeliveryState::Uncertain,
            buffered: Vec::new(),
            wire_text: wire_text.clone(),
            artifacts,
            context,
        };
        self.conversation
            .prepare_delivery(Delivery {
                operation: input.delivery.clone(),
                binding: self.binding.clone(),
                kind: DeliveryKind::Input {
                    run: input.run.clone(),
                },
                state: DeliveryState::Prepared,
            })
            .await?;
        let delivery = input.delivery.clone();
        let context = input.context.clone();
        self.native_input = Some(input);
        self.conversation
            .transition_delivery(delivery, DeliveryState::Prepared, DeliveryState::Uncertain)
            .await?;
        if let Some(context) = context {
            self.conversation
                .transition_delivery(context, DeliveryState::Prepared, DeliveryState::Uncertain)
                .await?;
        }
        if let AgentRequest::Input { prompt } = body {
            *prompt = e_runtime::PromptInput::text(wire_text);
        }
        Ok(())
    }

    pub async fn verify_dispatch_artifacts(&self, op: OperationId) -> storage::Result<()> {
        if let Some(input) = self
            .native_input
            .as_ref()
            .filter(|input| input.op == op && !input.artifacts.is_empty())
        {
            self.conversation
                .paste_paths(input.artifacts.clone())
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn prepare_task_result(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
    ) -> storage::Result<()> {
        if self.context.is_some() || self.failed {
            return Err(storage::Error::Conflict(
                "Task results cannot carry pending conversation context",
            ));
        }
        self.prepare_native_input(op, request, Vec::new(), true)
            .await
    }

    pub(crate) async fn prepare_shared_dsh(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        observe_user: bool,
    ) -> storage::Result<()> {
        self.prepare_native_input(op, request, Vec::new(), false)
            .await?;
        let input = self
            .native_input
            .as_ref()
            .expect("shared DSH input registered");
        self.dsh_observation = Some(DshObservation {
            run: input.run.clone(),
            phase: DshCapture::BeforeEcho(input.text.clone()),
            observe_user,
        });
        Ok(())
    }

    pub(crate) fn owns_dsh_user_echo(&self, event: &AgentEvent) -> bool {
        let Some(DshCapture::BeforeEcho(expected)) = self
            .dsh_observation
            .as_ref()
            .map(|observation| &observation.phase)
        else {
            return false;
        };
        matches!(event, AgentEvent::Timeline(TimelineEvent::Append(record))
            if matches!(&record.fact, TimelineFact::UserMessage { text, source_kind, .. }
                if expected == text && source_kind.as_deref() == Some("user")))
    }

    async fn observe_shared_dsh(&mut self, event: &AgentEvent) -> storage::Result<()> {
        let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
            return Ok(());
        };
        let observation = self.dsh_observation.as_mut().expect("shared DSH input");
        let content = match (&observation.phase, &record.fact) {
            (
                DshCapture::BeforeEcho(expected),
                TimelineFact::UserMessage {
                    text, source_kind, ..
                },
            ) if source_kind.as_deref() == Some("user") && expected == text => {
                observation.phase = DshCapture::AfterEcho;
                if !observation.observe_user {
                    return Ok(());
                }
                RecordContent::User { text: text.clone() }
            }
            (
                DshCapture::BeforeEcho(_),
                TimelineFact::UserMessage { .. } | TimelineFact::TurnEnd { .. },
            )
            | (
                DshCapture::AfterEcho,
                TimelineFact::UserMessage { .. } | TimelineFact::TurnEnd { .. },
            ) => {
                observation.phase = DshCapture::Finished;
                return Ok(());
            }
            (
                DshCapture::AfterEcho,
                fact @ (TimelineFact::ToolCall(_)
                | TimelineFact::ToolResult { .. }
                | TimelineFact::SubagentStarted { .. }
                | TimelineFact::SubagentFinished { .. }
                | TimelineFact::ToolSnapshot { .. }),
            ) => match self.activities.observe(Some(&observation.run), fact) {
                Some(content) => content,
                None => return Ok(()),
            },
            (DshCapture::AfterEcho, TimelineFact::AssistantMessage { text, .. })
                if !text.is_empty() =>
            {
                RecordContent::Assistant {
                    text: bounded(text, storage::MAX_TEXT_BYTES),
                }
            }
            _ => return Ok(()),
        };
        let run = observation.run.clone();
        self.append(Some(run), content).await
    }

    pub(crate) async fn settle_unobserved_dsh_cancellation(
        &mut self,
        op: Option<OperationId>,
        request_id: &str,
        session_id: &str,
    ) -> storage::Result<bool> {
        if !self.matches(op, request_id, session_id) {
            return Ok(false);
        }
        let Some(input) = self
            .native_input
            .as_ref()
            .filter(|input| input.state == DeliveryState::Uncertain)
        else {
            return Ok(false);
        };
        self.conversation
            .transition_delivery(
                input.delivery.clone(),
                DeliveryState::Uncertain,
                DeliveryState::Settled,
            )
            .await?;
        self.native_input = None;
        Ok(true)
    }

    pub fn observe_enqueued_input(&mut self, text: String) {
        if self.pi_inputs.len() == 64 {
            self.pi_inputs.pop_front();
        }
        self.pi_inputs.push_back(text);
    }

    pub async fn rejection(
        &mut self,
        op: Option<OperationId>,
        kind: RuntimeErrorKind,
    ) -> storage::Result<Option<String>> {
        if let Some(steer) = self.pending_steer.as_ref().filter(|steer| {
            Some(steer.op) == op
                && matches!(
                    kind,
                    RuntimeErrorKind::Rejected | RuntimeErrorKind::Unsupported
                )
        }) {
            self.conversation
                .transition_delivery(
                    steer.delivery.clone(),
                    DeliveryState::Uncertain,
                    DeliveryState::Rejected,
                )
                .await?;
            return Ok(self.pending_steer.take().map(|input| input.text));
        }
        if self.owns(op)
            && self.native_input.as_ref().is_some_and(|input| {
                input.state == DeliveryState::Uncertain
                    && input.buffered.is_empty()
                    && (kind == RuntimeErrorKind::Rejected
                        || (kind == RuntimeErrorKind::Unsupported && input.request_id.is_none()))
            })
        {
            let input = self.native_input.as_ref().unwrap();
            self.conversation
                .transition_delivery(
                    input.delivery.clone(),
                    DeliveryState::Uncertain,
                    DeliveryState::Rejected,
                )
                .await?;
            if let Some(context) = &input.context {
                self.conversation
                    .transition_delivery(
                        context.clone(),
                        DeliveryState::Uncertain,
                        DeliveryState::Rejected,
                    )
                    .await?;
            }
            return Ok(self.native_input.take().map(|input| input.text));
        }
        Ok(None)
    }

    pub async fn observe(
        &mut self,
        op: Option<OperationId>,
        event: &AgentEvent,
        model: Option<storage::UsedModel>,
    ) -> storage::Result<()> {
        if self.failed {
            return Ok(());
        }
        let result = self.capture(op, event, model).await;
        self.failed |= result.is_err();
        result
    }

    async fn capture(
        &mut self,
        op: Option<OperationId>,
        event: &AgentEvent,
        model: Option<storage::UsedModel>,
    ) -> storage::Result<()> {
        if self.dsh_observation.is_some() && matches!(event, AgentEvent::Timeline(_)) {
            return self.observe_shared_dsh(event).await;
        }
        if self.tracks_native_admission() && !self.owns(op) {
            return Ok(());
        }
        match event {
            AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                request_id,
                session_id,
                record_id,
            }) if *session_id == self.session => {
                let Some(input) = &mut self.native_input else {
                    return Ok(());
                };
                if self.backend == BackendId::Pi {
                    let owned = match (input.record, record_id) {
                        (true, Some(id)) => *id == input.op.0,
                        (false, None) => request_id.starts_with("pie-prompt-"),
                        _ => false,
                    };
                    if !owned || input.request_id.is_some() || op.is_some_and(|op| op != input.op) {
                        return Ok(());
                    }
                }
                input.request_id = Some(request_id.clone());
            }
            AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id,
                session_id,
                expects_run: true,
            }) if self.matches(op, request_id, session_id) => {
                self.accept(model).await?;
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                session_id,
                confirmed: true,
            }) if self.matches(op, request_id, session_id)
                && !self.native_input.as_ref().is_some_and(|input| input.record) =>
            {
                self.settle().await?;
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if self.backend == BackendId::Pi && self.native_input.is_some() {
                    if let TimelineFact::UserMessage {
                        text,
                        source_kind,
                        source,
                        ..
                    } = &record.fact
                    {
                        let input = self.native_input.as_mut().unwrap();
                        let prompt = e_runtime::PromptInput::text(input.wire_text.clone());
                        let mut consumed =
                            source_kind.as_deref() == Some("user") && *text == input.wire_text;
                        if input.record {
                            if let Some((name, message)) = prompt.skill_invocation() {
                                input.skill_seen |= source_kind.as_deref()
                                    == Some("skill-invocation")
                                    && source
                                        .summary
                                        .as_deref()
                                        .is_some_and(|value| value.eq_ignore_ascii_case(name));
                                consumed |= input.skill_seen
                                    && (message.is_empty()
                                        || (source_kind.as_deref() == Some("user")
                                            && text == message));
                            }
                        }
                        if consumed {
                            return self.accept(model).await;
                        }
                    }
                    self.fact(&record.fact).await?;
                    if matches!(record.fact, TimelineFact::RunFinished) {
                        self.settle().await?;
                    }
                } else {
                    self.fact(&record.fact).await?;
                    if self.backend == BackendId::Pi
                        && self.context.is_none()
                        && matches!(record.fact, TimelineFact::RunFinished)
                    {
                        self.conversation
                            .cover_current(self.binding.clone())
                            .await?;
                    }
                }
            }
            AgentEvent::Session(SessionEvent::Status(e_runtime::agent::AgentStatus::Idle))
                if self.backend == BackendId::Pi =>
            {
                self.pi_inputs.clear()
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) async fn finish_record(
        &mut self,
        operation: OperationId,
        success: bool,
    ) -> storage::Result<()> {
        if !self.owns(Some(operation)) {
            return Ok(());
        }
        if success
            || self
                .native_input
                .as_ref()
                .is_some_and(|input| input.state == DeliveryState::Accepted)
        {
            self.accept(None).await?;
            self.settle().await
        } else {
            self.rejection(Some(operation), RuntimeErrorKind::Rejected)
                .await?
                .map(|_| ())
                .ok_or(storage::Error::Conflict(
                    "Record admission remains uncertain; its body was not replayed",
                ))
        }
    }

    pub(crate) fn anchor_input(&mut self, operation: Option<OperationId>, anchor: String) {
        if let Some(input) = self
            .native_input
            .as_mut()
            .filter(|input| Some(input.op) == operation)
        {
            input.native_anchor = Some(anchor);
        }
    }

    async fn accept(&mut self, model: Option<storage::UsedModel>) -> storage::Result<()> {
        let mut input = self.native_input.take().expect("matched input");
        if input.state == DeliveryState::Uncertain {
            let mut user = self.record(
                Some(input.run.clone()),
                RecordContent::User {
                    text: input.text.clone(),
                },
            )?;
            user.native_item = input.native_anchor.take();
            user.attachments = std::mem::take(&mut input.artifacts);
            self.conversation
                .accept_input_with_model(
                    input.delivery.clone(),
                    user,
                    model,
                    input.context_excluded,
                )
                .await?;
            if let Some(context) = &input.context {
                self.conversation
                    .transition_delivery(
                        context.clone(),
                        DeliveryState::Uncertain,
                        DeliveryState::Consumed,
                    )
                    .await?;
                self.context = None;
            }
            input.state = DeliveryState::Accepted;
            if self.backend == BackendId::Pi {
                use sha2::{Digest, Sha256};
                self.pi_wire_hash = (!input.record && !input.context_excluded)
                    .then(|| Sha256::digest(input.wire_text.as_bytes()).into());
            }
            for (record, full) in std::mem::take(&mut input.buffered) {
                self.append_context(Some(input.run.clone()), record, full)
                    .await?;
            }
        }
        self.native_input = Some(input);
        Ok(())
    }

    async fn settle(&mut self) -> storage::Result<()> {
        let Some(input) = &self.native_input else {
            return Ok(());
        };
        if input.state == DeliveryState::Accepted {
            for delivery in self.consumed_steers.drain(..) {
                self.conversation
                    .transition_delivery(delivery, DeliveryState::Accepted, DeliveryState::Settled)
                    .await?;
            }
            if let Some(context) = &input.context {
                self.conversation
                    .transition_delivery(
                        context.clone(),
                        DeliveryState::Consumed,
                        DeliveryState::Settled,
                    )
                    .await?;
            }
            if self.backend == BackendId::Dsh {
                self.conversation
                    .transition_delivery(
                        input.delivery.clone(),
                        DeliveryState::Accepted,
                        DeliveryState::Settled,
                    )
                    .await?;
            } else {
                self.conversation
                    .settle_context_turn(
                        self.binding.clone(),
                        input.delivery.clone(),
                        !input.context_excluded && !input.record,
                    )
                    .await?;
            }
            self.native_input = None;
            if let Some(observation) = &mut self.dsh_observation {
                observation.phase = DshCapture::Finished;
            }
        }
        Ok(())
    }

    fn tracks_native_admission(&self) -> bool {
        matches!(
            self.backend,
            BackendId::Codex | BackendId::Antigravity | BackendId::Claude | BackendId::Cursor
        ) || self.dsh_observation.is_some()
    }

    fn matches(&self, op: Option<OperationId>, request_id: &str, session_id: &str) -> bool {
        (self.owns(op)
            || (self.backend == BackendId::Pi
                && self.native_input.as_ref().is_some_and(|input| input.record)))
            && self.session == session_id
            && self
                .native_input
                .as_ref()
                .and_then(|i| i.request_id.as_deref())
                == Some(request_id)
    }

    pub(crate) fn is_history_tool_event(&mut self, event: &e_runtime::RuntimeEventKind) -> bool {
        use e_runtime::{agent::ToolCapability, tool_data::ToolPreviewPrimary, RuntimeEventKind};
        if self.backend == BackendId::Dsh {
            return false;
        }
        let record = match event {
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            | RuntimeEventKind::CapturedTool { record, .. } => record,
            _ => return false,
        };
        let named = |name: &str| {
            ["e_history_search", "e_history_read"].iter().any(|tool| {
                name == *tool
                    || name.strip_prefix("mcp__e-agent__") == Some(*tool)
                    || name.strip_prefix("mcp_e-agent_") == Some(*tool)
                    || name.strip_prefix("mcp_e_agent_") == Some(*tool)
            })
        };
        match &record.fact {
            TimelineFact::ToolCall(call) => {
                let history = self.history_tools.contains(&call.id)
                    || matches!(&call.capability, ToolCapability::Custom { namespace, name } if namespace == "pi" && named(name))
                    || matches!(call.preview.as_ref().map(|preview| &preview.primary),
                        Some(ToolPreviewPrimary::Named { tool, server }) if server.as_deref().is_none_or(|name| name == "e-agent") && named(tool));
                if history {
                    self.history_tools.insert(call.id.clone());
                }
                history
            }
            TimelineFact::ToolResult { activity_id, .. } => self.history_tools.remove(activity_id),
            TimelineFact::RunFinished => {
                self.history_tools.clear();
                false
            }
            _ => false,
        }
    }

    pub(crate) fn link_tool_preview(&mut self, event: &mut AgentEvent) {
        if let AgentEvent::Timeline(TimelineEvent::Append(record)) = event {
            let run = self
                .dsh_observation
                .as_ref()
                .map(|o| &o.run)
                .or_else(|| self.native_input.as_ref().map(|i| &i.run))
                .or(self.pi_run.as_ref());
            self.activities.link(&mut record.fact, run);
        }
    }

    async fn fact(&mut self, fact: &TimelineFact) -> storage::Result<()> {
        let content = match fact {
            TimelineFact::RunStarted => {
                self.outcome = None;
                if self.backend == BackendId::Pi
                    && self.pi_run.is_none()
                    && self.native_input.is_none()
                {
                    self.pi_run = Some(RunId::random()?);
                }
                return Ok(());
            }
            TimelineFact::TurnStart if self.backend == BackendId::Dsh => {
                if self.pi_run.is_none() {
                    self.pi_run = Some(RunId::random()?);
                }
                return Ok(());
            }
            TimelineFact::UserMessage {
                text, source_kind, ..
            } if (self.backend == BackendId::Pi && source_kind.as_deref() == Some("user"))
                || (self.backend == BackendId::Dsh
                    && matches!(source_kind.as_deref(), None | Some("user"))) =>
            {
                let Some(index) = self
                    .pi_inputs
                    .iter()
                    .position(|candidate| candidate == text)
                else {
                    return Ok(());
                };
                self.pi_inputs.remove(index);
                if self.pi_run.is_none() {
                    self.pi_run = Some(RunId::random()?);
                }
                RecordContent::User { text: text.clone() }
            }
            TimelineFact::TurnEnd {
                reason,
                error_message,
                ..
            } => {
                self.outcome = match reason.as_deref() {
                    Some("interrupted" | "aborted" | "cancelled") => Some(RunOutcome::Interrupted),
                    Some(
                        "failed" | "error" | "length" | "max_tokens" | "max_turn_requests"
                        | "refusal",
                    ) => Some(RunOutcome::Failed),
                    Some("completed" | "stop" | "end_turn") => Some(RunOutcome::Completed),
                    _ if error_message.is_some() => Some(RunOutcome::Failed),
                    _ => None,
                };
                if self.backend == BackendId::Dsh {
                    if let (Some(run), Some(outcome)) = (self.pi_run.take(), self.outcome.take()) {
                        self.append(Some(run), RecordContent::RunOutcome { outcome })
                            .await?;
                    }
                }
                return Ok(());
            }
            TimelineFact::RunFinished => {
                let run = self.pi_run.take();
                let Some(outcome) = self.outcome.take() else {
                    return Ok(());
                };
                if run.is_some() {
                    return self
                        .append(run, RecordContent::RunOutcome { outcome })
                        .await;
                }
                RecordContent::RunOutcome { outcome }
            }
            _ => match self
                .activities
                .observe(
                    self.native_input
                        .as_ref()
                        .map(|i| &i.run)
                        .or(self.pi_run.as_ref()),
                    fact,
                )
                .or_else(|| match fact {
                    TimelineFact::AssistantMessage { .. } => finalized_content(fact),
                    _ => None,
                }) {
                Some(content) => content,
                None => return Ok(()),
            },
        };
        let full = match fact {
            TimelineFact::AssistantMessage { text, .. }
                if self.backend != BackendId::Dsh && text.len() > storage::MAX_TEXT_BYTES =>
            {
                Some(text.clone())
            }
            _ => None,
        };
        if let Some(input) = &mut self.native_input {
            if input.state == DeliveryState::Uncertain {
                if input.buffered.len() >= 32 {
                    return Err(storage::Error::Limit(
                        "too many finalized records before native admission",
                    ));
                }
                input.buffered.push((content, full));
                return Ok(());
            }
        }
        if let Some(run) = self
            .native_input
            .as_ref()
            .map(|input| input.run.clone())
            .or_else(|| self.pi_run.clone())
        {
            self.append_context(Some(run), content, full).await?;
        }
        Ok(())
    }

    fn record(&self, run: Option<RunId>, content: RecordContent) -> storage::Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: self.binding.clone(),
            run,
            native_item: None,
            content,
            attachments: Vec::new(),
        })
    }

    async fn append(&self, run: Option<RunId>, content: RecordContent) -> storage::Result<()> {
        self.append_context(run, content, None).await
    }

    async fn append_context(
        &self,
        run: Option<RunId>,
        content: RecordContent,
        full: Option<String>,
    ) -> storage::Result<()> {
        self.conversation
            .append_with_context(self.record(run, content)?, full)
            .await?;
        Ok(())
    }
}

pub(crate) fn finalized_content(fact: &TimelineFact) -> Option<RecordContent> {
    Some(match fact {
        TimelineFact::AssistantMessage { text, .. } if !text.is_empty() => {
            RecordContent::Assistant {
                text: bounded(text, storage::MAX_TEXT_BYTES),
            }
        }
        TimelineFact::ToolResult { state, .. } => {
            let (status, outcome) = tool_activity::outcome(*state)?;
            RecordContent::ToolSummary {
                tool: "native tool".into(),
                preview: None,
                facts: e_runtime::shared_session::ToolFacts {
                    status,
                    ..Default::default()
                },
                summary: outcome.into(),
            }
        }
        TimelineFact::ToolSnapshot { fact, .. } => return finalized_content(fact),
        _ => return None,
    })
}

fn bounded(text: &str, max: usize) -> String {
    const TRUNCATED: &str = "\n[truncated by application transcript]";
    if text.len() <= max {
        return text.into();
    }
    format!(
        "{}{TRUNCATED}",
        &text[..text.floor_char_boundary(max - TRUNCATED.len())]
    )
}
