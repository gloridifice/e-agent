use crate::{
    storage::{tracking::Commands, ConversationId, GitCheckout, GitProject, Store, TaskId},
    worktrees,
};
use e_runtime::agent::ActivityState;
use e_runtime::tool_observation::{Shell, ToolCall, ToolResult};
use std::{collections::HashMap, path::Path};
use std::{process::Command, time::Duration};

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn worktree_ownership_follows_verified_operations_not_task_lifetime() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("repo");
    std::fs::create_dir(&root)?;
    git(&root, &["init"]);
    git(&root, &["commit", "--allow-empty", "-m", "base"]);
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let checkout = worktrees::discover(&root).await?.unwrap();
    let a = ConversationId::random()?;
    let b = ConversationId::random()?;
    for id in [a.clone(), b.clone()] {
        store
            .create_in_project(id, root.clone(), "Saved".into(), Some(checkout.clone()))
            .await?;
    }
    let mut counts = store.tracking.subscribe();
    let mut commands = Commands::default();
    let task = TaskId::random()?;
    let mut observe = |id: &str, command: &str, code: i64| {
        let start = ToolCall::command(Shell::Bash, Some(command), root.to_str())
            .invoke(id, ActivityState::Running)
            .fact();
        let result = ToolResult {
            exit_code: Some(code),
            ..Default::default()
        }
        .project(id.into(), ActivityState::Success, false);
        for fact in [start, result] {
            commands.observe(&fact, tmp.path(), &store, &a, Some(&task));
        }
    };
    git(&root, &["worktree", "add", "-b", "other", "../other"]);
    git(&root, &["worktree", "add", "--detach", "../$WT"]);
    git(&root, &["worktree", "add", "--detach", "../[a]"]);
    git(&root, &["worktree", "add", "--detach", "../a"]);
    observe("glob", "git worktree add --detach ../[a]", 0);
    observe("variable", r#"git worktree add --detach "../$WT""#, 0);
    observe("bad", "git worktree add ../other", 1);
    observe("text", "echo git worktree add ../other", 0);
    observe("skipped", "false && git worktree add ../other || true", 0);
    store.tracking.drain().await;
    assert!(
        counts.borrow().is_empty(),
        "ambiguous commands must not claim existing checkouts"
    );
    git(
        &root,
        &["worktree", "add", "-b", "feature/auth", "../child dir"],
    );
    observe(
        "add",
        r#"pwsh.exe -NoProfile -Command "git -C . worktree add -b feature/auth '../child dir'""#,
        0,
    );
    tokio::time::timeout(Duration::from_secs(10), counts.changed()).await??;
    assert_eq!(counts.borrow().get(a.as_str()), Some(&1));
    let (linked, branch) = worktrees::delegated(&root, Some(&checkout), "child dir").await?;
    assert_eq!(branch.as_deref(), Some("feature/auth"));
    store.adopt_worktree(&b, linked);
    store.adopt_worktree(&b, tmp.path().join("other"));
    tokio::time::timeout(Duration::from_secs(10), counts.changed()).await??;
    assert_eq!(counts.borrow().get(b.as_str()), Some(&1));
    git(&root, &["worktree", "move", "../child dir", "../middle"]);
    git(&root, &["worktree", "move", "../middle", "../renamed"]);
    observe("move1", "git worktree move '../child dir' ../middle", 0);
    observe("move2", "git worktree move ../middle ../renamed", 0);
    git(&root, &["worktree", "remove", "../other"]);
    store.completed_command(&a, "git worktree remove ../other", &root);
    crate::shared_session::Service::new(store.clone())
        .shutdown()
        .await;
    counts.borrow_and_update();
    let reopened = Store::open(Some(state)).await?;
    assert_eq!(
        *reopened.tracking.subscribe().borrow(),
        HashMap::from([(a.as_str().to_owned(), 1)])
    );
    let (path, creator): (String, String) = rusqlite::Connection::open(
        reopened.root.join("history.sqlite3"),
    )?
    .query_row("SELECT path,creator_task FROM session_worktrees", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    assert!(path.ends_with("/renamed"));
    assert_eq!(creator, task.as_str());
    std::fs::remove_dir_all(tmp.path().join("renamed"))?;
    git(&root, &["worktree", "prune"]);
    observe("prune", "git worktree prune", 0);
    tokio::time::timeout(Duration::from_secs(10), counts.changed()).await??;
    assert!(counts.borrow().is_empty());
    Ok(())
}

#[tokio::test]
async fn worktree_first_observation_can_lag_moves_and_name_reuse() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("repo");
    std::fs::create_dir(&root)?;
    git(&root, &["init"]);
    git(&root, &["commit", "--allow-empty", "-m", "base"]);
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let checkout = worktrees::discover(&root).await?.unwrap();
    let a = ConversationId::random()?;
    let b = ConversationId::random()?;
    for id in [a.clone(), b.clone()] {
        store
            .create_in_project(id, root.clone(), "Saved".into(), Some(checkout.clone()))
            .await?;
    }
    git(&root, &["worktree", "add", "--detach", "../one"]);
    git(&root, &["worktree", "move", "../one", "../two"]);
    git(&root, &["worktree", "move", "../two", "../three"]);
    store.completed_command(&a, "git worktree add --detach ../one", &root);
    store.completed_command(&b, "git worktree move ../one ../two", &root);
    store.completed_command(&b, "git worktree move ../two ../three", &root);
    store.tracking.drain().await;
    assert_eq!(
        *store.tracking.subscribe().borrow(),
        HashMap::from([(a.as_str().to_owned(), 1)])
    );
    // The list already contains the second checkout at the first one's original path.
    git(&root, &["worktree", "add", "--detach", "../reused"]);
    git(&root, &["worktree", "move", "../reused", "../moved"]);
    git(&root, &["worktree", "add", "--detach", "../reused"]);
    store.completed_command(&a, "git worktree add --detach ../reused", &root);
    store.completed_command(&a, "git worktree move ../reused ../moved", &root);
    store.completed_command(&b, "git worktree add --detach ../reused", &root);
    store.tracking.drain().await;
    assert_eq!(
        *store.tracking.subscribe().borrow(),
        HashMap::from([(a.as_str().to_owned(), 2), (b.as_str().to_owned(), 1)])
    );
    git(&root, &["worktree", "remove", "../moved"]);
    git(&root, &["worktree", "remove", "../reused"]);
    git(&root, &["worktree", "remove", "../three"]);
    git(&root, &["worktree", "add", "--detach", "../one"]);
    store.completed_command(&a, "git worktree remove ../three", &root);
    store.completed_command(&b, "git worktree add --detach ../one", &root);
    store.tracking.drain().await;
    assert_eq!(
        *store.tracking.subscribe().borrow(),
        HashMap::from([(b.as_str().to_owned(), 1)])
    );
    // No removal event: Git has reused the old registration before the add is observed.
    git(&root, &["worktree", "remove", "../one"]);
    git(&root, &["worktree", "add", "--detach", "../one"]);
    git(&root, &["worktree", "move", "../one", "../new-location"]);
    store.completed_command(&a, "git worktree add --detach ../one", &root);
    store.completed_command(&b, "git worktree move ../one ../new-location", &root);
    store.tracking.drain().await;
    assert_eq!(
        *store.tracking.subscribe().borrow(),
        HashMap::from([(a.as_str().to_owned(), 1)])
    );
    Ok(())
}

