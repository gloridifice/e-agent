use super::*;
use crate::history::{context, record_json};
use e_runtime::{
    shared_session::{BranchPoint, ToolFacts, ToolKind, ToolStatus},
    tool_snapshot::ToolSnapshot,
};

fn tools(page: LocalRecordPage) -> Vec<(ToolFacts, bool)> {
    page.entries
        .into_iter()
        .filter_map(|(_, entry)| {
            let LocalRecord::Captured(record) = entry else {
                return None;
            };
            let RecordContent::ToolSummary { facts, preview, .. } = record.content else {
                return None;
            };
            Some((facts, preview.is_some()))
        })
        .collect()
}

#[tokio::test]
async fn legacy_inspection_upgrade_and_branch_preserve_local_facts_without_exporting_them(
) -> Result<()> {
    use ToolStatus::*;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let id = ConversationId::random()?;
    let binding = BindingId::random()?;
    let record = |summary: &str, facts: ToolFacts| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            content: RecordContent::ToolSummary {
                tool: "Command".into(),
                summary: summary.into(),
                facts,
                preview: Some((
                    "private-label".into(),
                    Box::new(ToolSnapshot {
                        conversation: id.as_str().into(),
                        call: None,
                        result: Some("a".repeat(32)),
                        raw_call: None,
                    }),
                )),
            },
            attachments: vec![],
        })
    };
    let store = Store::open(Some(root.clone())).await?;
    let chat = store
        .create(id.clone(), tmp.path().into(), "History".into())
        .await?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let cases = [
        ("a · b · Completed", Completed),
        ("Failed", Failed),
        ("tool · Cancelled", Cancelled),
        ("Started", Started),
        ("a · Started", Unknown),
        ("almost Completed", Unknown),
        ("Completed ", Unknown),
    ];
    for (summary, _) in cases {
        chat.append(record(summary, ToolFacts::default())?).await?;
    }
    let mark = chat.watermark().await?;
    let exported = chat
        .records(mark, Watermark::default())
        .await?
        .records
        .into_iter()
        .map(|(_, r)| record_json(r))
        .collect::<Vec<_>>();
    drop(chat);
    drop(store);
    let sql = rusqlite::Connection::open(root.join("history.sqlite3"))?;
    sql.execute_batch(
        "ALTER TABLE records DROP COLUMN tool_facts;
        ALTER TABLE records DROP COLUMN context_text;
        ALTER TABLE records DROP COLUMN context_excluded;
        ALTER TABLE bindings DROP COLUMN context_seal;
        DROP TABLE conversation_checkpoints;
        DROP TABLE conversation_turn_ends;
        PRAGMA user_version=16;",
    )?;
    let (readonly, version) = Database::open_read_only(Some(root.clone()))?;
    assert_eq!(version, 16);
    let legacy = tools(readonly.recent_records(&id, mark)?);
    assert_eq!(legacy.len(), cases.len());
    for ((facts, preview), (_, status)) in legacy.iter().zip(cases) {
        assert_eq!(
            facts,
            &ToolFacts {
                status,
                ..Default::default()
            }
        );
        assert!(preview);
    }
    drop(readonly);
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        16
    );
    let copy = tmp.path().join("upgrade");
    root::private_directory(&copy, true)?;
    sql.execute(
        "VACUUM INTO ?",
        [copy.join("history.sqlite3").to_str().unwrap()],
    )?;
    drop(sql);
    let store = Store::open(Some(copy.clone())).await?;
    let chat = store.acquire(id.clone()).await?;
    assert_eq!(chat.watermark().await?, mark);
    assert_eq!(tools(chat.recent_records(None).await?), legacy);
    assert_eq!(
        chat.records(mark, Watermark::default())
            .await?
            .records
            .into_iter()
            .map(|(_, r)| record_json(r))
            .collect::<Vec<_>>(),
        exported
    );
    let typed = ToolFacts {
        kind: ToolKind::Command,
        operand: Some("local · operand".into()),
        status: Failed,
        ..Default::default()
    };
    chat.append(record("Completed", typed.clone())?).await?;
    let last = chat.append(record("Completed", typed.clone())?).await?;
    drop(chat);
    drop(store);
    let sql = rusqlite::Connection::open(copy.join("history.sqlite3"))?;
    sql.execute(
        "UPDATE records SET tool_facts='not-json' WHERE seq=?",
        [last.0],
    )?;
    drop(sql);
    let store = Store::open(Some(copy)).await?;
    let chat = store.acquire(id).await?;
    let local = tools(chat.recent_records(None).await?);
    assert_eq!(
        &local[legacy.len()..],
        &[(typed, true), (ToolFacts::default(), true)]
    );
    let handoff = context::prepare(
        &chat,
        BackendId::Pi,
        mark,
        last,
        context::Input::new("continue", None),
    )
    .await?
    .unwrap();
    assert_eq!(handoff.selected.len(), 2);
    let prompt = handoff.prompt(BackendId::Pi, "continue")?;
    assert!(prompt.contains("Completed"));
    for private in [
        "local · operand",
        "private-label",
        "tool_facts",
        "tool_preview",
    ] {
        assert!(!prompt.contains(private));
    }
    let branch = ConversationId::random()?;
    chat.branch_history(
        branch.clone(),
        BranchPoint::SettledHead,
        r#"{"backend":"pi","model":null}"#.into(),
    )
    .await?;
    let inherited = tools(store.acquire(branch).await?.recent_records(None).await?);
    assert_eq!(
        inherited,
        local
            .into_iter()
            .map(|(facts, _)| (facts, false))
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test]
async fn failed_tool_upgrade_rolls_back_earlier_steps() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    drop(Store::open(Some(state.clone())).await?);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    // v16 can create the table, but v17 must fail on the deliberately conflicting column.
    sql.execute_batch("DROP TABLE temporary_sessions; PRAGMA user_version=15;")?;
    assert!(matches!(
        Store::open(Some(state)).await,
        Err(Error::Sqlite(_))
    ));
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        15
    );
    assert!(!sql.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='temporary_sessions')",
        [],
        |row| row.get::<_, bool>(0)
    )?);
    Ok(())
}
