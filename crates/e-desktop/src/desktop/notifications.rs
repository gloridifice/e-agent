use super::*;
use crate::notifications::{Feedback, Kind, Level, Notification, Source};

impl Desktop {
    pub(crate) fn local_error(&mut self, text: impl Into<String>) {
        self.report(Notification::new(
            Source::Local,
            Kind::Transient,
            Level::Error,
            None,
            text,
        ));
    }

    pub(crate) fn input_error(&mut self, key: Key, text: impl Into<String>) {
        self.report(Notification::new(
            Source::Local,
            Kind::Input,
            Level::Error,
            Some(key),
            text,
        ));
    }

    pub(crate) fn report(&mut self, notice: Notification) {
        if notice.text.trim().is_empty() {
            return;
        }
        let now = Instant::now();
        match notice.kind {
            Kind::Input | Kind::Draft | Kind::Dictation => {
                if let Some(chat) = notice.chat.and_then(|key| self.attachment_owner(key)) {
                    chat.set_feedback(Some(Feedback::new(notice, now)));
                }
                return;
            }
            Kind::Startup => {
                if let Some(setup) = self.setup.as_mut().filter(|setup| setup.first) {
                    setup.error = Some(notice.text);
                    return;
                }
            }
            Kind::Device => self.finish_failed_device_operation(),
            Kind::Stop => {
                if let Some(chat) = notice.chat.and_then(|key| self.chats.get_mut(&key)) {
                    chat.session.stopping = false;
                }
            }
            Kind::Transient => {}
        }
        let label = match notice.chat {
            Some(key) if self.chats.contains_key(&key) => Some(self.title(key)),
            Some(_) => return, // Retired subscription.
            None => None,
        };
        self.toasts.push(notice, label, now);
    }

    pub(crate) fn wake_notifications(&mut self, deadline: Option<Instant>, cx: &mut Context<Self>) {
        if self.notice_wake.as_ref().map(|(due, _)| *due) == deadline {
            return;
        }
        self.notice_wake = deadline.map(|due| {
            let task = cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(due.saturating_duration_since(Instant::now()))
                    .await;
                let _ = view.update(cx, |_, cx| cx.notify());
            });
            (due, task)
        });
    }
}
