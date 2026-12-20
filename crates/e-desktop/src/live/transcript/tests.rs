use e_client::conversation::{Index, Item, Transcript};
use e_runtime::{
    agent::{
        ActivityState, TimelineFact, TimelineRecord, ToolActivity, ToolCapability, ToolReference,
    },
    shared_session::{HistoryEntry, HistoryFact, ToolFacts},
    tool_snapshot::ToolSnapshot,
};
use std::path::Path;

fn items(t: &mut Transcript) -> Vec<Item> {
    let mut rows = Vec::new();
    Index::default().apply(&mut rows, t.publish(Vec::new(), true));
    rows
}

#[test]
fn restored_read_uses_untruncated_metadata_not_the_captured_result() {
    let mut t = Transcript::default();
    let path = format!("src/{} file.rs", "子目录/".repeat(80));
    t.history(
        vec![HistoryEntry {
            sequence: 1,
            fact: HistoryFact::ToolSnapshot {
                tool: format!("Read {path}"),
                summary: "not a file path".into(),
                facts: ToolFacts::default(),
                snapshot: snapshot("session"),
            },
        }],
        false,
    );
    let cwd = std::env::current_dir().unwrap();
    let items = items(&mut t);
    assert_eq!(
        crate::content::restored_read(&items[0], &cwd),
        Some(cwd.join(path).display().to_string())
    );
}

fn snapshot(conversation: &str) -> ToolSnapshot {
    ToolSnapshot {
        conversation: conversation.into(),
        call: Some("ab".into()),
        result: None,
        raw_call: None,
    }
}

#[test]
fn gallery_follows_successful_live_snapshot_calls_in_call_order() {
    let mut t = Transcript::default();
    t.presentation = super::presentation();
    t.source(Path::new("state").into(), "own".into());
    let send = |t: &mut Transcript, fact| {
        t.append(TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::ToolSnapshot {
                fact: Box::new(fact),
                snapshot: snapshot("own"),
            },
        })
    };
    let call = |id: &str, capability| {
        TimelineFact::ToolCall(ToolActivity {
            metadata: None,
            id: id.into(),
            capability,
            label: "Read".into(),
            summary: "ignored.png".into(),
            state: ActivityState::Running,
            reference: Some(ToolReference::Path {
                path: format!("{id}.JPEG"),
            }),
            items: vec![],
            preview: None,
        })
    };
    let finish = |id: &str, state| TimelineFact::ToolResult {
        activity_id: id.into(),
        state,
        output: "output.png".into(),
        output_truncated: false,
        execution_metrics: None,
        starts_thinking: false,
        mutation_diff: None,
        mutation_hunks: vec![],
    };
    t.restoring = true;
    send(&mut t, call("restored", ToolCapability::Read));
    send(&mut t, finish("restored", ActivityState::Success));
    t.finish_restore();
    for (id, capability) in [
        ("a", ToolCapability::Read),
        ("b", ToolCapability::View),
        ("shell", ToolCapability::Command),
        ("c", ToolCapability::Read),
        ("failed", ToolCapability::View),
    ] {
        send(&mut t, call(id, capability));
    }
    assert!(items(&mut t).iter().all(|i| i.read_images().is_empty()));
    for id in ["b", "shell", "a", "c"] {
        send(&mut t, finish(id, ActivityState::Success));
    }
    send(&mut t, finish("failed", ActivityState::Failure));
    let items = items(&mut t);
    let groups: Vec<Vec<_>> = crate::content::rows(&items, &Default::default(), false)
        .into_iter()
        .map(|row| {
            items[row.items]
                .iter()
                .flat_map(Item::read_images)
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty())
        .collect();
    assert_eq!(groups, [vec!["a.JPEG", "b.JPEG"], vec!["c.JPEG"]]);
}
