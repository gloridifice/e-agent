use super::*;
use crate::history::context;

pub(crate) const BATCH_BYTES: usize = 64 * 1024;

/// Counts the formatted text, including separators, without re-encoding a growing prefix.
pub(crate) struct ChildBudget {
    text: usize,
    encoded: usize,
    tokens: Option<u64>,
    estimate: context::TokenEstimate,
}

impl ChildBudget {
    pub(crate) fn new(
        backend: BackendId,
        idle: bool,
        model_budget: Option<u64>,
        used: Option<u64>,
    ) -> Self {
        // A single CallbackEntered frame also carries all result previews.
        let mut text =
            context::text_limit(backend).min(e_runtime::local_ipc::MAX_FRAME_BYTES - 16384);
        let mut encoded = context::encoded_limit(backend)
            .unwrap_or(usize::MAX)
            .saturating_sub(2);
        if idle && backend == BackendId::Pi {
            // subagents.mjs checks both the decoded content and the HTTP response body.
            const CONTENT_BYTES: usize = 96 * 1024;
            const RESPONSE_BYTES: usize = 128 * 1024;
            text = text.min(CONTENT_BYTES);
            let id = "0".repeat(32);
            encoded = RESPONSE_BYTES - super::pi_body(&id, &id, "").to_string().len();
        } else if idle {
            text = text.min(crate::storage::MAX_TEXT_BYTES);
        }
        if model_budget.is_none() || used.is_none() {
            text = text.min(BATCH_BYTES);
        }
        Self {
            text,
            encoded,
            tokens: model_budget.map(|limit| limit.saturating_sub(used.unwrap_or_default())),
            estimate: context::TokenEstimate::default(),
        }
    }

    pub(super) fn take(&mut self, text: &str) -> bool {
        if text.len() > self.text {
            return false;
        }
        self.estimate.append(text);
        if self
            .tokens
            .is_some_and(|limit| self.estimate.tokens() > limit)
        {
            return false;
        }
        let encoded = serde_json::to_string(text)
            .expect("serializable callback")
            .len()
            - 2;
        if encoded > self.encoded {
            return false;
        }
        self.text -= text.len();
        self.encoded -= encoded;
        true
    }
}
