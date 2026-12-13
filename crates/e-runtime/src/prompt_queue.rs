//! Session-scoped prompt records and admission queue.

use crate::{agent::ModelSelection, PromptInput};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDelivery {
    Asap,
    AfterTurn,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptState {
    pub model: Option<ModelSelection>,
    pub effort: Option<String>,
}

pub fn record_route(
    state: &PromptState,
    providers: &[crate::agent::ModelProvider],
    baseline: &ModelSelection,
) -> Result<ModelSelection, String> {
    if state.model.is_none() && state.effort.is_none() {
        return Ok(baseline.clone());
    }
    let mut target = state.model.clone().unwrap_or_else(|| baseline.clone());
    if state.model.is_some() {
        target.reasoning_effort = None;
    }
    let model = providers
        .iter()
        .find(|provider| provider.id == target.provider)
        .and_then(|provider| {
            provider
                .models
                .iter()
                .find(|model| model.id == target.model)
        })
        .ok_or_else(|| {
            format!(
                "Record model is unavailable: {}/{}",
                target.provider, target.model
            )
        })?;
    if let Some(effort) = &state.effort {
        target.reasoning_effort = Some(
            model
                .reasoning
                .as_ref()
                .and_then(|reasoning| {
                    reasoning
                        .efforts
                        .iter()
                        .find(|value| value.id.eq_ignore_ascii_case(effort))
                })
                .ok_or_else(|| format!("Unsupported record effort: {effort}"))?
                .id
                .clone(),
        );
    }
    Ok(target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub prompt: PromptInput,
    pub delivery: PromptDelivery,
    pub model: Option<ModelSelection>,
    pub new_mode: Option<String>,
    pub macro_input: Option<PromptInput>,
    pub record_id: Option<u64>,
    pub prompt_state: PromptState,
    pub command: bool,
    /// Direct native commands retain route changes; temporary Records restore the baseline.
    pub restore_route: bool,
    pub shared: Option<SharedQueueRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedQueueRow {
    pub transition: Option<crate::BackendId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionPhase {
    Queued,
    Waiting,
    Interrupting,
    Preparing,
    Configuring,
    Steering,
    CancellingSteer,
    Dispatched,
    Failed,
    Uncertain,
}

pub type PendingPrompt = Record;

impl Record {
    pub fn new(prompt: PromptInput, delivery: PromptDelivery) -> Self {
        Self {
            prompt,
            delivery,
            model: None,
            new_mode: None,
            macro_input: None,
            record_id: None,
            prompt_state: PromptState::default(),
            command: false,
            restore_route: true,
            shared: None,
        }
    }

    pub fn recovery_input(&self) -> PromptInput {
        self.macro_input
            .clone()
            .unwrap_or_else(|| self.prompt.clone())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingPromptQueue {
    local: Vec<PendingPrompt>,
    remote: Vec<PendingPrompt>,
    sending: Option<PendingPrompt>,
    failed: Vec<PendingPrompt>,
    clearing: bool,
    clear_sent: bool,
    display: Vec<PendingPrompt>,
}

impl PendingPromptQueue {
    pub fn push(&mut self, prompt: PromptInput, delivery: PromptDelivery) {
        self.push_pending(PendingPrompt::new(prompt, delivery));
    }

    pub fn push_pending(&mut self, pending: PendingPrompt) {
        self.local.push(pending);
        self.rebuild();
    }

    pub fn push_front(&mut self, pending: PendingPrompt) {
        self.local.insert(0, pending);
        self.rebuild();
    }

    pub fn capture_macro_input(&mut self, original: PromptInput) {
        if let Some(pending) = self.local.last_mut() {
            pending.macro_input = Some(original);
            self.rebuild();
        }
    }

    pub fn fail_model(&mut self, model: &ModelSelection) -> Option<PendingPrompt> {
        let index = self
            .local
            .iter()
            .position(|pending| pending.model.as_ref() == Some(model))?;
        let pending = self.local.remove(index);
        self.rebuild();
        Some(pending)
    }

    pub fn fail_record(&mut self, id: u64) -> Option<PendingPrompt> {
        let index = self
            .local
            .iter()
            .position(|pending| pending.record_id == Some(id))?;
        let pending = self.local.remove(index);
        self.rebuild();
        Some(pending)
    }

    pub fn retain_failed(&mut self, pending: PendingPrompt) {
        self.failed.push(pending);
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.display = self
            .remote
            .iter()
            .chain(self.sending.iter())
            .chain(self.failed.iter())
            .chain(self.local.iter())
            .cloned()
            .collect();
    }

    pub fn entries(&self) -> &[PendingPrompt] {
        &self.display
    }

    pub fn len(&self) -> usize {
        self.display.len()
    }

    pub fn is_empty(&self) -> bool {
        self.display.is_empty() && !self.clearing
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn has_asap(&self) -> bool {
        self.clearing
            || self
                .display
                .iter()
                .any(|entry| entry.delivery == PromptDelivery::Asap)
    }

    pub fn sending_record_id(&self) -> Option<u64> {
        self.sending.as_ref().and_then(|pending| pending.record_id)
    }

    pub fn has_backend(&self) -> bool {
        self.sending.is_some() || !self.remote.is_empty()
    }

    pub fn cancel_asap(&mut self) {
        if self.clearing {
            return;
        }
        self.local
            .retain(|entry| entry.delivery != PromptDelivery::Asap);
        self.failed
            .retain(|entry| entry.delivery != PromptDelivery::Asap);
        self.clearing = self.has_backend();
        self.rebuild();
    }

    pub fn take_clear_request(&mut self) -> bool {
        if self.clearing && !self.clear_sent && self.sending.is_none() {
            self.clear_sent = true;
            true
        } else {
            false
        }
    }

    pub fn complete_clear(&mut self) {
        self.clearing = false;
        self.clear_sent = false;
    }

    pub fn begin_submission(&mut self, pending: PendingPrompt) {
        self.sending = Some(pending);
        self.rebuild();
    }

    pub fn complete_submission(&mut self, failed: bool) {
        if let Some(pending) = self.sending.take() {
            if failed && !self.clearing {
                self.failed.push(pending);
            }
        }
        self.rebuild();
    }

    pub fn update_remote(&mut self, prompts: Vec<String>) {
        self.remote = prompts
            .into_iter()
            .map(|text| PendingPrompt::new(text.into(), PromptDelivery::Asap))
            .collect();
        self.rebuild();
    }

    pub fn cancel_latest(&mut self) -> Option<PendingPrompt> {
        let pending = self.local.pop().or_else(|| self.failed.pop());
        self.rebuild();
        pending
    }

    fn next_index(&self, agent_running: bool) -> Option<usize> {
        if self.sending.is_some() || self.clearing {
            return None;
        }
        self.local
            .iter()
            .position(|entry| entry.new_mode.is_some())
            .or_else(|| {
                self.local
                    .iter()
                    .position(|entry| entry.delivery == PromptDelivery::Asap)
            })
            .or_else(|| {
                (!agent_running
                    && self.remote.is_empty()
                    && self.failed.is_empty()
                    && !self.local.is_empty())
                .then_some(0)
            })
    }

    pub fn peek_next(&self, agent_running: bool) -> Option<&PendingPrompt> {
        self.local.get(self.next_index(agent_running)?)
    }

    pub fn take_next(&mut self, agent_running: bool) -> Option<PendingPrompt> {
        let index = self.next_index(agent_running)?;
        let pending = self.local.remove(index);
        self.rebuild();
        Some(pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_queue_prioritizes_asap_and_cancels_them_as_a_batch() {
        let mut dispatch = PendingPromptQueue::default();
        for (text, delivery) in [
            ("a", PromptDelivery::Asap),
            ("b", PromptDelivery::AfterTurn),
            ("c", PromptDelivery::Asap),
            ("d", PromptDelivery::AfterTurn),
        ] {
            dispatch.push(text.into(), delivery);
        }
        assert_eq!(dispatch.take_next(true).unwrap().prompt, "a");
        assert_eq!(dispatch.take_next(true).unwrap().prompt, "c");
        assert!(dispatch.take_next(true).is_none());
        assert_eq!(dispatch.take_next(false).unwrap().prompt, "b");
        assert_eq!(dispatch.take_next(false).unwrap().prompt, "d");

        let mut cancellation = PendingPromptQueue::default();
        for (text, delivery) in [
            ("a", PromptDelivery::Asap),
            ("b", PromptDelivery::AfterTurn),
            ("c", PromptDelivery::Asap),
            ("d", PromptDelivery::AfterTurn),
        ] {
            cancellation.push(text.into(), delivery);
        }
        cancellation.cancel_asap();
        let cancelled = std::iter::from_fn(|| cancellation.cancel_latest())
            .map(|entry| entry.prompt.plain_text().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(cancelled, ["d", "b"]);
    }

    #[test]
    fn cancellation_waits_for_admission_and_preserves_new_submissions() {
        let mut queue = PendingPromptQueue::default();
        queue.push("a".into(), PromptDelivery::Asap);
        queue.push("b".into(), PromptDelivery::AfterTurn);
        let sending = queue.take_next(true).unwrap();
        queue.begin_submission(sending);
        queue.push("c".into(), PromptDelivery::Asap);
        queue.cancel_asap();
        assert!(!queue.take_clear_request());
        assert!(queue.take_next(true).is_none());
        queue.push("new".into(), PromptDelivery::Asap);
        queue.cancel_asap();
        queue.update_remote(vec!["expanded a".into(), "extension".into()]);
        queue.complete_submission(false);
        assert!(queue.take_clear_request());
        assert!(!queue.take_clear_request());
        assert!(queue.take_next(true).is_none());
        queue.update_remote(Vec::new());
        assert!(!queue.is_empty());
        queue.complete_clear();
        assert_eq!(queue.take_next(true).unwrap().prompt, "new");
        assert_eq!(queue.cancel_latest().unwrap().prompt, "b");
        assert!(queue.is_empty());
    }

    #[test]
    fn duplicate_remote_prompts_are_authoritative_not_text_matched() {
        let mut queue = PendingPromptQueue::default();
        queue.update_remote(vec!["same".into(), "same".into()]);
        queue.push("same".into(), PromptDelivery::AfterTurn);
        assert_eq!(queue.len(), 3);
        queue.update_remote(vec!["same".into()]);
        assert_eq!(queue.len(), 2);
        assert!(queue.take_next(false).is_none());
        queue.cancel_asap();
        assert!(queue.take_clear_request());
        queue.complete_clear(); // Failed clear: snapshot was not emptied.
        assert!(queue.has_asap());
        assert_eq!(queue.len(), 2);
        queue.cancel_asap();
        assert!(queue.take_clear_request());
        queue.clear();
        assert!(queue.is_empty());
        assert!(!queue.take_clear_request());
    }

    #[test]
    fn rejected_admission_retains_payload_without_auto_retry() {
        let mut queue = PendingPromptQueue::default();
        queue.push("rejected".into(), PromptDelivery::Asap);
        let sending = queue.take_next(true).unwrap();
        queue.begin_submission(sending);
        queue.complete_submission(true);
        assert_eq!(queue.entries()[0].prompt, "rejected");
        assert!(queue.take_next(false).is_none());
        queue.cancel_asap();
        assert!(queue.is_empty());
    }
}
