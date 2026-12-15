use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{
        ActivityState, TimelineFact, TimelineRecord, ToolActivity, ToolReference,
        timeline::{LifecycleOutcome, ToolExecutionMetrics},
    },
    shared_session::{
        HistoryEntry, HistoryFact, Submission, SubmissionPhase, SubmissionProgress, ToolFacts,
        ToolStatus,
    },
    tool_snapshot::ToolSnapshot,
};

use super::Decisions;
use crate::i18n::tr;
use crate::port::{
    Answer, Item, Queued, Section, Snapshot, ToolDetail, ToolTiming, TranscriptOrigin,
};

mod tool;

const MAX_ITEMS: usize = 4096;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(PartialEq)]
enum Id {
    Stream(Option<u64>, Option<u64>, bool),
    Incomplete,
    Activity(String),
    Submission(u64),
    Retry(String),
    Fixed,
}

#[derive(Default)]
pub(super) struct Transcript {
    pub has_older: bool,
    pub origin: TranscriptOrigin,
    pub deadline: Option<Instant>,
    published_bytes: usize,
    pending_append: Option<(usize, usize)>,
    pub queue: Vec<Submission>,
    rows: VecDeque<(Id, Item)>,
    clipped: bool,
    turn: bool,
    pending_answer: bool,
    awaiting_model: bool,
    pub restoring: bool,
    compacting: Option<String>,
    extensions: BTreeMap<String, String>,
    /// Trusted state root and this transcript's own conversation id.
    source: Option<(Arc<Path>, String)>,
}

