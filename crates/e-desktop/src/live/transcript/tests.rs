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
    Index::default().apply(&mut rows, t.publish(true));
    rows
}

#[test]
fn replay_and_reopen_use_original_local_reply_times_without_promoting_partial_text() {
    use chrono::TimeZone;
    let mut t = Transcript::default();
    t.presentation = super::presentation();
    t.replaying = true;
    let at = |minute| {
        chrono::Local
            .with_ymd_and_hms(2020, 6, 10, 14, minute, 55)
            .unwrap()
            .timestamp_millis() as u64
    };
    t.history(
        vec![
            HistoryEntry {
                sequence: 1,
                fact: HistoryFact::Assistant {
                    text: "old".into(),
                    completed_unix_ms: None,
                    interrupted: false,
                },
            },
            HistoryEntry {
                sequence: 2,
                fact: HistoryFact::Assistant {
                    text: "before tool".into(),
                    completed_unix_ms: Some(at(32)),
                    interrupted: false,
                },
            },
            HistoryEntry {
                sequence: 3,
                fact: HistoryFact::Assistant {
                    text: "partial".into(),
                    completed_unix_ms: Some(at(33)),
                    interrupted: true,
                },
            },
        ],
        false,
    );
    assert_eq!(t.last_answer_index(), Some(1));
    t.append(TimelineRecord {
        sequence: Some(4),
        time_ms: Some(at(34)),
        surface: None,
        source_sequences: vec![],
        fact: TimelineFact::AssistantMessage {
            text: "replayed".into(),
            saved_sequence: Some(4),
            reasoning: String::new(),
            turn: None,
            step: None,
            content: vec![],
            usage: None,
        },
    });
    let rows = items(&mut t);
    let labels: Vec<_> = rows
        .iter()
        .map(|row| {
            let Item::Answer(a) = row else {
                panic!("expected reply")
            };
            (a.completed.as_deref(), a.unfinished, a.saved_sequence)
        })
        .collect();
    assert_eq!(
        labels,
        [
            (None, false, Some(1)),
            (Some("14:32"), false, Some(2)),
            (Some("14:33"), true, None),
            (Some("14:34"), false, Some(4))
        ]
    );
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

#[test]
fn history_time_stays_with_the_measured_call_when_prepending_pages() {
    use crate::port::ActivityTiming;
    use std::time::Duration;
    let mut t = Transcript::default();
    let record = |sequence| HistoryEntry {
        sequence,
        fact: HistoryFact::Tool {
            tool: "bash".into(),
            summary: String::new(),
            facts: ToolFacts::default(),
        },
    };
    t.history_with_durations(vec![record(9), record(10)], true, |seq| {
        (seq == 9).then_some(Duration::from_millis(125))
    });
    t.history_with_durations(vec![record(5)], false, |_| Some(Duration::ZERO));
    let times = items(&mut t)
        .into_iter()
        .map(|item| match item {
            Item::Tool { timing, .. } => timing,
            _ => panic!("unexpected history item"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        times,
        [
            ActivityTiming::Finished(Duration::ZERO),
            ActivityTiming::Finished(Duration::from_millis(125)),
            ActivityTiming::Unknown
        ]
    );
}
