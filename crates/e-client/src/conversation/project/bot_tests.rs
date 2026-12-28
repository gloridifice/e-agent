use super::*;
use e_runtime::{
    tool_observation::{ToolCall, ToolResult},
    tool_snapshot::write_capture,
};
use serde_json::{json, Value};

const OWNER: &str = "11111111111111111111111111111111";
const TASK: &str = "22222222222222222222222222222222";
const OTHER: &str = "33333333333333333333333333333333";

fn record(fact: TimelineFact) -> TimelineRecord {
    TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    }
}

#[tokio::test]
async fn workspace_bot_unread_only_yields_new_saved_final_replies() {
    use TimelineFact::*;
    let mut t = Transcript::new(OWNER, "actor", None);
    t.enable_inline_steering();
    t.history(
        vec![HistoryEntry {
            sequence: 1,
            fact: HistoryFact::Assistant {
                text: "Old history".into(),
                completed_unix_ms: None,
                interrupted: false,
            },
        }],
        true,
    );
    let reply = |sequence, text: &str| AssistantMessage {
        saved_sequence: sequence,
        text: text.into(),
        reasoning: String::new(),
        turn: None,
        step: None,
        content: vec![],
        usage: None,
    };
    let chunk = || AssistantChunk {
        text: "Streamed ".into(),
        reasoning: String::new(),
        turn: None,
        step: None,
        usage: None,
    };
    for (facts, end_reason, expected) in [
        (vec![], "stop", None),
        (vec![chunk()], "stop", None),
        (vec![reply(None, "No saved record")], "stop", None),
        (vec![reply(Some(2), "  ")], "stop", None),
        (vec![reply(Some(3), "I’ll use a tool")], "toolUse", None),
        (vec![reply(Some(4), "Partial output")], "interrupted", None),
        (vec![reply(Some(5), "Failed output")], "failed", None),
        (
            vec![chunk(), reply(Some(6), "Streamed reply")],
            "stop",
            Some(6),
        ),
        (vec![reply(Some(7), "Second reply")], "end_turn", Some(7)),
    ] {
        t.append_local(record(TurnStart)).await;
        for fact in facts {
            assert_eq!(t.append_local(record(fact)).await, None);
        }
        assert_eq!(t.append_local(record(end(end_reason))).await, expected);
        assert_eq!(t.append_local(record(end(end_reason))).await, None);
    }
    t.callback_silence(None, Some(8));
    assert_eq!(t.append_local(record(end("completed"))).await, None);
    for (restoring, replaying, sequence) in [(true, false, 9), (false, true, 10)] {
        t.restoring = restoring;
        t.replaying = replaying;
        t.append_local(record(TurnStart)).await;
        assert_eq!(
            t.append_local(record(reply(Some(sequence), "Restored reply")))
                .await,
            None
        );
        t.restoring = false;
        t.replaying = false;
        assert_eq!(t.append_local(record(end("completed"))).await, None);
    }
    t.append_local(record(TurnStart)).await;
    t.append_local(record(reply(Some(11), "New reply"))).await;
    assert_eq!(t.append_local(record(end("completed"))).await, Some(11));
}

async fn tool(t: &mut Transcript, root: &Path, n: u32, args: Value, result: Result<Value, &str>) {
    let id = n.to_string();
    let call = format!("{:032x}", n * 2);
    let output = format!("{:032x}", n * 2 + 1);
    let fact = ToolCall::custom(None, Some("e_bot"), Some("e-agent"), Some("MCP tool call"))
        .invoke(&id, ActivityState::Running)
        .fact();
    write_capture(root, OWNER, &call, &fact, Some(args)).unwrap();
    t.append_local(record(fact)).await;
    let (state, text) = match result {
        Ok(v) => (ActivityState::Success, v.to_string()),
        Err(error) => (ActivityState::Failure, error.to_string()),
    };
    let fact = ToolResult::default().project(id, state, false);
    write_capture(
        root,
        OWNER,
        &output,
        &fact,
        Some(json!({"content":[{"type":"text","text":text}]})),
    )
    .unwrap();
    t.append_local(record(TimelineFact::ToolSnapshot {
        fact: Box::new(fact),
        snapshot: ToolSnapshot {
            conversation: OWNER.into(),
            call: Some(call),
            raw_call: None,
            result: Some(output),
        },
    }))
    .await;
    t.fact(end("toolUse"));
    t.fact(TimelineFact::TurnStart);
}

