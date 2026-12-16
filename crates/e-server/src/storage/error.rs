use std::{fmt, io, path::PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictReason {
    PrivateCheckpoint,
    CrossWorkspaceDelegation,
    OutstandingWork,
    WorkspaceOwnership,
}

#[derive(Debug)]
pub enum Error {
    Maintenance(ConflictReason, &'static str),
    Invalid(&'static str),
    Limit(&'static str),
    ContextTransportCapacity,
    ContextModelBudget,
    Missing(&'static str),
    Conflict(&'static str),
    Busy,
    Locked,
    Closed,
    Entropy,
    ForeignDatabase,
    SchemaVersion(i64),
    UnsafePath(PathBuf),
    Integrity(PathBuf),
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Maintenance(_, why)
            | Self::Invalid(why)
            | Self::Limit(why)
            | Self::Missing(why)
            | Self::Conflict(why) => f.write_str(why),
            Self::ContextModelBudget => f.write_str("Conversation handoff exceeds the estimated model input budget; nothing was sent"),
            Self::ContextTransportCapacity => f.write_str("Complete conversation context exceeds the target transport capacity; nothing was sent"),
            Self::Busy => {
                f.write_str("history worker is busy; try again after pending work completes")
            }
            Self::Locked => f.write_str("another worker owns this conversation"),
            Self::Closed => {
                f.write_str("history worker stopped; check durable state before retrying")
            }
            Self::Entropy => f.write_str("cannot reserve a random history identity"),
            Self::ForeignDatabase => {
                f.write_str("not an e-agent history database; original left intact")
            }
            Self::SchemaVersion(version) => write!(
                f,
                "unsupported e-agent history schema version {version}; original left intact"
            ),
            Self::UnsafePath(path) => write!(f, "unsafe history storage path: {}", path.display()),
            Self::Integrity(path) => write!(
                f,
                "history artifact is missing or changed: {}",
                path.display()
            ),
            Self::Io(e) => write!(f, "history filesystem: {e}"),
            Self::Sqlite(e) => write!(f, "history database: {e}"),
            Self::Json(e) => write!(f, "history format: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) => Some(source),
            Self::Sqlite(source) => Some(source),
            Self::Json(source) => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}
impl From<serde_json::Error> for Error {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}
