use super::*;
use e_runtime::session_diagnostics::{self as timing, Work};

pub struct Chat {
    pub remote: Option<e_client::directory::WorkspaceKey>,
    pub(super) reminder_before_attach: bool,
    pub media: Option<crate::port::Media>,
    pub session: SessionState,
    pub composer: Composer,
    pub(crate) questions: Option<crate::ui::QuestionPanel>,
    pub transcript: Transcript,
    pub viewport: Viewport,
    pub preview: PreviewPane,
    pub(crate) panels: PanelArea,
    pub gallery: crate::ui::Gallery,
    pub motion: Motion,
}

#[derive(Default)]
pub(crate) enum Takeover {
    #[default]
    Idle,
    Pending,
    Failed(String),
}

pub struct SessionState {
    pub info: Session,
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) recoverable: bool,
    pub status: Status,
    pub(super) synchronized: Option<String>,
    pub stopping: bool,
    pub recovery: e_runtime::shared_session::RecoveryState,
    pub force_end: Option<crate::port::EndFence>,
    pub input_mode: e_runtime::composer::ComposerMode,
    pub row_order: Option<Key>,
    pub settled: Option<Settlement>,
    pub hidden_at_ms: Option<i64>,
    work_since: Instant,
    work_elapsed: Duration,
    pub context: Option<String>,
    pub permissions: Option<e_runtime::Permissions>,
    pub waiting: Vec<std::sync::Arc<crate::port::Queued>>,
    pub directory: Option<std::sync::Arc<crate::port::Directory>>,
    pub responding: bool,
    pub model_progress: Option<e_runtime::agent::progress::Progress>,
    pub connected: bool,
    pub(super) opening_new: bool,
    pub controller: bool,
    pub(crate) assignment_input: Option<(tokio::sync::watch::Sender<bool>, Option<bool>)>,
    pub(crate) takeover: Takeover,
    pub connection_error: Option<String>,
    pub decision_error: Option<String>,
    pub decision_warning: Option<String>,
    pub decision: Option<(u64, crate::port::DecisionReview)>,
    pub review_scroll: ScrollHandle,
    pub children: Vec<crate::port::ChildRow>,
    pub callbacks_paused: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Checkpoint {
    #[default]
    Empty,
    Loading,
    EditedDuringLoad,
    Stored,
    Clearing,
    Protected,
}

#[derive(Default)]
pub struct Composer {
    pub selection: Option<Route>,
    pub(super) pending_command: Option<String>,
    pub(crate) outbox: outbox::Outbox,
    pub(crate) delivery_warning: Option<String>,
    pub(crate) feedback: Option<crate::notifications::Feedback>,
    pub(super) cleared_send: bool,
    pub(super) checkpoint: std::cell::Cell<Checkpoint>,
    pub(super) clear_generation: u64,
    pub queue_edit: Option<QueueEdit>,
    pub attachments: attachments::Draft,
    pub input_history: crate::ui::InputHistory,
    pub editor: Option<Entity<TextareaState>>,
}

#[derive(Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    pub(crate) edits: crate::content::edits::Overviews,
    pub index: Index,
    pub inline: Option<crate::port::transcript::InlineSubmissions>,
    pub rows: Vec<crate::content::Row>,
    pub(super) markdown: OnceCell<crate::content::MarkdownWorkspace>,
    pub(super) expanded: HashSet<usize>,
    pub expanded_failures: std::collections::HashSet<usize>,
    pub sent_files: attachments::History,
    pub citation_replies: crate::ui::citations::VisibleReplies,
    pub last_answer: Option<usize>,
    pub timing_tools: bool,
    pub older: bool,
}

pub struct Viewport {
    pub list: Option<ListState>,
    pub scroll: ScrollHandle,
    pub scrolling_up: bool,
    pub manual_scroll: bool,
    pub restored_top: Option<ListOffset>,
    pub deferred_wheel: Pixels,
    pub scrollbar_timer: Option<Task<()>>,
    pub transcript_scope: base::TextSelectionScopeId,
}

