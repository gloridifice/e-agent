use super::*;

#[cfg(feature = "host")]
mod bot;
mod contention;
#[cfg(feature = "host")]
mod project_memory;
mod returns;
mod tool_facts;

fn remove_bot_tables(sql: &rusqlite::Connection) -> Result<()> {
    sql.execute_batch(
        "DROP TABLE app_returns; DROP TABLE bot_prompt_overrides; DROP TABLE bot_tasks; DROP TABLE bot_routes; DROP TABLE project_facts; DROP TABLE project_memory_defaults; DROP TABLE workspace_bots;",
    )?;
    Ok(())
}

fn recreate_legacy_bot_facts(sql: &rusqlite::Connection) -> Result<()> {
    sql.execute_batch("DROP TABLE project_facts; DROP TABLE project_memory_defaults;")?;
    let legacy = include_str!("bot.sql")
        .split_once("CREATE TABLE bot_facts")
        .unwrap()
        .1
        .split_once("CREATE TABLE bot_routes")
        .unwrap()
        .0;
    sql.execute_batch(&format!("CREATE TABLE bot_facts{legacy}"))?;
    Ok(())
}

fn remove_post_v23_tables(sql: &rusqlite::Connection) -> Result<i64> {
    let version = sql.pragma_query_value(None, "user_version", |r| r.get(0))?;
    remove_bot_tables(sql)?;
    sql.execute_batch("DROP TABLE conversation_usage;")?;
    Ok(version)
}

#[cfg(target_os = "macos")]
#[test]
fn macos_storage_aliases_do_not_authorize_descendant_links() -> Result<()> {
    let temp = tempfile::tempdir_in("/tmp")?;
    let parent = temp.path();
    let state = resolve_state_root(Some(parent.join("state")))?;
    assert_eq!(state, parent.canonicalize()?.join("state"));
    let link = parent.join("link");
    std::os::unix::fs::symlink(&state, &link)?;
    assert!(matches!(
        resolve_state_root(Some(link.join("other"))),
        Err(Error::UnsafePath(_))
    ));
    assert!(!state.join("other").exists());
    use std::os::unix::fs::PermissionsExt;
    let shared = parent.join("shared");
    fs::create_dir(&shared)?;
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777))?;
    assert!(matches!(
        resolve_state_root(Some(shared.join("new"))),
        Err(Error::UnsafePath(_))
    ));
    assert!(!shared.join("new").exists());
    Ok(())
}

#[tokio::test]
async fn manual_title_and_auto_restore_survive_reopening_without_writing_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(
            id.clone(),
            tmp.path().to_owned(),
            DEFAULT_CONVERSATION_TITLE.into(),
        )
        .await?;
    let before = chat.watermark().await?;
    chat.save_title("语音输入".into(), true).await?;
    drop(chat);
    let chat = store.acquire(id.clone()).await?;
    assert_eq!(chat.title_state().await?, (true, false));
    assert_eq!(store.recent().await?[0].title, "语音输入");
    chat.save_title("语音输入".into(), false).await?;
    drop(chat);
    let chat = store.acquire(id).await?;
    assert_eq!(chat.title_state().await?, (false, false));
    assert_eq!(chat.watermark().await?, before);
    Ok(())
}

#[tokio::test]
async fn project_delete_preflights_every_lease_and_only_removes_exact_workspace_history(
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let cwd = tmp.path().join("project");
    let nested = cwd.join("nested");
    fs::create_dir_all(&nested)?;
    let source = cwd.join("source");
    fs::write(&source, "keep")?;
    let store = Store::open(Some(state.clone())).await?;
    let a = ConversationId::parse(&"1".repeat(32))?;
    let b = ConversationId::parse(&"2".repeat(32))?;
    let other = ConversationId::random()?;
    store.create(other.clone(), nested, "Nested".into()).await?;
    let first = store.create(a.clone(), cwd.clone(), "First".into()).await?;
    let paste = first
        .create_paste(ArtifactId::random()?, "body".into())
        .await?;
    let remote = state.join("remote-resources").join(a.as_str());
    fs::create_dir_all(&remote)?;
    fs::write(remote.join("attachment-saved.txt"), "remote attachment")?;
    let snapshots = state.join("snapshots").join(a.as_str());
    fs::create_dir_all(&snapshots)?;
    fs::write(
        snapshots.join("0123456789abcdef0123456789abcdef.blob"),
        "preview",
    )?;
    drop(first);
    let last = store.create(b.clone(), cwd.clone(), "Last".into()).await?;
    assert!(matches!(
        store.delete_project(cwd.clone()).await,
        Err(Error::Locked)
    ));
    last.save_draft("draft".into()).await?;
    drop(last);
    assert!(matches!(
        store.delete_project(cwd.clone()).await,
        Err(Error::Maintenance(ConflictReason::OutstandingWork, _))
    ));
    assert_eq!(
        store
            .acquire(a.clone())
            .await?
            .read_artifact(paste.id)
            .await?,
        "body"
    );
    store
        .acquire(b.clone())
        .await?
        .save_draft(String::new())
        .await?;
    let private = state.join("private-drafts/client-test");
    fs::create_dir_all(&private)?;
    let checkpoint = private.join(format!("{}.json", b.as_str()));
    fs::write(&checkpoint, "")?;
    assert!(matches!(
        store.delete_project(cwd.clone()).await,
        Err(Error::Maintenance(ConflictReason::PrivateCheckpoint, _))
    ));
    assert_eq!(fs::read_to_string(&checkpoint)?, "");
    fs::remove_file(checkpoint)?;
    let blocked = state.join("artifacts").join(b.as_str()).join("unexpected");
    fs::create_dir_all(&blocked)?;
    assert!(matches!(
        store.delete_project(cwd.clone()).await,
        Err(Error::UnsafePath(_))
    ));
    store.acquire(a.clone()).await?;
    assert!(paste.path.exists() && snapshots.exists() && remote.exists());
    // Interrupt a single deletion, then retry its tombstone with the whole project.
    assert!(matches!(
        store.delete(b.clone()).await,
        Err(Error::UnsafePath(_))
    ));
    assert!(matches!(
        store.acquire(b.clone()).await,
        Err(Error::Missing(_))
    ));
    fs::remove_dir(blocked)?;
    store.delete_project(cwd).await?;
    assert!(!paste.path.exists() && !snapshots.exists() && !remote.exists());
    assert!(!state.join("artifacts").join(b.as_str()).exists());
    assert_eq!(fs::read_to_string(source)?, "keep");
    assert!(matches!(store.acquire(a).await, Err(Error::Missing(_))));
    assert!(matches!(store.acquire(b).await, Err(Error::Missing(_))));
    store.acquire(other).await?;
    Ok(())
}

