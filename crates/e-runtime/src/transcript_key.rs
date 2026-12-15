//! Logical transcript owners, independent of layout and wire sequence numbers.
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use crate::Binding;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stream {
    pub conversation: Arc<str>,
    pub stream: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowKey {
    History {
        conversation: Arc<str>,
        sequence: u64,
    },
    Submission {
        stream: Arc<Stream>,
        id: u64,
    },
    Activity {
        stream: Arc<Stream>,
        binding: Binding,
        id: Arc<str>,
    },
    Assistant {
        stream: Arc<Stream>,
        binding: Binding,
        turn: u64,
        step: u64,
        reasoning: bool,
    },
    Local {
        view: u64,
        ordinal: u64,
    },
}

impl RowKey {
    pub fn history_sequence(&self) -> Option<u64> {
        match self {
            Self::History { sequence, .. } => Some(*sequence),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Scope {
    stream: Arc<Stream>,
    binding: Option<Binding>,
    view: u64,
    next: u64,
}

impl Default for Scope {
    fn default() -> Self {
        Self::new("", "", None)
    }
}

impl Scope {
    pub fn new(conversation: &str, stream: &str, binding: Option<Binding>) -> Self {
        static VIEWS: AtomicU64 = AtomicU64::new(1);
        Self {
            stream: Arc::new(Stream {
                conversation: conversation.into(),
                stream: stream.into(),
            }),
            binding,
            view: VIEWS.fetch_add(1, Ordering::Relaxed),
            next: 0,
        }
    }

    pub fn view(&self) -> u64 {
        self.view
    }

    pub fn bind(&mut self, binding: Option<Binding>) -> Option<Binding> {
        std::mem::replace(&mut self.binding, binding)
    }

    pub fn local(&mut self) -> RowKey {
        self.next = self
            .next
            .checked_add(1)
            .expect("transcript identities exhausted");
        RowKey::Local {
            view: self.view,
            ordinal: self.next,
        }
    }

    pub fn history(&self, sequence: u64) -> RowKey {
        RowKey::History {
            conversation: self.stream.conversation.clone(),
            sequence,
        }
    }

    pub fn submission(&self, id: u64) -> RowKey {
        RowKey::Submission {
            stream: self.stream.clone(),
            id,
        }
    }

    pub fn activity(&self, id: &str) -> Option<RowKey> {
        if id.is_empty() {
            return None;
        }
        Some(RowKey::Activity {
            stream: self.stream.clone(),
            binding: self.binding?,
            id: id.into(),
        })
    }

    pub fn assistant(
        &self,
        turn: Option<u64>,
        step: Option<u64>,
        reasoning: bool,
    ) -> Option<RowKey> {
        Some(RowKey::Assistant {
            stream: self.stream.clone(),
            binding: self.binding?,
            turn: turn?,
            step: step?,
            reasoning,
        })
    }
}
