use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{
        response::ResponsePhase,
        timeline::{LifecycleOutcome, ToolExecutionMetrics},
        ActivityState, TimelineFact, TimelineRecord, ToolActivity, ToolReference,
    },
    shared_session::{
        BtwExchange, BtwState, ChildTaskStatus, HistoryEntry, HistoryFact, Submission,
        SubmissionPhase, SubmissionProgress, TaskReturn, ToolFacts, ToolStatus,
    },
    tool_snapshot::ToolSnapshot,
    transcript_key::{RowKey, Scope},
    Binding,
};

use super::{
    status::{Phase, Status},
    tool,
    transcript::{Batch, InlineSubmissions, Publisher},
    ActivityTiming, Answer, Item, Presentation, Queued, Section, Snapshot, Thought, ToolDetail,
    TranscriptOrigin,
};

#[cfg(feature = "local-catalog")]
mod bot;
#[cfg(all(test, feature = "local-catalog"))]
mod bot_tests;

#[derive(Default)]
struct Failures {
    other: Option<(ActivityState, String)>,
    #[cfg(feature = "local-catalog")]
    rejected: std::collections::BTreeSet<bot::FollowUp>,
}

impl Failures {
    fn outcome(self, _tr: crate::conversation::Translate) -> Option<(ActivityState, String)> {
        #[cfg(feature = "local-catalog")]
        if !self.rejected.is_empty() && self.other.is_none() {
            let reason = _tr(
                "后续任务未派发：follow_up 会继承 work 和 role，请移除这两个参数。",
                "Follow-up not dispatched: follow_up inherits work and role. Omit both fields.",
            );
            return Some((ActivityState::Failure, reason.into()));
        }
        self.other
    }
}

const MAX_ITEMS: usize = 4096;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(PartialEq)]
enum Id {
    Stream(Option<u64>, Option<u64>, bool),
    Incomplete,
    Activity(String),
    Submission(u64),
    SubmissionFailure(u64),
    Retry(String),
    TurnEnd(u64),
    Compaction(String),
    Fixed,
}

// Pi may report retry cancellation before or after the aborted turn ends.
enum Cancellation {
    Retry,
    Turn(u64),
}

enum PendingAnswer {
    Projected,
    LiveBot(u64),
}

struct Row {
    key: RowKey,
    revision: u64,
    correlation: Id,
    item: Item,
}

impl Row {
    fn new(key: RowKey, correlation: Id, item: Item) -> Self {
        Self {
            key,
            revision: 1,
            correlation,
            item,
        }
    }

    fn change(&mut self) -> &mut Item {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("source revisions exhausted");
        &mut self.item
    }
}

#[derive(Default)]
pub struct Transcript {
    pub composer: e_runtime::composer::ComposerFacts,
    pub presentation: Presentation,
    pub has_older: bool,
    pub origin: TranscriptOrigin,
    pub deadline: Option<Instant>,
    published_bytes: usize,
    pending_append: Option<(usize, usize)>,
    pub queue: Vec<Submission>,
    inline: Option<InlineSubmissions>,
    scope: Scope,
    rows: VecDeque<Row>,
    publisher: Publisher,
    notices: BTreeMap<String, Row>,
    cap: Option<Row>,
    clipped: bool,
    turn: bool,
    cancellation: Option<Cancellation>,
    pending_answer: Option<PendingAnswer>,
    thinking: Option<RowKey>,
    failures: Failures,
    pub result: crate::conversation::Status,
    pub replaying: bool,
    response: ResponsePhase,
    pub restoring: bool,
    compacting: Option<String>,
    extensions: BTreeMap<String, String>,
    /// Trusted state root and this transcript's own conversation id.
    source: Option<(Arc<Path>, String)>,
    remote: bool,
}