fn end(reason: &str) -> TimelineFact {
    TimelineFact::TurnEnd {
        reason: Some(reason.into()),
        error_message: None,
        error_code: None,
    }
}

#[tokio::test]
async fn only_a_confirmed_matching_bot_follow_up_recovers_the_rejected_request() {
    for mode in [
        "accepted",
        "explicit-after-implicit",
        "implicit-after-explicit",
        "promoted",
        "promoted-then-implicit",
        "status-replay",
        "status",
        "wrong-dispatch",
        "missing-receipt",
        "other-rejection",
        "reply-replay",
        "other",
        "unconfirmed",
        "unrelated-error",
        "ordinary",
        "stop",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Transcript::new(OWNER, "stream", None);
        t.source(dir.path().into(), OWNER.into());
        if mode != "ordinary" {
            t.enable_inline_steering();
        }
        t.restoring = mode.ends_with("-replay");
        if mode == "status-replay" {
            t.presentation.translate = |zh, _| zh;
        }
        t.fact(TimelineFact::TurnStart);
        t.assistant((None, None), false, "Starting".into(), true, None, None);
        let status = json!({"operation":"status", "task_id":TASK});
        tool(&mut t, dir.path(), 1, status.clone(), Ok(json!({}))).await;
        if mode == "unrelated-error" {
            tool(
                &mut t,
                dir.path(),
                2,
                status.clone(),
                Err("C:/private/secret"),
            )
            .await;
        }
        let mut invalid = json!({"operation":"follow_up","task_id":TASK,"work":"private","role":"secret","prompt":"private"});
        match mode {
            "implicit-after-explicit" => invalid["dispatch_id"] = json!(TASK),
            "promoted" | "promoted-then-implicit" => invalid["dispatch_id"] = json!(OTHER),
            _ => {}
        }
        let reason = if mode == "other-rejection" {
            "Bot control changed or the grant was revoked"
        } else {
            "Invalid Workspace Bot arguments"
        };
        tool(&mut t, dir.path(), 3, invalid, Err(reason)).await;
        let current = if mode.starts_with("promoted") {
            OTHER
        } else {
            TASK
        };
        let lookup = json!({"task_id":TASK,"dispatch_id":current});
        tool(&mut t, dir.path(), 4, status, Ok(lookup)).await;
        if mode == "reply-replay" {
            t.assistant((None, None), false, "Answered".into(), true, None, None);
        } else if !mode.starts_with("status") {
            let target = if mode == "other" { OTHER } else { TASK };
            let mut request =
                json!({"operation":"follow_up","task_id":target,"prompt":"corrected"});
            match mode {
                "explicit-after-implicit" | "promoted" => request["dispatch_id"] = json!(current),
                "wrong-dispatch" => request["dispatch_id"] = json!(OTHER),
                "other" => request["dispatch_id"] = json!(TASK),
                _ => {}
            }
            let mut receipt = json!({"queued":mode!="unconfirmed","task_id":target,"dispatch_id":"55555555555555555555555555555555","conversation":"44444444444444444444444444444444"});
            if mode == "missing-receipt" {
                receipt["dispatch_id"] = Value::Null;
            }
            tool(&mut t, dir.path(), 5, request, Ok(receipt)).await;
        }
        t.fact(end(if mode == "stop" { "aborted" } else { "stop" }));
        t.finish_restore();
        let items = t.items();
        assert!(items.iter().any(
            |i| matches!(i, Item::Tool {detail,..} if detail.facts.status == ToolStatus::Failed)
        ));
        match mode {
            "accepted"
            | "explicit-after-implicit"
            | "implicit-after-explicit"
            | "promoted"
            | "reply-replay" => assert!(
                !items.iter().any(|i| matches!(i, Item::Failure { .. })),
                "{mode}"
            ),
            "stop" => assert!(matches!(items.last(), Some(Item::TurnOutcome(_)))),
            _ => {
                let Some(Item::Failure { text, .. }) = items.last() else {
                    panic!("{mode}")
                };
                assert_eq!(text.contains("Click"), mode == "ordinary", "{mode}: {text}");
                assert!(!text.contains("private") && !text.contains("secret"));
                if mode.starts_with("status") {
                    assert!(text.contains("work") && text.contains("role"));
                    assert_eq!(text.contains("继承"), mode == "status-replay");
                    assert!(!text.contains("点击"));
                }
                if mode == "unrelated-error" {
                    assert!(text.contains("status"));
                }
                if mode == "other-rejection" {
                    assert!(text.contains("authorized"));
                }
            }
        }
    }
}
