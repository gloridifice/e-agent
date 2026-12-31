use super::*;
use e_runtime::{
    bot::Request as Bot,
    project_memory::{Operation, Request, Target, FACT_LIMIT, RECALL_LIMIT, SAMPLE_LIMIT},
};

async fn bot(store: &Store, cwd: &Path) -> Result<String> {
    Ok(store
        .bot_request(Bot::Create {
            cwd: cwd.to_owned(),
        })
        .await?
        .selected
        .unwrap())
}

fn project(target: Target, operation: Option<Operation>) -> Request {
    Request { target, operation }
}

#[tokio::test]
async fn project_memory_upgrade_verifies_hidden_and_other_owners_and_retries_safely() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a)?;
    fs::create_dir(&b)?;
    let settings = tmp.path().join("config");
    let store = Store::open_with_settings(Some(state.clone()), Some(settings.clone())).await?;
    assert!(store.project_memory_default);
    let first = bot(&store, &a).await?;
    let second = bot(&store, &b).await?;
    store
        .bot_request(Bot::Visibility {
            id: first.clone(),
            hidden: true,
        })
        .await?;
    drop(store);
    let db_path = state.join("history.sqlite3");
    let sql = rusqlite::Connection::open(&db_path)?;
    recreate_legacy_bot_facts(&sql)?;
    sql.execute_batch("DROP TABLE app_returns;")?;
    sql.execute_batch(include_str!("../app-returns.sql"))?;
    sql.pragma_update(None, "user_version", 32)?;
    let id = |seq| format!("{seq:032x}");
    let insert = |seq, owner: &str, body, pinned| {
        sql.execute(
            "INSERT INTO bot_facts VALUES(?,?,?,?,?)",
            params![seq, id(seq), owner, body, pinned],
        )
    };
    insert(4, &first, " 旧说明\n", true)?;
    insert(15, &first, "most recent", false)?;
    insert(8, &second, "other project", false)?;
    let legacy = |sql: &rusqlite::Connection| -> Result<()> {
        assert_eq!(
            sql.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
            32
        );
        assert_eq!(
            sql.query_row("SELECT count(*) FROM bot_facts", [], |r| r.get::<_, i64>(0))?,
            3
        );
        assert!(!sql.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='project_facts')",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        Ok(())
    };
    let backup_dir = state.join("project-memory-upgrade");
    fs::write(&backup_dir, b"not a directory")?;
    assert!(Store::open(Some(state.clone())).await.is_err());
    legacy(&sql)?;
    fs::remove_file(&backup_dir)?;
    sql.pragma_update(None, "foreign_keys", false)?;
    sql.execute("UPDATE bot_facts SET owner=? WHERE seq=8", [id(99)])?;
    assert!(Store::open(Some(state.clone())).await.is_err());
    legacy(&sql)?;
    assert!(!backup_dir.exists());
    sql.execute("UPDATE bot_facts SET owner=? WHERE seq=8", [&second])?;
    // Fail after the backup, at the destination index. Earlier DDL must roll back.
    sql.execute_batch("CREATE INDEX project_facts_order ON workspace_bots(hidden)")?;
    assert!(Store::open(Some(state.clone())).await.is_err());
    legacy(&sql)?;
    let backup_path = backup_dir.join("bot-facts-v1.json");
    let backup = fs::read(&backup_path)?;
    let saved: serde_json::Value = serde_json::from_slice(&backup)?;
    assert_eq!(saved["projects"].as_object().unwrap().len(), 2);
    assert_eq!(saved["facts"][0]["owner"], first);
    assert_eq!(saved["facts"][1]["owner"], second);
    assert_eq!(saved["facts"][0]["text"], " 旧说明\n");
    sql.execute_batch("DROP INDEX project_facts_order")?;
    let store = Store::open(Some(state.clone())).await?;
    assert!(!store.project_memory_default);
    sql.prepare("SELECT batch, position FROM app_returns")?;
    let rows = store
        .project_memory(project(Target::Workspace(a), None))
        .await?;
    assert_eq!(
        rows.iter()
            .map(|f| (f.id.clone(), f.text.as_str(), f.pinned))
            .collect::<Vec<_>>(),
        [(id(4), " 旧说明\n", true), (id(15), "most recent", false)]
    );
    assert_eq!(
        store
            .project_memory(project(Target::Workspace(b), None))
            .await?[0]
            .id,
        id(8)
    );
    assert!(
        store
            .bot(ConversationId::parse(&first)?)
            .await?
            .unwrap()
            .hidden
    );
    assert_eq!(fs::read(&backup_path)?, backup);
    assert_eq!(fs::read_dir(&backup_dir)?.count(), 1);
    assert!(!sql.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='bot_facts')",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    store
        .project_memory(project(
            Target::Bot(first.clone()),
            Some(Operation::Forget { fact_id: id(4) }),
        ))
        .await?;
    drop(store);
    let reopened = Store::open(Some(state)).await?;
    assert!(!reopened.project_memory_default);
    let config_only = tmp.path().join("old-config-no-db");
    fs::create_dir(&settings)?;
    fs::write(settings.join("key_mapping.toml"), "")?;
    assert!(
        !Store::open_with_settings(Some(config_only.clone()), Some(settings))
            .await?
            .project_memory_default
    );
    assert!(!Store::open(Some(config_only)).await?.project_memory_default);
    assert_eq!(
        reopened
            .project_memory(project(Target::Bot(first), None))
            .await?[0]
            .id,
        id(15)
    );
    assert_eq!(fs::read(backup_path)?, backup);
    Ok(())
}

