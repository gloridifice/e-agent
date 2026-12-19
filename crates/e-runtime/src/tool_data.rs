//! Structured tool observations; no terminal or layout state.

/// Display semantics for a single, literal tool Preview section.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PreviewSection {
    #[default]
    Plain,
    Name,
    Path,
    Json,
    Command,
    Terminal,
    Source {
        path: String,
        start: usize,
    },
    Diff {
        path: String,
        start: usize,
    },
}

/// A 1-based inclusive line window. `end: None` is open-ended (through EOF).
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct LineSelection {
    pub start: usize,
    pub end: Option<usize>,
}

/// Settled command metrics: retained line count, truncation qualification, and
/// wall-clock duration in milliseconds (None while still running or unknown).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub struct ToolMetrics {
    pub output_lines: usize,
    pub truncated: bool,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ToolPreviewPrimary {
    Location {
        path: String,
        lines: Option<LineSelection>,
    },
    Locations {
        paths: Vec<String>,
        omitted: bool,
    },
    Named {
        tool: String,
        server: Option<String>,
    },
    Command {
        command: String,
        metrics: ToolMetrics,
    },
    Search {
        query: String,
        path: Option<String>,
    },
    Json {
        source: String,
        truncated: bool,
    },
}

impl ToolPreviewPrimary {
    pub fn activity_operand(&self) -> Option<String> {
        Some(match self {
            Self::Location { path, .. } => path.clone(),
            Self::Locations { paths, omitted } => {
                let first = paths.first()?;
                match (paths.len() - 1, omitted) {
                    (0, false) => first.clone(),
                    (_, true) => format!("{first} (+more)"),
                    (n, false) => format!("{first} (+{n})"),
                }
            }
            Self::Named { tool, server } => server
                .as_ref()
                .map_or_else(|| tool.clone(), |server| format!("{tool} · {server}")),
            Self::Command { command, .. } => command.lines().next()?.replace('\t', " "),
            Self::Search { query, .. } if !query.is_empty() => query.clone(),
            _ => return None,
        })
    }
}

/// Accept only literal display operands. Command Preview may keep line breaks
/// but never receives escape sequences or invisible direction controls.
pub fn literal_tool_text(value: &str, max_bytes: usize, multiline: bool) -> Option<String> {
    let normalized;
    let value = if multiline && value.contains("\r\n") {
        normalized = value.replace("\r\n", "\n");
        &normalized
    } else {
        value
    };
    if value.trim().is_empty()
        || value.chars().any(|ch| {
            (ch.is_control() && !(multiline && matches!(ch, '\n' | '\t')))
                || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    if value.len() > max_bytes {
        let end = value.floor_char_boundary(max_bytes.saturating_sub('…'.len_utf8()));
        return Some(format!("{}…", &value[..end]));
    }
    Some(value.to_owned())
}

pub fn literal_tool_path(value: &str) -> Option<String> {
    (value.len() <= 4096)
        .then(|| literal_tool_text(value, 4096, false))
        .flatten()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ToolPreviewSecondary {
    Terminal { output: String, truncated: bool },
}

/// Provider-neutral structured tool preview. Semantic content only: no Ratatui
/// styles, no terminal-width wrapping, and no DSH-specific field names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ToolPreview {
    pub name: String,
    pub primary: ToolPreviewPrimary,
    pub secondary: Option<ToolPreviewSecondary>,
}

/// Event-authored unified mutation text. The optional path is a syntax hint;
/// `source` remains unchanged so adapters never need to parse or recompute it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct MutationDiff {
    pub path: Option<String>,
    pub source: String,
}

/// One event-supplied mutation fragment. `old`/`new` are the raw before/after
/// texts; `anchor_line` records an insert's 0-based insertion line when the
/// event supplied no before-image.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct MutationHunk {
    pub path: Option<String>,
    pub old: Option<String>,
    pub new: Option<String>,
    pub anchor_line: Option<usize>,
}

impl MutationHunk {
    pub fn display_diff(&self) -> String {
        let mut result = String::new();
        if let Some(path) = &self.path {
            result.push_str(&format!("--- {path}\n+++ {path}\n"));
        }
        for (sign, text) in [('-', &self.old), ('+', &self.new)] {
            for line in text.iter().flat_map(|text| text.lines()) {
                result.push(sign);
                result.push_str(line);
                result.push('\n');
            }
        }
        result
    }
}
