use super::*;

pub(crate) struct ReadTime {
    pub token: usize,
    pub label: Option<SharedString>,
    _wake: Task<()>,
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
        if reset {
            self.motion.read_time = None;
            return;
        }
        let items = &self.transcript.items;
        if origin == TranscriptOrigin::Live
            && let Some(i) = inserted
                .iter()
                .rev()
                .flat_map(|range| range.clone().rev())
                .find(|&i| matches!(items[i], Item::User(_)))
        {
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
                        read.label =
                            Some(chrono::Local::now().format("已读 %H:%M").to_string().into());
                        cx.notify();
                    }
                });
            });
            self.motion.read_time = Some(ReadTime {
                token,
                label: None,
                _wake: wake,
            });
        }
        let Some(read) = &self.motion.read_time else {
            return;
        };
        let Some(i) = self.transcript.index.resolve(read.token) else {
            self.motion.read_time = None;
            return;
        };
        if items[i + 1..].iter().any(|item| match item {
            Item::Answer(answer) => !answer.text.trim().is_empty(),
            Item::Failure { .. } | Item::TurnOutcome(_) | Item::User(_) => true,
            _ => false,
        }) {
            self.motion.read_time = None;
        }
    }
}