pub struct PreviewPane {
    pub(crate) edit: Option<std::sync::Arc<crate::content::edits::Selection>>,
    pub selected: Option<usize>,
    pub manual_preview: bool,
    pub sensitive_revealed: bool,
    pub detail: ScrollHandle,
    pub prefs: Preview,
    pub preview_scope: base::TextSelectionScopeId,
}

pub struct Motion {
    pub(crate) read_time: Option<read_time::ReadTime>,
    pub old_title: Option<(SharedString, Instant)>,
    pub flight: Option<crate::content::SendFlight>,
    pub callbacks: crate::content::callback::Motion,
    pub return_to_bottom: Option<Transition<f32>>,
    pub fold_motion: Option<(std::ops::Range<usize>, Instant)>,
    pub previous_token: usize,
    pub width: Option<Transition<f32>>,
    pub history_pending: bool,
}

impl Chat {
    pub(super) fn new(info: Session, status: Status, prefs: Preview) -> Self {
        Self {
            remote: None,
            reminder_before_attach: false,
            media: None,
            session: SessionState {
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                recoverable: !info.id.is_empty(),
                info,
                status,
                synchronized: None,
                stopping: false,
                recovery: Default::default(),
                force_end: None,
                input_mode: Default::default(),
                row_order: None,
                settled: None,
                hidden_at_ms: None,
                work_since: Instant::now(),
                work_elapsed: Duration::ZERO,
                context: None,
                permissions: None,
                waiting: Vec::new(),
                directory: None,
                responding: false,
                model_progress: None,
                connected: false,
                opening_new: false,
                controller: false,
                assignment_input: None,
                takeover: Takeover::Idle,
                connection_error: None,
                decision_error: None,
                decision_warning: None,
                decision: None,
                review_scroll: ScrollHandle::new(),
                children: Vec::new(),
                callbacks_paused: false,
            },
            composer: Composer::default(),
            questions: None,
            transcript: Transcript::default(),
            viewport: Viewport {
                list: None,
                scroll: ScrollHandle::new(),
                scrolling_up: false,
                manual_scroll: false,
                restored_top: None,
                deferred_wheel: px(0.),
                scrollbar_timer: None,
                transcript_scope: base::TextSelectionScopeId::new(),
            },
            preview: PreviewPane {
                edit: None,
                selected: None,
                manual_preview: false,
                sensitive_revealed: false,
                detail: ScrollHandle::new(),
                prefs,
                preview_scope: base::TextSelectionScopeId::new(),
            },
            panels: PanelArea::default(),
            gallery: Default::default(),
            motion: Motion {
                read_time: None,
                old_title: None,
                flight: None,
                callbacks: Default::default(),
                return_to_bottom: None,
                fold_motion: None,
                previous_token: 0,
                width: None,
                history_pending: true,
            },
        }
    }

    pub fn busy(&self) -> bool {
        self.session.status.session_working()
            || self.session.status == Status::Blocked
            || !self.session.children.is_empty()
            || !self.session.waiting.is_empty()
            || self.session.decision.is_some()
            || self.composer.submitting()
    }

    pub(super) fn retired(self) -> Self {
        let status = match self.session.status {
            Status::Blocked | Status::Failed | Status::Unread => self.session.status,
            _ => Status::Idle,
        };
        let mut next = Self::new(self.session.info, status, self.preview.prefs);
        next.panels
            .set_bot(self.panels.status.is_some(), &mut next.preview.prefs);
        next.remote = self.remote;
        next.reminder_before_attach = self.reminder_before_attach;
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        {
            next.session.recoverable = self.session.recoverable;
        }
        next.session.settled = self.session.settled;
        next.session.hidden_at_ms = self.session.hidden_at_ms;
        next.session.connection_error = self.session.connection_error;
        next.session.recovery = self.session.recovery;
        next.session.decision_warning = self.session.decision_warning;
        next.composer.delivery_warning = self.composer.delivery_warning;
        next.composer.feedback = self.composer.feedback;
        next.composer.selection = self.composer.selection;
        next
    }

