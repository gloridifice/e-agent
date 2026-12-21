//! Settled local conversation measurements. Not subscription quota or billing data.
use serde::{Deserialize, Serialize};

use crate::{agent::timeline::TokenUsage, shared_session::ToolStatus, BackendId};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Route {
    pub agent: BackendId,
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Amount {
    pub known: Option<u64>,
    pub partial: bool,
}

impl Amount {
    pub fn observe(&mut self, value: Option<u64>) {
        self.merge(Self {
            known: value,
            partial: value.is_none(),
        });
    }

    pub fn merge(&mut self, other: Self) {
        if let Some(value) = other.known {
            self.known = Some(self.known.unwrap_or_default().saturating_add(value));
        }
        self.partial |= other.partial;
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Totals {
    // Uncached input, output, cache reads, cache writes.
    pub tokens: [Amount; 4],
    pub cost_nanos: Amount,
    pub elapsed_ms: Amount,
    pub calls: Amount,
}

impl Totals {
    pub fn merge(&mut self, other: Self) {
        for (total, part) in self.tokens.iter_mut().zip(other.tokens) {
            total.merge(part);
        }
        self.cost_nanos.merge(other.cost_nanos);
        self.elapsed_ms.merge(other.elapsed_ms);
        self.calls.merge(other.calls);
    }

    pub fn token_total(self) -> Amount {
        let mut total = Amount::default();
        for part in self.tokens {
            total.merge(part);
        }
        total
    }

    pub fn observe_model_call(&mut self, tokens: Option<TokenUsage>, cost_nanos: Option<u64>) {
        let parts = tokens.map(|t| {
            [
                t.input_tokens,
                t.output_tokens,
                t.cache_read_tokens,
                t.cache_write_tokens,
            ]
        });
        for (index, total) in self.tokens.iter_mut().enumerate() {
            total.observe(parts.map(|parts| parts[index]));
        }
        self.cost_nanos.observe(cost_nanos);
        self.calls.observe(Some(1));
    }

    pub fn mark_model_partial(&mut self) {
        for total in &mut self.tokens {
            total.partial = true;
        }
        self.cost_nanos.partial = true;
        self.calls.partial = true;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Group {
    pub route: Route,
    pub totals: Totals,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Call {
    pub kind: CallKind,
    pub interval: Option<[u64; 2]>,
    pub outcome: ToolStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CallKind {
    Model {
        route: Route,
        tokens: Option<TokenUsage>,
        cost_nanos: Option<u64>,
    },
    Tool {
        name: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Turn {
    pub started_ms: i64,
    pub groups: Vec<Group>,
    pub model_ms: Option<u64>,
    pub tool_ms: Option<u64>,
    pub other_ms: Option<u64>,
    pub partial_activity: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub project: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: i64,
    pub session: Session,
    pub turn: Turn,
    pub detail: Option<Detail>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Detail {
    pub excerpt: Option<String>,
    pub calls: Vec<Call>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Scope {
    Range { since_ms: i64, until_ms: i64 },
    Conversation(String),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Cursor {
    pub after: i64,
    pub through: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Query {
    pub scope: Scope,
    pub cursor: Option<Cursor>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub session: Option<Session>,
    pub entries: Vec<Entry>,
    pub next: Option<Cursor>,
}
