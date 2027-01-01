use std::collections::{HashSet, VecDeque};

use crate::storage::{
    self, BindingId, Conversation, Delivery, DeliveryKind, DeliveryState, Record, RecordContent,
    RecordId, RunId, RunOutcome,
};
use e_agent_kernel::turn::{Evidence as TurnEvidence, Settlement, Turn};
use e_runtime::{
    agent::{
        AgentEvent, AttachedSession, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact,
    },
    AgentRequest, BackendId, OperationId, RuntimeErrorKind,
};

mod persistence;
mod returns;
use e_runtime::shared_session::{ContextRecovery, TaskReturn};
pub(crate) use returns::{ReturnContext, ReturnWithdrawal};
#[cfg(test)]
mod tests;
mod tool_activity;
mod usage;
pub(crate) use tool_activity::image_path;

pub(crate) fn ordinary_provider_text(text: &str) -> std::borrow::Cow<'_, str> {
    let rendered = e_runtime::reply_citations::provider_text(text);
    // Native CLIs can execute slash-prefixed prompts even on their ordinary input channel.
    if rendered.trim_start().starts_with('/') {
        format!("User message:\n{rendered}").into()
    } else {
        rendered
    }
}

pub struct LiveTranscript {
    conversation: Conversation,
    activities: tool_activity::Activities,
    history_tools: HashSet<String>,
    binding: BindingId,
    session: String,
    backend: BackendId,
    resumed: bool,
    ordinary_dispatched: bool,
    native_permission: e_runtime::PermissionLevel,
    attached_native: Option<storage::NativeSession>,
    native_proof_disabled: bool,
    settled_native_head: Option<(OperationId, ContextSeal)>,
    native_input: Option<Input>,
    discarded_returns: Vec<storage::TaskId>,
    pending_steer: Option<SteeringInput>,
    saved_assistant: Option<u64>,
    partial_replies: Vec<PartialReply>,
    consumed_steers: Vec<storage::OperationId>,
    context: Option<ContextReference>,
    pi_inputs: VecDeque<String>,
    pub(crate) pi_project_trusted: Option<bool>,
    pi_wire_hash: Option<[u8; 32]>,
    pi_steering: Vec<[u8; 32]>,
    pub(crate) pi_compaction: Option<[u8; 32]>,
    pi_verified_head: Option<(Option<[u8; 32]>, storage::Watermark)>,
    pi_recheck: bool,
    pi_run: Option<RunId>,
    outcome: Option<RunOutcome>,
    last_run_failed: bool,
    history_gap: bool,
}

struct PartialReply {
    turn: Option<u64>,
    step: Option<u64>,
    text: String,
}

impl PartialReply {
    fn push(&mut self, chunk: &str) {
        // Leave room for a UTF-8 scalar past the limit so bounded() can mark truncation.
        let remaining = (storage::MAX_TEXT_BYTES + 4).saturating_sub(self.text.len());
        self.text
            .push_str(&chunk[..chunk.floor_char_boundary(remaining)]);
    }
}

struct SteeringInput {
    op: OperationId,
    delivery: storage::OperationId,
    run: RunId,
    record: RecordId,
    text: String,
    wire_text: Option<String>,
    receipt: Option<SteerReceipt>,
}

#[derive(Clone, Copy)]
enum SteerReceipt {
    Consumed,
    Skipped,
    Rejected,
}

pub(crate) fn add_memory<'a>(
    text: std::borrow::Cow<'a, str>,
    memory: Option<&str>,
) -> std::borrow::Cow<'a, str> {
    match memory {
        Some(memory) => std::borrow::Cow::Owned(format!("{memory}\n\n{text}")),
        None => text,
    }
}

