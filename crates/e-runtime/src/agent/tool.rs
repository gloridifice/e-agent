//! Kernel-neutral tool presentation facts.

/// Workspace-relative display form of a file path: paths inside the workspace
/// lose the workspace prefix, paths outside keep their absolute form. Both
/// sides are normalized to forward slashes and compared case-insensitively,
/// so Windows and POSIX drives both relativize. Pure string work — the client
/// never reads the file.
pub fn workspace_relative_path(path: &str, workspace: Option<&str>) -> String {
    let normalize = |value: &str| value.trim_end_matches(['/', '\\']).replace('\\', "/");
    let normalized_path = normalize(path);
    let Some(workspace) = workspace else {
        return normalized_path;
    };
    let normalized_workspace = normalize(workspace);
    let path_parts = normalized_path.split('/').collect::<Vec<_>>();
    let workspace_parts = normalized_workspace.split('/').collect::<Vec<_>>();
    let inside = path_parts.len() >= workspace_parts.len()
        && path_parts
            .iter()
            .zip(&workspace_parts)
            .all(|(left, right)| left.eq_ignore_ascii_case(right));
    if !inside {
        return normalized_path;
    }
    let relative = &path_parts[workspace_parts.len()..];
    if relative.is_empty() {
        ".".into()
    } else {
        relative.join("/")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ToolCapability {
    Read,
    SkillRead,
    View,
    Edit,
    Insert,
    Replace,
    Search,
    Command,
    Create,
    Generic,
    Custom { namespace: String, name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ActivityState {
    Waiting,
    Running,
    Success,
    Failure,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToolReference {
    Path {
        path: String,
    },
    Link {
        label: Option<String>,
        url: String,
    },
    Text {
        text: String,
    },
    Diff {
        path: Option<String>,
        diff: String,
    },
    Lines {
        path: String,
        start: usize,
        lines: Vec<String>,
    },
    SearchResult {
        query: String,
        matches: Vec<String>,
    },
    Command {
        command: String,
    },
    Markdown {
        source: String,
    },
    PlainText {
        text: String,
    },
    Hunks(Vec<crate::tool_data::MutationHunk>),
    Custom {
        namespace: String,
        kind: String,
        value: String,
    },
}

impl ToolReference {
    /// Path-bearing references rewritten to their workspace-relative display
    /// form (`workspace_relative_path`); every other reference is returned
    /// unchanged.
    pub fn relativized(&self, workspace: Option<&str>) -> ToolReference {
        match self {
            Self::Path { path } => Self::Path {
                path: workspace_relative_path(path, workspace),
            },
            Self::Lines { path, start, lines } => Self::Lines {
                path: workspace_relative_path(path, workspace),
                start: *start,
                lines: lines.clone(),
            },
            Self::Hunks(hunks) => Self::Hunks(
                hunks
                    .iter()
                    .map(|hunk| crate::tool_data::MutationHunk {
                        path: hunk
                            .path
                            .as_deref()
                            .map(|path| workspace_relative_path(path, workspace)),
                        ..hunk.clone()
                    })
                    .collect(),
            ),
            _ => self.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolItem {
    pub id: String,
    pub label: String,
    pub reference: ToolReference,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolActivity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<crate::tool_observation::ToolMetadata>,
    pub id: String,
    pub capability: ToolCapability,
    pub label: String,
    pub summary: String,
    pub state: ActivityState,
    pub reference: Option<ToolReference>,
    pub items: Vec<ToolItem>,
    /// Adapter-provided structured preview seed (common-format tools).
    /// Mutation tools carry their preview through `reference` instead.
    pub preview: Option<crate::tool_data::ToolPreview>,
}

impl ToolActivity {
    pub fn operand_notice(&self, chinese: bool) -> Option<&'static str> {
        self.metadata.as_ref()?.availability?.explanation(chinese)
    }
}
