use std::path::PathBuf;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef};
use rusqlite::ToSql;
use serde::{Deserialize, Serialize};

use super::{Error, Result};

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn random() -> Result<Self> {
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).map_err(|_| Error::Entropy)?;
                let mut hex = String::with_capacity(32);
                for byte in bytes {
                    use std::fmt::Write;
                    write!(&mut hex, "{byte:02x}").expect("writing to a String cannot fail");
                }
                Ok(Self(hex))
            }

            pub fn parse(value: &str) -> Result<Self> {
                if value.len() == 32 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                    Ok(Self(value.to_owned()))
                } else {
                    Err(Error::Invalid(concat!(stringify!($name), " must be 32 lowercase hexadecimal digits")))
                }
            }

            pub fn as_str(&self) -> &str { &self.0 }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::parse(&value).map_err(serde::de::Error::custom)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                Self::parse(value.as_str()?).map_err(|e| FromSqlError::Other(Box::new(e)))
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> { Ok(self.as_str().into()) }
        }
    };
}

id!(ArtifactId);
id!(ConversationId);
id!(BindingId);
id!(RunId);
id!(RecordId);
id!(HandoffId);
id!(OperationId);
id!(TaskId);
#[cfg(feature = "host")]
id!(BotScope);

#[cfg(feature = "host")]
#[derive(Clone, Copy, Debug)]
pub enum BotRetirement {
    StopAll,
    BindingEnded,
    ProjectChanged,
}

#[cfg(feature = "host")]
#[derive(Clone, Debug, Serialize)]
pub struct BotPriorSuccess {
    pub dispatch_id: TaskId,
    pub run: RunId,
    pub summary: String,
}

#[cfg(feature = "host")]
#[derive(Clone, Debug)]
pub struct BotOffer {
    pub scope: BotScope,
    pub task: TaskId,
}

/// Held only during preparation; never reconstructed from stored operations.
#[cfg(feature = "host")]
pub struct BotClaim {
    pub(super) offer: BotOffer,
    pub(super) operation: OperationId,
}

pub const MAX_TEXT_BYTES: usize = 128 * 1024;
pub const MAX_SAVED_COMPOSER_BYTES: usize = MAX_TEXT_BYTES * 8;
pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;
pub const MAX_RECORD_ARTIFACTS: usize = 32;
pub const MAX_BINDINGS: usize = 64;
pub const PAGE_SIZE: usize = 32;
pub const DEFAULT_CONVERSATION_TITLE: &str = "Conversation";

#[derive(Debug, Serialize)]
pub struct ResumeSummary {
    pub id: ConversationId,
    #[serde(skip)]
    pub temporary: bool,
    pub title: String,
    pub workspace: String,
    pub last_bound_agent: Option<String>,
    pub activity_unix_ms: Option<i64>,
}

