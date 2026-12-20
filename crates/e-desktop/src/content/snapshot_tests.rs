use super::preview_sections;
use e_native_ui::content::code::Section;
use e_runtime::{
    agent::{ActivityState, TimelineFact, ToolActivity, ToolCapability, ToolReference},
    tool_data::{LineSelection, ToolPreview, ToolPreviewPrimary},
};

#[test]
fn snapshot_keeps_command_and_terminal_output_separate_for_copy() {
    let command = "cargo test --lib '中文 | ok' | head";
    let output = "\x1b]52;c;secret\x07\x1b[31m--- red\r\n+++ red\x1b[0m plain\x1b[2J\x1b[";
    let detail = crate::live::snapshot_detail(vec![
        TimelineFact::ToolCall(ToolActivity {
            metadata: None,
            id: "1".into(),
            capability: ToolCapability::Command,
            label: "bash".into(),
            summary: String::new(),
            state: ActivityState::Running,
            reference: Some(ToolReference::Command {
                command: command.into(),
            }),
            items: vec![],
            preview: None,
        }),
        TimelineFact::ToolResult {
            activity_id: "1".into(),
            state: ActivityState::Success,
            output: output.into(),
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: None,
            mutation_hunks: vec![],
        },
    ]);
    assert_eq!(detail.raw, format!("{command}\n{output}"));
    assert_eq!(
        preview_sections(&detail)
            .map(|(range, kind)| (&detail.raw[range], kind))
            .collect::<Vec<_>>(),
        [(command, Section::Command), (output, Section::Terminal)]
    );
}

#[test]
fn snapshot_read_preserves_selected_source_coordinates() {
    let detail = crate::live::snapshot_detail(vec![
        TimelineFact::ToolCall(ToolActivity {
            metadata: None,
            id: "1".into(),
            capability: ToolCapability::Read,
            label: "read".into(),
            summary: String::new(),
            state: ActivityState::Running,
            reference: Some(ToolReference::Path {
                path: "src/脚本.py".into(),
            }),
            items: vec![e_runtime::agent::ToolItem {
                id: "file".into(),
                label: "src/脚本.py".into(),
                reference: ToolReference::Path {
                    path: "src/脚本.py".into(),
                },
            }],
            preview: Some(ToolPreview {
                name: "read".into(),
                secondary: None,
                primary: ToolPreviewPrimary::Location {
                    path: "src/脚本.py".into(),
                    lines: Some(LineSelection {
                        start: 17,
                        end: None,
                    }),
                },
            }),
        }),
        TimelineFact::ToolResult {
            activity_id: "1".into(),
            state: ActivityState::Success,
            output: "# 中文\npass".into(),
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: None,
            mutation_hunks: vec![],
        },
    ]);
    let (range, kind) = preview_sections(&detail).last().unwrap();
    assert_eq!(
        kind,
        Section::Source {
            path: "src/脚本.py",
            start: 17
        }
    );
    assert_eq!(&detail.raw[range], "# 中文\npass");
}