#[tokio::test]
async fn session_delete_preserves_other_sessions_and_protected_drafts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let cwd = tmp.path().join("project");
    fs::create_dir(&cwd)?;
    let source = cwd.join("source");
    fs::write(&source, "keep")?;
    let store = Store::open(Some(state.clone())).await?;
    let maintenance = WorkspaceMaintenance::new(Some(state.clone()));
    let id = ConversationId::random()?;
    let target = store
        .create(id.clone(), cwd.clone(), "Target".into())
        .await?;
    let sibling = store
        .create(ConversationId::random()?, cwd.clone(), "Sibling".into())
        .await?;
    let paste = target
        .create_paste(ArtifactId::random()?, "old paste".into())
        .await?;
    assert!(matches!(
        maintenance.delete_session(cwd.clone(), id.clone()).await,
        Err(Error::Locked)
    ));
    drop(target);
    assert!(matches!(
        maintenance
            .delete_session(tmp.path().to_owned(), id.clone())
            .await,
        Err(Error::Missing(_))
    ));

    let private = state.join("private-drafts/client-test");
    fs::create_dir_all(&private)?;
    let checkpoint = private.join(format!("{}.json", id.as_str()));
    fs::write(&checkpoint, "draft")?;
    assert!(matches!(
        maintenance.delete_session(cwd.clone(), id.clone()).await,
        Err(Error::Maintenance(ConflictReason::PrivateCheckpoint, _))
    ));
    assert_eq!(fs::read_to_string(&checkpoint)?, "draft");
    assert_eq!(
        store
            .acquire(id.clone())
            .await?
            .read_artifact(paste.id)
            .await?,
        "old paste"
    );
    fs::remove_file(checkpoint)?;

    maintenance.delete_session(cwd, id.clone()).await?;
    assert!(matches!(store.acquire(id).await, Err(Error::Missing(_))));
    assert!(!paste.path.exists());
    assert_eq!(sibling.info().await?.title, "Sibling");
    assert_eq!(fs::read_to_string(source)?, "keep");
    Ok(())
}

#[tokio::test]
async fn abandoned_page_reads_leave_room_for_a_write_and_timeout_only_before_admission(
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let chat = store
        .create(
            ConversationId::random()?,
            tmp.path().into(),
            "original".into(),
        )
        .await?;
    let (release, wait) = std::sync::mpsc::channel();
    let blocked = store.request(move |_| {
        wait.recv_timeout(Duration::from_secs(5))
            .map_err(|_| Error::Closed)
    });
    tokio::pin!(blocked);
    tokio::select! {
        biased;
        _ = &mut blocked => panic!("worker released early"),
        _ = std::future::ready(()) => (),
    }
    for _ in 0..QUEUE_CAPACITY * 2 {
        tokio::select! {
            biased;
            _ = chat.recent_records(None) => panic!("page finished before release"),
            _ = std::future::ready(()) => (),
        }
    }
    let save = chat.save_title("updated".into(), true);
    tokio::pin!(save);
    tokio::select! {
        biased;
        _ = &mut save => panic!("admitted write must wait for commit"),
        page = chat.recent_records(None) => assert!(matches!(page, Err(Error::Busy))),
    }
    release.send(()).unwrap();
    blocked.await?;
    save.await?;
    assert_eq!(store.recent().await?[0].title, "updated");
    chat.recent_records(None).await?;
    Ok(())
}

#[tokio::test]
async fn dropped_delivery_wait_does_not_authorize_project_deletion() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let workspace = tmp.path().join("project");
    fs::create_dir(&workspace)?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), workspace.clone(), "Pending".into())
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
    let operation = OperationId::random()?;
    chat.prepare_delivery(Delivery {
        operation: operation.clone(),
        binding,
        kind: DeliveryKind::Input {
            run: RunId::random()?,
        },
        state: DeliveryState::Prepared,
    })
    .await?;
    // Hold the worker so the caller drops its wait after enqueue but before commit.
    let (release, wait) = std::sync::mpsc::channel();
    let block = store.request(move |_| {
        wait.recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| Error::Closed)
    });
    tokio::pin!(block);
    tokio::select! {
        biased;
        _ = &mut block => panic!("worker barrier released early"),
        _ = chat.transition_delivery(operation.clone(), DeliveryState::Prepared, DeliveryState::Uncertain) => panic!("transition finished before release"),
        _ = std::future::ready(()) => (),
    }
    drop(chat);
    release.send(()).unwrap();
    block.await?;
    assert!(matches!(
        store.delete_project(workspace).await,
        Err(Error::Maintenance(ConflictReason::OutstandingWork, _))
    ));
    let preserved = store.acquire(id).await?;
    assert_eq!(
        preserved.delivery(operation).await?.unwrap().state,
        DeliveryState::Uncertain
    );
    Ok(())
}

