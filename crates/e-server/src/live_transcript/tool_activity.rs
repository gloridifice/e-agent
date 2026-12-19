use crate::storage::{RecordContent, RunId};
use e_runtime::{
    agent::{ActivityState, TimelineFact},
    shared_session::{ToolFacts, ToolKind, ToolStatus},
    tool_observation::ToolMetadata,
};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(super) struct Activities {
    run: Option<RunId>,
    calls: HashMap<Key, Call>,
    settled: VecDeque<Key>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Tool(String),
    Nested(String),
}
struct Call {
    metadata: Option<ToolMetadata>,
    label: String,
    blob: Option<String>,
    raw_blob: Option<String>,
    #[cfg(feature = "lan")]
    image: Option<String>,
    started: std::time::Instant,
}

#[cfg(feature = "lan")]
pub(crate) fn image_path(call: &e_runtime::agent::ToolActivity) -> Option<&str> {
    use e_runtime::{
        agent::{ToolCapability, ToolReference},
        tool_observation::{sensitive, PROTECTED_DETAIL},
    };
    let Some(ToolReference::Path { path }) = &call.reference else {
        return None;
    };
    (matches!(call.capability, ToolCapability::Read | ToolCapability::View)
        && ![&call.label, &call.summary, path]
            .iter()
            .any(|s| sensitive(s) || s.contains(PROTECTED_DETAIL))
        && image::ImageFormat::from_path(path).is_ok())
    .then_some(path)
}

impl Activities {
    #[cfg(feature = "lan")]
    pub(super) fn pending_image(&self, id: &str, run: &RunId) -> Option<(String, String)> {
        if self.run.as_ref() != Some(run) || id.len() > 256 {
            return None;
        }
        let call = self.calls.get(&Key::Tool(id.to_owned()))?;
        Some((call.blob.clone()?, call.image.clone()?))
    }

    pub(super) fn link(&self, fact: &mut TimelineFact, run: Option<&RunId>) {
        if self.run.as_ref() != run {
            return;
        }
        let TimelineFact::ToolSnapshot { fact, snapshot } = fact else {
            return;
        };
        let (key, metrics) = match fact.as_mut() {
            TimelineFact::ToolResult {
                activity_id,
                execution_metrics,
                ..
            } => (Key::Tool(activity_id.clone()), execution_metrics.as_mut()),
            TimelineFact::SubagentFinished { id, .. } => (Key::Nested(id.clone()), None),
            _ => return,
        };
        if let Some(call) = self.calls.get(&key) {
            if snapshot.call.is_none() {
                snapshot.call.clone_from(&call.blob);
            }
            snapshot.raw_call.clone_from(&call.raw_blob);
            if let Some(metrics) = metrics {
                metrics
                    .duration_ms
                    .get_or_insert_with(|| call.started.elapsed().as_millis() as u64);
            }
        }
    }

    pub(super) fn observe(
        &mut self,
        run: Option<&RunId>,
        fact: &TimelineFact,
    ) -> Option<RecordContent> {
        if self.run.as_ref() != run {
            *self = Self {
                run: run.cloned(),
                ..Default::default()
            };
        }
        run?;
        let (fact, snapshot) = match fact {
            TimelineFact::ToolSnapshot { fact, snapshot } => (fact.as_ref(), Some(snapshot)),
            fact => (fact, None),
        };
        let (key, state, update) = match fact {
            TimelineFact::ToolCall(call) | TimelineFact::SubagentStarted { activity: call, .. } => {
                if call.id.is_empty() || call.id.len() > 256 {
                    return None;
                }
                let key = if matches!(fact, TimelineFact::ToolCall(_)) {
                    Key::Tool(call.id.clone())
                } else {
                    Key::Nested(call.id.clone())
                };
                if self.calls.len() >= 256 && !self.calls.contains_key(&key)
                    || self.settled.contains(&key)
                {
                    return None;
                }
                let prior = self.calls.remove(&key);
                let raw_blob = snapshot
                    .and_then(|s| s.raw_call.clone())
                    .or_else(|| prior.as_ref()?.raw_blob.clone());
                self.calls.insert(
                    key,
                    Call {
                        metadata: call.metadata.clone(),
                        label: call.label.clone(),
                        blob: snapshot.and_then(|s| s.call.clone()),
                        raw_blob,
                        #[cfg(feature = "lan")]
                        image: image_path(call).map(str::to_owned),
                        started: prior.map_or_else(std::time::Instant::now, |c| c.started),
                    },
                );
                return None;
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => (Key::Tool(activity_id.clone()), *state, None),
            TimelineFact::SubagentFinished {
                id, failed, update, ..
            } => (
                Key::Nested(id.clone()),
                if *failed {
                    ActivityState::Failure
                } else {
                    ActivityState::Success
                },
                update.as_deref(),
            ),
            _ => return None,
        };
        let (status, outcome) = outcome(state)?;
        if self.settled.contains(&key) {
            return None;
        }
        let call = self.calls.remove(&key);
        let (Key::Tool(id) | Key::Nested(id)) = &key;
        if !id.is_empty() && id.len() <= 256 {
            if self.settled.len() == 256 {
                self.settled.pop_front();
            }
            self.settled.push_back(key);
        }
        let mut metadata = call.as_ref().and_then(|c| c.metadata.clone());
        if let Some(next) = update.and_then(|u| u.metadata.as_ref()) {
            if metadata
                .as_ref()
                .is_none_or(|old| old.operand.is_none() && next.operand.is_some())
            {
                metadata = Some(next.clone());
            }
        }
        let operation = metadata.as_ref().map(|m| m.operation);
        let kind = operation.map_or(ToolKind::Native, |op| op.kind());
        let facts = ToolFacts {
            operation,
            kind,
            status,
            shell: metadata.as_ref().and_then(|m| m.shell.clone()),
            operand: metadata.as_ref().and_then(|m| {
                e_runtime::tool_data::literal_tool_text(m.operand.as_deref()?, 512, false)
            }),
        };
        let tool = match kind {
            ToolKind::Command => "Command",
            ToolKind::Search => "Search",
            ToolKind::File => "File",
            ToolKind::Tool => "Tool",
            ToolKind::Native => "native tool",
        };
        let summary = facts.operand.as_ref().map_or_else(
            || outcome.to_owned(),
            |operand| format!("{operand} · {outcome}"),
        );
        let preview = snapshot.map(|s| {
            let mut label = call.map_or_else(|| tool.into(), |c| c.label);
            if let Some(arg) = metadata
                .as_ref()
                .and_then(|m| m.operand.as_ref())
                .filter(|arg| **arg != label)
            {
                label.push(' ');
                label.push_str(arg);
            }
            (label, Box::new(s.clone()))
        });
        Some(RecordContent::ToolSummary {
            facts,
            tool: tool.into(),
            summary,
            preview,
        })
    }
}

pub(super) fn outcome(state: ActivityState) -> Option<(ToolStatus, &'static str)> {
    Some(match state {
        ActivityState::Success => (ToolStatus::Completed, "Completed"),
        ActivityState::Failure => (ToolStatus::Failed, "Failed"),
        ActivityState::Cancelled => (ToolStatus::Cancelled, "Cancelled"),
        _ => return None,
    })
}