#[tokio::test]
async fn worktrees_and_later_bot_share_facts_without_creating_a_session() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let work = tmp.path().join("one");
    let linked = tmp.path().join("two");
    let foreign = tmp.path().join("other").join("one");
    fs::create_dir(&work)?;
    fs::create_dir_all(&foreign)?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let status = std::process::Command::new("git")
            .current_dir(&work)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", tmp.path().join("no-git-config"))
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .status()?;
        anyhow::ensure!(status.success(), "Failed to set up the fixture checkout");
        Ok(())
    };
    git(&["init", "-q"])?;
    git(&["commit", "-q", "--allow-empty", "-m", "fixture"])?;
    git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        linked.to_str().unwrap(),
    ])?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let source = store.project_memory_scope(&work, None).await?;
    let linked = store.project_memory_scope(&linked, None).await?;
    let note = "Use pnpm 10%";
    let pinned = store
        .memory(
            source.clone(),
            Some(Operation::Remember {
                text: note.into(),
                pinned: true,
            }),
            FACT_LIMIT,
        )
        .await?
        .pop()
        .unwrap();
    for n in 1..35 {
        store
            .memory(
                source.clone(),
                Some(Operation::Remember {
                    text: format!("item {n}"),
                    pinned: false,
                }),
                FACT_LIMIT,
            )
            .await?;
    }
    assert!(store.bot_request(Bot::List).await?.profiles.is_empty());
    assert!(store.recent().await?.is_empty());
    let sample = store.memory(linked.clone(), None, SAMPLE_LIMIT).await?;
    assert_eq!(sample[0], pinned);
    assert_eq!(sample[7].text, "item 28");
    assert_eq!(
        store
            .memory(
                linked.clone(),
                Some(Operation::Recall {
                    query: "item".into()
                }),
                FACT_LIMIT
            )
            .await?
            .len(),
        usize::from(RECALL_LIMIT)
    );
    assert_eq!(
        store
            .memory(
                linked.clone(),
                Some(Operation::Recall { query: "%".into() }),
                RECALL_LIMIT
            )
            .await?,
        std::slice::from_ref(&pinned)
    );
    let foreign = store.project_memory_scope(&foreign, None).await?;
    assert!(store
        .memory(
            foreign,
            Some(Operation::Forget {
                fact_id: pinned.id.clone()
            }),
            RECALL_LIMIT
        )
        .await
        .is_err());
    let coordinator = bot(&store, &work).await?;
    store
        .project_memory(project(
            Target::Bot(coordinator),
            Some(Operation::Update {
                fact_id: pinned.id,
                text: "Use pnpm 11".into(),
                pinned: false,
            }),
        ))
        .await?;
    assert_eq!(
        store
            .memory(
                linked,
                Some(Operation::Recall {
                    query: "pnpm".into()
                }),
                RECALL_LIMIT
            )
            .await?[0]
            .text,
        "Use pnpm 11"
    );
    Ok(())
}