#[tokio::test]
async fn project_delete_cannot_cascade_across_a_worktree_switch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let main = tmp.path().join("main");
    let linked = tmp.path().join("linked");
    let parent_id = ConversationId::random()?;
    let parent = store
        .create(parent_id.clone(), main.clone(), "Parent".into())
        .await?;
    parent
        .remember_project(&GitCheckout {
            project: GitProject {
                main: main.clone(),
                common_dir: main.join(".git"),
            },
            root: main.clone(),
        })
        .await?;
    let binding = BindingId::random()?;
    parent
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    parent
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let task = TaskId::random()?;
    let child = parent
        .queue_task(TaskAdmission {
            callback: CallbackPolicy::Endpoint,
            id: task.clone(),
            parent_binding: binding,
            parent_epoch: 1,
            parent_run: None,
            target_agent: "pi".into(),
            prompt_summary: "Brief".into(),
            workspace: main.clone(),
        })
        .await?;
    let child_id = child.id().clone();
    drop(child);
    parent.recover_tasks().await?;
    drop(parent);
    assert!(matches!(
        store.delete_project(main.clone()).await,
        Err(Error::Maintenance(ConflictReason::OutstandingWork, _))
    ));
    let parent = store.acquire(parent_id.clone()).await?;
    parent.dismiss_task(task).await?;
    parent.switch_workspace(&main, &linked).await?;
    drop(parent);
    store.delete_project(main.clone()).await?;
    assert!(matches!(
        store.delete_project(linked.clone()).await,
        Err(Error::Maintenance(
            ConflictReason::CrossWorkspaceDelegation,
            _
        ))
    ));
    assert!(store.delegated_watermark(child_id.clone()).await?.is_some());
    store
        .acquire(parent_id)
        .await?
        .switch_workspace(&linked, &main)
        .await?;
    store.delete_project(main).await?;
    assert_eq!(store.delegated_watermark(child_id).await?, None);
    Ok(())
}