    pub(super) fn set_reminder(&mut self, reminders: &mut Reminders, marked: bool) {
        let id = &self.session.info.id;
        if id.is_empty() {
            self.reminder_before_attach = marked;
        } else {
            reminders.set(self.remote.as_ref(), id, marked);
        }
    }

    pub(super) fn submission_accepted(
        &mut self,
        submission: Option<u64>,
        reminders: &mut Reminders,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(token) = self.composer.outbox.accepted(submission) {
            self.composer.cleared_send = true;
            self.set_reminder(reminders, false);
            if let Some(flight) = &mut self.motion.flight {
                flight.accept(token, submission);
            }
            self.refresh_footer();
        } else {
            self.composer.accepted_command(&self.session.info.id, w, cx);
        }
        self.session.decision_warning = None;
        self.session.decision_error = None;
    }

    pub(crate) fn set_feedback(&mut self, feedback: Option<crate::notifications::Feedback>) {
        if feedback.is_some() || self.composer.feedback.is_some() {
            self.composer.feedback = feedback;
            self.refresh_footer();
        }
    }

    pub(crate) fn input_editor(&self) -> Option<&Entity<TextareaState>> {
        self.composer
            .editor
            .as_ref()
            .filter(|_| !self.session.observing())
    }

    pub(crate) fn has_questions(&self) -> bool {
        self.session.connected && self.session.controller && self.questions.is_some()
    }

    pub fn route(&self) -> &Route {
        self.composer
            .selection
            .as_ref()
            .unwrap_or(&self.session.info.route)
    }

    pub(crate) fn markdown(&self) -> &crate::content::MarkdownWorkspace {
        self.transcript.markdown.get_or_init(|| {
            crate::content::MarkdownWorkspace::new(
                self.remote.is_none().then_some(&self.session.info.cwd),
            )
        })
    }
}

impl SessionState {
    pub(crate) fn observing(&self) -> bool {
        self.connected && !self.controller && !self.opening_new
    }

    pub(super) fn set_status(&mut self, status: Status) {
        if self.status == status {
            return;
        }
        if self.status.session_working() {
            self.work_elapsed += self.work_since.elapsed();
        }
        match status {
            Status::Working | Status::ChildrenOnly => self.work_since = Instant::now(),
            Status::Idle | Status::Failed | Status::Unread => self.work_elapsed = Duration::ZERO,
            Status::Blocked => {}
        }
        self.status = status;
    }

    pub(super) fn observe_title(&mut self, items: &[Item]) {
        if (self.info.title.is_empty()
            || self.info.title == "新会话"
            || self.info.title == e_agent_store::offline::DEFAULT_CONVERSATION_TITLE)
            && let Some(Item::User(text)) = items.iter().find(|i| matches!(i, Item::User(_)))
        {
            self.info.title = text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(48)
                .collect();
        }
    }

    pub(super) fn disconnected(&mut self, error: String) {
        let failed_open = !self.connected
            && matches!(self.status, Status::Idle | Status::Unread | Status::Failed);
        self.input_mode = Default::default();
        self.children.clear();
        self.callbacks_paused = false;
        self.waiting.clear();
        self.connection_error = Some(error);
        self.decision_error = None;
        self.decision = None;
        self.force_end = None;
        self.controller = false;
        self.assignment_input = None;
        self.takeover = Takeover::Idle;
        self.connected = false;
        self.opening_new = false;
        self.synchronized = None;
        self.responding = false;
        self.model_progress = None;
        self.directory = None;
        self.set_status(if failed_open {
            Status::Failed
        } else {
            Status::Blocked
        });
    }

    pub fn working_seconds(&self) -> Option<u64> {
        self.status
            .session_working()
            .then(|| (self.work_elapsed + self.work_since.elapsed()).as_secs())
    }
}

