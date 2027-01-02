//! Provider-neutral evidence. Only the compact identity and existing display DTOs cross IPC.
use crate::{
    agent::{
        ActivityState, TimelineFact, ToolActivity, ToolCapability, ToolExecutionMetrics, ToolItem,
        ToolReference,
    },
    shared_session::{ToolFacts, ToolKind, ToolStatus},
    tool_data::{
        literal_tool_path, literal_tool_text, LineSelection, MutationDiff, MutationHunk,
        ToolPreview, ToolPreviewPrimary as Primary,
    },
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Read,
    Write,
    Edit,
    Command,
    Search,
    List,
    Custom,
}

impl Operation {
    pub fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Edit => "edit",
            Self::Command => "command",
            Self::Search => "search",
            Self::List => "list",
            Self::Custom => "custom",
        }
    }
    pub fn kind(self) -> ToolKind {
        match self {
            Self::Read | Self::Write | Self::Edit | Self::List => ToolKind::File,
            Self::Search => ToolKind::Search,
            Self::Command => ToolKind::Command,
            Self::Custom => ToolKind::Tool,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Sh,
    Fish,
    Pwsh,
    PowerShell,
    Cmd,
    Nushell,
    Custom(String),
    #[default]
    Unknown,
}

impl Shell {
    pub fn explicit(name: Option<&str>) -> Self {
        let Some(name) = name.filter(|s| !s.is_empty() && s.len() <= 4096) else {
            return Self::Unknown;
        };
        let lower = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let key = lower.strip_suffix(".exe").unwrap_or(&lower);
        match key {
            "bash" => Self::Bash,
            "zsh" => Self::Zsh,
            "sh" => Self::Sh,
            "fish" => Self::Fish,
            "pwsh" => Self::Pwsh,
            "powershell" => Self::PowerShell,
            "cmd" => Self::Cmd,
            "nu" | "nushell" => Self::Nushell,
            "unknown" => Self::Unknown,
            _ if safe_shell(key) && !name.contains(['/', '\\']) => Self::Custom(key.into()),
            _ => Self::Unknown,
        }
    }
    pub fn key(&self) -> &str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Sh => "sh",
            Self::Fish => "fish",
            Self::Pwsh => "pwsh",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
            Self::Nushell => "nushell",
            Self::Custom(s) if safe_shell(s) => s,
            _ => "unknown",
        }
    }
}

pub fn safe_shell(value: &str) -> bool {
    value.len() <= 32
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        && !sensitive(value)
}

pub const PROTECTED_DETAIL: &str = "(Sensitive information protected)";

