use super::*;
use crate::storage::{Binding, ConversationId, Record, RecordContent, Store};
use e_runtime::{
    shared_session::{ToolFacts, ToolStatus},
    tool_snapshot::ToolSnapshot,
};

#[tokio::test]
async fn read_only_selection_uses_finalized_turns_and_filters_before_budget() -> anyhow::Result<()>
{
    use ContextKind::{Assistant, ToolSummary, User};
    use ContextRange::{All, RecentMessages, RecentTurns, SequenceRange};
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let chat = store
        .create(
            ConversationId::random()?,
            tmp.path().into(),
            "Selected".into(),
        )
        .await?;
    let other = store
        .create(ConversationId::random()?, tmp.path().into(), "Other".into())
        .await?;
    let binding = |agent: &str| -> Result<Binding> {
        Ok(Binding {
            id: BindingId::random()?,
            agent_instance: agent.into(),
            compatibility: "test".into(),
            native: None,
        })
    };
    let record = |binding: &Binding, content| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.id.clone(),
            run: Some(crate::storage::RunId::random()?),
            native_item: None,
            content,
            attachments: vec![],
        })
    };
    let user = |text: &str| RecordContent::User {
        text: text.to_owned(),
    };
    let answer = |text: &str| RecordContent::Assistant {
        completed_unix_ms: None,
        text: text.to_owned(),
    };
    let tool = || RecordContent::ToolSummary {
        tool: "lookup".into(),
        summary: "tool text".into(),
        facts: Default::default(),
        preview: None,
    };
    let origin = binding("pi")?;
    let current = binding("codex")?;
    let foreign = binding("pi")?;
    chat.add_binding(origin.clone()).await?;
    chat.activate(None, origin.id.clone(), RecordId::random()?)
        .await?;
    other.add_binding(foreign.clone()).await?;
    other
        .activate(None, foreign.id.clone(), RecordId::random()?)
        .await?;
    let first = chat.append(record(&origin, user("first turn"))?).await?;
    let second = chat.append(record(&origin, user("second turn"))?).await?;
    chat.add_binding(current.clone()).await?;
    chat.activate(
        Some(origin.id.clone()),
        current.id.clone(),
        RecordId::random()?,
    )
    .await?;
    let third = chat.append(record(&current, user("third turn"))?).await?;
    let only_tool = chat.append(record(&current, tool())?).await?;
    other
        .append(record(&foreign, user("foreign dialogue"))?)
        .await?;
    chat.request(move |db, id| {
        for end in [first, second, third] {
            db.sql.execute("INSERT INTO conversation_turn_ends VALUES (?, ?)", params![id, end.0])?;
        }
        db.sql.execute("INSERT INTO conversation_checkpoints(conversation, covered, observed, summary) VALUES (?, ?, ?, 'private summary')", params![id, second.0, third.0])?;
        Ok(())
    }).await?;
    let read = |kinds: &[ContextKind], range, character_budget| {
        store.select_context(
            chat.id().clone(),
            ContextQuery {
                kinds: kinds.to_vec(),
                range,
                character_budget,
            },
        )
    };
    let msg = |kind, text: &str| ContextMessage {
        kind,
        text: text.into(),
    };
    assert_eq!(
        read(&[User, Assistant], RecentTurns(3), None).await?,
        [
            msg(User, "first turn"),
            msg(User, "second turn"),
            msg(User, "third turn")
        ]
    );
    let utterance = chat.append(record(&current, user("prefix雪🙂"))?).await?;
    let intermediate = chat.append(record(&current, answer("中"))?).await?;
    chat.append(record(&current, tool())?).await?;
    let excluded = chat
        .append(record(&current, answer("internal callback"))?)
        .await?;
    chat.request(move |db, id| {
        db.sql.execute(
            "UPDATE records SET context_excluded = 1 WHERE conversation = ? AND seq = ?",
            params![id, excluded.0],
        )?;
        Ok(())
    })
    .await?;
    chat.append(record(&current, answer("end"))?).await?;
    assert_eq!(
        read(&[User, Assistant], RecentTurns(3), None).await?,
        [
            msg(User, "second turn"),
            msg(User, "third turn"),
            msg(User, "prefix雪🙂"),
            msg(Assistant, "中"),
            msg(Assistant, "end")
        ]
    );
    assert_eq!(
        read(&[User, Assistant], RecentMessages(3), Some(6)).await?,
        [
            msg(User, "雪🙂"),
            msg(Assistant, "中"),
            msg(Assistant, "end")
        ]
    );
    assert_eq!(
        read(
            &[ToolSummary, Assistant],
            SequenceRange {
                after: third.sequence(),
                through: intermediate.sequence()
            },
            None
        )
        .await?,
        [msg(ToolSummary, "tool text"), msg(Assistant, "中")]
    );
    assert_eq!(
        read(&[ToolSummary], All, None).await?,
        [msg(ToolSummary, "tool text"), msg(ToolSummary, "tool text")]
    );
    assert!(read(&[], All, None).await?.is_empty());
    for range in [
        RecentTurns(0),
        RecentMessages(0),
        SequenceRange {
            after: utterance.sequence(),
            through: only_tool.sequence(),
        },
        SequenceRange {
            after: 0,
            through: u64::MAX,
        },
    ] {
        assert!(matches!(
            read(&[User], range, None).await,
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        read(&[User], All, Some(0)).await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}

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
    use e_runtime::shared_session::{BtwExchange, BtwState};
    let aside = || -> Result<Record> {
        Ok(Record {
            run: None,
            ..append(
                &origin.id,
                RecordContent::Btw {
                    exchange: BtwExchange {
                        question: "btw-secret-question".into(),
                        state: BtwState::Pending,
                    },
                },
            )?
        })
    };
    let saved = aside()?;
    let private = saved.id.clone();
    let position = chat.append(saved).await?;
    chat.finish_btw(position, BtwState::Answered("btw-secret-answer".into()))
        .await?;
    let orphan = chat.append(aside()?).await?;
    let id = chat.id().clone();
    drop(chat);
    let chat = store.acquire(id).await?;
    chat.interrupt_orphaned_btw().await?;
    let display = chat.recent_records(None).await?;
    let asides: Vec<_> = display
        .entries
        .into_iter()
        .filter_map(|(seq, record)| match record {
            crate::storage::LocalRecord::Captured(Record {
                content: RecordContent::Btw { exchange },
                ..
            }) => Some((seq, exchange.state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        asides,
        [
            (position, BtwState::Answered("btw-secret-answer".into())),
            (orphan, BtwState::Interrupted)
        ]
    );
    let exported = chat.records(orphan, Watermark::default()).await?;
    assert!(exported
        .records
        .iter()
        .all(|(_, r)| !matches!(r.content, RecordContent::Btw { .. })));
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
    let hidden = chat
        .agent_history_search(
            active.id.clone(),
            serde_json::from_value(json!({"keyword":"btw-secret"}))?,
        )
        .await?;
    assert!(hidden["records"].as_array().unwrap().is_empty());
    assert!(matches!(
        chat.agent_history_read(active.id.clone(), read(&private, 0)?)
            .await,
        Err(Error::Missing(_))
    ));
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
