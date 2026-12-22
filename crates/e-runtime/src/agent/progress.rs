//! Ephemeral, content-free progress carried by the existing status envelope.
use super::SessionEvent;

pub const KEY: &str = "model-progress";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Thinking,
    PreparingTool,
    Retrying,
    Quiet,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for model",
            Self::Thinking => "Thinking",
            Self::PreparingTool => "Preparing tool",
            Self::Retrying => "Retrying",
            Self::Quiet => "No new progress",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub seconds: u64,
}

impl Progress {
    pub fn event(value: Option<Self>) -> SessionEvent {
        SessionEvent::ExtensionStatus {
            key: KEY.into(),
            text: value.map(|p| format!("{} · {}s", p.phase.label(), p.seconds)),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        use Phase::*;
        let (label, time) = text.split_once(" · ")?;
        let phase = [Waiting, Thinking, PreparingTool, Retrying, Quiet]
            .into_iter()
            .find(|phase| phase.label() == label)?;
        Some(Self {
            phase,
            seconds: time.strip_suffix('s')?.parse().ok()?,
        })
    }
}
