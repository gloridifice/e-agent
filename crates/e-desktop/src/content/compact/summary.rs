use super::{Item, StepKind, tool_label_parts, tr};
use crate::port::ActivityTiming;
use std::time::{Duration, Instant};

impl StepKind {
    fn caption(self, items: &[Item], n: usize, hint: &str) -> String {
        let plural = |one, many| if n == 1 { one } else { many };
        let template = match self {
            Self::Thought => tr("思考中", "Thinking"),
            Self::Read if n == 1 => return format!("{} {hint}", tr("读取", "Read")),
            Self::Edit if n == 1 => return format!("{} {hint}", tr("编辑", "Edited")),
            Self::Read => {
                let mut files = std::collections::HashSet::new();
                if items
                    .iter()
                    .filter(|item| !super::hidden(item))
                    .all(|it| matches!(it, Item::Tool {label,..} if files.insert(label)))
                {
                    tr("读取 {n} 个文件", "Read {n} files")
                } else {
                    tr("读取文件 {n} 次", "{n} file reads")
                }
            }
            Self::Edit => tr("编辑 {n} 次", "{n} edits"),
            Self::Image => tr(
                "查看 {n} 张截图",
                plural("{n} screenshot", "{n} screenshots"),
            ),
            Self::Command => tr("运行 {n} 条命令", plural("{n} command", "{n} commands")),
            Self::Test if n == 1 => tr("运行测试", "Run tests"),
            Self::Test => tr("运行 {n} 次测试", "{n} tests"),
            Self::Search => tr("搜索 {n} 次", plural("{n} search", "{n} searches")),
            Self::List => tr("列出目录 {n} 次", plural("{n} listing", "{n} listings")),
            Self::Custom => tr("调用 {n} 次", plural("{n} tool call", "{n} tool calls")),
        };
        template.replace("{n}", &n.to_string())
    }

    fn hint(self, item: &Item) -> String {
        match item {
            Item::Thinking(thought) => thought
                .text
                .trim_start()
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect(),
            Item::Tool { label, detail, .. } => {
                if let Some(name) = &detail.skill_read {
                    return format!("[skill] {name}");
                }
                let (verb, arg) = tool_label_parts(label);
                if arg.is_empty() {
                    return verb.to_owned();
                }
                let arg = arg.as_ref();
                match self {
                    Self::Read | Self::Edit | Self::Image => {
                        arg.rsplit(['/', '\\']).next().unwrap_or(arg).to_owned()
                    }
                    Self::Test if arg.starts_with("cargo test ") => "cargo test".to_owned(),
                    Self::Search if arg.starts_with("rg ") => "rg".to_owned(),
                    _ => arg.chars().take(100).collect(),
                }
            }
            _ => String::new(),
        }
    }
}

pub(super) struct Summary {
    pub(super) label: String,
    pub(super) hint: String,
    pub(super) active: usize,
    pub(super) duration: Option<Duration>,
}

impl Summary {
    pub(super) fn new(kind: StepKind, items: &[Item], now: Instant) -> Self {
        let mut duration = Some(Duration::ZERO);
        let mut active = 0;
        let mut count = 0;
        let mut hints = Vec::new();
        for item in items.iter().filter(|item| !super::hidden(item)) {
            count += 1;
            let timing = match item {
                Item::Tool { timing, .. } => *timing,
                Item::Thinking(thought) => thought.timing,
                _ => ActivityTiming::Unknown,
            };
            duration = duration.and_then(|sum| sum.checked_add(timing.elapsed_at(now)?));
            if timing.active() {
                if active == 0 {
                    hints.clear();
                }
                active += 1;
            } else if active > 0 {
                continue;
            }
            if hints.len() < 6 {
                let name = kind.hint(item);
                if !name.is_empty() && !hints.contains(&name) {
                    hints.push(name);
                }
            }
        }
        let mut hint = hints.join(" · ");
        let label = kind.caption(items, count, &hint);
        if count == 1 && matches!(kind, StepKind::Read | StepKind::Edit) {
            hint.clear();
        }
        Self {
            label,
            hint,
            active,
            duration,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        shared_session::{ToolFacts, ToolStatus},
        tool_observation::Operation,
    };
    fn call(label: &str, timing: ActivityTiming, status: ToolStatus) -> Item {
        Item::Tool {
            label: label.into(),
            timing,
            snapshot: None,
            detail: crate::port::ToolDetail {
                facts: ToolFacts {
                    status,
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }
    #[test]
    fn concurrent_calls_include_failed_call_time() {
        let now = Instant::now();
        let calls = [
            call(
                "bash old",
                ActivityTiming::Finished(Duration::from_millis(125)),
                ToolStatus::Failed,
            ),
            call(
                "bash first",
                ActivityTiming::Running(now - Duration::from_secs(5)),
                ToolStatus::Started,
            ),
            call(
                "bash second",
                ActivityTiming::Running(now - Duration::from_secs(3)),
                ToolStatus::Started,
            ),
        ];
        let step = Summary::new(StepKind::Command, &calls, now);
        assert_eq!(step.active, 2);
        assert_eq!(step.hint, "first · second");
        assert_eq!(step.duration, Some(Duration::from_millis(8125)));
        let item = call("bash old", ActivityTiming::Unknown, ToolStatus::Completed);
        let mixed = Summary::new(StepKind::Command, &[item, calls[1].clone()], now);
        assert!(mixed.duration.is_none());
        assert_eq!(mixed.active, 1);
    }

    #[test]
    fn merged_reads_ignore_hidden_reasoning_in_caption_hint_and_duration() {
        let now = Instant::now();
        let timing = ActivityTiming::Finished(Duration::from_secs(1));
        let items = [
            call("Read a", timing, ToolStatus::Completed),
            Item::Thinking("plan".into()),
            call("Read b", timing, ToolStatus::Completed),
        ];
        let group = Summary::new(StepKind::Read, &items, now);
        assert_eq!(group.label, tr("读取 2 个文件", "Read 2 files"));
        assert_eq!(group.hint, "a · b");
        assert_eq!(group.duration, Some(Duration::from_secs(2)));
    }

    #[test]
    fn classify_structured_tools_and_keep_view_images_after_restore() {
        for (name, kind) in [
            ("view src/a.png", StepKind::Image),
            ("read src/main.rs", StepKind::Read),
            ("pwsh rg hello", StepKind::Search),
            ("bash cargo test -p example", StepKind::Test),
        ] {
            let item = call(name, ActivityTiming::Unknown, ToolStatus::Completed);
            assert_eq!(StepKind::of(&item), Some(kind));
        }
        let mut item = call(
            "custom foobar",
            ActivityTiming::Unknown,
            ToolStatus::Completed,
        );
        if let Item::Tool { detail, .. } = &mut item {
            detail.facts.operation = Some(Operation::Edit);
        }
        assert_eq!(StepKind::of(&item), Some(StepKind::Edit));
    }
}
