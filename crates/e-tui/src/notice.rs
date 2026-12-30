//! Frontend-owned transient notices and their exact expiry deadlines.

use std::time::{Duration, Instant};

use crate::i18n::{tr_args, Language};

pub const COPY_NOTICE_MIN_SECS: u64 = 3;

#[derive(Debug, Clone, Default)]
pub struct NoticeState {
    current: Option<(Toast, Instant)>,
}

#[derive(Debug, Clone)]
pub enum Toast {
    Info(String),
    Copied(String),
    Error(String),
}

impl NoticeState {
    pub fn show(&mut self, text: impl Into<String>, now: Instant) {
        self.current = Some((Toast::Info(text.into()), now));
    }

    pub fn show_error(&mut self, text: String, now: Instant) {
        self.current = Some((Toast::Error(text), now));
    }

    pub fn show_clipboard(
        &mut self,
        language: Language,
        lines: usize,
        preview: &str,
        truncated: bool,
        now: Instant,
    ) {
        let ellipsis = if truncated { "..." } else { "" };
        let text = tr_args(
            language,
            "notice.copied",
            &[
                ("lines", lines.to_string()),
                ("preview", preview.to_owned()),
                ("ellipsis", ellipsis.to_owned()),
            ],
        );
        self.current = Some((Toast::Copied(text), now));
    }

    pub fn deadline(&self, configured_secs: u64) -> Option<Instant> {
        let duration = Duration::from_secs(configured_secs.max(COPY_NOTICE_MIN_SECS));
        self.current
            .as_ref()
            .map(|(_, shown_at)| *shown_at + duration)
    }

    pub fn visible(&self, configured_secs: u64, now: Instant) -> Option<&Toast> {
        self.current
            .as_ref()
            .filter(|_| {
                self.deadline(configured_secs)
                    .is_some_and(|deadline| deadline > now)
            })
            .map(|(toast, _)| toast)
    }

    pub fn expire(&mut self, configured_secs: u64, now: Instant) -> bool {
        if self
            .deadline(configured_secs)
            .is_none_or(|deadline| deadline > now)
        {
            return false;
        }
        self.current = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_notice_formats_and_honors_legacy_duration_floor() {
        let shown_at = Instant::now();
        let mut notice = NoticeState::default();
        notice.show_clipboard(Language::SimplifiedChinese, 2, "one tw", true, shown_at);
        assert!(
            matches!(notice.visible(2, shown_at), Some(Toast::Copied(text)) if text == "已复制 2 行：one tw...")
        );
        assert_eq!(notice.deadline(2), Some(shown_at + Duration::from_secs(3)));
        assert!(!notice.expire(2, shown_at + Duration::from_millis(2999)));
        assert!(notice.expire(2, shown_at + Duration::from_secs(3)));
    }
}