pub fn snapshot_detail(facts: Vec<TimelineFact>, presentation: Presentation) -> ToolDetail {
    let mut transcript = Transcript {
        presentation,
        ..Default::default()
    };
    for fact in facts {
        transcript.fact(fact);
    }
    transcript
        .rows
        .into_iter()
        .rev()
        .find_map(|row| match row.item {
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
    // Unlike the terminal, desktop rows show the label without the summary.
    let label =
        if facts.kind == e_runtime::shared_session::ToolKind::Command && !label.contains(' ') {
            let verb = facts.display_label(&label);
            match &facts.operand {
                Some(command) => format!("{verb} {command}"),
                None => verb.to_owned(),
            }
        } else {
            label
        };
    Item::Tool {
        label,
        detail: ToolDetail {
            succeeded: facts.status == ToolStatus::Completed,
            facts,
            raw,
            ..Default::default()
        },
        timing: ActivityTiming::Unknown,
        snapshot,
    }
}

fn callback_result(row: TaskReturn, tasks: &[ChildTaskStatus]) -> Item {
    // Visitor callbacks omit log paths. Use the live task identity before eviction.
    let task = tasks.iter().find(|task| task.task == row.task);
    let command = task.map_or_else(
        || row.command_log.is_some() || row.redacted_command,
        |task| task.command,
    );
    Item::ChildResult {
        task: Some(row.task),
        batch: row.batch,
        watch: task.is_some_and(|t| t.watch_target.is_some()),
        command,
        command_log: row.command_log,
        label: row.label,
        succeeded: row.succeeded,
        summary: row.first_line.unwrap_or_default(),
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
    pub fn new(conversation: &str, stream: &str, binding: Option<Binding>) -> Self {
        Self {
            scope: Scope::new(conversation, stream, binding),
            ..Self::default()
        }
    }

    /// Visitor tools carry scoped occurrences, never a local snapshot locator.
    pub fn remote(conversation: &str, stream: &str, binding: Option<Binding>) -> Self {
        Self {
            remote: true,
            ..Self::new(conversation, stream, binding)
        }
    }

    /// Opt a local Desktop Bot into provisional rows and ordered echo tracking.
    pub fn enable_inline_steering(&mut self) {
        if !self.remote {
            self.inline.get_or_insert_default();
        }
    }

    fn qualified(&self, id: &Id) -> Option<RowKey> {
        match id {
            Id::Stream(turn, step, reasoning) => self.scope.assistant(*turn, *step, *reasoning),
            Id::Activity(id) => self.scope.activity(id),
            Id::Submission(id) => Some(self.scope.submission(*id)),
            _ => None,
        }
    }

    fn locate(&self, id: &Id) -> Option<usize> {
        let key = self.qualified(id);
        self.rows.iter().rposition(|row| match &key {
            Some(key) => row.key == *key,
            None => row.correlation == *id,
        })
    }

    fn push(&mut self, id: Id, item: Item, done: bool) {
        if matches!(
            item,
            Item::Failure { .. } | Item::TurnOutcome(_) | Item::User(_)
        ) && let Some(inline) = &mut self.inline
        {
            inline.unanswered_echo = None;
        }
        let key = self.qualified(&id).unwrap_or_else(|| self.scope.local());
        self.rows
            .push_back(Row::new(key, if done { Id::Fixed } else { id }, item));
    }

    fn fixed(&mut self, item: Item) {
        self.push(Id::Fixed, item, true);
    }

    #[cfg(any(feature = "local", test))]
    pub fn source(&mut self, root: Arc<Path>, conversation: String) {
        if !self.remote {
            self.source = Some((root, conversation));
        }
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

    pub fn bot_dispatch(&mut self, sequence: u64, link: e_runtime::bot::SessionLink) {
        let key = self.scope.history(sequence);
        if self.remote
            || !matches!(&key, RowKey::History { conversation, .. } if **conversation == link.owner)
            || self.rows.iter().rev().any(|row| row.key == key)
        {
            return;
        }
        self.rows
            .push_back(Row::new(key, Id::Fixed, Item::BotDispatch(link)));
        self.dirty();
    }

    pub fn btw(&mut self, sequence: u64, exchange: BtwExchange) {
        let key = self.scope.history(sequence);
        if let Some(row) = self.rows.iter_mut().rev().find(|row| row.key == key) {
            *row.change() = Item::Btw(exchange);
        } else if exchange.state == BtwState::Pending {
            self.rows
                .push_back(Row::new(key, Id::Fixed, Item::Btw(exchange)));
        } else {
            return;
        }
        self.dirty();
    }

    pub fn history(&mut self, entries: Vec<HistoryEntry>, has_older: bool) {
        self.history_with_durations(entries, has_older, |_| None);
    }

    pub fn history_with_durations(
        &mut self,
        entries: Vec<HistoryEntry>,
        has_older: bool,
        duration: impl Fn(u64) -> Option<Duration>,
    ) {
        self.origin = TranscriptOrigin::History;
        self.has_older = has_older && !self.clipped;
        for entry in entries.into_iter().rev() {
            let mut item = match entry.fact {
                HistoryFact::BotDispatch(link) => {
                    if self.remote
                        || !matches!(self.scope.history(entry.sequence), RowKey::History { conversation, .. } if *conversation == link.owner)
                    {
                        continue;
                    }
                    Item::BotDispatch(link)
                }
                HistoryFact::Btw(exchange) => Item::Btw(exchange),
                HistoryFact::CallbackBatch(results) => {
                    for row in results.into_iter().rev() {
                        if let Some(row) = self.new_return(row) {
                            self.rows.push_front(Row::new(
                                self.scope.local(),
                                Id::Fixed,
                                callback_result(row, &[]),
                            ));
                        }
                    }
                    continue;
                }
                HistoryFact::CallbackSilent => Item::CallbackSilent,
                HistoryFact::User(text) => Item::submitted(text),
                HistoryFact::Assistant {
                    text,
                    interrupted,
                    completed_unix_ms,
                } => Item::Answer(Answer {
                    text,
                    completed: completed_unix_ms.and_then(self.presentation.completion_time),
                    unfinished: interrupted,
                    saved_sequence: (!interrupted).then_some(entry.sequence),
                }),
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
            if !self.remote
                && let Item::Tool { timing, .. } = &mut item
                && let Some(elapsed) = duration(entry.sequence)
            {
                *timing = ActivityTiming::Finished(elapsed);
            }
            if self.remote
                && let Item::Tool { detail, .. } = &mut item
            {
                detail.remote = Some(e_runtime::remote_resources::Occurrence::History(
                    entry.sequence,
                ));
            }
            item.mark_restored();
            self.rows.push_front(Row::new(
                self.scope.history(entry.sequence),
                Id::Fixed,
                item,
            ));
        }
        self.dirty();
    }

    pub fn finish_restore(&mut self) {
        self.restoring = false;
        for row in &mut self.rows {
            row.item.mark_restored();
        }
    }

    pub fn view(&self) -> u64 {
        self.scope.view()
    }

    pub fn publish(&mut self, reset: bool) -> Batch {
        let view = self.view();
        if !reset && let Some((index, suffix)) = self.take_append() {
            let row = &self.rows[index - usize::from(self.clipped)];
            if let Some(batch) =
                self.publisher
                    .suffix(view, &row.key, row.revision, suffix, self.has_older)
            {
                return batch;
            }
        }
        let names = self.prepare();
        let origin = std::mem::replace(&mut self.origin, TranscriptOrigin::Live);
        let last = self.last_answer_index();
        let mut batch = self.publisher.publish(
            view,
            self.cap
                .iter()
                .chain(&self.rows)
                .chain(names.iter().map(|name| &self.notices[name]))
                .map(|r| (&r.key, r.revision, &r.item)),
            if reset {
                TranscriptOrigin::History
            } else {
                origin
            },
            self.has_older,
            last,
            reset,
        );
        batch.inline = self.inline.clone();
        batch
    }

    #[cfg(test)]
    fn items(&mut self) -> Vec<Item> {
        let names = self.prepare();
        self.cap
            .iter()
            .chain(&self.rows)
            .chain(names.iter().map(|name| &self.notices[name]))
            .map(|r| r.item.clone())
            .collect()
    }

    fn prepare(&mut self) -> Vec<String> {
        let tr = self.presentation.translate;
        self.deadline = None;
        self.pending_append = None;
        let mut bytes = 0;
        let keep = self
            .rows
            .iter()
            .rev()
            .take(MAX_ITEMS)
            .take_while(|row| {
                bytes += match &row.item {
                    Item::Tool { label, detail, .. } => label.len() + detail.raw.len(),
                    Item::ChildResult { label, summary, .. } => label.len() + summary.len(),
                    Item::BotDispatch(link) => {
                        link.title.len()
                            + link.cwd.as_os_str().len()
                            + link.owner.len()
                            + link.target.len()
                            + link.route.model.as_ref().map_or(0, |m| {
                                m.provider.len()
                                    + m.model.len()
                                    + m.reasoning_effort.as_ref().map_or(0, String::len)
                            })
                    }
                    Item::CallbackSilent | Item::PreviewUnavailable => 0,
                    Item::Status(status) => status.reason.len(),
                    Item::Failure { text, code } => {
                        text.len() + code.as_ref().map_or(0, String::len)
                    }
                    Item::Btw(exchange) => {
                        exchange.question.len()
                            + match &exchange.state {
                                BtwState::Answered(text) | BtwState::Failed(text) => text.len(),
                                _ => 0,
                            }
                    }
                    Item::Skill {
                        name,
                        message,
                        original,
                    } => name.len() + message.len() + original.len(),
                    Item::User(t)
                    | Item::Answer(Answer { text: t, .. })
                    | Item::Thinking(Thought { text: t, .. })
                    | Item::Notice(t)
                    | Item::Progress(t)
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
        let mut items = Vec::new();
        if self.clipped && self.cap.is_none() {
            self.cap = Some(Row::new(
                self.scope.local(),
                Id::Fixed,
                Item::Notice(
                    tr(
                        "已达到显示上限，更早内容请用 e history 查看",
                        "Display limit reached. Use e history to view earlier messages.",
                    )
                    .into(),
                ),
            ));
        }
        for entry in &self.queue {
            if let Some(display) = &entry.display
                && display.failure.is_none()
            {
                let progress = match display.progress {
                    SubmissionProgress::Starting => tr("正在启动", "Starting"),
                    SubmissionProgress::Switching => tr("正在切换", "Switching"),
                    SubmissionProgress::Sending if self.responding() => continue,
                    SubmissionProgress::Sending => tr("正在发送", "Sending"),
                };
                items.push((
                    format!("progress:{}", entry.id),
                    Item::Progress(format!("{progress} · {}", entry.route.backend.name())),
                ));
            }
        }
        items.extend(
            self.extensions
                .iter()
                .map(|(key, text)| (format!("extension:{key}"), Item::Notice(text.clone()))),
        );
        let mut previous = std::mem::take(&mut self.notices);
        items
            .into_iter()
            .map(|(name, item)| {
                let row = if let Some(mut row) = previous.remove(&name) {
                    if row.item != item {
                        *row.change() = item;
                    }
                    row
                } else {
                    Row::new(self.scope.local(), Id::Fixed, item)
                };
                self.notices.insert(name.clone(), row);
                name
            })
            .collect()
    }

    pub fn last_answer_index(&self) -> Option<usize> {
        self.rows
            .iter()
            .rposition(|row| {
                matches!(row.correlation, Id::Fixed)
                    && matches!(&row.item, Item::Answer(answer) if !answer.unfinished && !answer.text.trim().is_empty())
            })
            .map(|i| i + usize::from(self.clipped))
    }

    pub fn compacting(&self) -> bool {
        self.compacting.is_some()
    }

    pub fn busy(&self) -> bool {
        self.turn
            || self.compacting.is_some()
            || self.queue.first().is_some_and(|head| {
                !matches!(
                    head.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
            })
    }

    pub fn blocked(&self) -> bool {
        self.extensions.contains_key("antigravity-settlement") || self.has_uncertain_delivery()
    }

    pub fn has_uncertain_delivery(&self) -> bool {
        self.queue
            .iter()
            .any(|entry| entry.phase == SubmissionPhase::Uncertain)
    }

    pub fn reports_failure(&self, message: &str) -> bool {
        !message.is_empty()
            && self.queue.iter().any(|entry| {
                entry
                    .display
                    .as_ref()
                    .and_then(|d| d.failure.as_deref())
                    .is_some_and(|failure| {
                        failure == message
                            || failure
                                .strip_suffix(message)
                                .is_some_and(|prefix| prefix.ends_with(": "))
                    })
            })
    }

    pub fn responding(&self) -> bool {
        self.response.available()
            && !self.compacting()
            && !self.rows.iter().rev().any(|row| {
                matches!(&row.item, Item::Status(s) if s.phase == Phase::Active)
                    || matches!(&row.item, Item::Tool { timing, .. } if timing.active())
            })
    }

    pub fn running(&mut self) {
        if self.response == ResponsePhase::Idle {
            self.response.running();
            self.dirty();
        }
    }

    pub fn idle(&mut self) {
        self.failures = Failures::default();
        self.finish_step(None);
        self.response = ResponsePhase::Idle;
    }

    fn start_thought(&mut self, turn: Option<u64>, step: Option<u64>) {
        let Some(at) = self.locate(&Id::Stream(turn, step, true)) else {
            return;
        };
        if self.thinking.as_ref() == Some(&self.rows[at].key) {
            return;
        }
        let now = Instant::now();
        self.finish_thought(now);
        let row = &mut self.rows[at];
        if let Item::Thinking(thought) = row.change() {
            thought.timing = ActivityTiming::Running(now);
            self.thinking = Some(row.key.clone());
        }
    }

    fn finish_thought(&mut self, now: Instant) {
        let Some(key) = self.thinking.take() else {
            return;
        };
        if let Some(row) = self.rows.iter_mut().rev().find(|row| row.key == key)
            && let Item::Thinking(thought) = row.change()
            && let ActivityTiming::Running(start) = thought.timing
        {
            thought.timing = ActivityTiming::Finished(now.saturating_duration_since(start));
            self.dirty();
        }
    }

    fn finish_step(&mut self, interrupted_at: Option<u64>) -> Option<u64> {
        self.finish_thought(Instant::now());
        let mut changed = self.response.available();
        let mut completed = None;
        if let Some(pending) = self.pending_answer.take()
            && !self.replaying
            && let Some(row) = self.rows.iter().rev().find(|row| {
                !matches!(
                    row.item,
                    Item::Notice(_)
                        | Item::CallbackSilent
                        | Item::PreviewUnavailable
                        | Item::BotDispatch(_)
                        | Item::Failure { .. }
                        | Item::Status(_)
                        | Item::ChildResult { .. }
                )
            })
            && matches!(row.correlation, Id::Fixed)
            && let Item::Answer(answer) = &row.item
        {
            self.result = crate::conversation::Status::Unread;
            changed = true;
            if let PendingAnswer::LiveBot(sequence) = pending
                && answer.saved_sequence == Some(sequence)
            {
                completed = Some(sequence);
            }
        }
        self.turn = false;
        for row in &mut self.rows {
            if matches!(&row.item, Item::Tool { timing, .. } if timing.active())
                && let Item::Tool { timing, .. } = row.change()
            {
                *timing = ActivityTiming::Unknown;
                changed = true;
            }
            // A retry outcome can follow TurnEnd. Keep its identity for that update.
            if matches!(row.correlation, Id::Retry(_))
                && matches!(&row.item, Item::Status(s) if s.phase == Phase::Active)
                && let Item::Status(s) = row.change()
            {
                s.phase = Phase::Unconfirmed;
                changed = true;
            }
            if matches!(row.correlation, Id::Stream(..)) {
                if let Some(at) = interrupted_at
                    && matches!(row.item, Item::Answer(_))
                    && let Item::Answer(answer) = row.change()
                {
                    answer.completed = (self.presentation.completion_time)(at);
                    changed = true;
                }
                row.correlation = Id::Incomplete;
            }
        }
        if changed {
            self.dirty();
        }
        completed
    }

    pub fn rebind(&mut self, binding: Option<Binding>) {
        if self.scope.bind(binding) == binding {
            return;
        }
        self.composer = Default::default();
        self.idle();
        self.cancellation = None;
        self.extensions.clear();
        self.compacting = None;
        for row in &mut self.rows {
            if matches!(row.correlation, Id::Compaction(_))
                && let Item::Status(s) = row.change()
            {
                s.phase = Phase::Unconfirmed;
                row.correlation = Id::Fixed;
            }
            if matches!(
                row.correlation,
                Id::Activity(_) | Id::Retry(_) | Id::TurnEnd(_)
            ) {
                row.correlation = Id::Fixed;
            }
        }
        self.dirty();
    }

    pub fn extension(&mut self, key: String, text: Option<String>) {
        if self.extensions.get(&key) == text.as_ref() {
            return;
        }
        if let Some(text) = text {
            self.extensions.insert(key, text);
        } else {
            self.extensions.remove(&key);
        }
        self.dirty();
    }

    fn new_return(&self, mut row: TaskReturn) -> Option<TaskReturn> {
        if self.rows.iter().rev().any(|existing| {
            matches!(&existing.item, Item::ChildResult { task: Some(id), .. } if *id == row.task)
        }) {
            return None;
        }
        if self.remote {
            row.label = "Task".into();
            row.first_line = None;
            row.redacted_command |= row.command_log.take().is_some();
        }
        Some(row)
    }

    pub fn callback(&mut self, results: Vec<TaskReturn>, tasks: &[ChildTaskStatus]) -> Vec<String> {
        let mut entered = Vec::new();
        let mut failed = false;
        for row in results {
            let Some(row) = self.new_return(row) else {
                continue;
            };
            failed |= !row.succeeded;
            if !self.replaying {
                entered.push(row.task.clone());
            }
            self.fixed(callback_result(row, tasks));
            self.dirty();
        }
        if !entered.is_empty() {
            self.result = if failed {
                crate::conversation::Status::Failed
            } else {
                crate::conversation::Status::Unread
            };
        }
        entered
    }

    pub fn callback_silence(&mut self, remove: Option<u64>, add: Option<u64>) {
        if let Some(sequence) = remove {
            let key = self.scope.history(sequence);
            self.rows
                .retain(|row| row.key != key || !matches!(row.item, Item::CallbackSilent));
        }
        if let Some(sequence) = add {
            self.rows.push_back(Row::new(
                self.scope.history(sequence),
                Id::Fixed,
                Item::CallbackSilent,
            ));
        }
        self.dirty();
    }

    pub fn preview_unavailable(&mut self) {
        self.fixed(Item::PreviewUnavailable);
        self.dirty();
    }

    pub fn notice(&mut self, text: String) {
        self.fixed(Item::Notice(text));
        self.dirty();
    }

    pub fn failure(&mut self, text: String) {
        self.result = crate::conversation::Status::Failed;
        self.fixed(Item::Failure { text, code: None });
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
            if index == 0
                && entry.phase == SubmissionPhase::Queued
                && old.is_none()
                && !self
                    .inline
                    .as_ref()
                    .is_some_and(|s| s.steering.contains(&entry.id))
            {
                continue;
            }
            rows.push(Queued::project(entry, old));
        }
        rows
    }

    pub fn cancel_trust(&mut self, id: u64) -> Option<String> {
        let tr = self.presentation.translate;
        let entry = self
            .queue
            .iter()
            .find(|entry| entry.id == id && entry.phase == SubmissionPhase::Failed)?;
        let text = entry.text.clone();
        let detail = entry.display.as_ref()?.failure.as_ref()?;
        let index = self.locate(&Id::SubmissionFailure(id))?;
        *self.rows[index].change() = Item::TurnOutcome(format!(
            "{} {detail}",
            tr(
                "已取消工作区信任，消息未发送。",
                "Workspace trust canceled. Message not sent."
            )
        ));
        self.result = crate::conversation::Status::Idle;
        self.dirty();
        Some(text)
    }

    fn retire_previews(&mut self, entries: &[Submission]) {
        let Some(inline) = &mut self.inline else {
            return;
        };
        for old in &self.queue {
            if !inline.steering.contains(&old.id) || entries.iter().any(|e| e.id == old.id) {
                continue;
            }
            // An ordinary fallback can leave the queue before its echo.
            if old.display.is_some() && old.phase == SubmissionPhase::Dispatched {
                continue;
            }
            inline.steering.retain(|id| *id != old.id);
            self.rows
                .retain(|row| row.correlation != Id::Submission(old.id));
        }
    }

    fn preview_steering(&mut self, entry: &Submission, head: bool) {
        use e_runtime::prompt_queue::PromptDelivery;
        let Some(inline) = &mut self.inline else {
            return;
        };
        if entry.delivery != PromptDelivery::Asap
            || entry.record.is_some()
            || (entry.display.is_some() && entry.phase != SubmissionPhase::Interrupting)
            || matches!(
                entry.phase,
                SubmissionPhase::Failed | SubmissionPhase::Uncertain
            )
        {
            return;
        }
        if !inline.steering.contains(&entry.id) {
            // Idle Enter uses Asap too. Skip its transient enqueue.
            if head
                && entry.phase == SubmissionPhase::Queued
                && !self.turn
                && self.response == ResponsePhase::Idle
            {
                return;
            }
            inline.steering.push(entry.id);
        }
        let id = Id::Submission(entry.id);
        if let Some(at) = self.locate(&id) {
            if matches!(&self.rows[at].item, Item::User(text) if text != &entry.text) {
                *self.rows[at].change() = Item::User(entry.text.clone());
            }
        } else {
            self.push(id, Item::User(entry.text.clone()), false);
        }
    }

    pub fn submissions(&mut self, entries: Vec<Submission>) {
        self.retire_previews(&entries);
        let tr = self.presentation.translate;
        if entries
            .first()
            .is_some_and(|entry| self.queue.first().is_none_or(|old| entry.id != old.id))
        {
            self.result = crate::conversation::Status::Idle;
        }
        for (index, entry) in entries.iter().enumerate() {
            self.preview_steering(entry, index == 0);
            let Some(display) = &entry.display else {
                continue;
            };
            let old = self
                .queue
                .iter()
                .find(|old| old.id == entry.id)
                .and_then(|old| old.display.clone());
            if old.is_none() && self.locate(&Id::Submission(entry.id)).is_none() {
                let item = if entry.record.is_some() {
                    Item::submitted(entry.text.clone())
                } else {
                    Item::User(entry.text.clone())
                };
                self.push(Id::Submission(entry.id), item, false);
            }
            if let Some(notice) = &display.notice
                && old.as_ref().and_then(|d| d.notice.as_ref()) != Some(notice)
            {
                if notice.text == e_runtime::prompt::REFRESH_NOTICE {
                    self.fixed(Item::Notice(
                        tr(
                            "提示词配置已更新，Agent 已重新启动",
                            e_runtime::prompt::REFRESH_NOTICE,
                        )
                        .into(),
                    ));
                } else {
                    self.rows.push_back(Row::new(
                        self.scope.history(notice.sequence),
                        Id::Fixed,
                        Item::Notice(notice.text.clone()),
                    ));
                }
            }
            if let Some(error) = &display.failure
                && old.as_ref().and_then(|d| d.failure.as_ref()) != Some(error)
            {
                let item = if entry.phase == SubmissionPhase::Uncertain {
                    Item::TurnOutcome(
                        tr(
                            "上次消息可能已送达，请核对会话后再发送。",
                            "Your last message may have arrived. Check the conversation before sending again.",
                        )
                        .into(),
                    )
                } else {
                    let detail = (self.presentation.session_failure)(error);
                    let prefix = tr("发送失败：", "Send failed: ");
                    Item::Failure {
                        text: format!("{prefix}{detail}"),
                        code: None,
                    }
                };
                self.result = crate::conversation::Status::Failed;
                if let Some(inline) = &mut self.inline {
                    inline.steering.retain(|id| *id != entry.id);
                    if let Some(at) = self.locate(&Id::Submission(entry.id)) {
                        self.rows[at].correlation = Id::Fixed;
                    }
                }
                self.put(Id::SubmissionFailure(entry.id), item, false);
            }
        }
        for old in &self.queue {
            if old.display.as_ref().is_some_and(|display| {
                display.failure.is_none() && display.progress != SubmissionProgress::Sending
            }) && !entries.iter().any(|entry| entry.id == old.id)
            {
                self.rows.push_back(Row::new(
                    self.scope.local(),
                    Id::Fixed,
                    Item::Notice(tr("已取消排队的消息", "Queued message canceled").into()),
                ));
            }
        }
        self.queue = entries;
        self.dirty();
    }

    pub fn echo(&mut self, submission: u64, record: TimelineRecord) {
        let id = Id::Submission(submission);
        let TimelineFact::UserMessage {
            text, source_kind, ..
        } = record.fact
        else {
            return self.append(record);
        };
        self.failures = Failures::default();
        let existing = self.locate(&id);
        if let Some(index) = existing {
            if source_kind.as_deref() == Some("skill-invocation")
                && let Item::Skill { original, .. } = self.rows[index].change()
            {
                *original = text;
                self.dirty();
            }
        } else {
            self.push(id, Item::submitted(text), false);
            self.dirty();
        }
        if let Some(inline) = &mut self.inline
            && source_kind.as_deref() == Some("user")
            && let Some(index) = existing
            && self.rows[index].correlation == Id::Submission(submission)
        {
            // The row key survives settlement. A duplicate or replayed echo
            // cannot restart a receipt once this correlation has closed.
            self.rows[index].correlation = Id::Fixed;
            inline.steering.retain(|id| *id != submission);
            if !self.restoring
                && !self.replaying
                && self
                    .rows
                    .iter()
                    .rposition(|r| matches!(r.item, Item::User(_)))
                    == Some(index)
            {
                inline.unanswered_echo = Some(submission);
            }
            self.dirty();
        }
    }

    fn put(&mut self, id: Id, mut item: Item, done: bool) {
        if let Some(index) = self.locate(&id) {
            let row = &mut self.rows[index];
            let old = row.change();
            if let (Item::Thinking(previous), Item::Thinking(next)) = (&*old, &mut item) {
                next.timing = previous.timing;
            }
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
                if timing.active()
                    && (!previous.active()
                        || matches!(
                            (*previous, *timing),
                            (ActivityTiming::Preparing, ActivityTiming::Running(_))
                        ))
                {
                    self.response.tool_started();
                }
                if new.is_none() {
                    *new = kept.take();
                }
                if let ActivityTiming::Running(start) = *previous {
                    if timing.active() {
                        *timing = *previous;
                    } else if !self.restoring {
                        *timing = ActivityTiming::Finished(start.elapsed());
                    }
                }
            }
            *old = item;
            row.correlation = if done { Id::Fixed } else { id };
        } else {
            if matches!(&item, Item::Tool { timing, .. } if timing.active()) {
                self.response.tool_started();
            }
            self.push(id, item, done);
        }
    }

    fn assistant(
        &mut self,
        (turn, step): (Option<u64>, Option<u64>),
        thinking: bool,
        text: String,
        done: bool,
        saved_sequence: Option<u64>,
        time_ms: Option<u64>,
    ) {
        if text.is_empty() {
            return;
        }
        let id = Id::Stream(turn, step, thinking);
        // A completion or suffix of an answer already visible at entry is not
        // the first text of a new reply. Preserve event order within a batch.
        let existing = if !done || self.inline.is_some() {
            self.locate(&id)
        } else {
            None
        };
        if !thinking
            && let Some(inline) = &mut self.inline
            && inline.unanswered_echo.is_some()
            && !text.trim().is_empty()
            && !existing.is_some_and(
                |at| matches!(&self.rows[at].item, Item::Answer(a) if !a.text.trim().is_empty()),
            )
        {
            inline.unanswered_echo = None;
        }
        if !done
            && let Some(index) = existing
            && self.rows[index].correlation == id
            && let Item::Answer(Answer { text: body, .. })
            | Item::Thinking(Thought { text: body, .. }) = self.rows[index].change()
        {
            body.push_str(&text);
            return;
        }
        if !thinking {
            let answered = done && !text.trim().is_empty();
            self.pending_answer = (answered && !self.restoring).then(|| {
                if let Some(sequence) = saved_sequence
                    && self.inline.is_some()
                    && !self.replaying
                {
                    PendingAnswer::LiveBot(sequence)
                } else {
                    PendingAnswer::Projected
                }
            });
            if answered && (!self.restoring || self.inline.is_some()) {
                self.failures = Failures::default();
            }
        }
        self.put(
            id,
            if thinking {
                Item::Thinking(text.into())
            } else if done {
                Item::Answer(Answer {
                    saved_sequence,
                    completed: time_ms.and_then(self.presentation.completion_time),
                    ..text.into()
                })
            } else {
                Item::Answer(Answer::streaming(text))
            },
            done,
        );
    }

    fn call(&mut self, tool: ToolActivity) {
        let timing = match tool.state {
            ActivityState::Running | ActivityState::Waiting => {
                ActivityTiming::Running(Instant::now())
            }
            _ => ActivityTiming::Unknown,
        };
        let mut detail = tool::call(&tool, self.presentation.translate);
        let status = tool_status(tool.state);
        detail.facts = tool.metadata.as_ref().map_or_else(
            || ToolFacts {
                status,
                ..ToolFacts::default()
            },
            |meta| meta.facts(status),
        );
        if !self.restoring && !self.remote {
            detail.images = tool::images(&tool, self.presentation.image_path);
        }
        detail.succeeded = (self.remote || !self.restoring) && tool.state == ActivityState::Success;
        let mut label = tool.label;
        if let Some(operand) = tool
            .preview
            .as_ref()
            .and_then(|p| match &p.primary {
                e_runtime::tool_data::ToolPreviewPrimary::Locations { .. }
                    if !tool.summary.is_empty() =>
                {
                    Some(tool.summary.clone())
                }
                _ => p.primary.activity_operand(),
            })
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
        let tr = self.presentation.translate;
        let mut missing = Item::Tool {
            label: tr("工具", "Tool").into(),
            detail: ToolDetail::default(),
            timing: ActivityTiming::Unknown,
            snapshot: None,
        };
        let index = self.locate(&key);
        let item = match index {
            Some(index) => {
                let row = &mut self.rows[index];
                if !matches!(state, ActivityState::Running | ActivityState::Waiting) {
                    row.correlation = Id::Fixed;
                }
                row.change()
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
                *timing = duration.map_or(ActivityTiming::Unknown, ActivityTiming::Finished);
            }
            detail.restored = false;
            detail.facts.status = tool_status(state);
            detail.succeeded = (self.remote || !self.restoring) && state == ActivityState::Success;
            match state {
                ActivityState::Failure | ActivityState::Cancelled => {
                    let mut summary = label
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect::<String>();
                    let suffix = if state == ActivityState::Cancelled {
                        tr(" · 已取消", " · Canceled").to_owned()
                    } else if let Some(code) = metrics.and_then(|m| m.exit_code) {
                        format!("{} {code}", tr(" · 失败，退出码", " · Failed, exit code"))
                    } else {
                        tr(" · 失败", " · Failed").to_owned()
                    };
                    label.push_str(&suffix);
                    summary.push_str(&suffix);
                    if self.inline.is_some() {
                        summary = if state == ActivityState::Cancelled {
                            tr("工具执行已取消。", "Tool execution was canceled.")
                        } else {
                            tr(
                                "工具执行失败，未收到确认。",
                                "Tool execution failed without confirmation.",
                            )
                        }
                        .into();
                    }
                    self.failures.other = Some((state, summary));
                }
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
                patch.remote = detail.remote.take();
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
        if index.is_none() {
            self.push(key, missing, true);
        }
    }

    pub fn append(&mut self, record: TimelineRecord) {
        self.append_projected(record);
    }

    fn append_projected(&mut self, record: TimelineRecord) -> Option<u64> {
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
                    .find(|(_, row)| row.correlation == id)
                    .and_then(|(index, row)| match &row.item {
                        Item::Answer(Answer { text: body, .. })
                        | Item::Thinking(Thought {
                            text: body,
                            timing: ActivityTiming::Running(_),
                        }) if !body.trim().is_empty() => match self.pending_append {
                            Some((old, start)) => (old == index).then_some((index, start)),
                            None => Some((index, body.len())),
                        },
                        _ => None,
                    })
            }
            _ => None,
        };
        self.dirty();
        let activity = match &record.fact {
            TimelineFact::ToolCall(tool) | TimelineFact::SubagentStarted { activity: tool, .. }
                if self.remote =>
            {
                Some(tool.id.clone())
            }
            _ => None,
        };
        let completed = self.project(record.fact, record.sequence, record.time_ms);
        if let Some(activity) = activity
            && let Some(index) = self.locate(&Id::Activity(activity.clone()))
            && let Item::Tool { detail, .. } = &mut self.rows[index].item
        {
            detail.remote = Some(e_runtime::remote_resources::Occurrence::Timeline {
                sequence: record.sequence,
                activity,
            });
        }
        self.pending_append = append;
        completed
    }

    fn take_append(&mut self) -> Option<(usize, String)> {
        let (index, start) = self.pending_append.take()?;
        let (Item::Answer(Answer { text: body, .. }) | Item::Thinking(Thought { text: body, .. })) =
            &self.rows.get(index)?.item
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
        self.project(fact, None, None);
    }

    fn project(
        &mut self,
        fact: TimelineFact,
        sequence: Option<u64>,
        time_ms: Option<u64>,
    ) -> Option<u64> {
        use TimelineFact::*;
        let mut completed = None;
        let tr = self.presentation.translate;
        match &fact {
            RunStarted | UserMessage { .. } => {
                self.failures = Failures::default();
                self.cancellation = None;
            }
            ToolPreparation { state, .. }
                if !matches!(state, ActivityState::Running | ActivityState::Waiting)
                    && self.response == ResponsePhase::Tools =>
            {
                self.response = ResponsePhase::Output;
            }
            _ => {}
        }
        let before = self.response;
        self.response.observe(&fact);
        if matches!(
            &fact,
            AssistantMessage { .. }
                | RetryScheduled { .. }
                | RetryStarted { .. }
                | RetryProgress { .. }
        ) || matches!(&fact, AssistantChunk { text, .. } if !text.is_empty())
        {
            self.finish_thought(Instant::now());
        }
        if self.response != before {
            self.dirty();
        }
        match fact {
            ToolSnapshot { fact, snapshot } => {
                let id = match &*fact {
                    ToolCall(tool) | SubagentStarted { activity: tool, .. } => {
                        Some(tool.id.clone())
                    }
                    ToolResult { activity_id, .. }
                    | SubagentFinished {
                        id: activity_id, ..
                    } => Some(activity_id.clone()),
                    _ => None,
                };
                let key = id.map(Id::Activity);
                let existing = key.as_ref().and_then(|key| self.locate(key));
                let before = self.rows.len();
                self.fact(*fact);
                if let Some(snapshot) = self.snapshot(snapshot)
                    && let Some(index) =
                        existing.or_else(|| (self.rows.len() > before).then_some(before))
                    && let Item::Tool { snapshot: slot, .. } = &mut self.rows[index].item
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
                self.fixed(Item::Skill {
                    name,
                    message: String::new(),
                    original: text,
                });
            }
            UserMessage { text, .. } => self.fixed(Item::User(text)),
            AssistantChunk {
                text,
                reasoning,
                turn,
                step,
                ..
            } => {
                let streaming = self.response == ResponsePhase::Output
                    && !self.restoring
                    && !self.replaying
                    && text.is_empty()
                    && !reasoning.trim().is_empty();
                self.assistant((turn, step), true, reasoning, false, None, None);
                if streaming {
                    self.start_thought(turn, step);
                }
                self.assistant((turn, step), false, text, false, None, None);
            }
            AssistantMessage {
                saved_sequence,
                text,
                reasoning,
                turn,
                step,
                ..
            } => {
                self.assistant((turn, step), true, reasoning, true, None, None);
                self.assistant((turn, step), false, text, true, saved_sequence, time_ms);
            }
            TurnStart => {
                self.cancellation = None;
                self.turn = true;
                self.result = crate::conversation::Status::Idle;
                self.pending_answer = None;
            }
            TurnEnd {
                reason,
                error_message,
                error_code,
            } => {
                use e_runtime::agent::TurnStop;
                let stop = reason.as_deref().and_then(TurnStop::from_reason);
                let interrupted = matches!(stop, Some(TurnStop::Cancelled | TurnStop::Interrupted));
                let reply = self.finish_step(time_ms.filter(|_| interrupted));
                let clean = error_message.is_none() && error_code.is_none();
                // Pi ends a tool step before the model can answer in the next step.
                if matches!(reason.as_deref(), Some("toolUse" | "tool-use")) && clean {
                    return None;
                }
                let failure = std::mem::take(&mut self.failures).outcome(tr);
                let canceled = interrupted
                    || (stop.is_none()
                        && error_message.is_none()
                        && error_code.is_none()
                        && matches!(failure, Some((ActivityState::Cancelled, _))));
                let (diagnostic, code) = match error_message {
                    Some(message) => (Some(message), error_code),
                    None => (error_code, None),
                };
                let has_diagnostic = diagnostic.is_some();
                let outcome = diagnostic.or_else(|| {
                    let label = match stop? {
                        TurnStop::Cancelled | TurnStop::Interrupted => tr("已中断", "Interrupted"),
                        TurnStop::TokenLimit => {
                            tr("达到模型输出长度上限", "Model output limit reached")
                        }
                        TurnStop::RequestLimit => {
                            tr("达到本轮请求次数上限", "Turn request limit reached")
                        }
                        TurnStop::Refused => tr("模型拒绝了请求", "The model declined the request"),
                    };
                    Some(label.into())
                });
                let failed_tool = matches!(failure, Some((ActivityState::Failure, _)));
                let outcome = outcome.or_else(|| {
                    let (_, mut summary) = failure?;
                    if self.inline.is_some() {
                        return Some(summary);
                    }
                    summary.push_str(tr(
                        "。本轮没有收到回复。点击对应工具行查看执行详情。",
                        ". No reply was received this turn. Click the tool row for details.",
                    ));
                    Some(summary)
                });
                if let Some(text) = outcome {
                    self.result = if canceled {
                        crate::conversation::Status::Idle
                    } else {
                        crate::conversation::Status::Failed
                    };
                    if canceled && matches!(self.cancellation.take(), Some(Cancellation::Retry)) {
                        return None;
                    }
                    if canceled {
                        self.cancellation = sequence.map(Cancellation::Turn);
                    }
                    let item = if !canceled && (has_diagnostic || failed_tool) {
                        Item::Failure { text, code }
                    } else {
                        Item::TurnOutcome(text)
                    };
                    self.push(sequence.map_or(Id::Fixed, Id::TurnEnd), item, false);
                    self.dirty();
                } else if clean
                    && matches!(reason.as_deref(), Some("stop" | "completed" | "end_turn"))
                {
                    completed = reply;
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
                        ActivityTiming::Preparing
                    } else {
                        ActivityTiming::Unknown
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
                    timing: ActivityTiming::Running(Instant::now()),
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
            RetryScheduled { ref id, .. }
            | RetryStarted { ref id, .. }
            | RetryProgress { ref id, .. }
            | RetryPaused { ref id, .. }
            | RetryFinished { ref id, .. } => {
                let mut covered = match &fact {
                    RetryScheduled {
                        covered_turn_end, ..
                    }
                    | RetryProgress {
                        covered_turn_end, ..
                    }
                    | RetryFinished {
                        covered_turn_end, ..
                    } => *covered_turn_end,
                    _ => None,
                };
                let key = Id::Retry(id.clone());
                let mut status = self
                    .locate(&key)
                    .and_then(|i| match &self.rows[i].item {
                        Item::Status(s) => Some(s.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| Status::new(Phase::Active, None));
                let retry = status.retry.get_or_insert_default();
                let previous = retry.wait.take();
                let (phase, reason) = match fact {
                    RetryScheduled {
                        retry: n,
                        max_retries,
                        delay_ms,
                        reason,
                        ..
                    } => {
                        retry.wait = previous
                            .filter(|(_, delay)| {
                                retry.attempt == Some(n)
                                    && delay_ms.is_none_or(|ms| *delay == Duration::from_millis(ms))
                            })
                            .or_else(|| {
                                let delay = Duration::from_millis(delay_ms?);
                                Some((Instant::now().checked_add(delay)?, delay))
                            });
                        retry.attempt = Some(n);
                        retry.maximum = max_retries.or(retry.maximum);
                        (Phase::Active, reason)
                    }
                    RetryStarted {
                        retry: n, reason, ..
                    } => {
                        retry.attempt = Some(n);
                        (Phase::Active, reason)
                    }
                    RetryProgress {
                        state,
                        retry: n,
                        max_retries,
                        remaining_secs,
                        reason,
                        ..
                    } => {
                        retry.attempt = Some(n);
                        retry.maximum = Some(max_retries);
                        let phase = match state {
                            ActivityState::Waiting => {
                                retry.wait = remaining_secs.and_then(|s| {
                                    let delay = Duration::from_secs(s);
                                    Some((Instant::now().checked_add(delay)?, delay))
                                });
                                Phase::Active
                            }
                            ActivityState::Running => Phase::Active,
                            ActivityState::Success => Phase::Success,
                            ActivityState::Failure => Phase::Failure,
                            ActivityState::Cancelled => Phase::Cancelled,
                        };
                        (phase, reason)
                    }
                    RetryPaused { reason, .. } => (Phase::Stopped, reason),
                    RetryFinished {
                        outcome, reason, ..
                    } => (
                        match outcome {
                            LifecycleOutcome::Success => Phase::Success,
                            LifecycleOutcome::Failure => Phase::Failure,
                            LifecycleOutcome::Cancelled => Phase::Cancelled,
                        },
                        reason,
                    ),
                    _ => unreachable!(),
                };
                if phase == Phase::Cancelled {
                    match self.cancellation.take() {
                        Some(Cancellation::Turn(seq)) => covered = covered.or(Some(seq)),
                        _ if self.turn => self.cancellation = Some(Cancellation::Retry),
                        _ => {}
                    }
                }
                if let Some(seq) = covered
                    && let Some(index) = self.locate(&Id::TurnEnd(seq))
                {
                    self.rows.remove(index);
                }
                if let Some(reason) = reason {
                    status.reason = reason;
                }
                status.phase = if self.restoring && phase == Phase::Active {
                    Phase::Unconfirmed
                } else {
                    phase
                };
                self.put(
                    key,
                    Item::Status(status),
                    !matches!(phase, Phase::Active | Phase::Stopped),
                );
            }
            CompactionStarted { id, .. } | AutoCompactionStarted { id } => {
                self.compacting = Some(id.clone());
                let phase = if self.restoring {
                    Phase::Unconfirmed
                } else {
                    Phase::Active
                };
                self.put(
                    Id::Compaction(id),
                    Item::Status(Status::new(phase, None)),
                    false,
                );
            }
            CompactionSummary { summary, .. } | GoalChanged { summary } => self.notice(summary),
            Custom {
                summary: Some(summary),
                ..
            } if !summary.trim().is_empty() => {
                self.notice(summary.trim().to_owned());
            }
            CompactionFinished { id, error, .. } | AutoCompactionFinished { id, error } => {
                if self.compacting.as_ref() == Some(&id) {
                    self.compacting = None;
                }
                let phase = if error.is_some() {
                    Phase::Failure
                } else {
                    Phase::Success
                };
                self.put(
                    Id::Compaction(id),
                    Item::Status(Status::new(phase, error)),
                    true,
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
            ModeChanged { mode } | SessionState { state: mode } => self.notice(mode),
            _ => {}
        }
        if self.thinking.is_some() && (self.response != ResponsePhase::Output || self.compacting())
        {
            self.finish_thought(Instant::now());
        }
        completed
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
    fn tr(_: &'static str, en: &'static str) -> &'static str {
        en
    }

    #[test]
    fn callback_kind_follows_task_identity_even_without_a_log() {
        let task = |id: &str, command| ChildTaskStatus {
            group: None,
            watch_target: None,
            task: id.into(),
            label: "Task".into(),
            backend: e_runtime::BackendId::Pi,
            model: None,
            command_log: None,
            worktree_branch: None,
            started_unix_ms: 1,
            retrying: false,
            command,
            finished_unix_ms: Some(2),
        };
        let tasks = [task("agent", false), task("command", true)];
        let result = |id: &str, command_log| TaskReturn {
            redacted_command: false,
            task: id.into(),
            batch: Some("batch".into()),
            label: "Task".into(),
            succeeded: true,
            first_line: None,
            command_log,
        };
        let mut transcript = Transcript::default();
        transcript.callback(vec![result("command", None), result("agent", None)], &tasks);
        assert!(matches!(
            transcript.rows[0].item,
            Item::ChildResult {
                command: true,
                command_log: None,
                ..
            }
        ));
        assert!(matches!(
            transcript.rows[1].item,
            Item::ChildResult { command: false, .. }
        ));
        assert!(matches!(
            callback_result(result("history", Some("test.log".into())), &[]),
            Item::ChildResult { command: true, .. }
        ));
    }

    #[test]
    fn callback_replay_keeps_one_return_per_task_and_visitor_copy_private() {
        let result = |id: &str| TaskReturn {
            redacted_command: false,
            task: id.into(),
            batch: Some(id.into()),
            label: "private label".into(),
            succeeded: false,
            first_line: Some("private result".into()),
            command_log: Some("private.log".into()),
        };
        let mut transcript = Transcript::remote("conversation", "stream", None);
        transcript.history(
            vec![HistoryEntry {
                sequence: 2,
                fact: HistoryFact::CallbackBatch(vec![result("one")]),
            }],
            true,
        );
        transcript.history(
            vec![HistoryEntry {
                sequence: 1,
                fact: HistoryFact::User("Only summarize".into()),
            }],
            false,
        );
        transcript.replaying = true;
        transcript.callback(vec![result("one")], &[]);
        transcript.callback(vec![result("two")], &[]);
        let items: Vec<_> = transcript.rows.iter().map(|row| &row.item).collect();
        assert!(matches!(items.as_slice(), [Item::User(text), _, _] if text == "Only summarize"));
        for (item, id) in items[1..].iter().zip(["one", "two"]) {
            assert!(matches!(item, Item::ChildResult {
                task: Some(task), batch: Some(batch), label, succeeded: false,
                summary, command: true, command_log: None, ..
            } if task == id && batch == id && label == "Task" && summary.is_empty()));
        }
        assert_eq!(transcript.result, crate::conversation::Status::Idle);
    }

    #[test]
    fn native_turn_stops_have_one_explanation_but_success_is_quiet() {
        for reason in [
            "interrupted",
            "max_tokens",
            "max_turn_requests",
            "refusal",
            "end_turn",
        ] {
            let mut t = Transcript::default();
            t.fact(TimelineFact::TurnStart);
            t.fact(TimelineFact::TurnEnd {
                reason: Some(reason.into()),
                error_code: None,
                error_message: None,
            });
            let items = t.items();
            assert_ne!(t.result, crate::conversation::Status::Unread);
            if reason == "end_turn" {
                assert!(items.is_empty());
            } else {
                assert!(matches!(items.as_slice(), [Item::TurnOutcome(text)] if !text.is_empty()));
            }
        }
    }

    #[test]
    fn unanswered_tool_failure_is_not_a_completed_reply() {
        let mut t = Transcript::default();
        for (step, expected) in [
            (Some("toolUse"), crate::conversation::Status::Failed),
            (Some("tool-use"), crate::conversation::Status::Unread),
            (None, crate::conversation::Status::Failed),
            (None, crate::conversation::Status::Unread),
        ] {
            t.fact(TimelineFact::TurnStart);
            t.fact(TimelineFact::ToolResult {
                activity_id: "command".into(),
                state: ActivityState::Failure,
                output: String::new(),
                output_truncated: false,
                execution_metrics: Some(ToolExecutionMetrics {
                    exit_code: Some(127),
                    duration_ms: None,
                    output_lines: Some(1),
                    output_lines_truncated: false,
                    started_unix_ms: None,
                    ended_unix_ms: None,
                }),
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: vec![],
            });
            if let Some(reason) = step {
                t.fact(TimelineFact::TurnEnd {
                    reason: Some(reason.into()),
                    error_message: None,
                    error_code: None,
                });
                assert_eq!(t.result, crate::conversation::Status::Idle);
                assert!(matches!(
                    t.items().last(),
                    Some(Item::Tool { label, .. }) if label.contains("127")
                ));
                t.fact(TimelineFact::TurnStart);
            }
            if expected == crate::conversation::Status::Unread {
                t.assistant((None, None), false, "recovered".into(), true, None, None);
            }
            t.fact(TimelineFact::TurnEnd {
                reason: Some("stop".into()),
                error_message: None,
                error_code: None,
            });
            assert_eq!(t.result, expected, "{step:?}");
            match t.items().last() {
                Some(Item::Failure { text, .. }) => {
                    assert_eq!(expected, crate::conversation::Status::Failed);
                    assert!(text.contains("127"));
                }
                _ => assert_ne!(expected, crate::conversation::Status::Failed),
            }
        }
    }

    #[test]
    fn cancelled_retry_replaces_only_its_own_turn_outcomes() {
        for retry_first in [true, false] {
            check_cancelled_retry(retry_first);
        }
    }

    fn check_cancelled_retry(retry_first: bool) {
        use TimelineFact::*;
        let mut t = Transcript::default();
        let end = |sequence, reason: &str, error: &str| TimelineRecord {
            sequence: Some(sequence),
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TurnEnd {
                reason: Some(reason.into()),
                error_message: Some(error.into()),
                error_code: None,
            },
        };
        t.append(end(1, "error", "ECONNRESET"));
        for retry in 1..=3 {
            t.fact(TurnStart);
            t.append(end(retry + 1, "error", "ECONNRESET"));
            t.fact(RetryScheduled {
                id: "r".into(),
                retry,
                max_retries: Some(3),
                delay_ms: None,
                reason: Some("ECONNRESET".into()),
                step: None,
                covered_turn_end: Some(retry + 1),
            });
            t.fact(RetryStarted {
                id: "r".into(),
                retry,
                step: None,
                reason: None,
            });
        }
        t.fact(TurnStart);
        let cancel = RetryFinished {
            id: "r".into(),
            outcome: LifecycleOutcome::Cancelled,
            reason: None,
            covered_turn_end: None,
        };
        let aborted = end(5, "aborted", "Request was aborted");
        if retry_first {
            t.fact(cancel);
            t.append(aborted);
        } else {
            t.append(aborted);
            t.fact(cancel);
        }
        let items = t.items();
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], Item::Failure { text, .. } if text == "ECONNRESET"));
        assert!(
            matches!(&items[1], Item::Status(s) if s.phase == Phase::Cancelled
            && s.text(Instant::now(), tr).0.as_deref() == Some("3/3"))
        );
    }

    #[test]
    fn status_rows_keep_position_and_retry_metadata_across_turn_end() {
        use TimelineFact::*;
        let mut t = Transcript::default();
        t.fact(AutoCompactionStarted { id: "a".into() });
        t.fact(RetryScheduled {
            id: "a".into(),
            retry: 2,
            max_retries: Some(5),
            delay_ms: Some(15000),
            reason: Some("timeout".into()),
            step: None,
            covered_turn_end: None,
        });
        let Item::Status(waiting) = &t.rows[1].item else {
            panic!()
        };
        let (deadline, _) = waiting.retry.as_ref().unwrap().wait.unwrap();
        let (count, info) = waiting.text(deadline - Duration::from_millis(13_900), tr);
        assert_eq!(count.as_deref(), Some("2/5"));
        assert!(info.contains("00:14") && info.ends_with("timeout"));
        t.fact(AutoCompactionFinished {
            id: "a".into(),
            error: None,
        });
        t.fact(RetryStarted {
            id: "a".into(),
            retry: 2,
            step: None,
            reason: None,
        });
        let Item::Status(running) = &t.rows[1].item else {
            panic!()
        };
        assert_eq!(running.text(Instant::now(), tr).1, "timeout");
        t.fact(TurnEnd {
            reason: None,
            error_code: None,
            error_message: None,
        });
        t.fact(RetryFinished {
            id: "a".into(),
            outcome: LifecycleOutcome::Success,
            reason: None,
            covered_turn_end: None,
        });
        let items = t.items();
        let [Item::Status(compact), Item::Status(retry)] = items.as_slice() else {
            panic!()
        };
        assert_eq!(compact.phase, Phase::Success);
        assert_eq!(
            retry.text(Instant::now(), tr),
            (Some("2/5".into()), tr("重试成功", "Retry succeeded").into())
        );
    }

    #[test]
    fn scoped_owners_survive_enrichment_but_not_binding_reuse() {
        let binding = |epoch| Some(Binding { instance: 3, epoch });
        let mut transcript = Transcript::remote("chat", "stream", binding(1));
        let history = |sequence| HistoryEntry {
            sequence,
            fact: HistoryFact::Assistant {
                text: "same".into(),
                completed_unix_ms: None,
                interrupted: false,
            },
        };
        transcript.history(vec![history(2)], true);
        let chunk = || TimelineFact::AssistantChunk {
            text: "sa".into(),
            reasoning: String::new(),
            turn: Some(1),
            step: Some(1),
            usage: None,
        };
        transcript.fact(chunk());
        let answer = transcript.rows[1].key.clone();
        let version = transcript.rows[1].revision;
        transcript.fact(TimelineFact::AssistantMessage {
            saved_sequence: None,
            text: "same".into(),
            reasoning: String::new(),
            content: vec![],
            turn: Some(1),
            step: Some(1),
            usage: None,
        });
        transcript.history(vec![history(1)], false);
        assert_eq!(transcript.rows[0].key.history_sequence(), Some(1));
        assert_eq!(transcript.rows[1].key.history_sequence(), Some(2));
        assert_eq!(transcript.rows[2].key, answer);
        assert!(transcript.rows[2].revision > version);
        assert!(matches!(&transcript.rows[2].item, Item::Answer(body) if body.text == "same"));
        let prepare = || TimelineFact::ToolPreparation {
            id: "call".into(),
            name: "read".into(),
            received_chars: 3,
            state: ActivityState::Running,
        };
        transcript.fact(prepare());
        let tool = transcript.rows[3].key.clone();
        transcript.append(TimelineRecord {
            sequence: Some(12),
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::ToolCall(ToolActivity {
                metadata: None,
                id: "call".into(),
                capability: ToolCapability::Read,
                label: "read".into(),
                summary: String::new(),
                state: ActivityState::Running,
                reference: None,
                items: vec![],
                preview: None,
            }),
        });
        transcript.fact(TimelineFact::ToolResult {
            activity_id: "call".into(),
            output: "body".into(),
            state: ActivityState::Success,
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: None,
            mutation_hunks: vec![],
        });
        assert_eq!(transcript.rows[3].key, tool);
        let Item::Tool { detail, .. } = &transcript.rows[3].item else {
            panic!("missing completed tool")
        };
        assert!(detail.raw.contains("body") && detail.succeeded);
        assert_eq!(
            detail.remote,
            Some(e_runtime::remote_resources::Occurrence::Timeline {
                sequence: Some(12),
                activity: "call".into(),
            })
        );
        transcript.rebind(binding(2));
        transcript.fact(chunk());
        transcript.fact(prepare());
        assert_eq!(transcript.rows.len(), 6);
        assert_ne!(transcript.rows[4].key, answer);
        assert_ne!(transcript.rows[5].key, tool);
        let keys: std::collections::HashSet<_> =
            transcript.rows.iter().map(|row| &row.key).collect();
        assert_eq!(keys.len(), transcript.rows.len());
    }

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
        let (mut resets, mut materialized, mut suffixes) = (0, 0, 0);
        use crate::conversation::transcript::{Applied, Index};
        let mut view = Vec::new();
        let mut index = Index::default();
        let mut publish = |t: &mut Transcript| {
            let batch = t.publish(false);
            resets += usize::from(batch.reset());
            materialized += batch.materialized();
            match index.apply(&mut view, batch) {
                Applied::Suffix(_) => suffixes += 1,
                Applied::Changed { .. } => (),
                _ => panic!("ordered projector update rejected"),
            }
            assert!(view.iter().eq(t.rows.iter().map(|r| &r.item)));
            for (i, row) in t.rows.iter().enumerate() {
                assert_eq!(index.position(&row.key), Some(i));
                assert_eq!(index.stamp(i).unwrap().revision, row.revision);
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
        assert_eq!((resets, materialized, suffixes), (1, 55, 12));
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
                timing: ActivityTiming::Finished(_),
                ..
            }
        ));
        eprintln!("scrollback-v1 resets={resets} materialized={materialized} suffixes={suffixes}");
    }

    #[test]
    fn clipping_retires_deferred_work_and_anchors_to_the_surviving_successor() {
        use crate::conversation::transcript::{Applied, Index};
        let mut t = Transcript::new("chat", "stream", None);
        let mut index = Index::default();
        let mut items = Vec::new();
        t.history(
            (1..=MAX_ITEMS as u64)
                .map(|sequence| HistoryEntry {
                    sequence,
                    fact: HistoryFact::User("same".into()),
                })
                .collect(),
            true,
        );
        index.apply(&mut items, t.publish(false));
        let delayed = index.source(0);
        let successor = index.source(1);
        let anchor = index.anchor(0);
        t.notice("new tail".into());
        let batch = t.publish(false);
        assert!(!batch.reset() && !batch.older);
        assert_eq!(batch.materialized(), 2);
        assert!(matches!(
            index.apply(&mut items, batch),
            Applied::Changed { .. }
        ));
        assert!(matches!(items.first(), Some(Item::Notice(_))));
        assert_eq!(index.current(delayed), None);
        assert_eq!(index.position(&t.scope.history(1)), None);
        assert_eq!(anchor.restore(&index), Some(1));
        assert_eq!(index.current(successor), Some(1));
        assert_eq!(items.len(), MAX_ITEMS + 1);
    }

    #[test]
    fn markdown_block_hands_the_wait_to_tool_progress_without_an_extra_row() {
        use TimelineFact::*;
        let mut t = Transcript::default();
        t.fact(TurnStart);
        t.fact(AssistantChunk {
            text: "**Checking**".into(),
            reasoning: String::new(),
            turn: Some(1),
            step: Some(0),
            usage: None,
        });
        assert!(!t.responding());
        t.fact(AwaitingModel);
        assert!(t.responding());
        t.fact(ToolPreparation {
            id: "read".into(),
            name: "read".into(),
            received_chars: 8,
            state: ActivityState::Running,
        });
        t.fact(AssistantMessage {
            saved_sequence: None,
            text: "**Checking**".into(),
            reasoning: String::new(),
            content: vec![],
            turn: Some(1),
            step: Some(0),
            usage: None,
        });
        t.fact(AwaitingModel);
        assert!(!t.responding());
        t.fact(CommandStarted {
            id: "read".into(),
            name: "read".into(),
            args: None,
        });
        t.fact(CommandFinished {
            id: "read".into(),
            success: true,
            text: None,
        });
        assert!(t.responding());
        assert_eq!(t.items().len(), 2);
        t.fact(RunFinished);
        assert!(!t.responding());
    }

    #[test]
    fn parallel_commands_replace_response_wait_without_a_turn_start() {
        let mut t = Transcript::default();
        assert!(!t.responding());
        t.running();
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
            t.items().as_slice(),
            [
                Item::Tool {
                    timing: ActivityTiming::Running(_),
                    ..
                },
                Item::Tool {
                    timing: ActivityTiming::Finished(_),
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
        t.running();
        assert!(!t.responding());
        t.fact(TimelineFact::RunFinished);
        t.running();
        assert!(!t.responding());
        t.idle();
        t.running();
        assert!(t.responding());
    }

    #[test]
    fn custom_summaries_are_notices_not_replies_or_failures() {
        let mut transcript = Transcript::default();
        for summary in [Some("Extension ready"), Some(" \n\t"), None] {
            transcript.append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact: TimelineFact::Custom {
                    namespace: "example".into(),
                    kind: Some("unknown".into()),
                    summary: summary.map(str::to_owned),
                },
            });
        }
        assert!(
            matches!(transcript.items().as_slice(), [Item::Notice(text)] if text == "Extension ready")
        );
    }

    #[test]
    fn streaming_thought_follows_live_chunks_and_stops_at_the_next_action() {
        use super::super::{Applied, Index};
        use TimelineFact::*;
        let chunk = |text: &str, reasoning: &str| TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: AssistantChunk {
                text: text.into(),
                reasoning: reasoning.into(),
                turn: Some(1),
                step: Some(0),
                usage: None,
            },
        };
        let mut t = Transcript::default();
        let mut index = Index::default();
        let mut items = Vec::new();
        t.fact(TurnStart);
        t.append(chunk("", "first"));
        index.apply(&mut items, t.publish(false));
        let Item::Thinking(Thought {
            timing: ActivityTiming::Running(start),
            ..
        }) = items[0]
        else {
            panic!("live reasoning must start the clock");
        };
        assert!(!t.responding());
        t.append(chunk("", " more"));
        assert!(matches!(
            index.apply(&mut items, t.publish(false)),
            Applied::Suffix(0)
        ));
        assert!(
            matches!(&items[0], Item::Thinking(t) if t.timing == ActivityTiming::Running(start))
        );
        t.fact(CommandStarted {
            id: "a".into(),
            name: "read".into(),
            args: None,
        });
        index.apply(&mut items, t.publish(false));
        assert!(matches!(
            &items[0],
            Item::Thinking(Thought {
                timing: ActivityTiming::Finished(_),
                ..
            })
        ));

        for replaying in [true, false] {
            let mut t = Transcript {
                replaying,
                ..Default::default()
            };
            let mut index = Index::default();
            let mut items = Vec::new();
            t.fact(TurnStart);
            t.append(chunk("", "reason"));
            index.apply(&mut items, t.publish(false));
            assert_eq!(
                items.iter().position(Item::is_streaming_thought),
                (!replaying).then_some(0)
            );
            t.append(chunk("answer", ""));
            index.apply(&mut items, t.publish(false));
            assert_eq!(items.iter().position(Item::is_streaming_thought), None);
        }
    }

    #[test]
    fn completed_and_restored_reasoning_never_start_a_working_indicator() {
        use super::super::Index;
        use TimelineFact::*;
        let mut t = Transcript::default();
        let mut index = Index::default();
        let mut items = Vec::new();
        t.fact(TurnStart);
        let chunk = || AssistantChunk {
            text: String::new(),
            reasoning: "plan".into(),
            turn: Some(1),
            step: Some(0),
            usage: None,
        };
        t.restoring = true;
        t.fact(chunk());
        t.finish_restore();
        index.apply(&mut items, t.publish(false));
        assert!(matches!(&items[0], Item::Thinking(t) if t.timing == ActivityTiming::Unknown));
        t.fact(chunk());
        index.apply(&mut items, t.publish(false));
        let Item::Thinking(Thought {
            timing: ActivityTiming::Running(start),
            ..
        }) = items[0]
        else {
            panic!("live reasoning must start the clock");
        };
        let observed = Duration::from_millis(2460);
        t.finish_thought(start + observed);
        t.fact(AssistantMessage {
            saved_sequence: None,
            text: String::new(),
            reasoning: "plan".into(),
            turn: Some(1),
            step: Some(0),
            content: vec![],
            usage: None,
        });
        index.apply(&mut items, t.publish(false));
        assert!(
            matches!(&items[0], Item::Thinking(t) if t.timing == ActivityTiming::Finished(observed))
        );
        assert_eq!(
            serde_json::to_value(&items[0]).unwrap(),
            serde_json::json!({"Thinking":"plan"})
        );
        t.fact(chunk());
        t.idle();
        index.apply(&mut items, t.publish(false));
        assert!(matches!(
            &items[0],
            Item::Thinking(Thought {
                timing: ActivityTiming::Finished(_),
                ..
            })
        ));
    }

    #[test]
    fn workspace_bot_dispatches_keep_history_keys_and_ignore_foreign_or_remote_rows() {
        use e_runtime::{bot::SessionLink, shared_session::Route, BackendId};
        let link = SessionLink {
            owner: "bot".into(),
            target: "peer".into(),
            title: "same".into(),
            cwd: "workspace".into(),
            route: Route {
                backend: BackendId::Pi,
                model: None,
            },
        };
        let older = || {
            vec![
                HistoryEntry {
                    sequence: 1,
                    fact: HistoryFact::User("same".into()),
                },
                HistoryEntry {
                    sequence: 2,
                    fact: HistoryFact::BotDispatch(link.clone()),
                },
            ]
        };
        let mut local = Transcript::new("bot", "stream", None);
        local.history(
            vec![HistoryEntry {
                sequence: 3,
                fact: HistoryFact::Assistant {
                    text: "same".into(),
                    completed_unix_ms: None,
                    interrupted: false,
                },
            }],
            true,
        );
        for sequence in 4..=70 {
            local.bot_dispatch(sequence, link.clone());
        }
        local.bot_dispatch(70, link.clone());
        local.notice("later".into());
        local.history(older(), false);
        let rows = local.items();
        assert!(
            matches!(&rows[..3], [Item::User(_), Item::BotDispatch(old), Item::Answer(_)] if *old == link)
        );
        assert!(matches!(rows.last(), Some(Item::Notice(text)) if text == "later"));
        let ids = local
            .rows
            .iter()
            .filter(|r| matches!(r.item, Item::BotDispatch(_)))
            .map(|r| r.key.history_sequence().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, std::iter::once(2).chain(4..=70).collect::<Vec<_>>());
        for mut other in [
            Transcript::new("other", "stream", None),
            Transcript::remote("bot", "remote", None),
        ] {
            other.history(older(), false);
            other.bot_dispatch(3, link.clone());
            assert!(matches!(other.items().as_slice(), [Item::User(_)]));
        }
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
        t.items();
        t.append(chunk(" 中"));
        t.append(chunk("文"));
        assert_eq!(t.take_append(), Some((1, " 中文".into())));
        t.append(chunk("!"));
        t.notice("other".into());
        assert_eq!(t.take_append(), None);
        assert!(
            matches!(t.items().as_slice(), [Item::Notice(_), Item::Answer(s), Item::Notice(n)] if s.text == "first 中文!" && n == "other")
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
        let items = transcript.items();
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
    fn failed_head_is_not_work_but_uncertain_delivery_still_blocks() {
        use e_runtime::{
            prompt_queue::PromptDelivery,
            shared_session::{Route, SubmissionDisplay},
            BackendId,
        };
        let mut t = Transcript::default();
        let mut entry = Submission {
            id: 8,
            route: Route {
                backend: BackendId::Cursor,
                model: None,
            },
            delivery: PromptDelivery::Asap,
            text: "sum".into(),
            record: None,
            phase: SubmissionPhase::Failed,
            agent_transition: false,
            display: Some(SubmissionDisplay {
                progress: SubmissionProgress::Starting,
                notice: None,
                failure: Some("拒绝".into()),
            }),
        };
        let queued = Submission {
            id: 9,
            display: None,
            phase: SubmissionPhase::Queued,
            ..entry.clone()
        };
        t.submissions(vec![entry.clone(), queued]);
        assert!(!t.busy() && !t.blocked());
        assert_eq!(t.cancel_trust(7), None);
        assert_eq!(t.cancel_trust(8).as_deref(), Some("sum"));
        assert_eq!(t.result, crate::conversation::Status::Idle);
        entry.phase = SubmissionPhase::Uncertain;
        entry.display.as_mut().unwrap().failure = Some("delivery: cause".into());
        t.submissions(vec![entry]);
        assert!(t.blocked());
        assert!(t.reports_failure("cause"));
        assert!(t.items().iter().any(|item| matches!(item,
            Item::TurnOutcome(text) if !text.contains("delivery: cause") && !text.is_empty()
        )));
        assert!(!t.reports_failure("other cause"));
        assert!(t.cancel_trust(8).is_none());
    }

    #[test]
    fn scheduling_does_not_flash_a_notice_or_hide_waits_and_steering() {
        use e_runtime::{prompt_queue::PromptDelivery, shared_session::Route, BackendId};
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
        assert!(transcript.items().is_empty());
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
        assert!(transcript.items().is_empty());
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
        transcript.echo(
            5,
            TimelineRecord {
                sequence: Some(1),
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact: TimelineFact::UserMessage {
                    text: injected.into(),
                    source_kind: Some("skill-invocation".into()),
                    content: vec![],
                    source: e_runtime::agent::timeline::MessageSource {
                        summary: Some("review".into()),
                        ..Default::default()
                    },
                },
            },
        );
        transcript.submissions(vec![]);
        let items = transcript.items();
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
            matches!(reopened.items().as_slice(), [Item::Skill { name, message, original }]
            if name == "review" && message == "检查这段代码" && original == line)
        );
    }

    #[test]
    fn existing_actor_replay_does_not_stamp_the_client_start_time() {
        let mut t = Transcript::new("chat", "actor", None);
        t.finish_restore();
        t.replaying = true;
        t.fact(TimelineFact::TurnStart);
        t.assistant((Some(1), None), false, "old reply".into(), true, None, None);
        t.fact(TimelineFact::TurnEnd {
            reason: None,
            error_message: None,
            error_code: None,
        });
        assert_ne!(t.result, crate::conversation::Status::Unread);
        assert!(
            matches!(t.items().as_slice(), [Item::Answer(a)] if !a.unfinished && a.completed.is_none())
        );
    }

    #[test]
    fn copy_target_skips_unfinished_answers_even_after_interruption() {
        let mut transcript = Transcript::default();
        transcript.presentation.completion_time = |minute| Some(format!("12:{minute}"));
        let check = |transcript: &mut Transcript, expected: &str| {
            let items = transcript.items();
            assert!(
                matches!(transcript.last_answer_index().and_then(|i| items.get(i)),
                Some(Item::Answer(answer)) if answer.text == expected)
            );
        };
        transcript.assistant(
            (Some(1), None),
            false,
            "complete".into(),
            true,
            None,
            Some(34),
        );
        assert!(
            matches!(&transcript.items()[0], Item::Answer(a) if a.completed.as_deref() == Some("12:34"))
        );
        transcript.assistant((Some(2), None), false, "partial".into(), false, None, None);
        check(&mut transcript, "complete");
        assert!(matches!(&transcript.items()[1], Item::Answer(a) if a.completed.is_none()));
        transcript.project(
            TimelineFact::TurnEnd {
                reason: Some("interrupted".into()),
                error_message: None,
                error_code: None,
            },
            None,
            Some(35),
        );
        check(&mut transcript, "complete");
        transcript.assistant(
            (Some(3), None),
            false,
            "new answer".into(),
            true,
            None,
            Some(36),
        );
        check(&mut transcript, "new answer");
        transcript.idle();
        let items = transcript.items();
        let [Item::Answer(first), Item::Answer(partial), Item::TurnOutcome(_), Item::Answer(final_answer)] =
            items.as_slice()
        else {
            panic!("expected three answers")
        };
        assert!(!first.unfinished && first.completed.as_deref() == Some("12:34"));
        assert!(partial.unfinished && partial.completed.as_deref() == Some("12:35"));
        assert!(!final_answer.unfinished);
        assert_eq!(final_answer.completed.as_deref(), Some("12:36"));
    }

    #[test]
    fn preview_keeps_the_withheld_explanation_after_settlement() {
        use e_runtime::tool_observation::{Operand, Shell, ToolCall, ToolResult};
        let call = ToolCall::Command {
            shell: Shell::Pwsh,
            command: Operand::Withheld,
            cwd: None,
        }
        .invoke("review", ActivityState::Waiting)
        .fact();
        let result = ToolResult::default().project("review".into(), ActivityState::Failure, false);
        let detail = snapshot_detail(vec![call, result], Presentation::default());
        assert_eq!(detail.raw, "Tool details withheld from Preview");
        assert_eq!(detail.facts.status, ToolStatus::Failed);
        assert_eq!(
            detail.facts.operation,
            Some(e_runtime::tool_observation::Operation::Command)
        );
        assert_eq!(detail.facts.shell.as_deref(), Some("pwsh"));
        assert!(detail.facts.operand.is_none());
    }

    #[test]
    fn command_history_without_snapshot_uses_only_public_operands() {
        for (operand, expected) in [(Some("git status"), "bash git status"), (None, "bash")] {
            let mut transcript = Transcript::new("own", "stream", None);
            transcript.history(
                vec![HistoryEntry {
                    sequence: 1,
                    fact: HistoryFact::Tool {
                        tool: "Command".into(),
                        summary: "Completed".into(),
                        facts: ToolFacts {
                            operation: Some(e_runtime::tool_observation::Operation::Command),
                            kind: e_runtime::shared_session::ToolKind::Command,
                            shell: Some("bash".into()),
                            operand: operand.map(str::to_owned),
                            status: ToolStatus::Completed,
                        },
                    },
                }],
                false,
            );
            assert!(
                matches!(transcript.items().as_slice(), [Item::Tool { label, .. }] if label == expected)
            );
        }
    }

    #[test]
    fn snapshots_attach_only_for_own_conversation_and_name_hunk_paths() {
        let mut transcript = Transcript::default();
        transcript.source(Path::new("state").into(), "own".into());
        let snapshot = |conversation: &str| ToolSnapshot {
            conversation: conversation.into(),
            call: Some("ab".into()),
            result: None,
            raw_call: None,
        };
        let edit = |conversation: &str| TimelineFact::ToolSnapshot {
            fact: Box::new(TimelineFact::ToolCall(ToolActivity {
                metadata: None,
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
        let restored = || HistoryEntry {
            sequence: 1,
            fact: HistoryFact::ToolSnapshot {
                tool: "bash git status".into(),
                summary: "git status · Completed".into(),
                facts: ToolFacts {
                    operation: Some(e_runtime::tool_observation::Operation::Command),
                    kind: e_runtime::shared_session::ToolKind::Command,
                    shell: Some("bash".into()),
                    operand: Some("git status".into()),
                    status: ToolStatus::Completed,
                },
                snapshot: snapshot("own"),
            },
        };
        transcript.history(vec![restored()], false);
        let mut visitor = Transcript::remote("own", "stream", None);
        visitor.source(Path::new("state").into(), "own".into());
        visitor.history(vec![restored()], false);
        assert!(
            matches!(visitor.items().as_slice(), [Item::Tool { snapshot: None, detail, .. }]
            if detail.remote == Some(e_runtime::remote_resources::Occurrence::History(1)))
        );
        let rows: Vec<_> = transcript
            .rows
            .iter()
            .map(|row| match &row.item {
                Item::Tool {
                    label, snapshot, ..
                } => (label.as_str(), snapshot.is_some()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("bash git status", true),
                ("编辑 src/a.rs", true),
                ("编辑 src/a.rs", false)
            ]
        );
    }
}