#[tokio::test]
async fn native_heads_follow_settled_coverage_and_cannot_cross_a_local_cut() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let store = Store::open_with_settings(Some(state.clone()), None).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), dir.path().into(), "Test".into())
        .await?;
    let a = BindingId::random()?;
    let b = BindingId::random()?;
    let native = |binding: &BindingId| NativeSession {
        source_id: binding.as_str().into(),
        resume_ref: binding.as_str().into(),
    };
    for binding in [&a, &b] {
        chat.add_binding(Binding {
            id: binding.clone(),
            agent_instance: "codex".into(),
            compatibility: "test".into(),
            native: Some(native(binding)),
        })
        .await?;
    }
    let candidate = async |chat: &Conversation| {
        chat.native_candidate("codex".into(), "test".into(), chat.watermark().await?)
            .await
    };
    let dispatch = async |chat: &Conversation, binding: &BindingId| {
        let run = RunId::random()?;
        let operation = OperationId::random()?;
        chat.prepare_delivery(Delivery {
            operation: operation.clone(),
            binding: binding.clone(),
            kind: DeliveryKind::Input { run: run.clone() },
            state: DeliveryState::Prepared,
        })
        .await?;
        chat.transition_delivery(
            operation.clone(),
            DeliveryState::Prepared,
            DeliveryState::Uncertain,
        )
        .await?;
        assert!(candidate(chat).await?.is_none());
        Ok::<_, Error>((operation, run))
    };
    let admit = async |chat: &Conversation, binding: &BindingId| {
        let (operation, run) = dispatch(chat, binding).await?;
        let mark = chat
            .accept_input(
                operation.clone(),
                Record {
                    id: RecordId::random()?,
                    binding: binding.clone(),
                    run: Some(run),
                    native_item: None,
                    content: RecordContent::User {
                        text: "same text".into(),
                    },
                    attachments: vec![],
                },
            )
            .await?;
        Ok::<_, Error>((operation, mark))
    };
    let turn = async |chat: &Conversation, binding: &BindingId| {
        let (operation, mark) = admit(chat, binding).await?;
        chat.settle_context_turn(
            binding.clone(),
            operation,
            context::TurnCoverage::CompleteBoundary,
            true,
            None,
        )
        .await?;
        Ok::<_, Error>(mark)
    };
    chat.activate(None, a.clone(), RecordId::random()?).await?;
    let first = turn(&chat, &a).await?;
    drop(chat);
    drop(store);
    // Reopen with durable coverage but no proof, as after exit between the two writes.
    let store = Store::open_with_settings(Some(state), None).await?;
    let chat = store.acquire(id.clone()).await?;
    assert_eq!(chat.covered(a.clone()).await?, first);
    assert!(candidate(&chat).await?.is_none());
    chat.publish_native_head(a.clone(), first, native(&a), Some([1; 32]))
        .await?;
    chat.activate(Some(a.clone()), b.clone(), RecordId::random()?)
        .await?;
    // Activation alone (including its notice) is not an admitted input.
    assert_eq!(candidate(&chat).await?.unwrap().binding, a);
    let (rejected, _) = dispatch(&chat, &b).await?;
    drop(chat);
    let chat = store.acquire(id.clone()).await?;
    assert!(candidate(&chat).await?.is_none());
    chat.transition_delivery(rejected, DeliveryState::Uncertain, DeliveryState::Rejected)
        .await?;
    assert_eq!(candidate(&chat).await?.unwrap().binding, a);
    let (interrupted, _) = admit(&chat, &b).await?;
    chat.settle_context_turn(
        b.clone(),
        interrupted,
        context::TurnCoverage::Incomplete,
        false,
        None,
    )
    .await?;
    drop(chat);
    let chat = store.acquire(id.clone()).await?;
    assert!(chat.unsettled(None).await?.is_empty());
    assert_eq!(chat.covered(b.clone()).await?, Watermark::default());
    assert!(candidate(&chat).await?.is_none());
    let second = turn(&chat, &b).await?;
    assert!(candidate(&chat).await?.is_none());
    assert!(chat
        .publish_native_head(a.clone(), first, native(&a), Some([2; 32]))
        .await
        .is_err());
    assert!(chat
        .publish_native_head(b.clone(), second, native(&a), Some([2; 32]))
        .await
        .is_err());
    chat.publish_native_head(b.clone(), second, native(&b), Some([2; 32]))
        .await?;
    chat.activate(Some(b.clone()), a.clone(), RecordId::random()?)
        .await?;
    assert_eq!(candidate(&chat).await?.unwrap().seal, [2; 32]);
    let last = turn(&chat, &a).await?;
    assert!(candidate(&chat).await?.is_none());
    assert!(chat
        .publish_native_head(a.clone(), first, native(&a), Some([1; 32]))
        .await
        .is_err());
    chat.publish_native_head(a.clone(), last, native(&a), Some([3; 32]))
        .await?;
    assert_eq!(candidate(&chat).await?.unwrap().seal, [3; 32]);
    assert!(chat
        .native_candidate("codex".into(), "other".into(), last)
        .await?
        .is_none());
    assert!(chat
        .native_candidate("codex".into(), "test".into(), second)
        .await?
        .is_none());
    chat.commit_manual_omission(
        a.clone(),
        last,
        Watermark::default(),
        Watermark::default(),
        first,
    )
    .await?;
    assert!(chat
        .publish_native_head(a.clone(), last, native(&a), Some([3; 32]))
        .await
        .is_err());
    drop(chat);
    let reopened = store.acquire(id).await?;
    assert!(candidate(&reopened).await?.is_none());
    assert_eq!(reopened.omission().await?, first);
    let fresh = BindingId::random()?;
    reopened
        .add_binding(Binding {
            id: fresh.clone(),
            agent_instance: "codex".into(),
            compatibility: "test".into(),
            native: Some(native(&fresh)),
        })
        .await?;
    reopened
        .activate(Some(a), fresh.clone(), RecordId::random()?)
        .await?;
    let covered = turn(&reopened, &fresh).await?;
    reopened
        .publish_native_head(fresh.clone(), covered, native(&fresh), Some([4; 32]))
        .await?;
    assert_eq!(candidate(&reopened).await?.unwrap().binding, fresh);
    reopened.retire_for_new_input(fresh.clone()).await?;
    assert!(reopened
        .publish_native_head(fresh.clone(), covered, native(&fresh), Some([5; 32]))
        .await
        .is_err());
    assert!(candidate(&reopened).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn application_branches_keep_the_selected_prefix_without_native_ownership() -> Result<()> {
    use e_runtime::{
        shared_session::BranchPoint,
        usage_stats::{Query, Scope, Turn},
    };

    let dir = tempfile::tempdir()?;
    let workspace = dir.path().to_owned();
    let store = Store::open(Some(workspace.join("state"))).await?;
    let source_id = ConversationId::random()?;
    let source = store
        .create(source_id.clone(), workspace.clone(), "Source".into())
        .await?;
    let binding = BindingId::random()?;
    source
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "antigravity".into(),
            compatibility: "test".into(),
            native: Some(NativeSession {
                source_id: "source-session".into(),
                resume_ref: "source-session".into(),
            }),
        })
        .await?;
    source
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let record = |text: &str, run| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run,
            native_item: Some("private-native-item".into()),
            content: RecordContent::User { text: text.into() },
            attachments: vec![],
        })
    };
    let admit = async |text: &str, settled: bool| {
        let run = RunId::random()?;
        let operation = OperationId::random()?;
        source
            .prepare_delivery(Delivery {
                operation: operation.clone(),
                binding: binding.clone(),
                kind: DeliveryKind::Input { run: run.clone() },
                state: DeliveryState::Prepared,
            })
            .await?;
        source
            .transition_delivery(
                operation.clone(),
                DeliveryState::Prepared,
                DeliveryState::Uncertain,
            )
            .await?;
        let mark = source
            .accept_input(operation.clone(), record(text, Some(run))?)
            .await?;
        if settled {
            source
                .settle_context_turn(
                    binding.clone(),
                    operation,
                    context::TurnCoverage::Complete,
                    true,
                    Some((
                        Turn {
                            started_ms: 1000,
                            groups: vec![],
                            model_ms: None,
                            tool_ms: None,
                            other_ms: None,
                            partial_activity: true,
                        },
                        vec![],
                    )),
                )
                .await?;
        }
        Ok::<_, Error>(mark)
    };
    let first = admit("first", true).await?;
    let second = admit("second", true).await?;
    admit("in flight", false).await?;
    let totals = store
        .usage_statistics(Query {
            scope: Scope::Range {
                since_ms: 0,
                until_ms: 2000,
            },
            cursor: None,
        })
        .await?;
    assert_eq!(totals.entries.len(), 2);
    assert!(totals
        .entries
        .iter()
        .all(|entry| entry.session.id == source_id.as_str()));

    let route = r#"{"backend":"antigravity","model":null}"#;
    for (point, expected, editor) in [
        (
            BranchPoint::BeforeUser {
                sequence: second.sequence(),
            },
            &["first"][..],
            Some("second"),
        ),
        (
            BranchPoint::BeforeLatestUser,
            &["first", "second"][..],
            Some("in flight"),
        ),
        (BranchPoint::SettledHead, &["first", "second"][..], None),
        (
            BranchPoint::BeforeUser {
                sequence: first.sequence(),
            },
            &[][..],
            Some("first"),
        ),
    ] {
        let id = ConversationId::random()?;
        let prefill = source
            .branch_history(id.clone(), point, route.into())
            .await?;
        assert_ne!(id, source_id);
        assert_eq!(prefill.as_deref(), editor);
        let totals = store
            .usage_statistics(Query {
                scope: Scope::Conversation(id.as_str().into()),
                cursor: None,
            })
            .await?;
        assert!(
            totals.entries.is_empty(),
            "a branch must not inherit usage observations"
        );
        let target = store.acquire(id).await?;
        let info = target.info().await?;
        assert_eq!(info.workspace, workspace);
        assert_eq!(info.active_binding, None);
        assert!(target
            .bindings()
            .await?
            .iter()
            .all(|binding| binding.native.is_none()));
        assert!(target.unsettled(None).await?.is_empty());
        let page = target
            .records(target.watermark().await?, Watermark::default())
            .await?;
        let entries: Vec<_> = page
            .records
            .into_iter()
            .filter_map(|(_, record)| {
                assert!(record.native_item.is_none());
                match record.content {
                    RecordContent::User { text } => Some(text),
                    _ => None,
                }
            })
            .collect();
        assert_eq!(entries, expected);
    }
    assert_eq!(source.info().await?.active_binding, Some(binding));
    assert_eq!(source.unsettled(None).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn active_task_limit_is_shared_across_conversations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let store = Store::open(Some(root.join("state"))).await?;
    let create_parent = async || -> Result<(Conversation, BindingId)> {
        let parent = store
            .create(ConversationId::random()?, root.clone(), "Parent".into())
            .await?;
        let binding = BindingId::random()?;
        parent
            .add_binding(Binding {
                id: binding.clone(),
                agent_instance: "pi".into(),
                compatibility: "test".into(),
                native: None,
            })
            .await?;
        parent
            .activate(None, binding.clone(), RecordId::random()?)
            .await?;
        Ok((parent, binding))
    };
    let admission = |binding: &BindingId| -> Result<TaskAdmission> {
        Ok(TaskAdmission {
            callback: CallbackPolicy::Endpoint,
            id: TaskId::random()?,
            parent_binding: binding.clone(),
            parent_epoch: 1,
            parent_run: None,
            target_agent: "pi".into(),
            prompt_summary: "Brief".into(),
            workspace: root.clone(),
        })
    };
    let (first, a) = create_parent().await?;
    let (second, b) = create_parent().await?;
    let wait = |binding: &BindingId| -> Result<TaskAdmission> {
        Ok(TaskAdmission {
            target_agent: WATCH_TARGET.into(),
            ..admission(binding)?
        })
    };
    for _ in 0..WATCH_LIMIT {
        first.queue_watch(wait(&a)?).await?;
    }
    assert!(matches!(
        first.queue_watch(wait(&a)?).await,
        Err(Error::Limit(_))
    ));
    second.queue_watch(wait(&b)?).await?;
    assert_eq!(second.recover_tasks().await?, 1);
    assert!(!second.has_unsettled_tasks().await?);
    let expired = second.session_watches().await?.pop().unwrap();
    assert!(expired.child_conversation.is_none());
    assert_eq!(expired.child_state, TaskChildState::Uncertain);
    assert_eq!(expired.delivery_state, TaskDeliveryState::Unreconciled);
    assert!(second
        .ready_returns(
            Some(ReturnDestination {
                binding: b.clone(),
                epoch: 1,
                watches: true
            }),
            true,
            0,
            None,
            1
        )
        .await?
        .rows
        .is_empty());
    for _ in 0..15 {
        first.queue_task(admission(&a)?).await?;
    }
    let command = |binding: &BindingId| -> Result<TaskAdmission> {
        Ok(TaskAdmission {
            target_agent: "command".into(),
            ..admission(binding)?
        })
    };
    for _ in 0..COMMAND_LIMIT {
        first.queue_command(command(&a)?).await?;
    }
    second.queue_task(admission(&b)?).await?;
    assert!(matches!(
        second.queue_command(command(&b)?).await,
        Err(Error::Limit(_))
    ));
    assert!(matches!(
        first.queue_task(admission(&a)?).await,
        Err(Error::Limit(_))
    ));
    Ok(())
}

