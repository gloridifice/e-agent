use super::{Item, StepKind, tool_label_parts, tr};
use crate::port::ActivityTiming;
use e_runtime::shared_session::ToolStatus;
use std::time::{Duration, Instant};

impl StepKind {
    fn caption(self, items: &[Item], hint: &str) -> String {
        let n = items.len();
        let plural = |one, many| if n == 1 { one } else { many };
        let template = match self {
            Self::Thought => tr("思考过程", "Reasoning"),
            Self::Read if n == 1 => return format!("{} {hint}", tr("读取", "Read")),
            Self::Edit if n == 1 => return format!("{} {hint}", tr("编辑", "Edited")),
            Self::Read => {
                let mut files = std::collections::HashSet::new();
                if items
                    .iter()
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
    pub(super) failed: usize,
    pub(super) duration: Option<Duration>,
}

impl Summary {
    pub(super) fn new(kind: StepKind, items: &[Item], now: Instant) -> Self {
        let mut duration = Some(Duration::ZERO);
        let mut active = 0;
        let mut failed = 0;
        let mut hints = Vec::new();
        for item in items {
            let timing = match item {
                Item::Tool { timing, detail, .. } => {
                    failed += usize::from(detail.facts.status == ToolStatus::Failed);
                    *timing
                }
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
        let label = if kind == StepKind::Thought && active > 0 {
            tr("思考中", "Thinking").into()
        } else {
            kind.caption(items, &hint)
        };
        if items.len() == 1 && matches!(kind, StepKind::Read | StepKind::Edit) {
            hint.clear();
        }
        Self {
            label,
            hint,
            active,
            failed,
            duration,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{shared_session::ToolFacts, tool_observation::Operation};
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
    fn concurrent_calls_contribute_independent_clocks_and_keep_failures() {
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
        assert_eq!((step.active, step.failed), (2, 1));
        assert_eq!(step.hint, "first · second");
        assert_eq!(step.duration, Some(Duration::from_millis(8125)));
        let item = call("bash old", ActivityTiming::Unknown, ToolStatus::Completed);
        let mixed = Summary::new(StepKind::Command, &[item, calls[1].clone()], now);
        assert!(mixed.duration.is_none());
        assert_eq!(mixed.active, 1);
    }

    #[test]
    fn thought_durations_sum_only_observed_intervals() {
        let now = Instant::now();
        let thought = |timing| {
            Item::Thinking(crate::port::Thought {
                text: "plan".into(),
                timing,
            })
        };
        let finished = thought(ActivityTiming::Finished(Duration::from_millis(750)));
        let live = thought(ActivityTiming::Running(now - Duration::from_secs(2)));
        let group = Summary::new(StepKind::Thought, &[finished.clone(), live], now);
        assert_eq!(group.active, 1);
        assert_eq!(group.duration, Some(Duration::from_millis(2750)));
        let restored = Summary::new(
            StepKind::Thought,
            &[finished, thought(ActivityTiming::Unknown)],
            now,
        );
        assert_eq!(restored.active, 0);
        assert_eq!(restored.duration, None);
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