pub struct ResumePickerEntry {
    pub id: ConversationId,
    pub title: String,
    pub workspace: String,
    pub activity_unix_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct GitProject {
    pub main: PathBuf,
    pub common_dir: PathBuf,
}

#[derive(Clone, Debug)]
pub struct GitCheckout {
    pub project: GitProject,
    pub root: PathBuf,
}

#[derive(Debug)]
pub struct ConversationInfo {
    pub id: ConversationId,
    pub workspace: PathBuf,
    pub checkout: Option<GitCheckout>,
    pub previous_workspace: Option<PathBuf>,
    pub title: String,
    pub active_binding: Option<BindingId>,
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub id: BindingId,
    pub agent_instance: String,
    pub compatibility: String,
    pub native: Option<NativeSession>,
}

/// Both values must be adapter-vetted and credential-free. The readable ID, not
/// the opaque resume value, is included in history exports.
#[derive(Clone, PartialEq, Eq)]
pub struct NativeSession {
    pub resume_ref: String,
    pub source_id: String,
}

impl std::fmt::Debug for NativeSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSession")
            .field("source_id", &self.source_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecordContent {
    BotDispatch {
        link: e_runtime::bot::SessionLink,
    },
    Btw {
        exchange: e_runtime::shared_session::BtwExchange,
    },
    CallbackBatch {
        rows: Vec<e_runtime::shared_session::TaskReturn>,
    },
    CallbackSilent {
        batch: TaskId,
    },
    User {
        text: String,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completed_unix_ms: Option<u64>,
    },
    InterruptedReply {
        text: String,
        interrupted_unix_ms: u64,
    },
    ToolSummary {
        tool: String,
        summary: String,
        #[serde(skip)]
        facts: e_runtime::shared_session::ToolFacts,
        // Branches inherit facts, never preview links. Neither enters exported JSON.
        #[serde(skip)]
        preview: Option<(String, Box<e_runtime::tool_snapshot::ToolSnapshot>)>,
    },
    RunOutcome {
        outcome: RunOutcome,
    },
    BindingChanged {
        previous: Option<BindingId>,
    },
}

#[derive(Debug)]
pub struct Record {
    pub id: RecordId,
    pub binding: BindingId,
    pub run: Option<RunId>,
    pub native_item: Option<String>,
    pub content: RecordContent,
    pub attachments: Vec<ArtifactId>,
}

pub fn record_json(mut record: Record) -> serde_json::Value {
    if let RecordContent::Assistant {
        completed_unix_ms, ..
    } = &mut record.content
    {
        *completed_unix_ms = None;
    }
    if let RecordContent::User { text } = &mut record.content {
        if let std::borrow::Cow::Owned(rendered) = e_runtime::reply_citations::provider_text(text) {
            *text = rendered;
        }
    }
    serde_json::json!({"binding": record.binding, "run": record.run, "record": record.id, "content": record.content, "artifacts": record.attachments})
}

/// An immutable upper bound for chronological record pages, not a native head.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Watermark(pub(super) i64);

impl Watermark {
    pub fn from_sequence(sequence: u64) -> Option<Self> {
        i64::try_from(sequence)
            .ok()
            .filter(|sequence| *sequence > 0)
            .map(Self)
    }

    pub fn sequence(self) -> u64 {
        self.0.cast_unsigned()
    }
}

#[derive(Debug)]
pub struct RecordPage {
    pub records: Vec<(Watermark, Record)>,
    pub next_after: Option<Watermark>,
}

#[derive(Debug)]
pub enum LocalRecord {
    Captured(Record),
    CenteredNotice(String),
}

#[derive(Debug)]
pub struct LocalRecordPage {
    pub entries: Vec<(Watermark, LocalRecord)>,
    pub next_after: Option<Watermark>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub id: HandoffId,
    pub target: BindingId,
    pub watermark: Watermark,
    pub selected: Vec<RecordId>,
    pub omitted: Vec<RecordId>,
    pub history_index: Option<ArtifactId>,
    pub instruction_version: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryKind {
    Input { run: RunId },
    Context { handoff: HandoffId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i64)]
pub enum DeliveryState {
    Prepared = 0,
    Uncertain = 1,
    Accepted = 2,
    Consumed = 3,
    Settled = 4,
    Rejected = 5,
}

impl DeliveryState {
    pub(super) fn decode(value: i64) -> Result<Self> {
        use DeliveryState::*;
        match value {
            0 => Ok(Prepared),
            1 => Ok(Uncertain),
            2 => Ok(Accepted),
            3 => Ok(Consumed),
            4 => Ok(Settled),
            5 => Ok(Rejected),
            _ => Err(Error::Invalid("invalid persisted delivery state")),
        }
    }

    pub(super) fn permits(self, next: Self) -> bool {
        use DeliveryState::*;
        matches!(
            (self, next),
            (Prepared, Uncertain | Rejected)
                | (Uncertain, Accepted | Consumed | Settled | Rejected)
                | (Accepted, Consumed | Settled)
                | (Consumed, Settled)
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Delivery {
    pub operation: OperationId,
    pub binding: BindingId,
    pub kind: DeliveryKind,
    pub state: DeliveryState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedModel {
    pub backend: e_runtime::BackendId,
    pub provider: String,
    pub model: String,
}

impl UsedModel {
    pub(super) fn validate(&self) -> Result<()> {
        label(&self.provider, 256)?;
        label(&self.model, 512)?;
        if self.provider.trim().is_empty() || self.model.trim().is_empty() {
            return Err(Error::Invalid("provider and model must not be blank"));
        }
        Ok(())
    }
}

pub fn label(s: &str, max: usize) -> Result<()> {
    if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
        Err(Error::Invalid("invalid or oversized provenance label"))
    } else {
        Ok(())
    }
}
