use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

// The single desktop window and the driver threads share one UI language.
static ENGLISH: AtomicBool = AtomicBool::new(false);

impl Language {
    pub fn activate(self) {
        ENGLISH.store(self == Self::English, Ordering::Relaxed);
    }
}

pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        en
    } else {
        zh
    }
}

pub fn composer_hint() -> &'static str {
    tr(
        "输入消息，Enter 发送，Shift + Enter 换行",
        "Message · Enter to send, Shift + Enter for a new line",
    )
}
