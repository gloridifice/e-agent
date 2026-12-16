use super::*;
use crate::storage::{Binding, ConversationId, Record, RecordContent, Store};
use e_runtime::{
    shared_session::{ToolFacts, ToolStatus},
    tool_snapshot::ToolSnapshot,
};

#[tokio::test]
async fn history_pages_are_scoped_and_do_not_authorize_snapshot_access() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let chat = store
        .create(
            ConversationId::random()?,
            tmp.path().into(),
            "Context".into(),
        )
        .await?;
    let foreign = store
        .create(
            ConversationId::random()?,
            tmp.path().into(),
            "Foreign".into(),
        )
        .await?;
    let binding = |agent: &str| -> Result<Binding> {
        Ok(Binding {
            id: BindingId::random()?,
            agent_instance: agent.into(),
            compatibility: "test".into(),
            native: None,
        })
    };
    let origin = binding("pi")?;
    let active = binding("codex")?;
    let other = binding("pi")?;
    let append = |binding: &BindingId, content| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(crate::storage::RunId::random()?),
            native_item: None,
            content,
            attachments: vec![],
        })
    };
    chat.add_binding(origin.clone()).await?;
    chat.activate(None, origin.id.clone(), RecordId::random()?)
        .await?;
    foreign.add_binding(other.clone()).await?;
    foreign
        .activate(None, other.id.clone(), RecordId::random()?)
        .await?;
    let foreign_item = append(
        &other.id,
        RecordContent::User {
            text: "unrelated secret".into(),
        },
    )?;
    let foreign_id = foreign_item.id.clone();
    foreign.append(foreign_item).await?;
    let tool = |preview| RecordContent::ToolSummary {
        tool: "Search".into(),
        summary: "Found 雪🙂needle".into(),
        facts: ToolFacts {
            status: ToolStatus::Completed,
            ..Default::default()
        },
        preview,
    };
    let item = append(
        &origin.id,
        tool(Some((
            "private-label".into(),
            Box::new(ToolSnapshot {
                conversation: chat.id().as_str().into(),
                call: None,
                result: Some("a".repeat(32)),
                raw_call: None,
            }),
        ))),
    )?;
    let item_id = item.id.clone();
    chat.append(item).await?;
    let second = append(&origin.id, tool(None))?;
    let second_id = second.id.clone();
    chat.append(second).await?;
    let mut bash = None;
    for shell in ["bash", "pwsh", "powershell", "unknown", "elvish"] {
        let command = append(
            &origin.id,
            RecordContent::ToolSummary {
                tool: "Command".into(),
                summary: "Failed".into(),
                facts: ToolFacts {
                    kind: e_runtime::shared_session::ToolKind::Command,
                    operation: Some(e_runtime::tool_observation::Operation::Command),
                    shell: Some(shell.into()),
                    operand: None,
                    status: ToolStatus::Failed,
                },
                preview: None,
            },
        )?;
        if shell == "bash" {
            bash = Some(command.id.clone());
        }
        chat.append(command).await?;
    }
    let id = chat.id().clone();
    drop(chat);
    let chat = store.acquire(id).await?;
    chat.add_binding(active.clone()).await?;
    chat.activate(
        Some(origin.id.clone()),
        active.id.clone(),
        RecordId::random()?,
    )
    .await?;
    let commands = chat.agent_history_search(active.id.clone(), serde_json::from_value(json!({
        "kind":"tool_summary", "tool":"command", "operation":"command", "shell":"bash", "status":"failed", "agent":"pi", "limit":1
    }))?).await?;
    assert_eq!(commands["records"][0]["id"], json!(bash.unwrap()));
    assert_eq!(commands["records"][0]["shell"], "bash");
    assert!(commands["next"].is_null());
    let unknown = chat
        .agent_history_search(
            active.id.clone(),
            serde_json::from_value(json!({"shell":"unknown"}))?,
        )
        .await?;
    assert_eq!(unknown["records"].as_array().unwrap().len(), 1);
    assert_eq!(unknown["records"][0]["operation"], "command");
    let first = chat.agent_history_search(active.id.clone(), serde_json::from_value(json!({
        "keyword": "NEEDLE", "kind": "tool_summary", "tool": "search", "status": "completed", "agent": "pi",
        "order": "asc", "limit": 1
    }))?).await?;
    assert_eq!(first["records"][0]["id"], json!(item_id));
    assert!(!first.to_string().contains("Found"));
    let next = chat.agent_history_search(active.id.clone(), serde_json::from_value(json!({
        "after": first["next"]["after"], "through": first["next"]["through"], "order": "asc", "limit": 1, "tool": "search"
    }))?).await?;
    assert_eq!(next["records"][0]["id"], json!(second_id));
    assert!(next["next"].is_null());
    let read = |id: &RecordId, offset| {
        serde_json::from_value(json!({"id":id,"field":"all","offset":offset,"bytes":4}))
    };
    let page = chat
        .agent_history_read(active.id.clone(), read(&item_id, 6)?)
        .await?;
    assert_eq!(page["message"]["text"], "雪");
    assert_eq!(page["message"]["next_offset"], 9);
    assert_eq!(page["result"]["status"], "permission_required");
    assert!(!page.to_string().contains("private-label"));
    let missing = chat
        .agent_history_read(active.id.clone(), read(&second_id, 9)?)
        .await?;
    assert_eq!(missing["message"]["text"], "🙂");
    assert_eq!(missing["result"]["status"], "unavailable");
    assert!(matches!(
        chat.agent_history_read(active.id.clone(), read(&item_id, 7)?)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        chat.agent_history_read(active.id, read(&foreign_id, 0)?)
            .await,
        Err(Error::Missing(_))
    ));
    assert!(matches!(
        chat.agent_history_read(origin.id, read(&item_id, 0)?).await,
        Err(Error::Conflict(_))
    ));
    Ok(())
}
