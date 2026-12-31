use super::*;
use crate::{attachments::Card, ui::composer::Snapshot};

const CAPACITY: usize = 4;

#[derive(Default)]
pub(crate) struct Outbox {
    next: usize,
    restored: Option<usize>,
    waiting_tokens: HashMap<u64, usize>,
    pub entries: Vec<Outgoing>,
}

pub(crate) struct Outgoing {
    pub token: usize,
    pub cards: Vec<Card>,
    pub delivery: PromptDelivery,
    body_len: usize,
    route: Route,
    pub waiting_preview: Option<SharedString>,
    pub(super) text: String,
    draft: Snapshot,
    state: State,
}

enum State {
    Buffered,
    Sending,
    Accepted(u64),
    Failed(String),
}

impl Outgoing {
    pub fn body(&self) -> &str {
        &self.text[..self.body_len]
    }

    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            State::Failed(message) => Some(message),
            _ => None,
        }
    }

    fn command(&self, key: Key, remote: bool) -> Command {
        let text = self.text.clone();
        let route = self.route.clone();
        if remote && !self.cards.is_empty() {
            let files = self
                .cards
                .iter()
                .map(|c| (c.id, c.file.clone().unwrap()))
                .collect();
            Command::RemoteSend(key, text, files, route, self.delivery)
        } else {
            Command::Send(key, text, route, self.delivery)
        }
    }
}

impl Outbox {
    pub fn active(&self) -> bool {
        self.entries.iter().any(|e| e.failure().is_none())
    }

    pub(super) fn full(&self) -> bool {
        self.entries
            .iter()
            .filter(|e| e.failure().is_none())
            .count()
            >= CAPACITY
    }

    pub(super) fn sending(&self) -> Option<&Outgoing> {
        self.entries
            .iter()
            .find(|e| matches!(e.state, State::Sending))
    }

    pub(super) fn accepted(&mut self, id: Option<u64>) -> Option<usize> {
        let i = self
            .entries
            .iter()
            .position(|e| matches!(e.state, State::Sending))?;
        let token = self.entries[i].token;
        if let Some(id) = id {
            self.entries[i].state = State::Accepted(id);
        } else {
            self.entries.remove(i);
        }
        Some(token)
    }

    pub(super) fn projected(&mut self, mut visible: impl FnMut(u64) -> bool) {
        self.entries
            .retain(|e| !matches!(e.state, State::Accepted(id) if visible(id)));
    }

    pub(super) fn projected_waiting(&mut self, visible: impl Fn(u64) -> bool) {
        self.waiting_tokens.retain(|&id, _| visible(id));
        self.entries.retain(|entry| {
            if let State::Accepted(id) = entry.state
                && visible(id)
            {
                if entry.waiting_preview.is_some() {
                    self.waiting_tokens.insert(id, entry.token);
                }
                return false;
            }
            true
        });
    }

    pub fn waiting_token(&self, id: u64) -> Option<usize> {
        self.waiting_tokens.get(&id).copied()
    }

    pub(super) fn leave_controller(&mut self) {
        self.cancel_buffered();
        self.projected(|_| true);
    }

    pub(super) fn cancel_buffered(&mut self) {
        for entry in &mut self.entries {
            if matches!(entry.state, State::Buffered) {
                entry.waiting_preview = None;
                entry.state = State::Failed(tr("未发送", "Not sent").into());
            }
        }
    }
}

impl Chat {
    pub(super) fn refresh_footer(&self) {
        if let Some(list) = &self.viewport.list {
            let footer = self.transcript.rows.len();
            list.remeasure_items(footer..footer + 1);
        }
    }

    pub(super) fn disconnect_input(&mut self, w: &mut Window, cx: &mut Context<Desktop>) {
        self.composer.pending_command = None;
        if self.composer.outbox.sending().is_some() {
            self.composer.delivery_warning = Some(
                tr(
                    "连接中断，送达情况未知；请先检查会话，勿重复发送",
                    "Disconnected. Delivery unknown. Check the session before resending.",
                )
                .into(),
            );
        }
        self.fail_outbox(None, w, cx);
        self.composer.outbox.leave_controller();
    }

    pub(super) fn hold_buffered(&mut self, w: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(i) = self
            .composer
            .outbox
            .entries
            .iter()
            .position(|e| matches!(e.state, State::Buffered))
        {
            self.fail_from(i, None, w, cx);
        }
    }

    pub(super) fn fail_outbox(
        &mut self,
        error: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(i) = self
            .composer
            .outbox
            .entries
            .iter()
            .position(|e| matches!(e.state, State::Sending | State::Buffered))
        {
            self.fail_from(i, error, w, cx);
        }
    }

