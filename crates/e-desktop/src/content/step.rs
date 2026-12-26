use super::*;
use e_runtime::{shared_session::ToolKind, tool_observation::Operation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepKind {
    Thought,
    Read,
    Edit,
    Image,
    Command,
    Test,
    Search,
    List,
    Custom,
}

impl StepKind {
    pub(crate) fn of(item: &Item) -> Option<Self> {
        let Item::Tool { label, detail, .. } = item else {
            return matches!(item, Item::Thinking(s) if !s.text.trim().is_empty())
                .then_some(Self::Thought);
        };
        let (verb, arg) = tool_parts(label);
        let facts = &detail.facts;
        let command = || match arg.split_ascii_whitespace().next() {
            Some("rg" | "grep" | "git-grep") => Self::Search,
            Some("cargo" | "npm" | "pnpm" | "go")
                if arg.split_ascii_whitespace().nth(1) == Some("test") =>
            {
                Self::Test
            }
            Some("pytest") => Self::Test,
            _ => Self::Command,
        };
        if !detail.images.is_empty()
            || item.remote_image().is_some()
            || ["view", "view_image", "read_image", "image", "查看图片"]
                .iter()
                .any(|v| verb.eq_ignore_ascii_case(v))
        {
            return Some(Self::Image);
        }
        Some(match facts.operation {
            Some(Operation::Read) => Self::Read,
            Some(Operation::Write | Operation::Edit) => Self::Edit,
            Some(Operation::Command) => command(),
            Some(Operation::Search) => Self::Search,
            Some(Operation::List) => Self::List,
            Some(Operation::Custom) => Self::Custom,
            None => match verb.to_ascii_lowercase().as_str() {
                "read" | "read_file" | "读取" => Self::Read,
                "edit" | "edit_file" | "apply_patch" | "insert" | "replace" | "write" | "编辑" => {
                    Self::Edit
                }
                "search" | "搜索" | "rg" => Self::Search,
                "bash" | "pwsh" | "shell" | "command" | "运行" => command(),
                _ if facts.kind == ToolKind::Command => command(),
                _ if facts.kind == ToolKind::Search => Self::Search,
                _ => Self::Custom,
            },
        })
    }

    fn icon(self) -> Glyph {
        match self {
            Self::Thought => Glyph::Brain,
            Self::Read => Glyph::BookOpen,
            Self::Edit => Glyph::FilePenLine,
            Self::Image => Glyph::Image,
            Self::Command => Glyph::Terminal,
            Self::Test => Glyph::TestTubeDiagonal,
            Self::Search => Glyph::Search,
            Self::List => Glyph::FolderOpen,
            Self::Custom => Glyph::Wrench,
        }
    }

    pub(crate) fn standard_marker(self, working: Option<(&AnimationClock, Rgba)>, cx: &App) -> Div {
        self.marker(12., working, cx)
    }

    pub(super) fn compact_marker(self, working: Option<(&AnimationClock, Rgba)>, cx: &App) -> Div {
        self.marker(14., working, cx)
    }

    fn marker(self, size: f32, working: Option<(&AnimationClock, Rgba)>, cx: &App) -> Div {
        let badge =
            working.map(|(clock, background)| (WorkingIndicator::badge(clock, cx), background));
        let icon = indicator::marker(glyph(self.icon(), size), badge);
        activity_icon(h_flex().flex_none().justify_center().child(icon), cx)
    }
}
