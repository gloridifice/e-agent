use super::*;
use e_runtime::{agent::ToolCapability, tool_data::ToolPreviewPrimary};
use serde_json::Value;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FollowUp {
    task: String,
    dispatch: String,
}

enum Evidence {
    Rejected(FollowUp),
    Accepted(FollowUp),
    Failed(&'static str),
}

type ToolTail = Vec<(ToolStatus, Option<ToolSnapshot>)>;

impl Failures {
    fn observe(&mut self, evidence: Evidence) {
        match evidence {
            Evidence::Rejected(key) => {
                self.rejected.insert(key);
            }
            Evidence::Accepted(key) => {
                self.rejected.remove(&key);
            }
            Evidence::Failed(reason) => self.other = Some((ActivityState::Failure, reason.into())),
        }
    }
}

impl Transcript {
    /// Restoring a settled run does not replay TurnEnd or change live activity.
    pub async fn restore_bot_failures(&mut self, tails: BTreeMap<u64, ToolTail>) {
        let Some((root, conversation)) = self.source.clone() else {
            return;
        };
        if self.inline.is_none() || tails.is_empty() {
            return;
        }
        let tr = self.presentation.translate;
        let reasons = tokio::task::spawn_blocking(move || {
            tails
                .into_iter()
                .filter_map(|(seq, tools)| {
                    let mut failures = Failures::default();
                    for (status, snapshot) in tools {
                        let state = match status {
                            ToolStatus::Failed => ActivityState::Failure,
                            ToolStatus::Completed if !failures.rejected.is_empty() => {
                                ActivityState::Success
                            }
                            _ => continue,
                        };
                        let evidence = snapshot
                            .filter(|s| s.conversation == conversation)
                            .and_then(|value| {
                                inspect(
                                    &Snapshot {
                                        root: root.clone(),
                                        value,
                                    },
                                    None,
                                    state,
                                    tr,
                                )
                            });
                        if let Some(evidence) = evidence {
                            failures.observe(evidence);
                        } else if status == ToolStatus::Failed {
                            failures.observe(Evidence::Failed(tr(
                                "工具执行失败，未收到确认。",
                                "Tool execution failed without confirmation.",
                            )));
                        }
                    }
                    failures.outcome(tr).map(|(_, text)| (seq, text))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        for (seq, text) in reasons {
            let key = self.scope.history(seq);
            if let Some(at) = self.rows.iter().position(|row| row.key == key) {
                self.rows.insert(
                    at + 1,
                    Row::new(
                        self.scope.local(),
                        Id::Fixed,
                        Item::Failure { text, code: None },
                    ),
                );
                self.dirty();
            }
        }
    }

    /// Local Desktop delivery, including replay. Only inspect a successful result
    /// when it can resolve a prior rejection. Returns the saved sequence of a
    /// live final Bot reply at successful turn end, independent of activity.
    pub async fn append_local(&mut self, record: TimelineRecord) -> Option<u64> {
        let evidence = if self.inline.is_some()
            && let TimelineFact::ToolSnapshot { fact, snapshot } = &record.fact
            && let TimelineFact::ToolResult {
                state, activity_id, ..
            } = fact.as_ref()
            && (*state == ActivityState::Failure
                || (*state == ActivityState::Success && !self.failures.rejected.is_empty()))
            && let Some(snapshot) = self.snapshot(snapshot.clone())
        {
            let id = activity_id.clone();
            let state = *state;
            let tr = self.presentation.translate;
            tokio::task::spawn_blocking(move || inspect(&snapshot, Some(&id), state, tr))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        // Keep the failed activity row, but track a correctable rejection independently
        // of the last unrelated failure (which the ordinary projector would replace).
        if let Some(evidence) = evidence {
            let mut failures = std::mem::take(&mut self.failures);
            failures.observe(evidence);
            let completed = self.append_projected(record);
            self.failures = failures;
            completed
        } else {
            self.append_projected(record)
        }
    }
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn inspect(
    snapshot: &Snapshot,
    activity: Option<&str>,
    state: ActivityState,
    tr: crate::conversation::Translate,
) -> Option<Evidence> {
    let value = &snapshot.value;
    let load = |result| {
        if activity.is_some() {
            value.load_live_field(&snapshot.root, &value.conversation, result)
        } else {
            value.load_field(&snapshot.root, &value.conversation, result)
        }
        .ok()
    };
    let (TimelineFact::ToolCall(call), Some(args)) = load(false)? else {
        return None;
    };
    let pi = matches!(&call.capability, ToolCapability::Custom {namespace,name} if namespace == "pi" && name == "e_bot");
    let mcp = matches!(call.preview.as_ref().map(|p| &p.primary), Some(ToolPreviewPrimary::Named { tool, server: Some(server) }) if tool == "e_bot" && server == "e-agent");
    if activity.is_some_and(|id| call.id != id) || !(pi || mcp) {
        return None;
    }
    let follow = args["operation"] == "follow_up";
    if !follow && state == ActivityState::Success {
        return None;
    }
    let (
        TimelineFact::ToolResult {
            activity_id,
            state: captured,
            output,
            ..
        },
        result,
    ) = load(true)?
    else {
        return None;
    };
    if activity_id != call.id || captured != state {
        return None;
    }
    let result = result.as_ref().unwrap_or(&Value::Null);
    let text = result["content"][0]["text"].as_str().unwrap_or(&output);
    let labels = args.get("work").is_some() || args.get("role").is_some();
    let key = || {
        let task = id(&args["task_id"])?;
        // Like assignment control, omission names the initial dispatch, not a wildcard.
        // The receipt identifies the new dispatch, not the source being continued.
        let dispatch = match args.get("dispatch_id") {
            None => task,
            Some(v) => id(v)?,
        };
        Some(FollowUp {
            task: task.into(),
            dispatch: dispatch.into(),
        })
    };
    if state == ActivityState::Success {
        let receipt: Value = serde_json::from_str(text).ok()?;
        if labels
            || !args["prompt"].is_string()
            || result["isError"] == true
            || receipt["queued"] != true
        {
            return None;
        }
        id(&receipt["task_id"])?;
        id(&receipt["dispatch_id"])?;
        id(&receipt["conversation"])?;
        return key().map(Evidence::Accepted);
    }
    let error = text.strip_prefix("Error: ").unwrap_or(text);
    if follow
        && labels
        && matches!(
            error,
            "Invalid bridge request"
                | "Invalid Workspace Bot arguments"
                | e_runtime::bot::FOLLOW_UP_LABEL_ERROR
        )
    {
        return key().map(Evidence::Rejected);
    }
    Some(Evidence::Failed(match error {
        "Assignment follow-up already queued" => tr(
            "已有后续任务排队，请等待执行。",
            "A follow-up is already queued. Wait for it to run.",
        ),
        "Wait for assignment work or decisions to settle" => tr(
            "任务仍在执行或等待确认，暂时无法继续。",
            "The assignment is busy or waiting for a decision.",
        ),
        "Stale or uncertain assignment"
        | "No matching admitted assignment"
        | "Assignment identity changed" => tr(
            "任务状态已变化或尚未确认，请先核对任务状态。",
            "The assignment changed or is unconfirmed. Check its status first.",
        ),
        "Bot control changed or the grant was revoked" | "Assignment controller changed" => tr(
            "控制权已变更，操作未获授权。",
            "Control changed. The operation was not authorized.",
        ),
        "A controller decision is pending" => tr(
            "请先处理待确认的请求。",
            "Resolve the pending decision first.",
        ),
        "A live local Bot controller is required" | "Waiting for the original local controller" => {
            tr(
                "本地控制端未连接，无法执行 Bot 操作。",
                "The local controller is disconnected. The Bot operation could not run.",
            )
        }
        "Application tools require an active parent run"
        | "Bot turn retired"
        | "The original Bot operation is no longer active" => tr(
            "当前 Bot 回合未激活，无法执行操作。",
            "The Bot turn is not active. The operation could not run.",
        ),
        _ if follow => tr(
            "后续任务未确认受理，请先核对任务状态。",
            "Follow-up acceptance was not confirmed. Check the assignment status first.",
        ),
        _ if args["operation"] == "status" => tr(
            "无法查询任务状态。",
            "Could not retrieve assignment status.",
        ),
        _ => tr(
            "Bot 操作失败，未收到确认。",
            "The Bot operation failed without confirmation.",
        ),
    }))
}