#[tokio::test]
async fn delegated_history_survives_reopen_and_stays_out_of_resume_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let root = dir.path().canonicalize()?;
    #[cfg(not(unix))]
    let root = dir.path().to_owned();
    let state = root.join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = |n: usize| ConversationId::parse(&format!("{:032x}", u128::MAX - n as u128)).unwrap();
    let parent_id = id(0);
    let parent = store
        .create(parent_id.clone(), root.clone(), "Parent".into())
        .await?;
    for n in 1..PAGE_SIZE {
        store.create(id(n), root.clone(), "Regular".into()).await?;
    }
    let binding = BindingId::random()?;
    parent
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    parent
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let task = TaskId::random()?;
    let admission = || TaskAdmission {
        callback: CallbackPolicy::Endpoint,
        id: task.clone(),
        parent_binding: binding.clone(),
        parent_epoch: 1,
        parent_run: None,
        target_agent: "pi".into(),
        prompt_summary: "Brief".into(),
        workspace: root.clone(),
    };
    let child = parent.queue_task(admission()).await?;
    let child_id = child.id().clone();
    assert_ne!(child_id, parent_id);
    assert!(parent.queue_task(admission()).await.is_err());
    assert_eq!(
        parent.task(task.clone()).await?.unwrap().child_conversation,
        Some(child_id.clone())
    );
    assert_eq!(
        store
            .request(|db| Ok(db
                .sql
                .query_row("SELECT count(*) FROM conversations", [], |r| r
                    .get::<_, i64>(0))?))
            .await?,
        PAGE_SIZE as i64 + 1
    );
    parent
        .transition_task_child(
            task.clone(),
            TaskChildState::Queued,
            TaskChildState::Running,
            None,
            None,
        )
        .await?;
    for n in 0..=PAGE_SIZE {
        child
            .append(RecordContent::Assistant {
                completed_unix_ms: None,
                text: n.to_string(),
            })
            .await?;
    }
    let page = parent.task_history(task.clone()).await?.unwrap();
    assert!(page.next_after.is_some());
    assert!(
        matches!(&page.entries[0].1, LocalRecord::Captured(Record { content: RecordContent::Assistant { text, .. }, .. }) if text == "1")
    );
    let inspection = Inspection::new(Some(state.clone()));
    let reader = inspection.history(child_id.clone()).await?;
    child
        .append(RecordContent::Assistant {
            completed_unix_ms: None,
            text: "after snapshot".into(),
        })
        .await?;
    let first = reader.page(Watermark::default()).await?;
    let rest = reader.page(first.next_after.unwrap()).await?;
    assert!(!state.join("locks").join(child_id.as_str()).exists());
    assert_eq!(rest.records.len(), 1);
    assert!(
        matches!(&rest.records[0].1.content, RecordContent::Assistant { text, .. } if text == &PAGE_SIZE.to_string())
    );
    let listed = store.list(None).await?;
    let recent = store.recent().await?;
    let picker = store.recent_for_picker(&root, None).await?;
    assert_eq!(
        listed.into_iter().map(|row| row.id).collect::<Vec<_>>(),
        (0..PAGE_SIZE).rev().map(id).collect::<Vec<_>>()
    );
    assert_eq!(recent.len(), PAGE_SIZE);
    assert!(recent.iter().all(|row| row.id != child_id));
    assert_eq!(picker.len(), PAGE_SIZE);
    assert!(picker.iter().all(|row| row.id != child_id));
    assert!(matches!(
        store.acquire(child_id.clone()).await,
        Err(Error::Conflict(_))
    ));
    drop(child);
    drop(parent);
    drop(store);

    // Legacy v11 had delegated history but no shared-route column.
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    remove_post_v23_tables(&sql)?;
    sql.execute_batch(
        "DROP TABLE temporary_sessions; DROP VIEW unresolved_deliveries; DROP TABLE retired_bindings;
         ALTER TABLE records DROP COLUMN tool_facts;
         ALTER TABLE records DROP COLUMN context_text;
         ALTER TABLE records DROP COLUMN context_excluded;
         ALTER TABLE bindings DROP COLUMN context_seal;
         ALTER TABLE records DROP COLUMN tool_preview;
         ALTER TABLE conversations DROP COLUMN manual_title;
         ALTER TABLE conversations DROP COLUMN shared_route;
         DROP TABLE conversation_checkpoints;
         DROP TABLE conversation_turn_ends;
         PRAGMA user_version = 11;",
    )?;
    let tasks = inspection.tasks(parent_id.clone(), None).await?;
    assert_eq!(tasks[0].child_conversation.as_ref(), Some(&child_id));
    assert_eq!(inspection.recent().await?.len(), PAGE_SIZE);
    assert!(inspection
        .list(None)
        .await?
        .iter()
        .all(|row| row.id != child_id));
    assert!(inspection
        .picker_page(None)
        .await?
        .iter()
        .all(|row| row.id != child_id));
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        11
    );
    drop(sql);
    let reopened = Store::open(Some(state)).await?;
    let parent = reopened.acquire(parent_id.clone()).await?;
    assert_eq!(parent.shared_route().await?, None);
    parent.recover_tasks().await?;
    assert_eq!(
        parent.task(task.clone()).await?.unwrap().child_state,
        TaskChildState::Uncertain
    );
    let page = parent.task_history(task).await?.unwrap();
    assert!(
        matches!(&page.entries.last().unwrap().1, LocalRecord::Captured(Record { content: RecordContent::Assistant { text, .. }, .. }) if text == "after snapshot")
    );
    drop(parent);
    reopened.delete(parent_id).await?;
    assert_eq!(reopened.delegated_watermark(child_id).await?, None);
    Ok(())
}

