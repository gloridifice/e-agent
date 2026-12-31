//! Same-user project memory requests and shared tool arguments.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const FACT_LIMIT: u16 = 200;
pub const TEXT_LIMIT: usize = 1024;
pub const SAMPLE_LIMIT: u16 = 8;
pub const RECALL_LIMIT: u16 = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub id: String,
    pub text: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Remember {
        text: String,
        #[serde(default)]
        pinned: bool,
    },
    Recall {
        query: String,
    },
    Update {
        fact_id: String,
        text: String,
        pinned: bool,
    },
    Forget {
        fact_id: String,
    },
}

impl Operation {
    pub fn is_edit(&self) -> bool {
        !matches!(self, Self::Recall { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Workspace(PathBuf),
    Bot(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub target: Target,
    /// No operation lists the entire collection for the local editor.
    pub operation: Option<Operation>,
}

impl Request {
    pub fn is_edit(&self) -> bool {
        self.operation.as_ref().is_some_and(Operation::is_edit)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Preference {
    Read,
    Save {
        enabled: bool,
    },
    FinishSetup {
        enabled: bool,
        agents: Vec<(crate::BackendId, bool)>,
    },
}
