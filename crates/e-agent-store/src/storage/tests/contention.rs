use super::*;
use rusqlite::{Connection, OpenFlags, TransactionBehavior::Immediate};

fn mode(sql: &Connection) -> rusqlite::Result<String> {
    sql.query_row("PRAGMA journal_mode", [], |row| row.get(0))
}

#[tokio::test]
async fn read_snapshot_does_not_block_tool_commit_or_command_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(Some(dir.path().join("state"))).await?;
    let chat = store
        .create(ConversationId::random()?, dir.path().into(), "Test".into())
        .await?;
    let binding = BindingId::random()?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let task = TaskId::random()?;
    chat.queue_command(TaskAdmission {
        callback: CallbackPolicy::Endpoint,
        id: task.clone(),
        parent_binding: binding.clone(),
        parent_epoch: 1,
        parent_run: None,
        target_agent: "command".into(),
        prompt_summary: "test".into(),
        workspace: dir.path().into(),
    })
    .await?;

    let reader = Connection::open_with_flags(
        store.root.join("history.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let count = || {
        reader.query_row("SELECT count(*) FROM records", [], |row| {
            row.get::<_, i64>(0)
        })
    };
    reader.execute_batch("BEGIN")?;
    let before = count()?;
    chat.append(Record {
        id: RecordId::random()?,
        binding: binding.clone(),
        run: Some(RunId::random()?),
        native_item: None,
        content: RecordContent::ToolSummary {
            tool: "Command".into(),
            summary: "Completed".into(),
            facts: Default::default(),
            preview: None,
        },
        attachments: vec![],
    })
    .await?;
    chat.retire_failed_binding(binding, true).await?;
    assert_eq!(chat.recover_tasks().await?, 1);
    assert_eq!(
        chat.task(task).await?.unwrap().delivery_state,
        TaskDeliveryState::Unreconciled
    );
    assert_eq!(count()?, before);
    reader.execute_batch("COMMIT")?;
    assert_eq!(count()?, before + 1);
    Ok(())
}

#[tokio::test]
async fn writer_waits_for_release_but_never_commits_after_timeout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(Some(dir.path().join("state"))).await?;
    let mut other = Connection::open(store.root.join("history.sqlite3"))?;
    let tx = other.transaction_with_behavior(Immediate)?;
    let id = ConversationId::random()?;
    let (created, released) = tokio::join!(
        store.create(id.clone(), dir.path().into(), "kept".into()),
        async {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            tx.rollback()
        }
    );
    released?;
    let chat = created?;
    let tx = other.transaction_with_behavior(Immediate)?;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        chat.save_title("not committed".into(), true),
    )
    .await
    .expect("unbounded write wait");
    assert!(
        matches!(result, Err(Error::Sqlite(e)) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy))
    );
    tx.rollback()?;
    let saved = store.recent().await?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, id);
    assert_eq!(saved[0].title, "kept");
    Ok(())
}

#[test]
fn writer_converts_only_supported_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = Some(dir.path().join("state"));
    let root = resolve_state_root(state.clone())?;
    let sql = Connection::open(root.join("history.sqlite3"))?;
    sql.execute_batch("CREATE TABLE unrelated(x)")?;
    assert!(matches!(
        Database::open(state.clone()),
        Err(Error::ForeignDatabase)
    ));
    assert_eq!(mode(&sql)?, "delete");
    sql.execute_batch("DROP TABLE unrelated")?;
    drop(sql);
    let db = Database::open(state.clone())?;
    db.sql.execute_batch(
        "PRAGMA journal_mode = DELETE;
         INSERT INTO last_used_model VALUES (1, 'pi', 'provider', 'saved');",
    )?;
    let version: i64 = db
        .sql
        .query_row("PRAGMA user_version", [], |row| row.get(0))?;
    db.sql.pragma_update(None, "user_version", version + 1)?;
    assert!(
        matches!(Database::open(state.clone()), Err(Error::SchemaVersion(v)) if v == version + 1)
    );
    assert_eq!(mode(&db.sql)?, "delete");
    db.sql.pragma_update(None, "user_version", version)?;
    drop(db);
    let (reader, _) = Database::open_read_only(state.clone())?;
    assert_eq!(mode(&reader.sql)?, "delete");
    drop(reader);
    let writer = Database::open(state.clone())?;
    assert_eq!(mode(&writer.sql)?, "wal");
    assert_eq!(
        writer
            .sql
            .query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))?,
        2
    );
    recreate_legacy_bot_facts(&writer.sql)?;
    writer.sql.execute_batch(
        "PRAGMA journal_mode = DELETE;
         DROP TABLE app_returns;
         DROP TABLE bot_prompt_overrides;
         PRAGMA user_version = 30;",
    )?;
    drop(writer);
    let upgraded = Database::open(state)?;
    assert_eq!(mode(&upgraded.sql)?, "wal");
    assert_eq!(
        upgraded
            .sql
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
        version
    );
    let model: String = upgraded
        .sql
        .query_row("SELECT model FROM last_used_model", [], |row| row.get(0))?;
    assert_eq!(model, "saved");
    Ok(())
}
