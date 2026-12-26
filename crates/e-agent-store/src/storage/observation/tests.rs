use super::*;
use crate::storage::{Binding, BindingId, Conversation, Record, RecordContent, Store};

async fn saved(
    store: &Store,
    workspace: &std::path::Path,
    title: &str,
    time: i64,
) -> Result<Conversation> {
    let chat = store
        .create(ConversationId::random()?, workspace.into(), title.into())
        .await?;
    chat.keep_seeded_history().await?;
    chat.request(move |db, id| {
        db.sql.execute(
            "UPDATE conversations SET activity_ms=?2 WHERE id=?1",
            rusqlite::params![id, time],
        )?;
        Ok(())
    })
    .await?;
    Ok(chat)
}

#[tokio::test]
async fn discovery_resolves_display_titles_across_pages_and_never_guesses() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let other = tmp.path().join("other");
    std::fs::create_dir(&other)?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let inspection = Inspection::new(Some(store.root.clone()));
    let caller = saved(&store, tmp.path(), "Self", 1000).await?;
    let exact = saved(&store, tmp.path(), "Release", 1).await?;
    let foreign = saved(&store, &other, "Release", 999).await?;
    for i in 0..35 {
        saved(
            &store,
            tmp.path(),
            &format!("Release candidate {i}"),
            100 + i,
        )
        .await?;
    }
    let cwd = tmp.path().to_string_lossy().into_owned();
    let list = |v| serde_json::from_value(v);
    let resolved = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"name":"release","limit":1}))?,
        )
        .await?;
    assert_eq!(resolved["resolution"], "unique");
    assert_eq!(resolved["sessions"][0]["id"], json!(exact.id()));
    assert!(resolved["next"].is_null());
    let ambiguous = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"name":"Release","all_workspaces":true,"limit":1}))?,
        )
        .await?;
    assert_eq!(ambiguous["resolution"], "ambiguous");
    assert_eq!(ambiguous["sessions"][0]["id"], json!(foreign.id()));
    let next = inspection.session_list(caller.id().clone(), cwd.clone(), list(json!({"name":"Release","all_workspaces":true,"limit":1,"before":ambiguous["next"]}))?).await?;
    assert_eq!(next["resolution"], "ambiguous");
    assert_eq!(next["sessions"][0]["id"], json!(exact.id()));
    let latest = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"latest":true}))?,
        )
        .await?;
    assert_eq!(latest["sessions"][0]["title"], "Release candidate 34");
    let tied = saved(&store, tmp.path(), "Tied", 134).await?;
    let latest = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"latest":true,"limit":1}))?,
        )
        .await?;
    assert_eq!(latest["resolution"], "ambiguous");
    assert!(!latest["next"].is_null());
    let no_match = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"name":"missing"}))?,
        )
        .await?;
    assert_eq!(no_match["resolution"], "not_found");
    assert!(inspection
        .session_list(caller.id().clone(), cwd.clone(), list(json!({"limit":33}))?)
        .await
        .is_err());
    let mut cursor = Value::Null;
    let mut ids = std::collections::HashSet::new();
    loop {
        let mut args = json!({"limit":7});
        if !cursor.is_null() {
            args["before"] = cursor;
        }
        let page = inspection
            .session_list(caller.id().clone(), cwd.clone(), list(args)?)
            .await?;
        for row in page["sessions"].as_array().unwrap() {
            assert!(ids.insert(row["id"].as_str().unwrap().to_owned()));
            assert!(row["workspace"].is_string() && row["activity_unix_ms"].is_number());
        }
        cursor = page["next"].clone();
        if cursor.is_null() {
            break;
        }
    }
    assert_eq!(ids.len(), 37);
    assert!(!ids.contains(caller.id().as_str()) && !ids.contains(foreign.id().as_str()));
    assert!(ids.contains(tied.id().as_str()));
    let long_title = format!("Long title {}", "雪".repeat(500));
    let long = saved(&store, tmp.path(), "Conversation", 2000).await?;
    let binding = BindingId::random()?;
    long.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    long.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    long.append(Record {
        id: RecordId::random()?,
        binding,
        run: Some(crate::storage::RunId::random()?),
        native_item: None,
        content: RecordContent::User { text: long_title },
        attachments: vec![],
    })
    .await?;
    let bounded = inspection
        .session_list(
            caller.id().clone(),
            cwd.clone(),
            list(json!({"name":"Long title"}))?,
        )
        .await?;
    assert_eq!(bounded["resolution"], "unique");
    assert_eq!(bounded["sessions"][0]["title_truncated"], true);
    assert!(bounded["sessions"][0]["title"].as_str().unwrap().len() <= 512);

    let latest_time = i64::MAX;
    let mut tied_ids = std::collections::HashSet::new();
    for i in 0..super::super::PAGE_SIZE + 2 {
        let tied = saved(&store, tmp.path(), &format!("Latest tie {i}"), latest_time).await?;
        tied_ids.insert(tied.id().as_str().to_owned());
    }
    let mut before = Value::Null;
    loop {
        let page = inspection
            .session_list(
                caller.id().clone(),
                cwd.clone(),
                list(json!({"latest": true, "limit": 7, "before": before}))?,
            )
            .await?;
        assert_eq!(page["resolution"], "ambiguous");
        for row in page["sessions"].as_array().unwrap() {
            assert_eq!(row["activity_unix_ms"], latest_time);
            assert!(tied_ids.remove(row["id"].as_str().unwrap()));
        }
        before = page["next"].clone();
        if before.is_null() {
            break;
        }
    }
    assert!(tied_ids.is_empty());

    let (temporary, workspace) = store
        .create_temporary(
            None,
            e_runtime::shared_session::Route {
                backend: e_runtime::BackendId::Pi,
                model: None,
            },
        )
        .await?;
    let page = inspection
        .session_list(
            caller.id().clone(),
            cwd,
            list(json!({"workspace": workspace.to_string_lossy()}))?,
        )
        .await?;
    assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(page["sessions"][0]["id"], json!(temporary));
    assert_eq!(
        page["sessions"][0]["workspace"],
        workspace.to_string_lossy().as_ref()
    );
    assert!(inspection
        .host_picker_page(&workspace, None)
        .await?
        .is_empty());

    Ok(())
}