enum Purpose<'a> {
    Ordinary(Option<&'a str>),
    Callback,
    Recovery(
        ReturnContext,
        storage::ReturnDestination,
        &'a e_runtime::agent::CatalogEvent,
        Option<&'a str>,
    ),
    Bot(&'a str, Option<storage::BotOffer>),
}

struct Input {
    op: OperationId,
    returns: Option<Vec<TaskReturn>>,
    outcome: Option<RunOutcome>,
    record: bool,
    context_excluded: bool,
    skill_seen: bool,
    turn: Turn,
    delivery: storage::OperationId,
    run: RunId,
    request_id: Option<String>,
    native_anchor: Option<String>,
    text: String,
    state: DeliveryState,
    admission: Option<persistence::Admission>,
    settlement: Option<persistence::SettlementWrite>,
    completed_run: bool,
    context_seal: ContextSeal,
    buffered: Vec<(RecordContent, Option<String>)>,
    usage: Option<usage::Capture>,
    wire_text: String,
    artifacts: Vec<storage::ArtifactId>,
    context: Option<storage::OperationId>,
    recovery: Option<ContextRecovery>,
}

#[derive(Clone, Copy)]
enum ContextSeal {
    Awaiting,
    Deferred,
    Verified([u8; 32]),
    Blocked,
}

impl ContextSeal {
    fn observe(&mut self, seal: [u8; 32]) {
        *self = match self {
            Self::Awaiting => Self::Verified(seal),
            _ => Self::Blocked,
        };
    }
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
        let resumed = reuse.is_some();
        let attached_native = native.clone();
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
        let native_permission = crate::permissions::current(conversation.id().as_str()).effective();
        let log = Self {
            activities: Default::default(),
            history_tools: HashSet::new(),
            conversation,
            binding,
            session: attached.id.clone(),
            backend,
            resumed,
            ordinary_dispatched: false,
            native_permission,
            attached_native,
            native_proof_disabled: false,
            settled_native_head: None,
            native_input: None,
            discarded_returns: Vec::new(),
            pending_steer: None,
            saved_assistant: None,
            partial_replies: Vec::new(),
            consumed_steers: Vec::new(),
            context,
            pi_inputs: VecDeque::new(),
            pi_project_trusted: None,
            pi_wire_hash: None,
            pi_steering: Vec::new(),
            pi_compaction: None,
            pi_verified_head: None,
            pi_recheck: false,
            pi_run: None,
            outcome: None,
            last_run_failed: false,
            history_gap: false,
        };
        Ok((log, notice))
    }

    pub(crate) fn resumed(&self) -> bool {
        self.resumed
    }

    pub(crate) fn handoff_bytes(&self) -> usize {
        self.context
            .as_ref()
            .map_or(0, |ctx| ctx.context.reference_bytes())
    }

    pub(crate) fn reused_live_for_send(&mut self) -> bool {
        std::mem::replace(&mut self.ordinary_dispatched, true)
    }

    pub(crate) fn set_native_permission(&mut self, level: e_runtime::PermissionLevel) {
        self.native_permission = level;
    }

    pub(crate) fn native_permission_matches(&self, level: e_runtime::PermissionLevel) -> bool {
        self.native_permission == level
    }

    pub(crate) async fn invalidate_native_head(&mut self) -> storage::Result<()> {
        self.settled_native_head = None;
        if self.backend == BackendId::Pi || self.attached_native.is_some() {
            self.conversation
                .invalidate_native_head(self.binding.clone())
                .await?;
        }
        Ok(())
    }

    pub(crate) fn disable_native_proof(&mut self) {
        self.native_proof_disabled = true;
        self.pi_verified_head = None;
        self.discard_native_evidence();
    }

    pub(crate) fn discard_native_evidence(&mut self) {
        self.settled_native_head = None;
        self.discard_pi_run_proof();
        if let Some(input) = &mut self.native_input {
            input.context_seal = ContextSeal::Blocked;
        }
    }

    pub(crate) fn record_native_seal(&mut self, operation: OperationId, seal: [u8; 32]) {
        if self.native_proof_disabled
            || self.history_gap
            || self.attached_native.is_none()
            || !matches!(self.backend, BackendId::Codex | BackendId::Dsh)
        {
            return;
        }
        if let Some(input) = self.native_input.as_mut().filter(|input| {
            input.op == operation
                && input.state == DeliveryState::Accepted
                && input.settlement.is_none()
                && !input.record
        }) {
            input.context_seal.observe(seal);
        } else if let Some((_, proof)) = self
            .settled_native_head
            .as_mut()
            .filter(|(owner, _)| *owner == operation)
        {
            // The actor accepts this only for the still-owned run in the terminal batch.
            proof.observe(seal);
        }
    }

    pub(crate) fn finish_deferred_proof(&mut self, op: OperationId, seal: [u8; 32]) -> bool {
        if !matches!(self.settled_native_head, Some((owner, ContextSeal::Deferred)) if owner == op)
        {
            return false;
        }
        self.settled_native_head = Some((op, ContextSeal::Verified(seal)));
        true
    }

    pub(crate) fn take_settled_native_head(
        &mut self,
        operation: Option<OperationId>,
    ) -> Option<(storage::NativeSession, [u8; 32])> {
        let (owner, proof) = self.settled_native_head.take()?;
        if Some(owner) != operation
            || !self.switch_ready()
            || self.history_gap
            || self.native_proof_disabled
        {
            return None;
        }
        match proof {
            ContextSeal::Verified(seal) => Some((self.attached_native.clone()?, seal)),
            ContextSeal::Awaiting if self.backend == BackendId::Codex => {
                // Codex checks its paginated history outside the prompt lease. A
                // later dispatch revokes this one-shot slot before any mutation.
                self.settled_native_head = Some((owner, ContextSeal::Deferred));
                None
            }
            _ => None,
        }
    }

    pub(crate) async fn publish_native_head(
        &self,
        native: storage::NativeSession,
        seal: Option<[u8; 32]>,
    ) -> storage::Result<Option<storage::Watermark>> {
        if self.native_proof_disabled
            || self.history_gap
            || !self.native_permission_matches(
                crate::permissions::current(self.conversation.id().as_str()).effective(),
            )
        {
            return Ok(None);
        }
        let covered = self.conversation.covered(self.binding.clone()).await?;
        if covered == storage::Watermark::default() {
            return Ok(None);
        }
        self.conversation
            .publish_native_head(self.binding.clone(), covered, native, seal)
            .await?;
        Ok(Some(covered))
    }

    pub(crate) fn pi_seal_baseline(&mut self, head: Option<[u8; 32]>, through: storage::Watermark) {
        self.pi_verified_head = Some((head, through));
        self.pi_recheck = false;
    }

    pub(crate) fn discard_pi_run_proof(&mut self) {
        if self.backend == BackendId::Pi {
            self.pi_wire_hash = None;
            self.pi_steering.clear();
            self.pi_compaction = None;
            self.pi_recheck = self.pi_verified_head.is_some();
        }
    }

    pub(crate) fn take_pi_recheck(&mut self) -> Option<([u8; 32], storage::Watermark)> {
        if std::mem::take(&mut self.pi_recheck) {
            let (head, through) = self.pi_verified_head.take()?;
            // An empty startup has no verified digest to recover after a possible mutation.
            return Some((head?, through));
        }
        None
    }

    pub(crate) fn take_pi_seal_anchor(
        &mut self,
        callback: Option<[u8; 32]>,
    ) -> Option<crate::backends::pi::continuation::Advance> {
        let user = self.pi_wire_hash.take();
        let steering = std::mem::take(&mut self.pi_steering);
        let compaction = self.pi_compaction.take();
        let (prior, _) = self.pi_verified_head.filter(|_| !self.pi_recheck)?;
        if user.is_none() && (prior.is_none() || (callback.is_none() && compaction.is_none())) {
            return None;
        }
        Some(crate::backends::pi::continuation::Advance {
            prior,
            user,
            steering,
            callback,
            compaction,
        })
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

    pub(crate) fn run_outcome(&self) -> Option<RunOutcome> {
        self.outcome
    }

    pub(crate) fn foreground_retired(&self) -> bool {
        self.native_input.is_none() && self.pi_inputs.is_empty() && self.pi_run.is_none()
    }

    pub fn switch_ready(&self) -> bool {
        self.foreground_retired() && self.pending_steer.is_none() && self.consumed_steers.is_empty()
    }

    pub fn admitted(&self) -> bool {
        self.native_input.as_ref().is_some_and(|input| {
            input.state == DeliveryState::Accepted && input.settlement.is_none()
        })
    }

    pub(crate) fn ordinary_admitted(&self) -> bool {
        self.admitted_prompt().is_some()
    }

    pub(crate) fn awaiting_admission(&self, op: OperationId) -> bool {
        self.native_input.as_ref().is_some_and(|input| {
            input.op == op && input.request_id.is_some() && input.state == DeliveryState::Uncertain
        })
    }

    pub(crate) fn admitted_prompt(&self) -> Option<OperationId> {
        self.native_input
            .as_ref()
            .filter(|input| !input.context_excluded && self.admitted())
            .map(|input| input.op)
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
            }) if !expects_run && matches(request_id, session_id) => {
                input.turn.observe(TurnEvidence::LocalInput);
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                session_id,
                confirmed,
            }) if matches(request_id, session_id)
                && input.turn.observe(TurnEvidence::Receipt {
                    confirmed: *confirmed,
                }) == Settlement::LocalInput =>
            {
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

    pub(crate) fn attach_assistant_source(&mut self, event: &mut AgentEvent) {
        let sequence = self.saved_assistant.take();
        let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
            return;
        };
        if let TimelineFact::AssistantMessage { saved_sequence, .. } = &mut record.fact {
            *saved_sequence = sequence;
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
        memory: Option<&str>,
    ) -> storage::Result<Option<String>> {
        if self.context.is_some()
            && matches!(
                request.unwrapped(),
                AgentRequest::Input { .. }
                    | AgentRequest::Steer { .. }
                    | AgentRequest::NewInput { .. }
            )
            && !matches!(request, AgentRequest::Input { .. })
        {
            return Err(storage::Error::Conflict(
                "Send an ordinary prompt without a temporary model route to deliver the pending history reference",
            ));
        }
        let regular_pi = self.backend == BackendId::Pi
            && matches!(request, AgentRequest::Input { prompt } if prompt.plain_text().is_some());
        if self.tracks_native_admission()
            || regular_pi
            || (self.backend == BackendId::Pi && matches!(request, AgentRequest::Record { .. }))
        {
            self.prepare_native_input(op, request, artifacts, Purpose::Ordinary(memory))
                .await?;
        } else if self.backend == BackendId::Pi {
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
        !self.persistence_pending()
            && self.admitted()
            && self.pending_steer.is_none()
            && self.consumed_steers.len() < 32
    }

    pub(crate) async fn prepare_steer(
        &mut self,
        op: OperationId,
        prompt: &mut e_runtime::PromptInput,
        memory: Option<&str>,
    ) -> storage::Result<()> {
        if !self.can_steer() {
            return Err(storage::Error::Conflict(
                "No steering slot on the admitted turn",
            ));
        }
        let text = prompt
            .plain_text()
            .ok_or(storage::Error::Invalid("Steering requires text"))?;
        let provider = add_memory(ordinary_provider_text(text), memory);
        let wire_text = match &provider {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(wire) => {
                crate::history::context::validate_input(self.backend, wire, None)?;
                Some(wire.clone())
            }
        };
        let input = SteeringInput {
            op,
            delivery: storage::OperationId::random()?,
            run: RunId::random()?,
            record: RecordId::random()?,
            receipt: None,
            text: text.into(),
            wire_text,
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
        if let std::borrow::Cow::Owned(provider) = provider {
            *prompt = e_runtime::PromptInput::text(provider);
        }
        self.pending_steer = Some(input);
        Ok(())
    }

    pub(crate) fn redact_steering_echo(
        &self,
        op: OperationId,
        record: &mut e_runtime::agent::TimelineRecord,
    ) {
        let Some(input) = self.pending_steer.as_ref().filter(|input| input.op == op) else {
            return;
        };
        let TimelineFact::UserMessage { text, content, .. } = &mut record.fact else {
            return;
        };
        if input.wire_text.as_ref() == Some(&*text) {
            text.clone_from(&input.text);
            content.clear();
        }
    }

    pub(crate) async fn skip_steer(&mut self, op: OperationId) -> storage::Result<()> {
        self.discard_pi_run_proof();
        self.steer_receipt(op, SteerReceipt::Skipped).await
    }

    pub(crate) fn leave_steer_uncertain(&mut self, op: OperationId) -> storage::Result<()> {
        self.pending_steer
            .take_if(|input| input.op == op && input.receipt.is_none())
            .ok_or(storage::Error::Conflict("Unowned steering settlement"))?;
        self.discard_native_evidence();
        Ok(())
    }

    pub(crate) async fn consume_steer(&mut self, op: OperationId) -> storage::Result<()> {
        self.steer_receipt(op, SteerReceipt::Consumed).await
    }

    async fn steer_receipt(
        &mut self,
        op: OperationId,
        receipt: SteerReceipt,
    ) -> storage::Result<()> {
        let input = self
            .pending_steer
            .as_mut()
            .filter(|input| input.op == op && input.receipt.is_none())
            .ok_or(storage::Error::Conflict("Unowned steering receipt"))?;
        // The actor reduces the native outcome once. Only this local write may be retried.
        input.receipt = Some(receipt);
        if self.persist_steer(false).await.is_err() {
            self.discard_native_evidence();
        }
        Ok(())
    }

    pub(crate) async fn prepare_bot_input(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        reference: &str,
        offer: Option<storage::BotOffer>,
    ) -> storage::Result<Option<storage::BotClaim>> {
        self.prepare_native_input(op, request, Vec::new(), Purpose::Bot(reference, offer))
            .await
    }

    pub(crate) async fn withdraw_bot_input(
        &mut self,
        op: OperationId,
        claim: storage::BotClaim,
        permit: e_runtime::CommandPermit<'_>,
    ) -> storage::Result<()> {
        drop(permit);
        let input = self
            .native_input
            .as_ref()
            .filter(|i| i.op == op && i.context_excluded && i.state == DeliveryState::Uncertain)
            .ok_or(storage::Error::Conflict("No matching prepared Bot input"))?;
        self.conversation
            .withdraw_bot_offer(claim, input.context.clone())
            .await?;
        self.native_input = None;
        Ok(())
    }

    async fn prepare_native_input(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        artifacts: Vec<storage::ArtifactId>,
        purpose: Purpose<'_>,
    ) -> storage::Result<Option<storage::BotClaim>> {
        let context_excluded = matches!(purpose, Purpose::Callback | Purpose::Bot(_, Some(_)));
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
            _ => return Ok(None),
        };
        if self.native_input.is_some() {
            return Err(storage::Error::Conflict(
                "the previous native input is not settled; it will not be replayed",
            ));
        }
        let text = prompt
            .plain_text()
            .filter(|text| !text.trim().is_empty())
            .ok_or(storage::Error::Invalid(
                "This backend requires an ordinary text prompt",
            ))?;
        if text.len() > storage::MAX_TEXT_BYTES {
            return Err(storage::Error::Limit(
                "input exceeds the transcript byte limit",
            ));
        }
        let text = text.to_owned();
        let provider = if record || context_excluded {
            std::borrow::Cow::Borrowed(text.as_str())
        } else {
            ordinary_provider_text(&text)
        };
        let provider = match &purpose {
            Purpose::Bot(data, _) => std::borrow::Cow::Owned(format!("{data}\n\n{provider}")),
            Purpose::Ordinary(memory) => add_memory(provider, *memory),
            Purpose::Recovery(bundle, _, catalog, memory) => {
                let provider = add_memory(provider, *memory);
                let combined = bundle.provider_text(&provider);
                crate::history::context::validate_input(self.backend, &combined, Some(catalog))?;
                std::borrow::Cow::Owned(combined)
            }
            _ => provider,
        };
        let (context, wire_text, recovery) = if let Some(context) = &mut self.context {
            let wire_text = context.context.prompt(self.backend, &provider)?;
            let handoff = match context.prepared.take() {
                Some(id) => id,
                None => context.prepare(&self.conversation, &self.binding).await?,
            };
            let operation = storage::OperationId::random()?;
            (
                Some(Delivery {
                    operation,
                    binding: self.binding.clone(),
                    kind: DeliveryKind::Context { handoff },
                    state: DeliveryState::Prepared,
                }),
                wire_text,
                context.context.recovery(&self.conversation).await,
            )
        } else {
            if matches!(purpose, Purpose::Ordinary(Some(_)) | Purpose::Bot(..)) {
                crate::history::context::validate_input(self.backend, &provider, None)?;
            }
            (None, provider.into_owned(), None)
        };
        let mut input = Input {
            op,
            returns: None,
            outcome: None,
            record,
            context_excluded,
            skill_seen: false,
            turn: Turn::parent(self.backend),
            delivery: storage::OperationId::random()?,
            run: RunId::random()?,
            request_id: None,
            native_anchor: None,
            text,
            state: DeliveryState::Uncertain,
            admission: None,
            settlement: None,
            completed_run: false,
            context_seal: ContextSeal::Awaiting,
            buffered: Vec::new(),
            usage: None,
            wire_text: wire_text.clone(),
            artifacts,
            context: context.as_ref().map(|d| d.operation.clone()),
            recovery,
        };
        let prepared = Delivery {
            operation: input.delivery.clone(),
            binding: self.binding.clone(),
            kind: DeliveryKind::Input {
                run: input.run.clone(),
            },
            state: DeliveryState::Prepared,
        };
        if let Purpose::Recovery(bundle, destination, _, _) = purpose {
            let ids = bundle
                .rows
                .iter()
                .map(|r| storage::TaskId::parse(&r.task))
                .collect::<storage::Result<Vec<_>>>()?;
            self.conversation
                .prepare_return_delivery(prepared, context, ids, destination, bundle.through)
                .await?;
            input.returns = Some(bundle.rows);
            self.partial_replies.clear();
            self.native_input = Some(input);
            if let AgentRequest::Input { prompt } = body {
                *prompt = e_runtime::PromptInput::text(wire_text);
            }
            return Ok(None);
        }
        if let Some(delivery) = context {
            self.conversation.prepare_delivery(delivery).await?;
        }
        let claim = match purpose {
            Purpose::Bot(_, Some(offer)) => Some(
                self.conversation
                    .prepare_bot_delivery(prepared, offer)
                    .await?,
            ),
            _ => {
                self.conversation.prepare_delivery(prepared).await?;
                None
            }
        };
        let delivery = input.delivery.clone();
        let context = input.context.clone();
        self.partial_replies.clear();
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
        Ok(claim)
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

    pub(crate) fn last_run_failed(&self) -> bool {
        self.last_run_failed
    }

    pub(crate) async fn prepare_task_result(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
    ) -> storage::Result<()> {
        if self.context.is_some() || self.persistence_pending() {
            return Err(storage::Error::Conflict(
                "Task results cannot carry pending conversation context",
            ));
        }
        self.prepare_native_input(op, request, Vec::new(), Purpose::Callback)
            .await
            .map(|_| ())
    }

    pub(crate) async fn settle_unobserved_cancellation(
        &mut self,
        op: Option<OperationId>,
        request_id: &str,
        session_id: &str,
    ) -> storage::Result<bool> {
        if !self.matches(op, request_id, session_id) {
            return Ok(false);
        }
        let Some(input) = &mut self.native_input else {
            return Ok(false);
        };
        if input.turn.observe(TurnEvidence::CancelledBeforeAdmission)
            != Settlement::CancelledBeforeAdmission
        {
            return Ok(false);
        }
        self.conversation
            .transition_delivery(
                input.delivery.clone(),
                DeliveryState::Uncertain,
                DeliveryState::Settled,
            )
            .await?;
        if let Some(context) = &input.context {
            self.conversation
                .transition_delivery(
                    context.clone(),
                    DeliveryState::Uncertain,
                    DeliveryState::Settled,
                )
                .await?;
        }
        self.discard_unadmitted();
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
        if let Some(steer) = self.pending_steer.as_mut().filter(|steer| {
            Some(steer.op) == op
                && steer.receipt.is_none()
                && matches!(
                    kind,
                    RuntimeErrorKind::Rejected | RuntimeErrorKind::Unsupported
                )
        }) {
            let op = steer.op;
            let text = std::mem::take(&mut steer.text);
            self.steer_receipt(op, SteerReceipt::Rejected).await?;
            return Ok(Some(text));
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
            return Ok(self.discard_unadmitted());
        }
        Ok(None)
    }

    pub async fn observe(
        &mut self,
        op: Option<OperationId>,
        event: &AgentEvent,
        model: Option<storage::UsedModel>,
    ) -> storage::Result<Option<ContextRecovery>> {
        if matches!(
            event,
            AgentEvent::Session(SessionEvent::Status(e_runtime::agent::AgentStatus::Idle))
        ) {
            let _ = self.reconcile_history().await;
        }
        if self.tracks_native_admission() && !self.owns(op) {
            return Ok(None);
        }
        match event {
            AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                request_id,
                session_id,
                record_id,
            }) if *session_id == self.session => {
                let Some(input) = &mut self.native_input else {
                    return Ok(None);
                };
                if input.request_id.is_some() {
                    return Ok(None);
                }
                if self.backend == BackendId::Pi {
                    let owned = match (input.record, record_id) {
                        (true, Some(id)) => *id == input.op.0,
                        (false, None) => !request_id.is_empty(),
                        _ => false,
                    };
                    if !owned || op != Some(input.op) {
                        return Ok(None);
                    }
                }
                input.request_id = Some(request_id.clone());
            }
            AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id,
                session_id,
                expects_run: true,
            }) if self.matches(op, request_id, session_id) => {
                return self.accept(model).await;
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                session_id,
                confirmed,
            }) if self.matches(op, request_id, session_id) => {
                if let Some(input) = self.native_input.as_mut().filter(|input| !input.record) {
                    if input.turn.observe(TurnEvidence::Receipt {
                        confirmed: *confirmed,
                    }) == Settlement::Run
                    {
                        self.settle().await?;
                    }
                }
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if let Some(input) = self
                    .native_input
                    .as_mut()
                    .filter(|input| !input.context_excluded)
                {
                    if matches!(record.fact, TimelineFact::RunStarted) && input.usage.is_none() {
                        input.usage = Some(usage::Capture::new(self.backend, model.as_ref()));
                    }
                    if let Some(usage) = &mut input.usage {
                        usage.observe(&record.fact);
                    }
                }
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
                    self.fact(&record.fact, record.time_ms).await?;
                    if matches!(record.fact, TimelineFact::RunFinished)
                        && self.native_input.as_mut().is_some_and(|input| {
                            input.turn.observe(TurnEvidence::RunFinished) == Settlement::Run
                        })
                    {
                        self.settle().await?;
                    }
                } else {
                    self.fact(&record.fact, record.time_ms).await?;
                    if self.backend == BackendId::Pi
                        && self.context.is_none()
                        && !self.history_gap
                        && matches!(record.fact, TimelineFact::RunFinished)
                        && self
                            .conversation
                            .cover_current(self.binding.clone())
                            .await
                            .is_err()
                    {
                        self.mark_history_gap();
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
        Ok(None)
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

    async fn accept(
        &mut self,
        model: Option<storage::UsedModel>,
    ) -> storage::Result<Option<ContextRecovery>> {
        let input = self.native_input.as_mut().expect("matched input");
        if input.state != DeliveryState::Uncertain {
            return Ok(None);
        }
        if self.backend == BackendId::Dsh && !input.context_excluded {
            input.usage = Some(usage::Capture::new(self.backend, model.as_ref()));
        }
        input.admission = Some(persistence::Admission {
            id: RecordId::random()?,
            model,
            returns: input.returns.clone().unwrap_or_default(),
        });
        input.state = DeliveryState::Accepted;
        input.turn.observe(TurnEvidence::Admission);
        if self.backend == BackendId::Pi && !self.history_gap {
            use sha2::{Digest, Sha256};
            self.pi_wire_hash = (!input.record && !input.context_excluded)
                .then(|| Sha256::digest(input.wire_text.as_bytes()).into());
        }
        let recovery = input.recovery.take();
        // A local write error leaves the admission pending, not the native prompt.
        if self.persist_input(false).await.is_err() {
            self.discard_native_evidence();
        }
        Ok(recovery)
    }

    async fn settle(&mut self) -> storage::Result<()> {
        let retry = self.persistence_pending();
        if let Some(input) = self
            .native_input
            .as_mut()
            .filter(|i| i.state == DeliveryState::Accepted)
        {
            if input.settlement.is_none() {
                input.settlement = Some(persistence::SettlementWrite {
                    usage: input.usage.take().map(usage::Capture::finish),
                });
            }
            if !self.steer_write_pending() && self.persist_input(retry).await.is_err() {
                self.discard_native_evidence();
            }
        }
        Ok(())
    }

    fn tracks_native_admission(&self) -> bool {
        matches!(
            self.backend,
            BackendId::Codex
                | BackendId::Antigravity
                | BackendId::Claude
                | BackendId::Cursor
                | BackendId::Omp
                | BackendId::Dsh
        )
    }

    pub(crate) fn matches(
        &self,
        op: Option<OperationId>,
        request_id: &str,
        session_id: &str,
    ) -> bool {
        self.owns(op)
            && self.session == session_id
            && self
                .native_input
                .as_ref()
                .and_then(|i| i.request_id.as_deref())
                == Some(request_id)
    }

    pub(crate) fn is_history_tool_event(&mut self, event: &e_runtime::RuntimeEventKind) -> bool {
        use e_runtime::RuntimeEventKind;
        let record = match event {
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            | RuntimeEventKind::CapturedTool { record, .. } => record,
            _ => return false,
        };
        match &record.fact {
            TimelineFact::ToolPreparation { name, .. } => {
                e_runtime::tool_observation::is_history_tool_name(name)
            }
            TimelineFact::ToolCall(call) => {
                let history = self.history_tools.contains(&call.id)
                    || call.metadata.as_ref().is_some_and(|m| m.history_lookup);
                if history {
                    self.history_tools.insert(call.id.clone());
                }
                history
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                if tool_activity::outcome(*state).is_some() {
                    self.history_tools.remove(activity_id)
                } else {
                    self.history_tools.contains(activity_id)
                }
            }
            TimelineFact::RunFinished => {
                self.history_tools.clear();
                false
            }
            _ => false,
        }
    }

    fn active_run(&self) -> Option<&RunId> {
        self.native_input
            .as_ref()
            .map(|i| &i.run)
            .or(self.pi_run.as_ref())
    }

    #[cfg(feature = "lan")]
    pub(crate) fn pending_image(&self, activity: &str) -> Option<(String, String)> {
        self.activities.pending_image(activity, self.active_run()?)
    }

    pub(crate) fn link_tool_preview(&mut self, event: &mut AgentEvent) {
        if let AgentEvent::Timeline(TimelineEvent::Append(record)) = event {
            self.activities.link(&mut record.fact, self.active_run());
        }
    }

    async fn fact(&mut self, fact: &TimelineFact, time_ms: Option<u64>) -> storage::Result<()> {
        let content = match fact {
            TimelineFact::AssistantChunk {
                turn, step, text, ..
            } => {
                const MAX_OPEN_REPLIES: usize = 16;
                if text.is_empty() || self.active_run().is_none() {
                    return Ok(());
                }
                let replies = &mut self.partial_replies;
                if let Some(reply) = replies
                    .iter_mut()
                    .find(|r| r.turn == *turn && r.step == *step)
                {
                    reply.push(text);
                } else if replies.len() < MAX_OPEN_REPLIES {
                    let mut reply = PartialReply {
                        turn: *turn,
                        step: *step,
                        text: String::new(),
                    };
                    reply.push(text);
                    replies.push(reply);
                }
                return Ok(());
            }
            TimelineFact::AssistantMessage { turn, step, .. } => {
                let Some(content) = finalized_content(fact, time_ms) else {
                    return Ok(());
                };
                self.partial_replies
                    .retain(|r| r.turn != *turn || r.step != *step);
                content
            }
            TimelineFact::TurnStart => {
                self.partial_replies.clear();
                return Ok(());
            }
            TimelineFact::RunStarted => {
                self.partial_replies.clear();
                self.outcome = None;
                self.last_run_failed = false;
                if self.backend == BackendId::Pi
                    && self.pi_run.is_none()
                    && self.native_input.is_none()
                {
                    self.pi_run = Some(RunId::random()?);
                }
                return Ok(());
            }
            TimelineFact::UserMessage {
                text, source_kind, ..
            } if self.backend == BackendId::Pi && source_kind.as_deref() == Some("user") => {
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
                use e_runtime::agent::TurnStop;
                self.outcome = match reason.as_deref().and_then(TurnStop::from_reason) {
                    Some(TurnStop::Interrupted | TurnStop::Cancelled) => {
                        Some(RunOutcome::Interrupted)
                    }
                    Some(_) => Some(RunOutcome::Failed),
                    None => match reason.as_deref() {
                        Some("failed" | "error") => Some(RunOutcome::Failed),
                        Some("completed" | "stop" | "end_turn") => Some(RunOutcome::Completed),
                        _ if error_message.is_some() => Some(RunOutcome::Failed),
                        _ => None,
                    },
                };
                if let Some(input) = &mut self.native_input {
                    input.outcome = self.outcome;
                }
                let replies = std::mem::take(&mut self.partial_replies);
                if let (Some(RunOutcome::Interrupted), Some(interrupted_unix_ms)) =
                    (self.outcome, time_ms)
                {
                    for reply in replies.into_iter().filter(|r| !r.text.trim().is_empty()) {
                        self.capture_content(
                            RecordContent::InterruptedReply {
                                text: bounded(&reply.text, storage::MAX_TEXT_BYTES),
                                interrupted_unix_ms,
                            },
                            None,
                        )
                        .await?;
                    }
                }
                return Ok(());
            }
            TimelineFact::RunFinished => {
                self.partial_replies.clear();
                let completed = matches!(self.outcome, Some(RunOutcome::Completed));
                if let Some(input) = &mut self.native_input {
                    input.completed_run = completed;
                }
                if self.backend == BackendId::Pi && !completed {
                    self.discard_pi_run_proof();
                }
                let run = self.pi_run.take();
                self.last_run_failed = matches!(self.outcome, Some(RunOutcome::Failed));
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
            _ => match self.activities.observe(
                self.native_input
                    .as_ref()
                    .map(|i| &i.run)
                    .or(self.pi_run.as_ref()),
                fact,
            ) {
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
        self.capture_content(content, full).await
    }

    async fn capture_content(
        &mut self,
        content: RecordContent,
        full: Option<String>,
    ) -> storage::Result<()> {
        let behind_steer = self.steer_write_pending();
        if let Some(input) = &mut self.native_input {
            if input.state == DeliveryState::Uncertain || input.admission.is_some() || behind_steer
            {
                if input.buffered.len() >= 32 {
                    self.mark_history_gap();
                } else {
                    input.buffered.push((content, full));
                }
                return Ok(());
            }
        }
        if let Some(run) = self
            .native_input
            .as_ref()
            .map(|input| input.run.clone())
            .or_else(|| self.pi_run.clone())
        {
            let assistant = matches!(content, RecordContent::Assistant { .. });
            let sequence = self.save_content(Some(run), content, full).await;
            if assistant {
                self.saved_assistant = sequence.map(storage::Watermark::sequence);
            }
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

    async fn append(&mut self, run: Option<RunId>, content: RecordContent) -> storage::Result<()> {
        self.save_content(run, content, None).await;
        Ok(())
    }

    async fn append_context(
        &self,
        run: Option<RunId>,
        content: RecordContent,
        full: Option<String>,
    ) -> storage::Result<storage::Watermark> {
        self.conversation
            .append_with_context(self.record(run, content)?, full)
            .await
    }
}

pub(crate) fn finalized_content(
    fact: &TimelineFact,
    completed_unix_ms: Option<u64>,
) -> Option<RecordContent> {
    Some(match fact {
        TimelineFact::AssistantMessage { text, .. } if !text.is_empty() => {
            RecordContent::Assistant {
                completed_unix_ms,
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
        TimelineFact::ToolSnapshot { fact, .. } => {
            return finalized_content(fact, completed_unix_ms)
        }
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