#[tokio::test]
async fn temporary_workspace_survives_restart_and_rejects_replacement_until_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let root = dir.path().canonicalize()?;
    #[cfg(not(unix))]
    let root = dir.path().to_owned();
    let state = root.join("state");
    let store = Store::open(Some(state.clone())).await?;
    let route = e_runtime::shared_session::Route {
        backend: BackendId::Pi,
        model: None,
    };
    let (id, path) = store.create_temporary(None, route.clone()).await?;
    let (second, other) = store
        .create_temporary(Some(root.join("custom")), route)
        .await?;
    assert!(
        other.starts_with(root.join("custom"))
            && path.starts_with(state.join("cache/temporary-sessions"))
    );
    assert!(fs::read_dir(&path)?.next().is_none());
    let lease = store.acquire(id.clone()).await?;
    lease.save_draft("draft".into()).await?;
    fs::write(path.join("work"), "keep")?;
    let private = state.join("private-drafts/client-test");
    fs::create_dir_all(&private)?;
    let checkpoint = private.join(format!("{}.json", id.as_str()));
    fs::write(&checkpoint, "private draft")?;
    assert!(matches!(
        store.delete_temporary(id.clone()).await,
        Err(Error::Locked)
    ));
    drop(lease);
    drop(store);
    let store = Store::open(Some(state)).await?;
    assert!(store
        .recent()
        .await?
        .iter()
        .any(|row| row.id == id && row.temporary));
    assert!(matches!(
        store.delete_project(path.clone()).await,
        Err(Error::Maintenance(ConflictReason::WorkspaceOwnership, _))
    ));
    assert!(store
        .create(ConversationId::random()?, path.clone(), "Other".into())
        .await
        .is_err());
    let moved = root.join("saved");
    fs::rename(&path, &moved)?;
    fs::create_dir(&path)?;
    fs::write(path.join("foreign"), "safe")?;
    assert!(matches!(
        store.delete_temporary(id.clone()).await,
        Err(Error::UnsafePath(_))
    ));
    assert!(path.join("foreign").is_file());
    assert_eq!(
        store.acquire(id.clone()).await?.draft().await?.as_deref(),
        Some("draft")
    );
    fs::remove_dir_all(&path)?;
    let target = path.parent().unwrap().join("foreign");
    fs::create_dir(&target)?;
    fs::write(target.join("data"), "safe")?;
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .current_dir(path.parent().unwrap())
        .args(["/d", "/c", "mklink", "/J", id.as_str(), "foreign"])
        .output()?
        .status
        .success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &path)?;
    assert!(matches!(
        store.delete_temporary(id.clone()).await,
        Err(Error::UnsafePath(_))
    ));
    assert!(target.join("data").is_file() && checkpoint.is_file());
    #[cfg(windows)]
    fs::remove_dir(&path)?;
    #[cfg(unix)]
    fs::remove_file(&path)?;
    fs::rename(moved, &path)?;
    store.delete_temporary(id.clone()).await?;
    assert!(!checkpoint.exists());
    assert!(!path.exists() && path.parent().unwrap().is_dir());
    assert!(store.acquire(id).await.is_err());
    assert!(other.is_dir() && store.acquire(second).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn shared_route_v11_survives_upgrade() -> Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let root = dir.path().canonicalize()?;
    #[cfg(not(unix))]
    let root = dir.path().to_owned();
    let state = root.join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::random()?;
    let lease = store.create(id.clone(), root, "Shared".into()).await?;
    let route = r#"{"backend":"codex","model":null}"#;
    lease.save_shared_route(route.into()).await?;
    let binding = BindingId::random()?;
    lease
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "codex".into(),
            compatibility: "test".into(),
            native: Some(NativeSession {
                source_id: "saved".into(),
                resume_ref: "saved".into(),
            }),
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let mark = lease
        .append(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            content: RecordContent::User {
                text: "legacy".into(),
            },
            attachments: vec![],
        })
        .await?;
    lease.cover_current(binding.clone()).await?;
    drop(lease);
    drop(store);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    let current = remove_post_v23_tables(&sql)?;
    sql.execute_batch(
        "DROP TABLE temporary_sessions; DROP VIEW unresolved_deliveries; DROP TABLE retired_bindings;
        ALTER TABLE records DROP COLUMN tool_facts;
        ALTER TABLE records DROP COLUMN context_text;
        ALTER TABLE records DROP COLUMN context_excluded;
        ALTER TABLE bindings DROP COLUMN context_seal;
        ALTER TABLE records DROP COLUMN tool_preview;
        ALTER TABLE conversations DROP COLUMN manual_title;
        DROP INDEX delegated_conversation_by_task;
        ALTER TABLE conversations DROP COLUMN delegated_task;
        DROP TABLE conversation_checkpoints;
        DROP TABLE conversation_turn_ends;
        PRAGMA user_version = 11;",
    )?;
    let inspection = Inspection::new(Some(state.clone()));
    assert!(inspection.tasks(id.clone(), None).await?.is_empty());
    assert_eq!(inspection.recent().await?[0].id, id);
    assert_eq!(inspection.list(None).await?[0].id, id);
    let page = inspection
        .history(id.clone())
        .await?
        .page(Watermark::default())
        .await?;
    assert!(page.records.iter().any(
        |(_, record)| matches!(&record.content, RecordContent::User { text } if text == "legacy")
    ));
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        11
    );
    let reopened = Store::open(Some(state)).await?;
    let lease = reopened.acquire(id).await?;
    assert_eq!(lease.shared_route().await?.as_deref(), Some(route));
    assert_eq!(lease.covered(binding).await?, mark);
    assert!(lease
        .native_candidate("codex".into(), "test".into(), mark)
        .await?
        .is_none());
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        current
    );
    Ok(())
}