#[tokio::test]
async fn worktree_directory_without_git_is_usable_but_not_a_redirect() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path().join("local");
    std::fs::create_dir(&local)?;
    let saved = GitCheckout {
        project: GitProject {
            common_dir: tmp.path().join("missing"),
            main: tmp.path().to_owned(),
        },
        root: local.clone(),
    };
    assert!(worktrees::available(&local, Some(&saved)).await?);
    let root = tmp.path().join("late-init");
    std::fs::create_dir(&root)?;
    git(&root, &["init"]);
    git(&root, &["commit", "--allow-empty", "-m", "base"]);
    git(&root, &["worktree", "add", "--detach", "../detached"]);
    let (_, branch) = worktrees::delegated(&root, None, "detached").await?;
    assert_eq!(branch.as_deref(), Some("detached"));
    // Force only the porcelain listing over its read limit. rev-parse still works.
    std::fs::write(
        root.join(".git/worktrees/detached/locked"),
        vec![b'x'; 1024 * 1024],
    )?;
    let detached = tmp.path().join("detached");
    let (resolved, _) = worktrees::delegated(&root, None, detached.to_str().unwrap()).await?;
    assert_eq!(resolved, detached);
    let other = tmp.path().join("foreign");
    std::fs::create_dir(&other)?;
    git(&other, &["init"]);
    assert!(worktrees::delegated(&root, None, other.to_str().unwrap())
        .await
        .is_err());
    let (path, branch) =
        worktrees::delegated(tmp.path(), Some(&saved), local.to_str().unwrap()).await?;
    assert_eq!(path, local);
    assert_eq!(branch.as_deref(), Some("local"));
    std::fs::remove_dir(&local)?;
    assert!(!worktrees::available(&local, Some(&saved)).await?);
    assert!(
        worktrees::delegated(tmp.path(), Some(&saved), local.to_str().unwrap())
            .await
            .is_err()
    );
    Ok(())
}
