use super::*;

pub(crate) struct ReadTime {
    pub token: usize,
    pub label: Option<SharedString>,
    confirmed: bool,
    delay: Option<Task<()>>,
}

impl ReadTime {
    fn reveal(&mut self) {
        if self.confirmed && self.delay.is_none() && self.label.is_none() {
            self.label = Some(chrono::Local::now().format("已读 %H:%M").to_string().into());
        }
    }
}

impl Chat {
    pub(super) fn update_read_time(
        &mut self,
        key: Key,
        origin: TranscriptOrigin,
        reset: bool,
        inserted: &[std::ops::Range<usize>],
        cx: &mut Context<Desktop>,
    ) {
        let items = &self.transcript.items;
        let removed = self
            .motion
            .read_time
            .as_ref()
            .is_some_and(|r| self.transcript.index.resolve(r.token).is_none());
        if reset || removed {
            self.motion.read_time = None;
        }
        let latest = inserted
            .iter()
            .rev()
            .flat_map(|range| range.clone().rev())
            .find(|&i| matches!(items[i], Item::User(_)))
            .filter(|_| !reset && origin == TranscriptOrigin::Live);
        // A withdrawal and the predecessor's echo may share a batch.
        let pending = || {
            let inline = self.transcript.inline.as_ref()?;
            let just_confirmed = removed && !reset && inline.unanswered_echo.is_some();
            if self.motion.read_time.is_some() || (!just_confirmed && inline.steering.is_empty()) {
                return None;
            }
            let i = items
                .iter()
                .rposition(|item| matches!(item, Item::User(_)))?;
            let id = self.transcript.submission(i)?;
            (inline.steering.contains(&id)
                || (just_confirmed && inline.unanswered_echo == Some(id)))
            .then_some(i)
        };
        if let Some(i) = latest.or_else(pending) {
            let token = self.transcript.index.token(i);
            let delay = cx.background_executor().timer(Duration::from_millis(500));
            let wake = cx.spawn(async move |view, cx| {
                delay.await;
                let _ = view.update(cx, |s, cx| {
                    if let Some(read) = s
                        .chats
                        .get_mut(&key)
                        .and_then(|c| c.motion.read_time.as_mut())
                        && read.token == token
                    {
                        read.delay = None;
                        read.reveal();
                        cx.notify();
                    }
                });
            });
            self.motion.read_time = Some(ReadTime {
                token,
                label: None,
                confirmed: false,
                delay: Some(wake),
            });
        }
        let Some(read) = &mut self.motion.read_time else {
            return;
        };
        let Some(i) = self.transcript.index.resolve(read.token) else {
            self.motion.read_time = None;
            return;
        };
        if let Some(inline) = &self.transcript.inline {
            if inline.unanswered_echo.is_some()
                && inline.unanswered_echo == self.transcript.submission(i)
            {
                read.confirmed = true;
                read.reveal();
            } else if read.confirmed {
                self.motion.read_time = None;
            }
            return;
        }
        // The isolated fixture driver has no service submissions.
        if self.transcript.submission(i).is_some()
            || items[i + 1..].iter().any(|item| match item {
                Item::Answer(answer) => !answer.text.trim().is_empty(),
                Item::Failure { .. } | Item::TurnOutcome(_) | Item::User(_) => true,
                _ => false,
            })
        {
            self.motion.read_time = None;
        } else {
            read.confirmed = true;
        }
    }
}