pub fn snapshot_detail(facts: Vec<TimelineFact>) -> ToolDetail {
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

fn history_tool(
    label: String,
    raw: String,
    facts: ToolFacts,
    snapshot: Option<Arc<Snapshot>>,
) -> Item {
    Item::Tool {
        label,
        detail: ToolDetail {
            succeeded: facts.status == ToolStatus::Completed,
            facts,
            raw,
            ..Default::default()
        },
        timing: ToolTiming::Unknown,
        snapshot,
    }
}

fn tool_status(state: ActivityState) -> ToolStatus {
    match state {
        ActivityState::Success => ToolStatus::Completed,
        ActivityState::Failure => ToolStatus::Failed,
        ActivityState::Cancelled => ToolStatus::Cancelled,
        ActivityState::Running | ActivityState::Waiting => ToolStatus::Started,
    }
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
        self.pending_append = None;
        self.deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(32));
    }

    pub fn history(&mut self, entries: Vec<HistoryEntry>, has_older: bool) {
        self.origin = TranscriptOrigin::History;
        self.has_older = has_older && !self.clipped;
        for entry in entries.into_iter().rev() {
            let mut item = match entry.fact {
                HistoryFact::User(text) => Item::submitted(text),
                HistoryFact::Assistant(text) => Item::Answer(text.into()),
                HistoryFact::Tool {
                    tool,
                    summary,
                    facts,
                } => history_tool(tool, summary, facts, None),
                HistoryFact::ToolSnapshot {
                    tool,
                    summary,
                    facts,
                    snapshot,
                } => history_tool(tool, summary, facts, self.snapshot(snapshot)),
                HistoryFact::Notice(text) => Item::Notice(text),
            };
            item.mark_restored();
            self.rows.push_front((Id::Fixed, item));
        }
        self.dirty();
    }

    pub fn finish_restore(&mut self) {
        self.restoring = false;
        for (_, item) in &mut self.rows {
            item.mark_restored();
        }
    }

    pub fn items(&mut self, decisions: &Decisions) -> Vec<Item> {
        zone!("Live.Materialize");
        self.deadline = None;
        self.pending_append = None;
        let mut bytes = 0;
        let keep = self
            .rows
            .iter()
            .rev()
            .take(MAX_ITEMS)
            .take_while(|(_, item)| {
                bytes += match item {
                    Item::Tool { label, detail, .. } => label.len() + detail.raw.len(),
                    Item::ChildResult { label, summary, .. } => label.len() + summary.len(),
                    Item::Skill {
                        name,
                        message,
                        original,
                    } => name.len() + message.len() + original.len(),
                    Item::User(t)
                    | Item::Answer(Answer { text: t, .. })
                    | Item::Thinking(t)
                    | Item::Notice(t)
                    | Item::TurnOutcome(t) => t.len(),
                };
                bytes <= MAX_BYTES
            })
            .count();
        self.published_bytes = bytes;
        if keep < self.rows.len() {
            self.rows.drain(..self.rows.len() - keep);
            self.clipped = true;
            self.has_older = false;
        }
        let mut items = Vec::with_capacity(self.rows.len() + 1);
        if self.clipped {
            items.push(Item::Notice(
                tr(
                    "已达到显示上限，更早内容请用 e history 查看",
                    "Display limit reached. Use e history to view earlier messages.",
                )
                .into(),
            ));
        }
        items.extend(self.rows.iter().map(|(_, item)| item.clone()));
        for entry in &self.queue {
            if let Some(display) = &entry.display
                && display.failure.is_none()
            {
                let progress = match display.progress {
                    SubmissionProgress::Starting => tr("正在启动", "Starting"),
                    SubmissionProgress::Switching => tr("正在切换", "Switching"),
                    SubmissionProgress::Sending => tr("正在发送", "Sending"),
                };
                items.push(Item::Notice(format!(
                    "{progress} · {}",
                    entry.route.backend.name()
                )));
            }
        }
        items.extend(self.extensions.values().cloned().map(Item::Notice));
        decisions.questions(&mut items);
        items
    }

    pub fn last_answer_index(&self) -> Option<usize> {
        self.rows
            .iter()
            .rposition(|(id, item)| {
                matches!(id, Id::Fixed)
                    && matches!(item, Item::Answer(answer) if !answer.text.trim().is_empty())
            })
            .map(|i| i + usize::from(self.clipped))
    }

    pub fn compacting(&self) -> bool {
        self.compacting.is_some()
    }

    pub fn busy(&self) -> bool {
        self.turn || self.compacting.is_some() || !self.queue.is_empty()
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

    pub fn responding(&self) -> bool {
        self.turn
            && self.awaiting_model
            && !self.compacting()
            && !self.rows.iter().rev().any(|(id, item)| {
                matches!(id, Id::Retry(_))
                    || matches!(item, Item::Tool { timing, .. } if timing.active())
            })
    }

    pub fn idle(&mut self) {
        let mut changed = self.awaiting_model;
        if std::mem::take(&mut self.pending_answer)
            && let Some((Id::Fixed, Item::Answer(answer))) = self
                .rows
                .iter_mut()
                .rev()
                .find(|(_, item)| !matches!(item, Item::Notice(_) | Item::ChildResult { .. }))
        {
            answer.finish();
            changed = true;
        }
        self.turn = false;
        self.awaiting_model = false;
        for (key, item) in &mut self.rows {
            if let Item::Tool { timing, .. } = item
                && timing.active()
            {
                *timing = ToolTiming::Unknown;
                changed = true;
            }
            if matches!(key, Id::Retry(_)) {
                *key = Id::Fixed;
            }
            if matches!(key, Id::Stream(..)) {
                *key = Id::Incomplete;
            }
        }
        if changed {
            self.dirty();
        }
    }

    pub fn retire(&mut self) {
        self.idle();
        self.extensions.clear();
        self.compacting = None;
        for (key, _) in &mut self.rows {
            if matches!(key, Id::Activity(_)) {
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

    pub fn settle(
        &mut self,
        label: String,
        succeeded: bool,
        first_line: Option<String>,
        command_log: Option<std::path::PathBuf>,
    ) {
        self.rows.push_back((
            Id::Fixed,
            Item::ChildResult {
                command_log,
                label,
                succeeded,
                summary: first_line.unwrap_or_default(),
            },
        ));
        self.dirty();
    }

    pub fn notice(&mut self, text: String) {
        self.rows.push_back((Id::Fixed, Item::Notice(text)));
        self.dirty();
    }

    pub fn waiting(&self, previous: &[Arc<Queued>]) -> Vec<Arc<Queued>> {
        let mut rows = Vec::new();
        for (index, entry) in self.queue.iter().enumerate() {
            if entry.display.is_some() {
                continue;
            }
            let old = previous.iter().find(|row| row.entry.id == entry.id);
            // Enqueue broadcasts the new head before scheduling. Only Waiting or
            // native steering proves it needs a row; followers are already blocked.
            if index == 0 && entry.phase == SubmissionPhase::Queued && old.is_none() {
                continue;
            }
            rows.push(Queued::project(entry, old));
        }
        rows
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
                let item = if entry.record.is_some() {
                    Item::submitted(entry.text.clone())
                } else {
                    Item::User(entry.text.clone())
                };
                self.rows.push_back((Id::Submission(entry.id), item));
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
                self.rows.push_back((
                    Id::Fixed,
                    Item::Notice(format!("{}{error}", tr("发送失败：", "Send failed: "))),
                ));
            }
        }
        for old in &self.queue {
            if old.display.as_ref().is_some_and(|display| {
                display.failure.is_none() && display.progress != SubmissionProgress::Sending
            }) && !entries.iter().any(|entry| entry.id == old.id)
            {
                self.rows.push_back((
                    Id::Fixed,
                    Item::Notice(tr("已取消排队的消息", "Queued message canceled").into()),
                ));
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
            if let (
                Item::Tool {
                    snapshot: kept,
                    timing: previous,
                    ..
                },
                Item::Tool {
                    snapshot: new,
                    timing,
                    ..
                },
            ) = (&mut *old, &mut item)
            {
                if new.is_none() {
                    *new = kept.take();
                }
                if let ToolTiming::Running(start) = *previous {
                    if timing.active() {
                        *timing = *previous;
                    } else if !self.restoring {
                        *timing = ToolTiming::Finished(start.elapsed());
                    }
                }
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
            && let Some((_, Item::Answer(Answer { text: body, .. }) | Item::Thinking(body))) =
                self.rows.iter_mut().rev().find(|(key, _)| *key == id)
        {
            body.push_str(&text);
            return;
        }
        if !thinking {
            self.pending_answer = done && !self.restoring;
        }
        self.put(
            id,
            if thinking {
                Item::Thinking(text)
            } else {
                Item::Answer(text.into())
            },
            done,
        );
    }

    fn call(&mut self, tool: ToolActivity) {
        let timing = match tool.state {
            ActivityState::Running | ActivityState::Waiting => ToolTiming::Running(Instant::now()),
            _ => ToolTiming::Unknown,
        };
        let mut detail = tool::call(&tool);
        detail.facts.status = tool_status(tool.state);
        if !self.restoring {
            detail.images = tool::images(&tool);
            detail.succeeded = tool.state == ActivityState::Success;
        }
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
        self.put(
            Id::Activity(tool.id),
            Item::Tool {
                label,
                detail,
                timing,
                snapshot: None,
            },
            false,
        );
    }

    fn finish(
        &mut self,
        id: String,
        state: ActivityState,
        output: ToolDetail,
        truncated: bool,
        metrics: Option<ToolExecutionMetrics>,
    ) {
        let key = Id::Activity(id);
        let mut missing = Item::Tool {
            label: tr("工具", "Tool").into(),
            detail: ToolDetail::default(),
            timing: ToolTiming::Unknown,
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
        if let Item::Tool {
            label,
            detail,
            timing,
            ..
        } = item
        {
            if !matches!(state, ActivityState::Running | ActivityState::Waiting) {
                let duration = match metrics {
                    Some(m) => m.duration_ms.map(Duration::from_millis),
                    None if self.restoring => None,
                    None => timing.elapsed(),
                };
                *timing = duration.map_or(ToolTiming::Unknown, ToolTiming::Finished);
            }
            detail.restored = false;
            detail.facts.status = tool_status(state);
            detail.succeeded = !self.restoring && state == ActivityState::Success;
            match state {
                ActivityState::Failure => label.push_str(tr(" · 失败", " · Failed")),
                ActivityState::Cancelled => label.push_str(tr(" · 已取消", " · Canceled")),
                _ => {}
            }
            if !output.sections.is_empty() {
                let mut patch = output;
                if let [(_, Section::Diff { path, .. })] = patch.sections.as_mut_slice()
                    && path.is_empty()
                    && let Some(hint) =
                        detail.sections.iter().find_map(|(range, kind)| match kind {
                            Section::Diff { path, .. } => Some(path.as_str()),
                            Section::Path => Some(&detail.raw[range.clone()]),
                            _ => None,
                        })
                {
                    path.push_str(hint);
                }
                patch.images = std::mem::take(&mut detail.images);
                patch.succeeded = detail.succeeded;
                patch.facts = std::mem::take(&mut detail.facts);
                *detail = patch;
            } else if !output.raw.is_empty()
                && !detail.sections.iter().any(|(range, kind)| {
                    matches!(kind, Section::Source { .. } | Section::Terminal)
                        && detail.raw[range.clone()] == output.raw
                })
            {
                let kind = match (&detail.result, state) {
                    (Section::Source { .. }, ActivityState::Failure) => Section::Plain,
                    (Section::Plain, _) if output.raw.contains('\x1b') => Section::Terminal,
                    (kind, _) => kind.clone(),
                };
                detail.push(kind, &output.raw);
            }
            if truncated {
                detail.push(Section::Plain, tr("[输出已截断]", "[Output truncated]"));
            }
        }
        if absent {
            self.rows.push_back((Id::Fixed, missing));
        }
    }

    pub fn append(&mut self, record: TimelineRecord) {
        // Only a pure extension of an already published stream can skip materialization.
        let append = match &record.fact {
            TimelineFact::AssistantChunk {
                text,
                reasoning,
                turn,
                step,
                ..
            } if text.is_empty() != reasoning.is_empty()
                && self.origin == TranscriptOrigin::Live
                && (self.deadline.is_none() || self.pending_append.is_some()) =>
            {
                let thinking = text.is_empty();
                let id = Id::Stream(*turn, *step, thinking);
                self.rows
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, (key, _))| *key == id)
                    .and_then(|(index, (_, item))| match item {
                        Item::Answer(Answer { text: body, .. }) | Item::Thinking(body)
                            if !body.trim().is_empty() =>
                        {
                            match self.pending_append {
                                Some((old, start)) => (old == index).then_some((index, start)),
                                None => Some((index, body.len())),
                            }
                        }
                        _ => None,
                    })
            }
            _ => None,
        };
        self.dirty();
        self.fact(record.fact);
        self.pending_append = append;
    }

    pub fn take_append(&mut self) -> Option<(usize, String)> {
        let (index, start) = self.pending_append.take()?;
        let (_, Item::Answer(Answer { text: body, .. }) | Item::Thinking(body)) =
            self.rows.get(index)?
        else {
            return None;
        };
        let suffix = body.get(start..)?;
        if self.published_bytes + suffix.len() > MAX_BYTES {
            return None;
        }
        self.published_bytes += suffix.len();
        self.deadline = None;
        Some((index + usize::from(self.clipped), suffix.to_owned()))
    }

    fn fact(&mut self, fact: TimelineFact) {
        use TimelineFact::*;
        match &fact {
            TurnStart | CommandStarted { .. } | SubagentStarted { .. } => {
                self.awaiting_model = true
            }
            ToolCall(tool)
                if matches!(tool.state, ActivityState::Running | ActivityState::Waiting) =>
            {
                self.awaiting_model = true
            }
            ToolPreparation { state, .. } => {
                self.awaiting_model =
                    matches!(state, ActivityState::Running | ActivityState::Waiting)
            }
            AssistantChunk {
                text, reasoning, ..
            } if !text.is_empty() || !reasoning.is_empty() => self.awaiting_model = false,
            AssistantMessage { text, .. } if !text.is_empty() || self.responding() => {
                self.awaiting_model = false
            }
            RunFinished
            | RetryScheduled { .. }
            | RetryStarted { .. }
            | RetryProgress { .. }
            | ToolResult {
                state: ActivityState::Cancelled,
                ..
            }
            | ResponseMetrics {
                outcome: Some(LifecycleOutcome::Failure | LifecycleOutcome::Cancelled),
                ..
            } => self.awaiting_model = false,
            _ => {}
        }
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
            UserMessage {
                text,
                source_kind,
                source,
                ..
            } if source_kind.as_deref() == Some("skill-invocation") => {
                let name = source
                    .summary
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| tr("未知技能", "Unknown skill").into());
                let active = self.queue.first().map(|entry| Id::Submission(entry.id));
                if let Some((_, Item::Skill { original, .. })) = self.rows.iter_mut().rev().find(|(id, item)| {
                    Some(id) == active.as_ref() && matches!(item, Item::Skill { name: submitted, .. } if submitted.eq_ignore_ascii_case(&name))
                }) {
                    *original = text;
                } else {
                    self.rows.push_back((Id::Fixed, Item::Skill { name, message: String::new(), original: text }));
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
                let outcome = error_message.or(error_code).or_else(|| {
                    (reason.as_deref() == Some("cancelled"))
                        .then(|| tr("已中断", "Interrupted").into())
                });
                if let Some(text) = outcome {
                    self.rows.push_back((Id::Fixed, Item::TurnOutcome(text)));
                    self.dirty();
                }
            }
            ToolPreparation {
                id,
                name,
                received_chars,
                state,
            } => self.put(
                Id::Activity(id),
                Item::Tool {
                    snapshot: None,
                    timing: if matches!(state, ActivityState::Waiting | ActivityState::Running) {
                        ToolTiming::Preparing
                    } else {
                        ToolTiming::Unknown
                    },
                    label: name,
                    detail: format!(
                        "{} · {received_chars} {}",
                        tr("正在准备", "Preparing"),
                        tr("字符", "chars")
                    )
                    .into(),
                },
                false,
            ),
            ToolCall(tool) | SubagentStarted { activity: tool, .. } => self.call(tool),
            ToolResult {
                activity_id,
                output,
                state,
                output_truncated,
                mutation_diff,
                mutation_hunks,
                execution_metrics,
                ..
            } => {
                let output = if mutation_diff.is_some() || !mutation_hunks.is_empty() {
                    tool::mutation(mutation_diff, &mutation_hunks)
                } else {
                    output.into()
                };
                self.finish(
                    activity_id,
                    state,
                    output,
                    output_truncated,
                    execution_metrics,
                );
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
                    output.into(),
                    output_truncated,
                    None,
                );
            }
            CommandStarted { id, name, args } => self.put(
                Id::Activity(id),
                Item::Tool {
                    snapshot: None,
                    label: name,
                    detail: args.unwrap_or_default().into(),
                    timing: ToolTiming::Running(Instant::now()),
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
                text.unwrap_or_default().into(),
                false,
                None,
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
                Item::Notice(format!(
                    "{} {retry} · {}",
                    tr("重试", "Retry"),
                    reason.unwrap_or_default()
                )),
                false,
            ),
            RetryPaused { id, reason } => self.put(
                Id::Retry(id),
                Item::Notice(format!(
                    "{} · {}",
                    tr("重试暂停", "Retry paused"),
                    reason.unwrap_or_default()
                )),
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
                    "{} · {outcome:?} {}",
                    tr("重试结束", "Retry finished"),
                    reason.unwrap_or_default()
                )),
                true,
            ),
            CompactionStarted { id, .. } | AutoCompactionStarted { id } => {
                self.compacting = Some(id);
                self.notice(tr("正在压缩上下文", "Compacting context").into());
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
                self.notice(
                    error.unwrap_or_else(|| tr("上下文压缩完成", "Context compacted").into()),
                );
            }
            WorkflowStarted { name, .. } => {
                self.notice(format!("{} · {name}", tr("工作流", "Workflow")))
            }
            WorkflowMemberStarted { label, .. } => self.notice(label),
            WorkflowMemberFinished { outcome, .. } | WorkflowFinished { outcome, .. } => {
                self.notice(format!("{} · {outcome:?}", tr("工作流", "Workflow")))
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

#[cfg(test)]
mod tests {
    use e_runtime::{agent::ToolCapability, tool_data::MutationHunk};

    use super::*;

    #[test]
    fn scrollback_stream_and_tool_workload_v1() {
        let history = |first| {
            (first..first + 4)
                .map(|sequence| HistoryEntry {
                    sequence,
                    fact: HistoryFact::User(sequence.to_string()),
                })
                .collect()
        };
        let chunk = |s: &str| TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::AssistantChunk {
                text: s.into(),
                reasoning: String::new(),
                turn: Some(1),
                step: Some(1),
                usage: None,
            },
        };
        let mut t = Transcript::default();
        let decisions = Decisions::default();
        let (mut resets, mut materialized, mut suffixes) = (0, 0, 0);
        let mut view = Vec::new();
        let mut publish = |t: &mut Transcript| {
            if let Some((index, suffix)) = t.take_append() {
                let Item::Answer(answer) = &mut view[index] else {
                    panic!("wrong suffix owner")
                };
                answer.text.push_str(&suffix);
                suffixes += 1;
            } else {
                view = t.items(&decisions);
                resets += 1;
                materialized += view.len();
            }
        };
        t.history(history(49), true);
        publish(&mut t);
        t.origin = TranscriptOrigin::Live;
        t.append(chunk("first"));
        publish(&mut t);
        for page in (0..12).rev() {
            let first = page * 4 + 1;
            t.history(history(first), first > 1);
            publish(&mut t);
            t.origin = TranscriptOrigin::Live;
            t.append(chunk("中"));
            publish(&mut t);
        }
        t.fact(TimelineFact::CommandStarted {
            id: "a".into(),
            name: "check".into(),
            args: None,
        });
        publish(&mut t);
        t.fact(TimelineFact::CommandFinished {
            id: "a".into(),
            success: true,
            text: None,
        });
        publish(&mut t);
        assert_eq!(view.len(), 54);
        for (i, item) in view[..52].iter().enumerate() {
            assert!(matches!(item, Item::User(s) if *s == (i + 1).to_string()));
        }
        assert!(
            matches!(&view[52], Item::Answer(a) if a.text == format!("first{}", "中".repeat(12)))
        );
        assert!(matches!(
            &view[53],
            Item::Tool {
                timing: ToolTiming::Finished(_),
                ..
            }
        ));
        eprintln!("scrollback-v1 resets={resets} materialized={materialized} suffixes={suffixes}");
    }

    #[test]
    fn parallel_commands_replace_response_wait_until_the_last_result() {
        let mut t = Transcript::default();
        let decisions = Decisions::default();
        t.fact(TimelineFact::TurnStart);
        assert!(t.responding());
        for id in ["a", "b"] {
            t.fact(TimelineFact::CommandStarted {
                id: id.into(),
                name: "check".into(),
                args: None,
            });
        }
        let finish = |id: &str| TimelineFact::CommandFinished {
            id: id.into(),
            success: true,
            text: None,
        };
        t.fact(finish("b"));
        assert!(!t.responding());
        assert!(matches!(
            t.items(&decisions).as_slice(),
            [
                Item::Tool {
                    timing: ToolTiming::Running(_),
                    ..
                },
                Item::Tool {
                    timing: ToolTiming::Finished(_),
                    ..
                }
            ]
        ));
        t.fact(finish("a"));
        assert!(t.responding());
        t.fact(TimelineFact::AssistantChunk {
            text: "done".into(),
            reasoning: String::new(),
            turn: None,
            step: None,
            usage: None,
        });
        assert!(!t.responding());
    }

    #[test]
    fn streamed_suffixes_do_not_replace_history_or_hide_other_pending_changes() {
        let chunk = |s: &str| TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::AssistantChunk {
                text: s.into(),
                reasoning: String::new(),
                turn: Some(1),
                step: None,
                usage: None,
            },
        };
        let mut t = Transcript {
            origin: TranscriptOrigin::Live,
            ..Default::default()
        };
        t.notice("earlier".into());
        t.append(chunk("first"));
        assert_eq!(t.take_append(), None);
        let decisions = Decisions::default();
        t.items(&decisions);
        t.append(chunk(" 中"));
        t.append(chunk("文"));
        assert_eq!(t.take_append(), Some((1, " 中文".into())));
        t.append(chunk("!"));
        t.notice("other".into());
        assert_eq!(t.take_append(), None);
        assert!(
            matches!(t.items(&decisions).as_slice(), [Item::Notice(_), Item::Answer(s), Item::Notice(n)] if s.text == "first 中文!" && n == "other")
        );
    }

    #[test]
    fn restored_status_ignores_words_and_never_activates_a_historical_start() {
        let mut transcript = Transcript::default();
        let statuses = [
            ToolStatus::Failed,
            ToolStatus::Cancelled,
            ToolStatus::Started,
            ToolStatus::Unknown,
            ToolStatus::Completed,
        ];
        transcript.history(
            statuses
                .into_iter()
                .enumerate()
                .map(|(index, status)| HistoryEntry {
                    sequence: 1 + index as u64,
                    fact: HistoryFact::Tool {
                        tool: "Command".into(),
                        summary: "operand · Completed".into(),
                        facts: ToolFacts {
                            status,
                            ..Default::default()
                        },
                    },
                })
                .collect(),
            false,
        );
        let items = transcript.items(&Decisions::default());
        assert_eq!(items.len(), statuses.len());
        for (item, expected) in items.iter().zip(statuses) {
            let Item::Tool { detail, timing, .. } = item else {
                panic!("lost history tool")
            };
            assert_eq!(detail.facts.status, expected);
            assert_eq!(detail.succeeded, expected == ToolStatus::Completed);
            assert!(!timing.active() && item.read_images().is_empty());
        }
    }

    #[test]
    fn restored_read_uses_untruncated_metadata_not_the_captured_result() {
        let mut t = Transcript::default();
        let path = format!("src/{} file.rs", "子目录/".repeat(80));
        t.history(
            vec![HistoryEntry {
                sequence: 1,
                fact: HistoryFact::ToolSnapshot {
                    tool: format!("Read {path}"),
                    summary: "not a file path".into(),
                    facts: ToolFacts::default(),
                    snapshot: snapshot("session"),
                },
            }],
            false,
        );
        let cwd = std::env::current_dir().unwrap();
        let items = t.items(&Decisions::default());
        assert_eq!(
            crate::content::restored_read(&items[0], &cwd),
            Some(cwd.join(path).display().to_string())
        );
    }

    #[test]
    fn scheduling_does_not_flash_a_notice_or_hide_waits_and_steering() {
        use e_runtime::{BackendId, prompt_queue::PromptDelivery, shared_session::Route};
        let mut transcript = Transcript::default();
        let mut head = Submission {
            id: 1,
            route: Route {
                backend: BackendId::Pi,
                model: None,
            },
            delivery: PromptDelivery::Asap,
            text: "one\ntwo".into(),
            record: None,
            phase: SubmissionPhase::Queued,
            agent_transition: false,
            display: None,
        };
        transcript.submissions(vec![head.clone()]);
        assert!(transcript.items(&Decisions::default()).is_empty());
        assert!(transcript.waiting(&[]).is_empty());
        let mut next = Submission {
            id: 2,
            delivery: PromptDelivery::AfterTurn,
            ..head.clone()
        };
        head.phase = SubmissionPhase::Steering;
        transcript.submissions(vec![head, next.clone()]);
        let rows = transcript.waiting(&[]);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].entry.editable());
        assert_eq!(rows[1].preview, "one two");
        next.phase = SubmissionPhase::Waiting;
        transcript.submissions(vec![next]);
        let promoted = transcript.waiting(&rows);
        assert!(promoted[0].same_revision(&rows[1]));
        assert!(transcript.items(&Decisions::default()).is_empty());
    }

    #[test]
    fn skill_echo_keeps_one_compact_submission_with_message_and_copy_source() {
        use e_runtime::shared_session::{Route, SubmissionDisplay, SubmittedRecord};
        let mut transcript = Transcript::default();
        let line = "/skill review 检查这段代码";
        transcript.submissions(vec![Submission {
            id: 5,
            route: Route {
                backend: e_runtime::BackendId::Pi,
                model: None,
            },
            delivery: e_runtime::prompt_queue::PromptDelivery::Asap,
            text: line.into(),
            record: Some(SubmittedRecord {
                state: Default::default(),
                restore_route: false,
                binding: e_runtime::Binding {
                    instance: 1,
                    epoch: 5,
                },
            }),
            phase: SubmissionPhase::Dispatched,
            agent_transition: false,
            display: Some(SubmissionDisplay {
                progress: SubmissionProgress::Sending,
                notice: None,
                failure: None,
            }),
        }]);
        let injected = "<skill name=\"review\">instructions</skill>";
        transcript.fact(TimelineFact::UserMessage {
            text: injected.into(),
            source_kind: Some("skill-invocation".into()),
            content: vec![],
            source: e_runtime::agent::timeline::MessageSource {
                summary: Some("review".into()),
                ..Default::default()
            },
        });
        transcript.submissions(vec![]);
        let items = transcript.items(&Decisions::default());
        assert!(
            matches!(items.as_slice(), [Item::Skill { name, message, original }]
            if name == "review" && message == "检查这段代码" && original == injected)
        );
        let mut reopened = Transcript::default();
        reopened.history(
            vec![HistoryEntry {
                sequence: 1,
                fact: HistoryFact::User(line.into()),
            }],
            false,
        );
        assert!(
            matches!(reopened.items(&Decisions::default()).as_slice(), [Item::Skill { name, message, original }]
            if name == "review" && message == "检查这段代码" && original == line)
        );
    }

    #[test]
    fn copy_target_skips_unfinished_answers_even_after_interruption() {
        let mut transcript = Transcript::default();
        let check = |transcript: &mut Transcript, expected: &str| {
            let items = transcript.items(&Decisions::default());
            assert!(
                matches!(transcript.last_answer_index().and_then(|i| items.get(i)),
                Some(Item::Answer(answer)) if answer.text == expected)
            );
        };
        transcript.assistant(Some(1), None, false, "complete".into(), true);
        transcript.assistant(Some(2), None, false, "partial".into(), false);
        check(&mut transcript, "complete");
        transcript.idle();
        check(&mut transcript, "complete");
        transcript.assistant(Some(3), None, false, "new answer".into(), true);
        check(&mut transcript, "new answer");
        transcript.idle();
        let items = transcript.items(&Decisions::default());
        let [
            Item::Answer(_),
            Item::Answer(partial),
            Item::Answer(final_answer),
        ] = items.as_slice()
        else {
            panic!("expected three answers")
        };
        assert!(partial.completed.is_none());
        assert!(
            chrono::NaiveTime::parse_from_str(final_answer.completed.as_deref().unwrap(), "%H:%M")
                .is_ok()
        );
    }

    fn snapshot(conversation: &str) -> ToolSnapshot {
        ToolSnapshot {
            conversation: conversation.into(),
            call: Some("ab".into()),
            result: None,
        }
    }

    #[test]
    fn gallery_follows_successful_live_snapshot_calls_in_call_order() {
        let mut t = Transcript::default();
        t.source(Path::new("state").into(), "own".into());
        let send = |t: &mut Transcript, fact| {
            t.fact(TimelineFact::ToolSnapshot {
                fact: Box::new(fact),
                snapshot: snapshot("own"),
            })
        };
        let call = |id: &str, capability| {
            TimelineFact::ToolCall(ToolActivity {
                id: id.into(),
                capability,
                label: "Read".into(),
                summary: "ignored.png".into(),
                state: ActivityState::Running,
                reference: Some(ToolReference::Path {
                    path: format!("{id}.JPEG"),
                }),
                items: vec![],
                preview: None,
            })
        };
        let finish = |id: &str, state| TimelineFact::ToolResult {
            activity_id: id.into(),
            state,
            output: "output.png".into(),
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: None,
            mutation_hunks: vec![],
        };
        t.restoring = true;
        send(&mut t, call("restored", ToolCapability::Read));
        send(&mut t, finish("restored", ActivityState::Success));
        t.finish_restore();
        for (id, capability) in [
            ("a", ToolCapability::Read),
            ("b", ToolCapability::View),
            ("shell", ToolCapability::Command),
            ("c", ToolCapability::Read),
            ("failed", ToolCapability::View),
        ] {
            send(&mut t, call(id, capability));
        }
        let decisions = Decisions::default();
        assert!(
            t.items(&decisions)
                .iter()
                .all(|i| i.read_images().is_empty())
        );
        for id in ["b", "shell", "a", "c"] {
            send(&mut t, finish(id, ActivityState::Success));
        }
        send(&mut t, finish("failed", ActivityState::Failure));
        let items = t.items(&decisions);
        let groups: Vec<Vec<_>> = crate::content::rows(&items, &Default::default())
            .into_iter()
            .map(|row| {
                items[row.items]
                    .iter()
                    .flat_map(Item::read_images)
                    .map(|r| r.path.as_str())
                    .collect::<Vec<_>>()
            })
            .filter(|group| !group.is_empty())
            .collect();
        assert_eq!(groups, [vec!["a.JPEG", "b.JPEG"], vec!["c.JPEG"]]);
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
        transcript.history(
            vec![HistoryEntry {
                sequence: 1,
                fact: HistoryFact::ToolSnapshot {
                    tool: "读取 b.rs".into(),
                    summary: "b.rs".into(),
                    facts: ToolFacts::default(),
                    snapshot: snapshot("own"),
                },
            }],
            false,
        );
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
