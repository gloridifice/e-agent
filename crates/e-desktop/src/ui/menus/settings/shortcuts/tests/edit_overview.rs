use super::*;
use crate::port::{Section, ToolDetail, transcript::Publisher};
use e_runtime::{tool_observation::Operation, transcript_key};

#[gpui::test]
fn live_edits_open_in_order_without_history_or_failed_calls(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let edit = |operation, succeeded, patch| {
        let mut detail = ToolDetail {
            succeeded,
            ..Default::default()
        };
        detail.facts.operation = Some(operation);
        detail.push(
            Section::Diff {
                path: "src/main.rs".into(),
                start: 1,
            },
            patch,
        );
        Item::Tool {
            label: "edit".into(),
            detail,
            snapshot: None,
            timing: Default::default(),
        }
    };
    let conversation = "a".repeat(32);
    let result = "b".repeat(32);
    let disk_edit = Item::Tool {
        label: "edit".into(),
        detail: {
            let mut detail = ToolDetail {
                succeeded: true,
                ..Default::default()
            };
            detail.facts.operation = Some(Operation::Edit);
            detail.push(Section::Path, "src/main.rs");
            detail
        },
        snapshot: Some(std::sync::Arc::new(crate::port::Snapshot {
            root: app._dir.path().into(),
            value: e_runtime::tool_snapshot::ToolSnapshot {
                conversation: conversation.clone(),
                call: None,
                raw_call: None,
                result: Some(result.clone()),
            },
        })),
        timing: Default::default(),
    };
    let mut scope = transcript_key::Scope::default();
    let rows = [
        edit(Operation::Edit, true, "+disabled"),
        edit(Operation::Edit, true, "+history"),
        edit(Operation::Write, true, "+first"),
        edit(Operation::Edit, false, "+failed"),
        edit(Operation::Command, true, "+shell"),
        disk_edit,
        Item::Answer("Done".to_string().into()),
    ]
    .map(|item| (scope.local(), item));
    let mut publisher = Publisher::default();
    let mut send = |n, origin| {
        let batch = publisher.publish(
            scope.view(),
            rows[..n].iter().map(|(key, item)| (key, 1, item)),
            origin,
            false,
            None,
            false,
        );
        app.tx.try_send(Event::Transcript(k, batch)).unwrap();
    };
    send(1, TranscriptOrigin::Live);
    cx.run_until_parked();
    app.view.update(cx, |s, _| {
        assert!(!s.edit_overview);
        s.edit_overview = true;
    });
    send(2, TranscriptOrigin::History);
    app.tx.try_send(Event::State(k, Status::Working)).unwrap();
    send(rows.len(), TranscriptOrigin::Live);
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    assert!(window.debug_bounds("edit-overview").is_none());
    app.tx.try_send(Event::State(k, Status::Idle)).unwrap();
    window.run_until_parked();
    // Only the immutable preview store has the final patch, not the transcript or workspace.
    e_runtime::tool_snapshot::write(
        app._dir.path(),
        &conversation,
        &result,
        &e_runtime::agent::TimelineFact::ToolResult {
            activity_id: "edit-2".into(),
            state: e_runtime::agent::ActivityState::Success,
            output: String::new(),
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: false,
            mutation_diff: Some(e_runtime::tool_data::MutationDiff {
                path: Some("src/main.rs".into()),
                source: "-first\n+second".into(),
            }),
            mutation_hunks: vec![],
        },
    )
    .unwrap();
    let point = window
        .debug_bounds("edit-file")
        .expect("small cards start expanded")
        .center();
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_click(point, Default::default());
    window.run_until_parked();
    window.update(|_, cx| {
        app.view.update(cx, |s, cx| {
            let chat = &s.chats[&k];
            assert_eq!(chat.transcript.items.len(), rows.len());
            let preview = chat.preview.edit.as_ref().unwrap();
            assert_eq!(preview.path, "src/main.rs");
            crate::content::copy(chat, preview.owner, None, cx);
        });
    });
    window.run_until_parked();
    assert_eq!(
        window.read_from_clipboard().unwrap().text().unwrap(),
        "+first\n-first\n+second"
    );
}
