use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use e_runtime::{
    agent::{ActivityState, TimelineFact, TimelineRecord, ToolActivity, ToolReference},
    shared_session::{
        ChildTaskStatus, HistoryEntry, HistoryFact, Submission, SubmissionPhase, SubmissionProgress,
    },
    tool_data::{MutationHunk, ToolPreviewPrimary, ToolPreviewSecondary},
    tool_snapshot::ToolSnapshot,
};

use super::Decisions;
use crate::port::{Item, Snapshot, TranscriptOrigin};

const MAX_ITEMS: usize = 4096;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(PartialEq)]
enum Id {
    Stream(Option<u64>, Option<u64>, bool),
    Activity(String),
    Submission(u64),
    Retry(String),
    Fixed,
}

#[derive(Default)]
pub(super) struct Transcript {
    pub before: Option<u64>,
    pub origin: TranscriptOrigin,
    pub deadline: Option<Instant>,
    pub queue: Vec<Submission>,
    rows: VecDeque<(Id, Item)>,
    clipped: bool,
    turn: bool,
    compacting: Option<String>,
    tasks: BTreeMap<String, ChildTaskStatus>,
    extensions: BTreeMap<String, String>,
    /// Trusted state root and this transcript's own conversation id.
    source: Option<(Arc<Path>, String)>,
}

/// Renders a loaded snapshot's original call/result facts as preview text.
pub fn snapshot_detail(facts: Vec<TimelineFact>) -> String {
    let mut transcript = Transcript::default();
    for fact in facts {
        transcript.fact(fact);
    }
    transcript
        .rows
        .into_iter()
        .rev()
        .find_map(|(_, item)| match item {
            Item::Tool { detail, .. } => Some(detail),
            _ => None,
        })
        .unwrap_or_default()
}

impl Transcript {
    pub fn source(&mut self, root: Arc<Path>, conversation: String) {
        self.source = Some((root, conversation));
    }

    fn snapshot(&self, value: ToolSnapshot) -> Option<Arc<Snapshot>> {
        let (root, conversation) = self.source.as_ref()?;
        (value.conversation == *conversation).then(|| {
            Arc::new(Snapshot {
                root: root.clone(),
                value,
            })
        })
    }