#[tokio::test]
async fn catalog_startup_recovers_interrupted_write_without_migrating_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("source");
    let db = Database::open(Some(source.clone()))?;
    db.sql.execute_batch(
        "PRAGMA journal_mode = DELETE;
         PRAGMA user_version = 21;
         INSERT INTO last_used_model VALUES (1, 'pi', 'provider', 'committed');
         BEGIN IMMEDIATE;
         UPDATE last_used_model SET model = 'interrupted';",
    )?;
    db.sql.cache_flush()?;
    // Freeze the on-disk state before closing the writer rolls back its transaction.
    let state = resolve_state_root(Some(tmp.path().join("state")))?;
    for name in ["history.sqlite3", "history.sqlite3-journal"] {
        fs::copy(source.join(name), state.join(name))?;
    }
    drop(db);

    let inspection = Inspection::new(Some(state.clone()));
    assert!(matches!(
        inspection.recent().await,
        Err(Error::Sqlite(e)) if e.sqlite_extended_error_code() == Some(rusqlite::ffi::SQLITE_READONLY_ROLLBACK)
    ));
    let (model, _) = CatalogRefresh::new(Some(state.clone())).load().await?;
    assert_eq!(model.unwrap().model, "committed");
    assert_eq!(
        inspection.last_used_model().await?.unwrap().model,
        "committed"
    );
    let (db, version) = Database::open_read_only(Some(state))?;
    assert_eq!(version, 21);
    assert_eq!(
        db.sql
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?,
        "delete"
    );
    Ok(())
}

#[tokio::test]
async fn empty_catalog_replaces_only_its_own_backend_after_reopen() -> Result<()> {
    use e_runtime::agent::{ModelDescriptor, ModelReasoning, ReasoningEffort};

    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let root = dir.path().canonicalize()?;
    #[cfg(not(unix))]
    let root = dir.path().to_owned();
    let state = root.join("state");
    let directory = vec![ModelProvider {
        id: "provider".into(),
        name: "Provider".into(),
        models: vec![ModelDescriptor {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            context_window: Some(128_000),
            reasoning: Some(ModelReasoning {
                efforts: vec![ReasoningEffort {
                    id: "low".into(),
                    name: "Low".into(),
                    description: None,
                }],
                default_effort: Some("low".into()),
            }),
        }],
    }];
    let store = Store::open(Some(state.clone())).await?;
    for backend in [BackendId::Pi, BackendId::Codex] {
        store
            .save_detached_model_catalog(backend, &directory)
            .await?;
    }
    store
        .save_detached_model_catalog(BackendId::Pi, &[])
        .await?;
    drop(store);

    let reopened = Store::open(Some(state)).await?;
    let saved: HashMap<_, _> = reopened
        .detached_model_catalogs()
        .await?
        .into_iter()
        .collect();
    assert_eq!(saved.len(), 2);
    assert!(
        saved[&BackendId::Pi].is_empty(),
        "the old Pi route was removed"
    );
    assert_eq!(saved[&BackendId::Codex], directory);
    Ok(())
}

#[tokio::test]
async fn detached_catalog_upgrade_keeps_legacy_data_and_reserved_keys() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    drop(Store::open(Some(state.clone())).await?);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    let current = remove_post_v23_tables(&sql)?;
    let legacy: &[u8] = br#"[{"id":"native","name":"Native","models":[]}]"#;
    sql.execute_batch(
        "DROP TABLE detached_model_catalogs;
         CREATE TABLE detached_model_catalogs (
             backend TEXT PRIMARY KEY CHECK (backend IN ('pi', 'dsh', 'codex', 'antigravity')),
             catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
         ) STRICT;
         PRAGMA user_version=18;",
    )?;
    sql.execute(
        "INSERT INTO detached_model_catalogs VALUES ('pi', ?)",
        [legacy],
    )?;
    assert_eq!(
        Inspection::new(Some(state.clone()))
            .detached_model_catalogs()
            .await?[0]
            .0,
        BackendId::Pi
    );
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
        18
    );
    let store = Store::open(Some(state.clone())).await?;
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
        current
    );
    let preserved: Vec<u8> = sql.query_row(
        "SELECT catalog FROM detached_model_catalogs WHERE backend='pi'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(preserved, legacy);
    for backend in [BackendId::Claude, BackendId::Cursor] {
        store.save_detached_model_catalog(backend, &[]).await?;
    }
    for invalid in [
        "INSERT INTO detached_model_catalogs VALUES ('unknown', x'5b5d')",
        "INSERT INTO detached_model_catalogs VALUES ('cursor', x'5b5d')",
        "INSERT INTO detached_model_catalogs VALUES ('dsh', zeroblob(2097153))",
        "INSERT INTO detached_model_catalogs VALUES ('dsh', 'not a blob')",
    ] {
        assert!(sql.execute(invalid, []).is_err());
    }
    drop(store);
    // The provider-only v18 also has to keep its existing catalogs.
    remove_post_v23_tables(&sql)?;
    sql.execute_batch(
        "ALTER TABLE records DROP COLUMN context_text;
         ALTER TABLE records DROP COLUMN context_excluded;
         ALTER TABLE bindings DROP COLUMN context_seal;
         PRAGMA user_version=18;",
    )?;
    let _upgraded = Store::open(Some(state.clone())).await?;
    sql.prepare("SELECT context_text, context_excluded FROM records")?;
    sql.prepare("SELECT context_seal FROM bindings")?;
    let inspected = Inspection::new(Some(state))
        .detached_model_catalogs()
        .await?;
    let mut names: Vec<_> = inspected
        .iter()
        .map(|(backend, _)| backend.name())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["claude", "cursor", "pi"]);
    Ok(())
}