impl Composer {
    pub(super) fn has_draft(&self, cx: &App) -> bool {
        !self.attachments.files.is_empty()
            || self
                .editor
                .as_ref()
                .is_some_and(|e| !e.read(cx).value().is_empty())
    }

    pub(super) fn edited(&self) {
        if self.checkpoint.get() == Checkpoint::Loading {
            self.checkpoint.set(Checkpoint::EditedDuringLoad);
        }
    }

    pub(super) fn checkpoint(
        &self,
        drafts: &crate::drafts::Drafts,
        id: &str,
        dictation: Option<&str>,
        cx: &App,
    ) {
        let Some(editor) = &self.editor else { return };
        let field = editor.read(cx);
        if matches!(
            self.checkpoint.get(),
            Checkpoint::Loading | Checkpoint::EditedDuringLoad | Checkpoint::Protected
        ) {
            return;
        }
        let pending = self.pending_command.as_ref().is_some_and(|text| {
            crate::ui::citations::submitted(&field.content(), id)
                .as_deref()
                .and_then(|body| self.attachments.message(body))
                .as_ref()
                == Some(text)
        });
        let mut draft = if pending {
            crate::drafts::Draft::default()
        } else {
            crate::drafts::Draft::capture(field.content(), &self.attachments)
        };
        if let Some(text) = dictation {
            draft.append_dictation(text);
        }
        self.checkpoint.set(Checkpoint::Stored);
        drafts.save(id, draft);
    }

    pub(crate) fn submitting(&self) -> bool {
        self.pending_command.is_some() || self.outbox.active()
    }

    pub(crate) fn pending(&self) -> Option<&str> {
        self.pending_command
            .as_deref()
            .or_else(|| self.outbox.sending().map(|entry| entry.text.as_str()))
    }

    pub(super) fn rejected(&mut self, text: &str) -> bool {
        if self.pending() != Some(text) {
            return false;
        }
        self.pending_command = None;
        true
    }

    fn accepted_command(&mut self, id: &str, w: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(text) = self.pending_command.take()
            && let Some(edit) = &self.editor
            && let Some(body) = crate::ui::citations::submitted(&edit.read(cx).content(), id)
            && self.attachments.message(&body).as_ref() == Some(&text)
        {
            self.cleared_send = true;
            self.attachments = Default::default();
            edit.update(cx, |e, cx| e.set_value("", w, cx));
        }
    }
}

impl Motion {
    pub(super) fn received(&mut self, origin: TranscriptOrigin, structural: bool) {
        self.history_pending |= origin == TranscriptOrigin::History;
        if structural {
            self.fold_motion = None;
        }
    }
}