    fn fail_from(
        &mut self,
        i: usize,
        error: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        let outbox = &mut self.composer.outbox;
        let entry = &mut outbox.entries[i];
        let snapshot = entry.draft.clone();
        let mut restored = Some(entry.token);
        if matches!(entry.state, State::Sending) {
            if let Some(error) = error {
                entry.state =
                    State::Failed(format!("{}{error}", tr("发送失败：", "Send failed: ")));
                entry.waiting_preview = None;
            } else {
                // An ambiguous delivery may already be in the host's queue or history.
                outbox.entries.remove(i);
                restored = None;
            }
        }
        outbox.cancel_buffered();
        if !self.composer.has_draft(cx) {
            self.composer.outbox.restored = restored;
            snapshot.restore(self, w, cx);
        }
        self.refresh_footer();
    }
}

impl Desktop {
    pub(super) fn capture_message(
        &mut self,
        key: Key,
        text: String,
        delivery: PromptDelivery,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bot = self.bot_profile(key).is_some();
        let chat = self.chats.get_mut(&key).unwrap();
        let editor = chat.composer.editor.clone().unwrap();
        let draft = Snapshot::capture(editor.read(cx), &chat.composer.attachments);
        let route = chat.route().clone();
        let cards = draft.attachments.cards();
        let body_len = if chat.remote.is_none() && !cards.is_empty() {
            attachments::split(&text).map_or(text.len(), |(body, _)| body.len())
        } else {
            text.len()
        };
        let delivery = if chat.session.input_mode.compacting() {
            PromptDelivery::AfterTurn
        } else {
            delivery
        };
        let queued = chat.needs_queue_preview() && !(bot && delivery == PromptDelivery::Asap);
        let waiting_preview = queued.then(|| {
            let preview = e_runtime::reply_citations::visible_text(&text[..body_len]);
            if preview.trim().is_empty() {
                format!("{} · {}", tr("附件", "Attachments"), cards.len()).into()
            } else {
                preview
                    .trim_start()
                    .chars()
                    .take(512)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect::<String>()
                    .into()
            }
        });
        chat.set_feedback(None);
        let composer = &mut chat.composer;
        composer.delivery_warning = None;
        composer
            .input_history
            .record(editor.read(cx), &composer.attachments);
        composer.attachments = Default::default();
        composer.edited();
        editor.update(cx, |e, cx| e.set_value("", w, cx));
        let outbox = &mut composer.outbox;
        if let Some(token) = outbox.restored.take() {
            outbox.entries.retain(|entry| entry.token != token);
        }
        // Bound retained failed uploads as well as pending sends.
        if outbox.entries.len() >= 2 * CAPACITY
            && let Some(oldest) = outbox.entries.iter().position(|e| e.failure().is_some())
        {
            outbox.entries.remove(oldest);
        }
        outbox.next += 1;
        let token = outbox.next;
        outbox.entries.push(Outgoing {
            token,
            body_len,
            cards,
            text,
            route,
            delivery,
            waiting_preview,
            draft,
            state: State::Buffered,
        });
        if !queued && !cx.reduce_motion() && chat.viewport.at_end() {
            chat.motion.flight = Some(crate::content::SendFlight::new(token));
        }
        chat.refresh_footer();
        self.drain_outbox(key, w, cx);
        cx.notify();
    }

    pub(super) fn drain_outbox(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.get_mut(&key) else {
            return;
        };
        if !chat.session.connected
            || !chat.session.controller
            || chat.composer.pending().is_some()
            || chat.session.decision.is_some()
            || chat.has_questions()
            || chat.session.stopping
        {
            return;
        }
        let Some(entry) = chat
            .composer
            .outbox
            .entries
            .iter_mut()
            .find(|e| matches!(e.state, State::Buffered))
        else {
            return;
        };
        entry.state = State::Sending;
        let command = entry.command(key, chat.remote.is_some());
        if self.dispatch(command) {
            let chat = self.chats.get_mut(&key).unwrap();
            if chat.remote.is_none()
                && let Some(entry) = chat.composer.outbox.sending()
            {
                attachments::remember(
                    &entry.draft.attachments,
                    &entry.text,
                    &mut self.receipts,
                    &mut chat.transcript.sent_files,
                );
            }
        } else {
            let chat = self.chats.get_mut(&key).unwrap();
            chat.fail_outbox(Some(tr("请求未发送", "Request not sent")), w, cx);
        }
    }

    pub(crate) fn edit_failed(
        &mut self,
        key: Key,
        token: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chats.get_mut(&key) else {
            return;
        };
        let Some(i) = chat
            .composer
            .outbox
            .entries
            .iter()
            .position(|e| e.token == token && e.failure().is_some())
        else {
            return;
        };
        if chat.input_editor().is_none() {
            return;
        }
        let restored = chat.composer.outbox.restored == Some(token);
        if !restored && chat.composer.has_draft(cx) {
            self.input_error(
                key,
                tr("请先处理当前草稿", "Finish the current draft first."),
            );
            return;
        }
        let failed = chat.composer.outbox.entries.remove(i);
        chat.composer.outbox.restored = None;
        if !restored || !chat.composer.has_draft(cx) {
            failed.draft.restore(chat, w, cx);
        }
        chat.refresh_footer();
        if let Some(editor) = chat.input_editor() {
            cx.focus_view(editor, w);
        }
    }
}