#[tokio::test]
async fn both_v19_layouts_upgrade_without_losing_checkpoint_or_cursor_catalog() -> Result<()> {
    for checkpoint_build in [false, true] {
        let tmp = tempfile::tempdir()?;
        let state = tmp.path().join("state");
        let id = ConversationId::random()?;
        let store = Store::open(Some(state.clone())).await?;
        store
            .create(id.clone(), tmp.path().to_owned(), "Saved".into())
            .await?;
        drop(store);
        let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
        remove_post_v23_tables(&sql)?;
        if checkpoint_build {
            sql.execute_batch(
                "DROP TABLE detached_model_catalogs;
                 CREATE TABLE detached_model_catalogs (
                     backend TEXT PRIMARY KEY CHECK (backend IN ('pi', 'dsh', 'codex', 'antigravity')),
                     catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
                 ) STRICT;",
            )?;
            sql.execute(
                "INSERT INTO conversation_turn_ends VALUES (?, 1)",
                [id.as_str()],
            )?;
            sql.execute(
                "INSERT INTO conversation_checkpoints VALUES (?, 1, 2, 'keep')",
                [id.as_str()],
            )?;
        } else {
            sql.execute_batch(
                "DROP TABLE conversation_checkpoints;
                 DROP TABLE conversation_turn_ends;
                 INSERT INTO detached_model_catalogs VALUES ('cursor', x'5b5d');",
            )?;
        }
        sql.pragma_update(None, "user_version", 19)?;
        let upgraded = Store::open(Some(state)).await?;
        let summary: Option<String> = sql.query_row(
            "SELECT (SELECT summary FROM conversation_checkpoints WHERE conversation = ?)",
            [id.as_str()],
            |row| row.get(0),
        )?;
        assert_eq!(summary.as_deref(), checkpoint_build.then_some("keep"));
        if checkpoint_build {
            upgraded
                .save_detached_model_catalog(BackendId::Cursor, &[])
                .await?;
        }
        assert_eq!(
            upgraded.detached_model_catalogs().await?,
            vec![(BackendId::Cursor, vec![])]
        );
    }
    Ok(())
}

#[tokio::test]
async fn resume_picker_scopes_workspace_before_recent_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let root = dir.path().canonicalize()?;
    #[cfg(not(unix))]
    let root = dir.path().to_owned();
    let store = Store::open(Some(root.join("state"))).await?;
    let project = GitProject {
        main: dir.path().join("project"),
        common_dir: dir.path().join("project").join(".git"),
    };
    let linked = dir.path().join("linked-worktree");
    let plain = dir.path().join("plain");
    let id = |n: usize| ConversationId::parse(&format!("{n:032x}")).unwrap();

    for (n, workspace) in [(1, &project.main), (2, &linked)] {
        let checkout = GitCheckout {
            project: project.clone(),
            root: workspace.clone(),
        };
        store
            .create_in_project(id(n), workspace.clone(), "Saved".into(), Some(checkout))
            .await?;
    }
    store.create(id(3), linked.clone(), "Legacy".into()).await?;
    store.create(id(4), plain.clone(), "Plain".into()).await?;
    let foreign = GitCheckout {
        root: project.main.join("nested-repo"),
        project: GitProject {
            main: project.main.join("nested-repo"),
            common_dir: project.main.join("nested-repo").join(".git"),
        },
    };
    store
        .create_in_project(id(5), foreign.root.clone(), "Nested".into(), Some(foreign))
        .await?;
    for n in 6..6 + PAGE_SIZE {
        store
            .create(id(n), dir.path().join("plain-other"), "Unrelated".into())
            .await?;
    }

    let rows = store.recent_for_picker(&linked, Some(&project)).await?;
    let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
    assert_eq!(ids, vec![id(3), id(2), id(1)]);
    let rows = store.recent_for_picker(&plain, None).await?;
    let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
    assert_eq!(ids, vec![id(4)]);

    let first = store.picker_page(None).await?;
    assert_eq!(first.len(), PAGE_SIZE);
    let last = first.last().unwrap();
    let next = store
        .picker_page(Some((
            last.activity_unix_ms.unwrap_or_default(),
            last.id.clone(),
        )))
        .await?;
    let ids: Vec<_> = first.into_iter().chain(next).map(|row| row.id).collect();
    assert_eq!(ids, (1..6 + PAGE_SIZE).rev().map(id).collect::<Vec<_>>());
    Ok(())
}

#[tokio::test]
async fn v33_catalog_upgrade_preserves_entries_and_accepts_omp() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    drop(Store::open(Some(state.clone())).await?);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    sql.execute_batch("DROP TABLE detached_model_catalogs;
    CREATE TABLE detached_model_catalogs (
        backend TEXT PRIMARY KEY CHECK (backend IN ('pi','dsh','codex','antigravity','claude','cursor')),
        catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
    ) STRICT;
    INSERT INTO detached_model_catalogs VALUES ('pi',x'5b5d');
    PRAGMA user_version=33;")?;
    let store = Store::open(Some(state)).await?;
    store
        .save_detached_model_catalog(BackendId::Omp, &[])
        .await?;
    let mut ids: Vec<_> = store
        .detached_model_catalogs()
        .await?
        .into_iter()
        .map(|(id, _)| id.name())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["omp", "pi"]);
    Ok(())
}