#[cfg(feature = "host")]
#[tokio::test]
async fn ordinary_session_observation_does_not_publish_a_coordinator() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let inspection = Inspection::new(Some(store.root.clone()));
    let project = tmp.path().join("project");
    std::fs::create_dir(&project)?;
    let caller = saved(&store, &project, "Caller", 2).await?;
    let ordinary = saved(&store, &project, "Peer", 1).await?;
    let created = store
        .bot_request(e_runtime::bot::Request::Create {
            cwd: project.clone(),
        })
        .await?;
    let id = ConversationId::parse(&created.selected.unwrap())?;
    assert!(store.acquire(id.clone()).await.is_ok());
    let listed = inspection
        .session_list(
            caller.id().clone(),
            project.to_string_lossy().into_owned(),
            serde_json::from_value(json!({"all_workspaces":true}))?,
        )
        .await?;
    let sessions = listed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], json!(ordinary.id()));
    assert!(inspection.session_info(id.clone()).await.is_err());
    assert!(inspection
        .session_search(id, serde_json::from_value(json!({}))?)
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn observation_reads_a_leased_session_with_fixed_history_pages_and_scoped_fields(
) -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let inspection = Inspection::new(Some(store.root.clone()));
    let chat = saved(&store, tmp.path(), "Conversation", 1).await?;
    let foreign = saved(&store, tmp.path(), "Foreign", 2).await?;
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
    let append = |content| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(crate::storage::RunId::random()?),
            native_item: None,
            content,
            attachments: vec![],
        })
    };
    let first = append(RecordContent::User {
        text: "Display fallback 雪🙂".into(),
    })?;
    let record = first.id.clone();
    chat.append(first).await?;
    chat.append(append(RecordContent::Assistant {
        completed_unix_ms: None,
        text: "answer".into(),
    })?)
    .await?;
    let tool = append(RecordContent::ToolSummary {
        tool: "Read".into(),
        summary: "Completed".into(),
        facts: Default::default(),
        preview: Some((
            "private".into(),
            Box::new(e_runtime::tool_snapshot::ToolSnapshot {
                conversation: chat.id().as_str().into(),
                call: None,
                result: Some("a".repeat(32)),
                raw_call: None,
            }),
        )),
    })?;
    let tool_id = tool.id.clone();
    chat.append(tool).await?;
    let info = inspection.session_info(chat.id().clone()).await?;
    assert_eq!(info["title"], "Display fallback 雪🙂");
    let query = |v| serde_json::from_value(v);
    let first = inspection
        .session_search(chat.id().clone(), query(json!({"order":"asc","limit":1}))?)
        .await?;
    assert_eq!(first["records"][0]["id"], json!(record));
    assert!(!first.to_string().contains("Display fallback"));
    chat.append(append(RecordContent::Assistant {
        completed_unix_ms: None,
        text: "later".into(),
    })?)
    .await?;
    let mut continuation = first["next"].clone();
    continuation["order"] = json!("asc");
    let next = inspection
        .session_search(chat.id().clone(), query(continuation)?)
        .await?;
    assert_eq!(next["records"].as_array().unwrap().len(), 2);
    let read = |v| serde_json::from_value(v);
    let page = inspection
        .session_read(
            chat.id().clone(),
            read(json!({"id":record,"offset":17,"bytes":4}))?,
        )
        .await?;
    assert_eq!(page["message"]["text"], "雪");
    assert!(inspection
        .session_read(foreign.id().clone(), read(json!({"id":record}))?)
        .await
        .is_err());
    let raw = inspection
        .session_read(
            chat.id().clone(),
            read(json!({"id":tool_id,"field":"all"}))?,
        )
        .await?;
    assert_eq!(raw["result"]["status"], "permission_required");
    assert!(!raw.to_string().contains("private"));
    assert!(inspection
        .session_snapshot(foreign.id().clone(), tool_id, context::Field::Result)
        .await
        .is_err());
    assert!(inspection
        .session_info(ConversationId::random()?)
        .await
        .is_err());
    Ok(())
}
