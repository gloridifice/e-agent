use std::collections::HashMap;

use e_runtime::{
    agent::{ActivityState, TimelineFact, ToolActivity, ToolReference},
    tool_data::{literal_tool_text, ToolPreviewPrimary},
};

use crate::storage::{RecordContent, RunId};

#[derive(Default)]
pub(super) struct Activities {
    run: Option<RunId>,
    calls: HashMap<String, Call>,
}

struct Call {
    operand: Option<(&'static str, String)>,
    label: String,
    blob: Option<String>,
    started: std::time::Instant,
}

impl Activities {
    pub(super) fn link(&self, fact: &mut TimelineFact, run: Option<&RunId>) {
        let TimelineFact::ToolSnapshot { fact, snapshot } = fact else {
            return;
        };
        let TimelineFact::ToolResult {
            activity_id,
            execution_metrics,
            ..
        } = fact.as_mut()
        else {
            return;
        };
        if let Some(call) = self
            .calls
            .get(activity_id)
            .filter(|_| self.run.as_ref() == run)
        {
            snapshot.call.clone_from(&call.blob);
            if let Some(metrics) = execution_metrics {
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
            self.calls.clear();
            self.run = run.cloned();
        }
        run?;
        let (fact, snapshot) = match fact {
            TimelineFact::ToolSnapshot { fact, snapshot } => (fact.as_ref(), Some(snapshot)),
            fact => (fact, None),
        };
        match fact {
            TimelineFact::ToolCall(call) if call.id.len() <= 256 => {
                if self.calls.len() < 256 || self.calls.contains_key(&call.id) {
                    let operand = display_operand(call);
                    let mut label = call.label.clone();
                    if let Some((_, arg)) = operand.as_ref().filter(|(_, arg)| !label.contains(arg))
                    {
                        label.push(' ');
                        label.push_str(arg);
                    }
                    let started = self
                        .calls
                        .get(&call.id)
                        .map_or_else(std::time::Instant::now, |c| c.started);
                    self.calls.insert(
                        call.id.clone(),
                        Call {
                            operand,
                            label,
                            started,
                            blob: snapshot.and_then(|s| s.call.clone()),
                        },
                    );
                }
                None
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                let outcome = match state {
                    ActivityState::Success => "Completed",
                    ActivityState::Failure => "Failed",
                    ActivityState::Cancelled => "Cancelled",
                    _ => return None,
                };
                let call = self.calls.remove(activity_id);
                let (tool, summary) = match call.as_ref().and_then(|c| c.operand.as_ref()) {
                    Some((tool, operand)) => (*tool, format!("{operand} · {outcome}")),
                    None => ("native tool", outcome.into()),
                };
                Some(RecordContent::ToolSummary {
                    tool: tool.into(),
                    summary,
                    preview: snapshot.map(|s| {
                        (
                            call.map_or_else(|| tool.into(), |c| c.label),
                            Box::new(s.clone()),
                        )
                    }),
                })
            }
            _ => None,
        }
    }
}

fn display_operand(call: &ToolActivity) -> Option<(&'static str, String)> {
    let candidate = match call.preview.as_ref().map(|p| &p.primary) {
        Some(
            primary @ (ToolPreviewPrimary::Command { .. }
            | ToolPreviewPrimary::Locations { .. }
            | ToolPreviewPrimary::Location { .. }
            | ToolPreviewPrimary::Search { .. }
            | ToolPreviewPrimary::Named { .. }),
        ) => {
            let label = match primary {
                ToolPreviewPrimary::Command { .. } => "Command",
                ToolPreviewPrimary::Search { .. } => "Search",
                ToolPreviewPrimary::Named { .. } => "Tool",
                _ => "File",
            };
            (label, primary.activity_operand()?)
        }
        _ => match call.reference.as_ref()? {
            ToolReference::Command { command } => ("Command", command.lines().next()?.to_owned()),
            ToolReference::Path { path }
            | ToolReference::Lines { path, .. }
            | ToolReference::Diff {
                path: Some(path), ..
            } => ("File", path.clone()),
            ToolReference::SearchResult { query, .. } => ("Search", query.clone()),
            _ => return None,
        },
    };
    let lower = candidate.1.to_ascii_lowercase();
    if [
        "authorization",
        "bearer ",
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private key",
        "sk-",
        "ghp_",
        "xoxb-",
        "://",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return None;
    }
    Some((candidate.0, literal_tool_text(&candidate.1, 512, false)?))
}
