use super::{
    dsh::{bridge::adapter::normalize_server_message, protocol::ServerMessage},
    pi::{adapter::PiAdapter, protocol::RpcRecord},
};
use crate::native_acp::tool;
use e_runtime::agent::{ActivityState, AgentEvent, TimelineEvent, TimelineFact, ToolActivity};
use serde_json::{json, Value};

fn activity(event: AgentEvent) -> ToolActivity {
    let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
        panic!("missing timeline event")
    };
    let TimelineFact::ToolCall(call) = record.fact else {
        panic!("missing call")
    };
    call
}

pub(super) fn pi(name: &str, args: &Value) -> ToolActivity {
    let start = RpcRecord::from_value(
        json!({"type":"tool_execution_start","toolCallId":"c1","toolName":name,"args":args}),
    )
    .unwrap();
    activity(
        PiAdapter::new(".", "sessions")
            .record(start)
            .events
            .remove(0),
    )
}

fn bridge(name: &str, args: &Value) -> ToolActivity {
    let wire = json!({"type":"event","event":{"seq":1,"type":"tool/call","data":{"callId":"c1","name":name,"arguments":args.to_string()}}});
    activity(
        normalize_server_message(ServerMessage::from_wire(&wire.to_string()).unwrap()).unwrap(),
    )
}

#[test]
fn tool_contract_matches_file_search_and_list_evidence() {
    for (name, label, args, acp) in [
        (
            "read",
            "read",
            json!({"path":"a.rs","offset":4,"limit":3}),
            Some((
                "read",
                json!({"AbsolutePath":"a.rs","StartLine":4,"EndLine":6}),
            )),
        ),
        (
            "edit",
            "edit",
            json!({"path":"a.rs"}),
            Some(("edit", json!({"TargetFile":"a.rs"}))),
        ),
        ("write", "write", json!({"path":"a.rs"}), None),
        (
            "grep",
            "search",
            json!({"pattern":"needle","path":"src"}),
            Some(("search", json!({"Query":"needle","SearchPath":"src"}))),
        ),
        ("ls", "list", json!({"path":"src"}), None),
    ] {
        let expected = pi(name, &args);
        assert_eq!(expected.label, label);
        assert_eq!(bridge(name, &args), expected);
        if let Some((kind, raw)) = acp {
            let call = tool::call(&json!({"kind":kind}), &raw, None);
            assert_eq!(
                call.invoke("c1", ActivityState::Running).project(),
                expected
            );
        }
    }
}

#[test]
fn tool_contract_preserves_explicit_shells_across_sparse_acp_updates() {
    for (shell, key) in [
        (None, "unknown"),
        (Some("PowerShell.exe"), "powershell"),
        (Some("pwsh.exe"), "pwsh"),
        (Some("Elvish"), "elvish"),
    ] {
        let args = json!({"shell":shell,"command":"echo example"});
        let expected = pi("command", &args);
        assert_eq!(
            expected.metadata.as_ref().unwrap().shell.as_deref(),
            Some(key)
        );
        assert_eq!(bridge("run_command", &args), expected);
        let start = tool::call(&json!({"kind":"execute"}), &json!({"Shell":shell}), None);
        let update = tool::call(
            &json!({"status":"in_progress"}),
            &json!({"CommandLine":"echo example"}),
            Some(&start),
        );
        assert_eq!(
            update.invoke("c1", ActivityState::Running).project(),
            expected
        );
    }
}