    pub fn dirty(&mut self) {
        self.deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(32));
    }

    pub fn history(&mut self, entries: Vec<HistoryEntry>, before: Option<u64>) -> Result<()> {
        ensure!(
            entries
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence)
                && self
                    .before
                    .is_none_or(|last| before.is_none_or(|next| next < last)
                        && entries.iter().all(|entry| entry.sequence < last)),
            "历史记录顺序错误"
        );
        self.origin = TranscriptOrigin::History;
        self.before = before;
        for entry in entries.into_iter().rev() {
            let item = match entry.fact {
                HistoryFact::User(text) => Item::User(text),
                HistoryFact::Assistant(text) => Item::Answer(text),
                HistoryFact::Tool { tool, summary } => Item::Tool {
                    label: tool,
                    detail: summary,
                    snapshot: None,
                },
                HistoryFact::ToolSnapshot {
                    tool,
                    summary,
                    snapshot,
                } => Item::Tool {
                    label: tool,
                    detail: summary,
                    snapshot: self.snapshot(snapshot),
                },
                HistoryFact::Notice(text) => Item::Notice(text),
            };
            self.rows.push_front((Id::Fixed, item));
        }
        self.dirty();
        Ok(())
    }

    pub fn items(&mut self, decisions: &Decisions) -> Vec<Item> {
        zone!("Live.Materialize");
        self.deadline = None;
        let mut bytes = 0;
        let keep = self
            .rows
            .iter()
            .rev()
            .take(MAX_ITEMS)
            .take_while(|(_, item)| {
                bytes += match item {
                    Item::Tool { label, detail, .. } => label.len() + detail.len(),
                    Item::User(t) | Item::Answer(t) | Item::Thinking(t) | Item::Notice(t) => {
                        t.len()
                    }
                };
                bytes <= MAX_BYTES
            })
            .count();
        if keep < self.rows.len() {
            self.rows.drain(..self.rows.len() - keep);
            self.clipped = true;
            self.before = None;
        }
        let mut items = Vec::with_capacity(self.rows.len() + 1);
        if self.clipped {
            items.push(Item::Notice(
                "已达到显示上限，更早内容请用 e history 查看".into(),
            ));
        }
        items.extend(self.rows.iter().map(|(_, item)| item.clone()));
        for entry in &self.queue {
            if entry.display.is_none() {
                items.push(Item::Notice(format!(
                    "排队中 · {}\n{}",
                    entry.route.backend.name(),
                    entry.text
                )));
            } else if let Some(display) = &entry.display
                && display.failure.is_none()
            {
                let progress = match display.progress {
                    SubmissionProgress::Starting => "正在启动",
                    SubmissionProgress::Switching => "正在切换",
                    SubmissionProgress::Sending => "正在发送",
                };
                items.push(Item::Notice(format!(
                    "{progress} · {}",
                    entry.route.backend.name()
                )));
            }
        }
        for task in self.tasks.values() {
            let phase = if task.retrying {
                "重试中"
            } else {
                "运行中"
            };
            items.push(Item::Notice(format!("子任务 · {phase} · {}", task.label)));
        }
        items.extend(self.extensions.values().cloned().map(Item::Notice));
        decisions.questions(&mut items);
        items
    }

    pub fn busy(&self) -> bool {
        self.turn || self.compacting.is_some() || !self.queue.is_empty() || !self.tasks.is_empty()
    }

    pub fn blocked(&self) -> bool {
        self.extensions.contains_key("antigravity-settlement")
            || self.extensions.contains_key("dsh-shared-delivery")
            || self.queue.iter().any(|entry| {
                matches!(
                    entry.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
            })
    }

    pub fn idle(&mut self) {
        self.turn = false;
        for (key, _) in &mut self.rows {
            if matches!(key, Id::Stream(..)) {
                *key = Id::Fixed;
            }
        }
    }

    pub fn retire(&mut self) {
        self.idle();
        self.extensions.clear();
        self.compacting = None;
        for (key, _) in &mut self.rows {
            if matches!(key, Id::Activity(_) | Id::Retry(_)) {
                *key = Id::Fixed;
            }
        }
        self.dirty();
    }

    pub fn extension(&mut self, key: String, text: Option<String>) {
        if let Some(text) = text {
            self.extensions.insert(key, text);
        } else {
            self.extensions.remove(&key);
        }
        self.dirty();
    }

    pub fn child(&mut self, task: ChildTaskStatus) {
        self.tasks.insert(task.task.clone(), task);
        self.dirty();
    }

    pub fn settle(
        &mut self,
        task: String,
        label: String,
        succeeded: bool,
        first_line: Option<String>,
    ) {
        self.tasks.remove(&task);
        let status = if succeeded { "完成" } else { "失败" };
        self.notice(format!(
            "子任务{status} · {label}\n{}",
            first_line.unwrap_or_default()
        ));
    }

    pub fn notice(&mut self, text: String) {
        self.rows.push_back((Id::Fixed, Item::Notice(text)));
        self.dirty();
    }

    pub fn submissions(&mut self, entries: Vec<Submission>) {
        for entry in &entries {
            let Some(display) = &entry.display else {
                continue;
            };
            let old = self
                .queue
                .iter()
                .find(|old| old.id == entry.id)
                .and_then(|old| old.display.as_ref());
            if old.is_none() {
                self.rows
                    .push_back((Id::Submission(entry.id), Item::User(entry.text.clone())));
            }
            if let Some(notice) = &display.notice
                && old.and_then(|d| d.notice.as_ref()) != Some(notice)
            {
                self.rows
                    .push_back((Id::Fixed, Item::Notice(notice.text.clone())));
            }
            if let Some(error) = &display.failure
                && old.and_then(|d| d.failure.as_ref()) != Some(error)
            {
                self.rows
                    .push_back((Id::Fixed, Item::Notice(format!("发送失败：{error}"))));
            }
        }
        for old in &self.queue {
            if old.display.as_ref().is_some_and(|display| {
                display.failure.is_none() && display.progress != SubmissionProgress::Sending
            }) && !entries.iter().any(|entry| entry.id == old.id)
            {
                self.rows
                    .push_back((Id::Fixed, Item::Notice("已取消排队的消息".into())));
            }
        }
        self.queue = entries;
        self.dirty();
    }

    pub fn echo(&mut self, submission: u64, record: TimelineRecord) {
        if !self
            .rows
            .iter()
            .any(|(id, _)| id == &Id::Submission(submission))
        {
            self.append(record);
        }
    }

    fn put(&mut self, id: Id, mut item: Item, done: bool) {
        if let Some((key, old)) = self.rows.iter_mut().rev().find(|(key, _)| *key == id) {
            if let (Item::Tool { snapshot: kept, .. }, Item::Tool { snapshot: new, .. }) =
                (&mut *old, &mut item)
                && new.is_none()
            {
                *new = kept.take();
            }
            *old = item;
            if done {
                *key = Id::Fixed;
            }
        } else {
            self.rows
                .push_back((if done { Id::Fixed } else { id }, item));
        }
    }

    fn assistant(
        &mut self,
        turn: Option<u64>,
        step: Option<u64>,
        thinking: bool,
        text: String,
        done: bool,
    ) {
        if text.is_empty() {
            return;
        }
        let id = Id::Stream(turn, step, thinking);
        if !done
            && let Some((_, Item::Answer(body) | Item::Thinking(body))) =
                self.rows.iter_mut().rev().find(|(key, _)| *key == id)
        {
            body.push_str(&text);
            return;
        }
        self.put(
            id,
            if thinking {
                Item::Thinking(text)
            } else {
                Item::Answer(text)
            },
            done,
        );
    }

    fn call(&mut self, tool: ToolActivity) {
        let mut label = tool.label;
        if let Some(operand) = tool
            .preview
            .as_ref()
            .and_then(|p| p.primary.activity_operand())
            .or_else(|| tool.reference.as_ref().and_then(operand))
            .or_else(|| {
                let mut paths = tool
                    .items
                    .iter()
                    .filter_map(|item| operand(&item.reference));
                let first = paths.next()?;
                Some(match paths.count() {
                    0 => first,
                    more => format!("{first} +{more}"),
                })
            })
            && !label.contains(&operand)
        {
            label.push_str(&format!(" {operand}"));
        }
        let mut detail = tool
            .reference
            .as_ref()
            .map(reference)
            .or_else(|| {
                tool.preview.as_ref().map(|preview| match &preview.primary {
                    ToolPreviewPrimary::Command { command, .. } => command.clone(),
                    ToolPreviewPrimary::Json { source, .. } => source.clone(),
                    primary => primary.activity_operand().unwrap_or_default(),
                })
            })
            .unwrap_or_default();
        for item in &tool.items {
            detail.push_str(&format!("\n{}\n{}", item.label, reference(&item.reference)));
        }
        if let Some(ToolPreviewSecondary::Terminal { output, truncated }) =
            tool.preview.and_then(|preview| preview.secondary)
            && !detail.ends_with(&output)
        {
            detail.push('\n');
            detail.push_str(&output);
            if truncated {
                detail.push_str("\n[输出已截断]");
            }
        }
        if detail.trim().is_empty() {
            detail = tool.summary;
        }
        self.put(
            Id::Activity(tool.id),
            Item::Tool {
                label,
                detail,
                snapshot: None,
            },
            false,
        );
    }

    fn finish(&mut self, id: String, state: ActivityState, output: String, truncated: bool) {
        let key = Id::Activity(id);
        let mut missing = Item::Tool {
            label: "工具".into(),
            detail: String::new(),
            snapshot: None,
        };
        let row = self.rows.iter_mut().rev().find(|(k, _)| k == &key);
        let absent = row.is_none();
        let item = match row {
            Some((key, item)) => {
                if !matches!(state, ActivityState::Running | ActivityState::Waiting) {
                    *key = Id::Fixed;
                }
                item
            }
            None => &mut missing,
        };
        if let Item::Tool { label, detail, .. } = item {
            match state {
                ActivityState::Failure => label.push_str(" · 失败"),
                ActivityState::Cancelled => label.push_str(" · 已取消"),
                _ => {}
            }
            if !output.is_empty() && !detail.ends_with(&output) {
                if ["diff --git ", "@@ ", "--- "]
                    .iter()
                    .any(|prefix| output.starts_with(prefix))
                {
                    *detail = output;
                } else {
                    if !detail.is_empty() {
                        detail.push('\n');
                    }
                    detail.push_str(&output);
                }
            }
            if truncated {
                detail.push_str("\n[输出已截断]");
            }
        }
        if absent {
            self.rows.push_back((Id::Fixed, missing));
        }
    }

    pub fn append(&mut self, record: TimelineRecord) {
        self.dirty();
        self.fact(record.fact);
    }

    fn fact(&mut self, fact: TimelineFact) {
        use TimelineFact::*;
        match fact {
            ToolSnapshot { fact, snapshot } => {
                let id = match &*fact {
                    ToolCall(tool) => Some(tool.id.clone()),
                    ToolResult { activity_id, .. } => Some(activity_id.clone()),
                    _ => None,
                };
                let key = id.map(Id::Activity);
                let existing = key
                    .as_ref()
                    .and_then(|key| self.rows.iter().rposition(|(k, _)| k == key));
                let before = self.rows.len();
                self.fact(*fact);
                let Some(snapshot) = self.snapshot(snapshot) else {
                    return;
                };
                let index = existing.or((self.rows.len() > before).then(|| self.rows.len() - 1));
                if let Some((_, Item::Tool { snapshot: slot, .. })) =
                    index.and_then(|index| self.rows.get_mut(index))
                {
                    *slot = Some(snapshot);
                }
            }
            UserMessage { text, .. } => self.rows.push_back((Id::Fixed, Item::User(text))),
            AssistantChunk {
                text,
                reasoning,
                turn,
                step,
                ..
            } => {
                self.assistant(turn, step, true, reasoning, false);
                self.assistant(turn, step, false, text, false);
            }
            AssistantMessage {
                text,
                reasoning,
                turn,
                step,
                ..
            } => {
                self.assistant(turn, step, true, reasoning, true);
                self.assistant(turn, step, false, text, true);
            }
            TurnStart => self.turn = true,
            TurnEnd {
                reason,
                error_message,
                error_code,
            } => {
                self.idle();
                if let Some(error) = error_message.or(error_code) {
                    self.notice(error);
                } else if reason.as_deref() == Some("cancelled") {
                    self.notice("已中断".into());
                }
            }
            ToolPreparation {
                id,
                name,
                received_chars,
                ..
            } => self.put(
                Id::Activity(id),
                Item::Tool {
                    snapshot: None,
                    label: name,
                    detail: format!("正在准备 · {received_chars} 字符"),
                },
                false,
            ),
            ToolCall(tool) | SubagentStarted { activity: tool, .. } => self.call(tool),
            ToolResult {
                activity_id,
                mut output,
                state,
                output_truncated,
                mutation_diff,
                mutation_hunks,
                ..
            } => {
                if let Some(diff) = mutation_diff {
                    output = diff.source;
                } else if !mutation_hunks.is_empty() {
                    output = hunks(&mutation_hunks);
                }
                self.finish(activity_id, state, output, output_truncated);
            }
            SubagentFinished {
                id,
                failed,
                output,
                output_truncated,
                update,
            } => {
                if let Some(tool) = update {
                    self.call(*tool);
                }
                self.finish(
                    id,
                    if failed {
                        ActivityState::Failure
                    } else {
                        ActivityState::Success
                    },
                    output,
                    output_truncated,
                );
            }
            CommandStarted { id, name, args } => self.put(
                Id::Activity(id),
                Item::Tool {
                    snapshot: None,
                    label: name,
                    detail: args.unwrap_or_default(),
                },
                false,
            ),
            CommandFinished { id, success, text } => self.finish(
                id,
                if success {
                    ActivityState::Success
                } else {
                    ActivityState::Failure
                },
                text.unwrap_or_default(),
                false,
            ),
            RetryScheduled {
                id, retry, reason, ..
            }
            | RetryStarted {
                id, retry, reason, ..
            }
            | RetryProgress {
                id, retry, reason, ..
            } => self.put(
                Id::Retry(id),
                Item::Notice(format!("重试 {retry} · {}", reason.unwrap_or_default())),
                false,
            ),
            RetryPaused { id, reason } => self.put(
                Id::Retry(id),
                Item::Notice(format!("重试暂停 · {}", reason.unwrap_or_default())),
                false,
            ),
            RetryFinished {
                id,
                outcome,
                reason,
                ..
            } => self.put(
                Id::Retry(id),
                Item::Notice(format!(
                    "重试结束 · {outcome:?} {}",
                    reason.unwrap_or_default()
                )),
                true,
            ),
            CompactionStarted { id, .. } | AutoCompactionStarted { id } => {
                self.compacting = Some(id);
                self.notice("正在压缩上下文".into());
            }
            CompactionSummary { summary, .. }
            | GoalChanged { summary }
            | Custom {
                summary: Some(summary),
                ..
            } => self.notice(summary),
            CompactionFinished { id, error, .. } | AutoCompactionFinished { id, error } => {
                if self.compacting.as_ref() == Some(&id) {
                    self.compacting = None;
                }
                self.notice(error.unwrap_or_else(|| "上下文压缩完成".into()));
            }
            WorkflowStarted { name, .. } => self.notice(format!("工作流 · {name}")),
            WorkflowMemberStarted { label, .. } => self.notice(label),
            WorkflowMemberFinished { outcome, .. } | WorkflowFinished { outcome, .. } => {
                self.notice(format!("工作流 · {outcome:?}"))
            }
            TodoWrite { todos } => self.notice(
                todos
                    .into_iter()
                    .map(|(task, status)| format!("{status} · {task}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            ModeChanged { mode }
            | PresetSelected { preset: mode }
            | SessionState { state: mode } => self.notice(mode),
            _ => {}
        }
    }
}

fn operand(value: &ToolReference) -> Option<String> {
    match value {
        ToolReference::Path { path } | ToolReference::Lines { path, .. } => Some(path.clone()),
        ToolReference::Diff { path, .. } => path.clone(),
        ToolReference::Hunks(hunks) => hunks.iter().find_map(|hunk| hunk.path.clone()),
        ToolReference::Command { command } => command.lines().next().map(str::to_owned),
        _ => None,
    }
}

fn reference(value: &ToolReference) -> String {
    match value {
        ToolReference::Path { path } => path.clone(),
        ToolReference::Link { url, .. } => url.clone(),
        ToolReference::Text { text }
        | ToolReference::PlainText { text }
        | ToolReference::Diff { diff: text, .. }
        | ToolReference::Command { command: text }
        | ToolReference::Markdown { source: text }
        | ToolReference::Custom { value: text, .. } => text.clone(),
        ToolReference::Lines { lines, .. } => lines.join("\n"),
        ToolReference::SearchResult { query, matches } => {
            format!("{query}\n{}", matches.join("\n"))
        }
        ToolReference::Hunks(values) => hunks(values),
    }
}

fn hunks(values: &[MutationHunk]) -> String {
    let mut result = String::new();
    for value in values {
        if let Some(path) = &value.path {
            result.push_str(&format!("--- {path}\n+++ {path}\n"));
        }
        for (sign, text) in [('-', &value.old), ('+', &value.new)] {
            for line in text.iter().flat_map(|text| text.lines()) {
                result.push(sign);
                result.push_str(line);
                result.push('\n');
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use e_runtime::agent::ToolCapability;

    use super::*;

    fn snapshot(conversation: &str) -> ToolSnapshot {
        ToolSnapshot {
            conversation: conversation.into(),
            call: Some("ab".into()),
            result: None,
        }
    }

    #[test]
    fn snapshots_attach_only_for_own_conversation_and_name_hunk_paths() {
        let mut transcript = Transcript::default();
        transcript.source(Path::new("state").into(), "own".into());
        let edit = |conversation: &str| TimelineFact::ToolSnapshot {
            fact: Box::new(TimelineFact::ToolCall(ToolActivity {
                id: conversation.into(),
                capability: ToolCapability::Edit,
                label: "编辑".into(),
                summary: String::new(),
                state: ActivityState::Running,
                reference: Some(ToolReference::Hunks(vec![MutationHunk {
                    path: Some("src/a.rs".into()),
                    old: None,
                    new: None,
                    anchor_line: None,
                }])),
                items: vec![],
                preview: None,
            })),
            snapshot: snapshot(conversation),
        };
        transcript.fact(edit("own"));
        transcript.fact(edit("other"));
        transcript
            .history(
                vec![HistoryEntry {
                    sequence: 1,
                    fact: HistoryFact::ToolSnapshot {
                        tool: "读取 b.rs".into(),
                        summary: "b.rs".into(),
                        snapshot: snapshot("own"),
                    },
                }],
                None,
            )
            .unwrap();
        let rows: Vec<_> = transcript
            .rows
            .iter()
            .map(|(_, item)| match item {
                Item::Tool {
                    label, snapshot, ..
                } => (label.as_str(), snapshot.is_some()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("读取 b.rs", true),
                ("编辑 src/a.rs", true),
                ("编辑 src/a.rs", false)
            ]
        );
    }
}
