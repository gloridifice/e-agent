use crate::Binding;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    #[default]
    Full,
    Automatic,
    Manual,
}

impl PermissionLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "full" => Some(Self::Full),
            "automatic" => Some(Self::Automatic),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Full => Self::Automatic,
            Self::Automatic => Self::Manual,
            Self::Manual => Self::Full,
        }
    }
    pub fn label(self, chinese: bool) -> &'static str {
        match (self, chinese) {
            (Self::Full, true) => "完全访问",
            (Self::Automatic, true) => "自动审批",
            (Self::Manual, true) => "手动审批",
            (Self::Full, false) => "Full access",
            (Self::Automatic, false) => "Auto approval",
            (Self::Manual, false) => "Manual approval",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Permissions {
    pub global: PermissionLevel,
    pub session: Option<PermissionLevel>,
}
impl Permissions {
    pub fn effective(self) -> PermissionLevel {
        self.session.unwrap_or(self.global)
    }
    pub fn cycle(self) -> Option<PermissionLevel> {
        match self.session {
            None => Some(PermissionLevel::Full),
            Some(PermissionLevel::Manual) => None,
            Some(level) => Some(level.next()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApprovalKey {
    pub binding: Binding,
    pub request_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApprovalDecision {
    Approve,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApprovalAction {
    Command,
    FileChange,
    Permission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApprovalScope {
    Once,
    Turn,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApprovalField {
    pub label: String,
    pub value: String,
}

/// Service-only evidence. Never accept policy inputs back from IPC clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOperation {
    Command {
        line: String,
        exact: bool,
    },
    Read,
    Change,
    Grant,
    Native,
    /// A live ACP tool callback, but not a consistent review for a narrower policy.
    CurrentRequestOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApprovalReview {
    #[serde(skip)]
    pub automation: Option<ToolOperation>,
    pub key: ApprovalKey,
    pub action: ApprovalAction,
    pub scope: ApprovalScope,
    pub fields: Vec<ApprovalField>,
    pub reason: Option<String>,
    pub child_task: Option<String>,
}

impl ApprovalReview {
    /// Refuse unreviewable requests rather than silently shortening them.
    pub fn is_reviewable(&self, label: &str) -> bool {
        let fields = self.fields.iter().flat_map(|f| [&*f.label, &*f.value]);
        let text = std::iter::once(label)
            .chain(fields)
            .chain(self.reason.as_deref())
            .chain(self.child_task.as_deref());
        let mut bytes = 0;
        !label.trim().is_empty()
            && !label.contains('\n')
            && !self.fields.is_empty()
            && self.fields.iter().all(|f| !f.label.trim().is_empty() && !f.label.contains('\n'))
            && text.into_iter().all(|text| {
            bytes += text.len();
            bytes <= 64 * 1024 && !text.chars().any(|ch| {
                (ch.is_control() && ch != '\n')
                    || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        })
    }
}