impl Transcript {
    pub fn submission(&self, index: usize) -> Option<u64> {
        match &self.index.stamp(index)?.key {
            e_runtime::transcript_key::RowKey::Submission { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn in_waiting_strip(&self, entry: &e_runtime::shared_session::Submission) -> bool {
        !(self.inline.is_some() && entry.delivery == PromptDelivery::Asap && entry.record.is_none())
    }

    pub fn steering(&self, index: usize) -> Option<u64> {
        let inline = self.inline.as_ref()?;
        self.submission(index)
            .filter(|id| inline.steering.contains(id))
    }

    pub(super) fn apply(&mut self, mut batch: crate::port::transcript::Batch) -> Applied {
        let older = batch.older;
        let inline = batch.inline.take();
        let result = self.index.apply(&mut self.items, batch);
        if let Applied::Changed { last_answer, .. } = &result {
            self.inline = inline;
            self.expanded_failures.retain(|&token| {
                self.index
                    .resolve(token)
                    .is_some_and(|i| matches!(self.items[i], Item::Failure { .. }))
            });
            self.older = older;
            self.last_answer = last_answer.map(|i| self.index.token(i));
            self.timing_tools = self
                .items
                .iter()
                .any(|item| matches!(item, Item::Tool { timing, .. } if timing.active()));
        }
        result
    }

    pub(super) fn disconnected(&mut self) {
        self.inline = None;
        self.timing_tools = false;
        for item in &mut self.items {
            if let Item::Tool { timing, .. } | Item::Thinking(crate::port::Thought { timing, .. }) =
                item
                && timing.active()
            {
                *timing = Default::default();
            }
        }
    }

    pub(super) fn row_for_item(rows: &[crate::content::Row], index: usize) -> Option<usize> {
        // A progress row can remain visible inside a summary's source span.
        let end = rows.partition_point(|row| row.items.start <= index);
        rows[..end]
            .iter()
            .rposition(|row| row.items.contains(&index))
    }

    fn grouped_rows(&self, compact: bool) -> Vec<crate::content::Row> {
        let expanded = self
            .expanded
            .iter()
            .filter_map(|&t| self.index.resolve(t))
            .collect();
        crate::content::rows(&self.items, &expanded, compact)
    }
}

impl Viewport {
    // GPUI has already applied the burst to the last paint's indices and size hints.
    pub(crate) fn hold_wheel(&mut self, top: ListOffset, distance: Pixels) {
        let Some(list) = &self.list else { return };
        if top.item_ix == list.item_count() {
            list.set_follow_mode(FollowMode::Tail);
        } else {
            list.scroll_to(top);
        }
        self.deferred_wheel += distance;
    }

    pub(crate) fn replay_wheel(&mut self) {
        let Some(list) = &self.list else { return };
        let height = list.viewport_bounds().size.height;
        // Advance at most one overlapping page per layout. Unmeasured history
        // above the leading overdraw contributes nothing to GPUI's scroll range.
        let delta = self.deferred_wheel.min(height * 0.9);
        self.deferred_wheel -= delta;
        self.scrolling_up = delta > px(0.);
        if list.is_following_tail() {
            if self.scrolling_up {
                list.scroll_by(-height - delta);
            }
        } else {
            list.scroll_by(-delta);
        }
        let top = list.logical_scroll_top();
        // An event before the next paint still targets the pre-replay anchor.
        self.restored_top = Some(top);
        if top.item_ix == 0 && top.offset_in_item == px(0.) {
            self.deferred_wheel = px(0.);
        }
    }

    pub fn at_end(&self) -> bool {
        if let Some(list) = &self.list {
            return list.is_following_tail();
        }
        self.bottom_gap() <= 6.
    }
    pub fn bottom_gap(&self) -> f32 {
        let gap = if let Some(list) = &self.list {
            if list.is_following_tail() {
                return 0.;
            }
            list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y
        } else {
            self.scroll.max_offset().y + self.scroll.offset().y.min(px(0.))
        };
        f32::from(gap).max(0.)
    }
}

impl Chat {
    pub fn toggle_failure(&mut self, source: crate::port::transcript::Source) {
        let Some(index) = self.transcript.index.current(source) else {
            return;
        };
        let token = self.transcript.index.token(index);
        if !self.transcript.expanded_failures.remove(&token) {
            self.transcript.expanded_failures.insert(token);
        }
        self.remeasure_item(index);
        self.viewport.manual_scroll = true;
        self.motion.return_to_bottom = None;
    }

    pub(crate) fn remeasure_item(&mut self, index: usize) {
        if let Some(row) = Transcript::row_for_item(&self.transcript.rows, index) {
            if let Some(list) = &self.viewport.list {
                list.remeasure_items(row..row + 1);
            }
            self.gallery.heights.remove(&row);
            self.gallery.dirty = true;
        }
    }

    pub fn toggle_fold(&mut self, token: usize) {
        let Some(key) = self.transcript.index.resolve(token) else {
            return;
        };
        let Some(index) = self
            .transcript
            .rows
            .iter()
            .position(|r| r.items.start == key && r.fold.is_some())
        else {
            return;
        };
        self.motion.fold_motion = Some((self.transcript.rows[index].items.clone(), Instant::now()));
        let fold = self.transcript.rows[index].fold.unwrap();
        if !self.transcript.expanded.remove(&token) {
            self.transcript.expanded.insert(token);
        }
        let compact = !matches!(fold, crate::content::Fold::Middle(_));
        let rows = self.transcript.grouped_rows(compact);
        if let Some(list) = &self.viewport.list {
            let old = self.transcript.rows.len();
            // A bottom-aligned list uses the end sentinel rather than its first visible row.
            if rows.len() > old && list.logical_scroll_top().item_ix > index {
                list.scroll_by(-list.viewport_bounds().size.height);
            }
            list.splice(
                index + 1..index + 1 + old.saturating_sub(rows.len()),
                rows.len().saturating_sub(old),
            );
            list.remeasure_items(index..index + 1);
        }
        self.transcript.rows = rows;
        self.gallery.heights.clear();
        self.gallery.dirty = true;
        self.motion.return_to_bottom = None;
        self.viewport.manual_scroll = true;
    }
    pub(super) fn anchor(&self) -> Option<(Anchor, Pixels)> {
        let list = self.viewport.list.as_ref()?;
        if list.is_following_tail() {
            return None;
        }
        let top = list.logical_scroll_top();
        let row = self.transcript.rows.get(top.item_ix)?;
        Some((
            self.transcript.index.anchor(row.items.start),
            top.offset_in_item,
        ))
    }

    fn newly_folded_in_view(&self, rows: &[crate::content::Row], first: usize) -> Option<usize> {
        let list = self.viewport.list.as_ref()?;
        let top = list.logical_scroll_top().item_ix;
        let start = self.transcript.rows.get(top)?.items.start;
        for (i, (old, row)) in self.transcript.rows.iter().zip(rows).enumerate() {
            if row.items.start >= first {
                break;
            }
            if matches!(row.fold, Some(crate::content::Fold::Middle(_)))
                && old.fold.is_none()
                && old.items.start == row.items.start
                && row.items.end > start
                && (i <= top
                    || list
                        .bounds_for_item(i)
                        .is_some_and(|bounds| bounds.top() < list.viewport_bounds().bottom()))
            {
                return Some(self.transcript.index.token(row.items.start));
            }
        }
        None
    }

    pub(super) fn update_rows(
        &mut self,
        first: usize,
        anchor: Option<(Anchor, Pixels)>,
        history: bool,
        viewport_height: Pixels,
        compact: bool,
        bot: bool,
    ) {
        let items = &self.transcript.items;
        let mut rows = if bot {
            let (rows, dispatches) = crate::content::bot_rows(items);
            if let Some(status) = &mut self.panels.status {
                status.dispatches = dispatches;
                status.files.invalidate();
            }
            rows
        } else {
            self.transcript.grouped_rows(compact)
        };
        // Closing live work must not fold the rows under a reader back to the tail.
        if !bot
            && !history
            && !compact
            && anchor.is_some()
            && let Some(token) = self.newly_folded_in_view(&rows, first)
        {
            self.transcript.expanded.insert(token);
            rows = self.transcript.grouped_rows(compact);
        }
        self.transcript.expanded = rows
            .iter()
            .filter(|row| row.items.is_empty())
            .map(|row| self.transcript.index.token(row.items.start))
            .collect();
        let old = self.transcript.rows.len();
        let count = rows.len();
        if count == 0
            || (!self.transcript.older
                && items.len() <= 32
                && self.viewport.list.is_none()
                && !self.gallery.active())
        {
            self.viewport.list = None;
            self.viewport.deferred_wheel = px(0.);
        } else if let Some(list) = &self.viewport.list {
            let previous_top = list.logical_scroll_top();
            if history && first == 0 && count > old {
                // Keep the old rows' size hints with the suffix, not the incoming page.
                list.splice(0..0, count - old);
            } else if count != old {
                list.splice(count.min(old)..old, count.saturating_sub(old));
            }
            let unchanged = rows
                .iter()
                .zip(&self.transcript.rows)
                .take_while(|(a, b)| a == b && a.items.end <= first)
                .count();
            let invalidated = unchanged..count + 1;
            timing::count(Work::InvalidatedRow, invalidated.len());
            list.remeasure_items(invalidated);
            if let Some((anchor, offset_in_item)) = anchor
                && let Some(index) = anchor.restore(&self.transcript.index)
            {
                let item_ix = Transcript::row_for_item(&rows, index).unwrap_or_else(|| {
                    rows.partition_point(|r| r.items.start < index)
                        .min(count - 1)
                });
                let top = ListOffset {
                    item_ix,
                    offset_in_item,
                };
                if previous_top.item_ix != item_ix || self.viewport.restored_top.is_some() {
                    self.viewport.restored_top = Some(top);
                }
                list.scroll_to(top);
            }
        } else {
            let list = ListState::new(count + 1, ListAlignment::Bottom, viewport_height);
            list.set_follow_mode(FollowMode::Tail);
            if old != 0 && !self.viewport.at_end() {
                list.scroll_to(ListOffset {
                    item_ix: if history {
                        count.saturating_sub(old)
                    } else {
                        0
                    },
                    offset_in_item: (-self.viewport.scroll.offset().y).max(px(0.)),
                });
            }
            self.viewport.list = Some(list);
        }
        self.transcript.rows = rows;
    }
    pub(crate) fn show_responding(&self) -> bool {
        let progress = self.session.model_progress.is_some_and(|p| {
            p.phase != e_runtime::agent::progress::Phase::Thinking
                || !self
                    .transcript
                    .items
                    .iter()
                    .rev()
                    .any(Item::is_streaming_thought)
        });
        self.session.status == Status::Working
            && (self.session.responding || progress)
            && !self.session.input_mode.compacting()
            && self.viewport.at_end()
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.preview
            .selected
            .and_then(|t| self.transcript.index.resolve(t))
    }

    pub fn select(&mut self, idx: usize, reveal: bool) {
        self.preview.select(&self.transcript.index, idx);
        if reveal {
            self.reveal_panels();
        }
    }

    pub(crate) fn follow_up(&self) -> bool {
        self.session.input_mode.working_keys()
    }

    pub(crate) fn offers_main_stop(&self) -> bool {
        self.follow_up()
            && self.session.controller
            && self.session.connected
            && self.session.status == Status::Working
    }

    pub(super) fn needs_queue_preview(&self) -> bool {
        self.follow_up() || !self.session.waiting.is_empty() || self.composer.outbox.active()
    }

    pub(crate) fn send_blocker(&self) -> Option<&'static str> {
        if self.composer.outbox.full() {
            Some(tr(
                "待发送消息已满，请稍候",
                "Too many pending messages. Please wait.",
            ))
        } else if self.session.stopping {
            Some(tr(
                "请等待停止操作完成",
                "Wait for the stop request to finish.",
            ))
        } else if self.session.opening_new {
            None
        } else if !self.session.connected {
            Some(tr(
                "请等待会话重新连接",
                "Wait for the session to reconnect.",
            ))
        } else if !self.session.controller {
            Some(tr("请先接管会话", "Take control of the session first."))
        } else if self.session.decision.is_some() {
            Some(tr(
                "请先处理待确认请求",
                "Resolve the pending decision first.",
            ))
        } else if self.has_questions() {
            Some(tr(
                "请先完成上方问题回答",
                "Answer the pending questions first.",
            ))
        } else if self.composer.pending_command.is_some() {
            Some(tr(
                "请等待上次发送确认",
                "Wait for the previous submission to be acknowledged.",
            ))
        } else {
            None
        }
    }

    pub(crate) fn blocks_shortcuts(&self) -> bool {
        self.session.decision.is_some() || self.session.status == Status::Blocked
    }

    pub(crate) fn blocked_or_recovering(&self) -> bool {
        self.session.status == Status::Blocked || self.session.recovery != Default::default()
    }

    pub(crate) fn can_force_end(&self) -> Option<crate::port::EndFence> {
        self.session.force_end.filter(|fence| {
            self.session.connected
                && self.session.controller
                && !self.session.stopping
                && (self.session.status.session_working()
                    || !self.session.children.is_empty()
                    || (fence.binding.is_some()
                        && (self.session.status == Status::Blocked
                            || self.session.recovery != Default::default())))
        })
    }
    pub(crate) fn can_interrupt(&self) -> bool {
        (self.session.status == Status::Working || !self.session.waiting.is_empty())
            && self.session.connected
            && self.session.controller
            && (self.composer.pending().is_none()
                || (self.remote.is_some()
                    && self
                        .composer
                        .outbox
                        .sending()
                        .is_some_and(|e| !e.cards.is_empty())))
    }
    pub(crate) fn pages_preview(&self, focused: bool) -> bool {
        self.panels.active == PanelTab::Preview
            && (self.panels_full() || (focused && !self.panels_collapsed()))
    }
    pub(crate) fn panels_collapsed(&self) -> bool {
        self.preview.prefs.hidden
            || self.panels.auto_hidden
            || (self.panels.active == PanelTab::Preview
                && self.preview.selected.is_none()
                && !self.panels.show_empty)
    }
    pub(crate) fn panels_full(&self) -> bool {
        self.panels.full
            || (!self.panels_collapsed()
                && self.panels.last_width < crate::ui::CHAT_MIN + crate::ui::PREVIEW_MIN)
    }
    pub(crate) fn reveal_panels(&mut self) {
        self.preview.prefs.hidden = false;
        self.panels.auto_hidden = false;
        self.panels.show_empty = true;
    }
    pub fn toggle(&mut self) {
        if self.panels.full {
            self.panels.full = false;
            if self.panels.active != PanelTab::Status {
                return;
            }
        }
        self.preview.prefs.hidden = !self.panels_collapsed();
        self.panels.show_empty = true;
        if self.panels.active == PanelTab::Preview
            && self.preview.selected.is_none()
            && let Some(i) = self
                .transcript
                .items
                .iter()
                .rposition(crate::content::auto_preview)
        {
            self.select(i, false);
        }
        self.panels.auto_hidden = false;
    }
}

impl PreviewPane {
    fn select(&mut self, index: &Index, at: usize) {
        let Some(stamp) = index.stamp(at) else { return };
        let token = index.token(at);
        if self.edit.take().is_some() || self.selected != Some(token) {
            self.sensitive_revealed = false;
            self.manual_preview = false;
            self.detail = ScrollHandle::new();
        }
        self.selected = Some(token);
        self.prefs.selected_history = stamp.key.history_sequence();
    }

    pub(super) fn reconcile(
        &mut self,
        transcript: &Transcript,
        initial: bool,
        origin: TranscriptOrigin,
        inserted: &[std::ops::Range<usize>],
    ) {
        let index = &transcript.index;
        let items = &transcript.items;
        if initial {
            let legacy = self.prefs.selected.take();
            let restored = match self.prefs.selected_history {
                Some(sequence) => (0..items.len()).find(|&i| {
                    index.stamp(i).and_then(|s| s.key.history_sequence()) == Some(sequence)
                }),
                None => legacy,
            };
            if let Some(i) =
                restored.filter(|&i| items.get(i).is_some_and(crate::content::previewable))
            {
                self.select(index, i);
            }
        }
        let latest = items.iter().rposition(crate::content::auto_preview);
        if origin == TranscriptOrigin::Live
            && let Some(i) = latest
            && inserted.iter().any(|range| range.contains(&i))
        {
            self.select(index, i);
        }
        if !self
            .selected
            .and_then(|t| index.resolve(t))
            .is_some_and(|i| crate::content::previewable(&items[i]))
        {
            self.sensitive_revealed = false;
            self.manual_preview = false;
            self.selected = None;
            self.edit = None;
            self.prefs.selected_history = None;
            self.detail = ScrollHandle::new();
            if let Some(i) = latest {
                self.select(index, i);
            }
        }
    }
}