pub fn sensitive(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "authorization",
        "bearer ",
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private key",
        "sk-",
        "ghp_",
        "xoxb-",
        "://",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperandAvailability {
    Present,
    Unavailable,
    Withheld,
}

impl OperandAvailability {
    pub fn explanation(self, chinese: bool) -> Option<&'static str> {
        match (self, chinese) {
            (Self::Present, _) => None,
            (Self::Unavailable, false) => Some("Tool details unavailable"),
            (Self::Unavailable, true) => Some("工具详情不可用"),
            (Self::Withheld, false) => Some("Tool details withheld from Preview"),
            (Self::Withheld, true) => Some("工具详情不在预览中公开"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Operand<T> {
    Present(T),
    #[default]
    Unavailable,
    Withheld,
}

impl<T> Operand<T> {
    pub fn availability(&self) -> OperandAvailability {
        match self {
            Self::Present(_) => OperandAvailability::Present,
            Self::Unavailable => OperandAvailability::Unavailable,
            Self::Withheld => OperandAvailability::Withheld,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMetadata {
    /// Consumed before capture, never a client-supplied authorization signal.
    #[serde(skip)]
    pub history_lookup: bool,
    #[serde(skip)]
    pub command_cwd: Option<String>,
    pub operation: Operation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    pub operand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<OperandAvailability>,
}

impl ToolMetadata {
    pub fn facts(&self, status: ToolStatus) -> ToolFacts {
        ToolFacts {
            operation: Some(self.operation),
            kind: self.operation.kind(),
            shell: self.shell.clone(),
            operand: self
                .operand
                .as_deref()
                .and_then(|value| literal_tool_text(value, 512, false)),
            status,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Targets {
    paths: Vec<(String, Option<String>)>,
    moves: Vec<(String, String)>,
    pub lines: Option<LineSelection>,
    pub omitted: bool,
}
impl Targets {
    fn merge(&mut self, old: &Self, limit: usize) {
        let update = std::mem::replace(self, old.clone());
        self.omitted |= update.omitted;
        self.lines = update.lines.or(self.lines.take());
        for (path, diff) in update.paths {
            self.add(&path, diff.as_deref(), limit);
        }
        for (from, to) in update.moves {
            self.move_to(&from, &to, limit);
        }
    }
    pub fn move_to(&mut self, from: &str, to: &str, limit: usize) {
        self.add(to, None, limit);
        if from == to || !self.paths().any(|p| p == from) || !self.paths().any(|p| p == to) {
            return;
        }
        if let Some((_, dest)) = self.moves.iter_mut().find(|(src, _)| src == from) {
            to.clone_into(dest);
        } else {
            self.moves.push((from.into(), to.into()));
        }
    }
    pub fn one(path: Option<&str>) -> Self {
        let mut targets = Self::default();
        if let Some(path) = path {
            targets.add(path, None, 1);
        }
        targets
    }
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.paths.iter().map(|(path, _)| path.as_str())
    }
    pub fn add(&mut self, path: &str, diff: Option<&str>, limit: usize) {
        let Some(path) = literal_tool_path(path) else {
            return;
        };
        let diff = diff
            .filter(|s| s.len() <= 2048)
            .and_then(|s| literal_tool_text(s, 2048, true));
        if let Some((_, old)) = self.paths.iter_mut().find(|(p, _)| p == &path) {
            if diff.is_some() {
                *old = diff;
            }
        } else if self.paths.len() < limit {
            self.paths.push((path, diff));
        } else {
            self.omitted = true;
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditMode {
    #[default]
    Edit,
    Insert,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    Read {
        targets: Targets,
        view: bool,
    },
    Write(Targets),
    Edit {
        targets: Targets,
        mode: EditMode,
        hunks: Vec<MutationHunk>,
    },
    Command {
        shell: Shell,
        command: Operand<String>,
        cwd: Option<String>,
    },
    Search {
        query: Option<String>,
        path: Option<String>,
    },
    List {
        path: Option<String>,
    },
    Custom {
        namespace: Option<String>,
        name: Option<String>,
        server: Option<String>,
        fallback: Option<String>,
    },
}

pub fn is_history_tool_name(name: &str) -> bool {
    [
        "e_history_search",
        "e_history_read",
        "e_memory",
        "e_session_list",
        "e_session_status",
        "e_session_search",
        "e_session_read",
    ]
    .into_iter()
    .any(|tool| {
        name == tool
            || [
                "mcp__e-agent__",
                "mcp_e-agent_",
                "mcp_e_agent_",
                "mcp__e_agent_",
            ]
            .into_iter()
            .any(|prefix| name.strip_prefix(prefix) == Some(tool))
    })
}

impl ToolCall {
    pub fn command(shell: Shell, command: Option<&str>, cwd: Option<&str>) -> Self {
        Self::Command {
            shell,
            command: command.map_or(Operand::Unavailable, |text| {
                literal_tool_text(text, 8192, true).map_or(Operand::Withheld, Operand::Present)
            }),
            cwd: cwd.and_then(literal_tool_path),
        }
    }
    pub fn search(query: Option<&str>, path: Option<&str>) -> Self {
        Self::Search {
            query: query.and_then(|s| literal_tool_text(s, 4096, false)),
            path: path.and_then(literal_tool_path),
        }
    }
    pub fn custom(
        namespace: Option<&str>,
        name: Option<&str>,
        server: Option<&str>,
        fallback: Option<&str>,
    ) -> Self {
        let id = |s: &str| literal_tool_text(s, 256, false);
        Self::Custom {
            namespace: namespace.and_then(id),
            name: name.and_then(id),
            server: server.and_then(id),
            fallback: fallback.and_then(id),
        }
    }
    /// Fill gaps only from an already correlated call, never a display record.
    pub fn enriched(mut self, previous: Option<&Self>, limit: usize) -> Self {
        let Some(prior) = previous else { return self };
        match (&mut self, prior) {
            (
                Self::Command {
                    shell,
                    command,
                    cwd,
                },
                Self::Command {
                    shell: old,
                    command: cmd,
                    cwd: dir,
                },
            ) => {
                if *shell == Shell::Unknown {
                    *shell = old.clone();
                }
                if *command == Operand::Unavailable {
                    command.clone_from(cmd);
                }
                if cwd.is_none() {
                    cwd.clone_from(dir);
                }
            }
            (Self::Search { query, path }, Self::Search { query: q, path: p }) => {
                if query.is_none() {
                    query.clone_from(q);
                }
                if path.is_none() {
                    path.clone_from(p);
                }
            }
            (
                Self::Read { targets, view },
                Self::Read {
                    targets: old,
                    view: v,
                },
            ) if view == v => targets.merge(old, limit),
            (Self::Write(targets), Self::Write(old)) => targets.merge(old, limit),
            (
                Self::Edit { targets, hunks, .. },
                Self::Edit {
                    targets: old,
                    hunks: changes,
                    ..
                },
            ) => {
                targets.merge(old, limit);
                if hunks.is_empty() {
                    hunks.clone_from(changes);
                }
            }
            (Self::List { path }, Self::List { path: old }) if path.is_none() => {
                path.clone_from(old)
            }
            (
                Self::Custom {
                    namespace,
                    name,
                    server,
                    fallback,
                },
                Self::Custom {
                    namespace: ns,
                    name: n,
                    server: s,
                    fallback: f,
                },
            ) if namespace == ns => {
                if name.is_none() {
                    name.clone_from(n);
                }
                if server.is_none() {
                    server.clone_from(s);
                }
                if fallback.is_none() {
                    fallback.clone_from(f);
                }
            }
            _ => {}
        }
        self
    }
    fn history_lookup(&self) -> bool {
        let Self::Custom {
            name: Some(name),
            server,
            ..
        } = self
        else {
            return false;
        };
        server.as_deref().is_none_or(|s| s == "e-agent") && is_history_tool_name(name)
    }
    pub fn operation(&self) -> Operation {
        match self {
            Self::Read { .. } => Operation::Read,
            Self::Write(_) => Operation::Write,
            Self::Edit { .. } => Operation::Edit,
            Self::Command { .. } => Operation::Command,
            Self::Search { .. } => Operation::Search,
            Self::List { .. } => Operation::List,
            Self::Custom { .. } => Operation::Custom,
        }
    }
    pub fn capability(&self) -> ToolCapability {
        match self {
            Self::Read { view: true, .. } => ToolCapability::View,
            Self::Read { targets, .. } if skill(targets).is_some() => ToolCapability::SkillRead,
            Self::Read { .. } => ToolCapability::Read,
            Self::Write(_) => ToolCapability::Create,
            Self::Edit { mode, .. } => match mode {
                EditMode::Insert => ToolCapability::Insert,
                EditMode::Replace => ToolCapability::Replace,
                EditMode::Edit => ToolCapability::Edit,
            },
            Self::Command { .. } => ToolCapability::Command,
            Self::Search { .. } | Self::List { .. } => ToolCapability::Search,
            Self::Custom {
                namespace: Some(ns),
                name: Some(name),
                ..
            } => ToolCapability::Custom {
                namespace: ns.clone(),
                name: name.clone(),
            },
            Self::Custom { .. } => ToolCapability::Generic,
        }
    }
    pub fn invoke(self, id: impl Into<String>, state: ActivityState) -> ToolInvocation {
        ToolInvocation {
            id: id.into(),
            state,
            call: self,
            parent: None,
            arguments: None,
        }
    }
}

fn skill(targets: &Targets) -> Option<&str> {
    let [(path, _)] = targets.paths.as_slice() else {
        return None;
    };
    let mut parts = path.rsplit(['/', '\\']);
    (parts.next() == Some("SKILL.md")).then(|| {
        parts
            .next()
            .filter(|part| !matches!(*part, "" | "." | ".."))
            .unwrap_or_default()
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInvocation {
    pub id: String,
    pub state: ActivityState,
    pub call: ToolCall,
    pub parent: Option<(String, String)>,
    pub arguments: Option<(String, bool)>,
}
impl ToolInvocation {
    pub fn fact(self) -> TimelineFact {
        let parent = self.parent.clone();
        let activity = self.project();
        match parent {
            Some((root_id, parent_id)) => TimelineFact::SubagentStarted {
                root_id,
                parent_id,
                activity,
            },
            None => TimelineFact::ToolCall(activity),
        }
    }
    pub fn project(self) -> ToolActivity {
        let history_lookup = self.call.history_lookup();
        let capability = self.call.capability();
        let operation = self.call.operation();
        let mut shell = None;
        let mut command_cwd = None;
        let mut reference = None;
        let mut items = Vec::new();
        let mut summary = None;
        let mut preview_name = None;
        let mut operand = None;
        let mut availability = None;
        let (label, primary) = match self.call {
            ToolCall::Command {
                shell: identity,
                command,
                cwd,
            } => {
                command_cwd = cwd;
                let key = identity.key();
                shell = Some(key.to_owned());
                let label = if key == "unknown" { "command" } else { key };
                availability = Some(command.availability());
                let primary = if let Operand::Present(command) = command {
                    reference = Some(ToolReference::Command {
                        command: command.clone(),
                    });
                    Some(Primary::Command {
                        command,
                        metrics: Default::default(),
                    })
                } else {
                    None
                };
                (label.to_owned(), primary)
            }
            ToolCall::Search { query, path } => {
                if let Some(q) = &query {
                    reference = Some(ToolReference::SearchResult {
                        query: q.clone(),
                        matches: vec![],
                    });
                    if let Some(p) = &path {
                        summary = Some(format!("{q:?} at {p:?}"));
                    }
                } else {
                    summary = path.clone();
                }
                (
                    "search".into(),
                    (query.is_some() || path.is_some()).then(|| Primary::Search {
                        query: query.unwrap_or_default(),
                        path,
                    }),
                )
            }
            ToolCall::List { path } => (
                "list".into(),
                path.map(|path| {
                    reference = Some(ToolReference::Path { path: path.clone() });
                    Primary::Location { path, lines: None }
                }),
            ),
            ToolCall::Custom {
                name,
                server,
                fallback,
                ..
            } => {
                let label = fallback
                    .or_else(|| name.clone())
                    .unwrap_or_else(|| "tool".into());
                if name.as_ref() == Some(&label) && server.is_none() {
                    summary = Some(String::new());
                }
                (label, name.map(|tool| Primary::Named { tool, server }))
            }
            file => {
                let (label, targets) = match file {
                    ToolCall::Read { targets, view } => {
                        if !view {
                            summary = skill(&targets).map(str::to_owned);
                        }
                        (if view { "view" } else { "read" }, targets)
                    }
                    ToolCall::Write(t) => ("write", t),
                    ToolCall::Edit {
                        targets,
                        mode,
                        hunks,
                    } => {
                        if !hunks.is_empty() {
                            reference = Some(ToolReference::Hunks(hunks));
                        }
                        (
                            match mode {
                                EditMode::Edit => "edit",
                                EditMode::Replace => "replace",
                                EditMode::Insert => "insert",
                            },
                            targets,
                        )
                    }
                    _ => unreachable!(),
                };
                if let Some((from, to)) = targets.moves.first() {
                    let mut text = format!("{from} → {to}");
                    if targets.omitted {
                        text.push_str(" (+more)");
                    } else if targets.paths.len() > 2 {
                        text.push_str(&format!(" (+{})", targets.paths.len() - 2));
                    }
                    operand = Some(text);
                    let moves = targets
                        .moves
                        .iter()
                        .map(|(from, to)| format!("{from} → {to}"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    preview_name = Some(format!("{label} · {moves}"));
                }
                for (index, (path, diff)) in targets.paths.iter().enumerate() {
                    let item = match diff {
                        Some(diff) => ToolReference::Diff {
                            path: Some(path.clone()),
                            diff: diff.clone(),
                        },
                        None if operation == Operation::Read => ToolReference::Lines {
                            path: path.clone(),
                            start: targets.lines.as_ref().map_or(1, |l| l.start),
                            lines: vec![],
                        },
                        None => ToolReference::Path { path: path.clone() },
                    };
                    items.push(ToolItem {
                        id: format!("target:{index}"),
                        label: path.clone(),
                        reference: item,
                    });
                }
                let primary = match items.as_slice() {
                    [] => None,
                    [item] if !targets.omitted => {
                        operand = Some(item.label.clone());
                        if reference.is_none() {
                            reference = Some(if operation == Operation::Read {
                                ToolReference::Path {
                                    path: item.label.clone(),
                                }
                            } else {
                                item.reference.clone()
                            });
                        }
                        (operation != Operation::Edit
                            && !matches!(
                                reference,
                                Some(ToolReference::Hunks(_) | ToolReference::Diff { .. })
                            ))
                        .then(|| Primary::Location {
                            path: item.label.clone(),
                            lines: targets.lines,
                        })
                    }
                    _ => Some(Primary::Locations {
                        paths: items.iter().map(|i| i.label.clone()).collect(),
                        omitted: targets.omitted,
                    }),
                };
                (label.into(), primary)
            }
        };
        let operand = operand.or_else(|| primary.as_ref()?.activity_operand());
        let summary = summary.or_else(|| operand.clone()).unwrap_or_default();
        let operand = operand.filter(|v| !sensitive(v)).and_then(|s| {
            let limit = if operation == Operation::Read {
                4096
            } else {
                512
            };
            literal_tool_text(&s, limit, false)
        });
        let primary = self
            .arguments
            .map(|(source, truncated)| Primary::Json { source, truncated })
            .or(primary);
        let availability = if primary.is_some() || reference.is_some() || !items.is_empty() {
            Some(OperandAvailability::Present)
        } else {
            availability.or_else(|| {
                (operation != Operation::Custom).then_some(OperandAvailability::Unavailable)
            })
        };
        ToolActivity {
            id: self.id,
            state: self.state,
            capability,
            summary,
            preview: primary.map(|primary| ToolPreview {
                name: preview_name.unwrap_or_else(|| label.clone()),
                primary,
                secondary: None,
            }),
            label,
            reference,
            items,
            metadata: Some(ToolMetadata {
                history_lookup,
                command_cwd,
                operation,
                shell,
                operand,
                availability,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolResult {
    pub output: Option<String>,
    pub truncated: bool,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<u64>,
    pub diff: Option<MutationDiff>,
    pub hunks: Vec<MutationHunk>,
}
impl ToolResult {
    pub fn outcome(&self, state: ActivityState) -> ActivityState {
        if state == ActivityState::Success && self.exit_code.is_some_and(|code| code != 0) {
            ActivityState::Failure
        } else {
            state
        }
    }
    pub fn project(
        self,
        activity_id: String,
        state: ActivityState,
        starts_thinking: bool,
    ) -> TimelineFact {
        let state = self.outcome(state);
        let execution_metrics = (self.duration_ms.is_some()
            || self.exit_code.is_some()
            || self.output.as_deref().is_none_or(str::is_empty))
        .then(|| ToolExecutionMetrics {
            exit_code: self.exit_code,
            duration_ms: self.duration_ms,
            output_lines: self.output.as_ref().map(|s| s.lines().count()),
            output_lines_truncated: self.truncated,
            started_unix_ms: None,
            ended_unix_ms: None,
        });
        TimelineFact::ToolResult {
            activity_id,
            state,
            output: self.output.unwrap_or_default(),
            output_truncated: self.truncated,
            execution_metrics,
            starts_thinking,
            mutation_diff: self.diff,
            mutation_hunks: self.hunks,
        }
    }
    pub fn nested(
        self,
        id: String,
        state: ActivityState,
        update: Option<ToolInvocation>,
    ) -> TimelineFact {
        TimelineFact::SubagentFinished {
            id,
            failed: self.outcome(state) == ActivityState::Failure,
            output: self.output.unwrap_or_default(),
            output_truncated: self.truncated,
            update: update.map(|call| Box::new(call.project())),
        }
    }
}
