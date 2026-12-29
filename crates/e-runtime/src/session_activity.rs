//! Read-only activity and reminder facts. Sequence zero replaces the entire view.
use crate::host_catalog::WorkspaceId;
use serde::{Deserialize, Serialize};

pub const MAX_ACTORS: usize = 32;
pub const MAX_MOUNTS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Activity {
    Idle,
    Working,
    Blocked,
    Background,
    Failed,
}

impl Activity {
    pub fn timed(self) -> bool {
        matches!(self, Self::Working | Self::Background)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub workspace: WorkspaceId,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub mount: Option<Mount>,
    pub conversation: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Approval,
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Completed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alert<T> {
    pub revision: std::num::NonZeroU64,
    pub kind: T,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub decision: Option<Alert<Decision>>,
    pub outcome: Option<Alert<Outcome>>,
    /// Opaque incarnation, also used by the full subscription.
    pub stream: String,
    pub state: Activity,
    /// Active time at emission, independent of host/visitor clock skew.
    pub elapsed_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub sequence: u64,
    pub changes: Vec<(Key, Option<Sample>)>,
}

impl Frame {
    pub fn valid_for(&self, mounts: &[Mount]) -> bool {
        fn opaque(value: &str) -> bool {
            value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
        }
        let mut keys = std::collections::HashSet::new();
        let snapshot = self.sequence == 0;
        self.changes.len() <= if snapshot { MAX_ACTORS } else { MAX_ACTORS * 2 }
            && self.changes.iter().all(|(key, value)| {
                (!snapshot || value.is_some())
                    && keys.insert(key)
                    && opaque(&key.conversation)
                    && match &key.mount {
                        Some(mount) => mounts.contains(mount),
                        None => mounts.is_empty(),
                    }
                    && value.as_ref().is_none_or(|sample| opaque(&sample.stream))
            })
    }
}
