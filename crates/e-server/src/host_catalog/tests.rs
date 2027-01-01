use super::*;
use crate::storage::{GitCheckout, GitProject, Store};
use e_runtime::{
    agent::ModelSelection,
    shared_session::{AttachTarget, Route},
    BackendId,
};
use std::{collections::HashSet, fs};

#[cfg(all(
    any(windows, target_os = "macos", target_os = "linux"),
    feature = "lan"
))]
pub(crate) async fn while_catalog_busy(
    catalog: &HostCatalog,
    workspace: &WorkspaceId,
    check: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    use std::time::Duration;
    let mut workers = tokio::task::JoinSet::new();
    let mut release = Vec::new();
    for _ in 0..catalog.workers.available_permits() {
        let catalog = catalog.clone();
        let id = workspace.clone();
        let (ready, entered) = tokio::sync::oneshot::channel();
        let (done, wait) = std::sync::mpsc::channel();
        release.push(done);
        workers.spawn(async move {
            catalog
                .registry(move |registry| {
                    registry.resolve(&id)?;
                    let _ = ready.send(());
                    wait.recv_timeout(Duration::from_secs(10))?;
                    Ok(())
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(3), entered).await??;
    }
    assert!(!release.is_empty() && catalog.workers.available_permits() == 0);
    let result = check.await;
    for done in release {
        done.send(())?;
    }
    while let Some(joined) = workers.join_next().await {
        joined??;
    }
    result
}

struct Host {
    _temp: tempfile::TempDir,
    base: PathBuf,
}

impl Host {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        #[cfg(unix)]
        let base = temp.path().canonicalize()?;
        #[cfg(windows)]
        let base = temp.path().to_owned();
        Ok(Self { _temp: temp, base })
    }

    async fn catalog(&self) -> Result<HostCatalog> {
        HostCatalog::open(Some(self.base.join("state")), self.base.join("config.toml")).await
    }

    fn dir(&self, name: &str) -> Result<PathBuf> {
        let path = self.base.join(name);
        fs::create_dir_all(&path)?;
        Ok(path)
    }
}

#[tokio::test]
async fn empty_root_and_exclusion_survive_reopen_without_rebinding_history() -> Result<()> {
    let host = Host::new()?;
    let project = host.dir("empty")?;
    let catalog = host.catalog().await?;
    let id = catalog.register(project.clone()).await?;
    assert!(catalog
        .list_conversations(&id, None)
        .await?
        .conversations
        .is_empty());
    assert_eq!(host.catalog().await?.list_workspaces().await?[0].id, id);
    assert!(catalog
        .resolve(&WorkspaceId(project.display().to_string()), None)
        .await
        .is_err());
    assert!(catalog
        .resolve(&WorkspaceId("0".repeat(32)), None)
        .await
        .is_err());
    let store = Store::open(Some(host.base.join("state"))).await?;
    let saved = ConversationId::random()?;
    store
        .create(saved.clone(), project.clone(), "Private title".into())
        .await?;
    fs::write(
        host.base.join("state/desktop-v1.json"),
        serde_json::to_vec(&serde_json::json!({
            "hidden_projects": [&project], "settled": {(saved.as_str()): "Hidden"}
        }))?,
    )?;
    catalog.set_shared(&id, false).await?;
    let catalog = host.catalog().await?;
    assert_eq!(catalog.register(project.clone()).await?, id);
    assert!(catalog.list_workspaces().await?.is_empty());
    #[cfg(feature = "lan")]
    {
        let managed = catalog.managed_workspaces().await?;
        assert_eq!(managed.len(), 1);
        assert_eq!(managed[0].0.id, id);
        assert!(!managed[0].1);
    }
    assert!(catalog.list_conversations(&id, None).await.is_err());
    assert!(catalog.resolve(&id, Some(saved.as_str())).await.is_err());
    catalog.set_shared(&id, true).await?;
    assert_eq!(
        catalog.list_conversations(&id, None).await?.conversations[0].title,
        "Private title"
    );
    assert_eq!(catalog.resolve(&id, Some(saved.as_str())).await?, project);
    fs::rename(&project, host.base.join("moved"))?;
    assert!(catalog.resolve(&id, None).await.is_err());
    fs::create_dir(&project)?;
    let catalog = host.catalog().await?;
    assert!(catalog.list_workspaces().await?.is_empty());
    assert!(catalog.register(project).await.is_err());
    assert!(catalog.resolve(&id, Some(saved.as_str())).await.is_err());
    Ok(())
}

#[tokio::test]
async fn workspace_bot_is_private_even_on_a_shared_project() -> Result<()> {
    use e_runtime::bot::Request;

    let host = Host::new()?;
    let store = Store::open(Some(host.base.join("state"))).await?;
    let created = store
        .bot_request(Request::Create {
            cwd: host.dir("shared")?,
        })
        .await?;
    let project = created.profiles[0].root.clone();
    let bot = created.selected.unwrap();
    let catalog = host.catalog().await?;
    assert!(catalog.list_workspaces().await?.is_empty());
    let id = catalog.register(project.clone()).await?;
    let ordinary = ConversationId::random()?;
    store
        .create(ordinary.clone(), project.clone(), "Shared".into())
        .await?;
    for hidden in [false, true] {
        store
            .bot_request(Request::Visibility {
                id: bot.clone(),
                hidden,
            })
            .await?;
        let page = catalog.list_conversations(&id, None).await?;
        assert_eq!(page.conversations.len(), 1);
        assert_eq!(page.conversations[0].id, ordinary.as_str());
        assert_eq!(
            catalog.resolve(&id, Some(ordinary.as_str())).await?,
            project
        );
        assert!(catalog.resolve(&id, Some(&bot)).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn picker_scope_precedes_paging_and_follows_worktree_switches() -> Result<()> {
    let host = Host::new()?;
    let store = Store::open(Some(host.base.join("state"))).await?;
    let project = host.dir("main")?;
    let other = host.dir("linked")?;
    let mut expected = HashSet::new();
    for i in 0..PAGE_SIZE {
        let id = ConversationId::random()?;
        expected.insert(id.as_str().to_owned());
        store
            .create(id, project.clone(), format!("Saved {i}"))
            .await?;
    }
    let moving = ConversationId::random()?;
    expected.insert(moving.as_str().to_owned());
    let session = store
        .create_in_project(
            moving.clone(),
            project.clone(),
            "Moving".into(),
            Some(GitCheckout {
                project: GitProject {
                    main: project.clone(),
                    common_dir: project.join(".git"),
                },
                root: project.clone(),
            }),
        )
        .await?;
    let foreign = ConversationId::random()?;
    store
        .create(foreign.clone(), other.clone(), "Other".into())
        .await?;
    let scratch = store.create_scratch_workspace().await?;
    store
        .create(ConversationId::random()?, scratch.clone(), "Scratch".into())
        .await?;
    let (_, temporary) = store
        .create_temporary(
            Some(host.base.join("custom")),
            Route {
                backend: BackendId::Pi,
                model: None,
            },
        )
        .await?;
    let catalog = host.catalog().await?;
    let roots = catalog.list_workspaces().await?;
    assert_eq!(roots.len(), 2);
    let id = &roots.iter().find(|w| w.name == "main").unwrap().id;
    let linked = &roots.iter().find(|w| w.name == "linked").unwrap().id;
    assert!(catalog.register(scratch).await.is_err());
    fs::create_dir(temporary.join("child"))?;
    assert!(catalog.register(temporary.join("child")).await.is_err());
    assert!(catalog.register(temporary).await.is_err());
    let page = catalog.list_conversations(id, None).await?;
    assert_eq!(page.conversations.len(), PAGE_SIZE);
    let tail = catalog.list_conversations(id, page.next).await?;
    assert!(tail.next.is_none());
    assert_eq!(
        page.conversations
            .into_iter()
            .chain(tail.conversations)
            .map(|c| c.id)
            .collect::<HashSet<_>>(),
        expected
    );
    assert!(catalog.resolve(id, Some(foreign.as_str())).await.is_err());
    assert_eq!(catalog.resolve(id, Some(moving.as_str())).await?, project);
    session.switch_workspace(&project, &other).await?;
    assert!(catalog.resolve(id, Some(moving.as_str())).await.is_err());
    assert_eq!(catalog.resolve(linked, Some(moving.as_str())).await?, other);
    Ok(())
}

#[tokio::test]
async fn completion_cannot_walk_into_private_or_crossing_directories() -> Result<()> {
    let host = Host::new()?;
    let catalog = host.catalog().await?;
    let id = catalog.register(host.dir("project")?).await?;
    host.dir("project/src")?;
    fs::write(host.base.join("project/src/File.rs"), b"private body")?;
    let nested = catalog.register(host.dir("project/nested")?).await?;
    catalog.set_shared(&nested, false).await?;
    host.dir("private")?;
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .current_dir(host.base.join("project"))
        .args(["/d", "/c", "mklink", "/J", "link", "..\\private"])
        .output()?
        .status
        .success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(host.base.join("private"), host.base.join("project/link"))?;
    assert!(catalog
        .register(host.base.join("project/link"))
        .await
        .is_err());
    assert_eq!(catalog.complete(&id, "").await?, ["src/"]);
    assert_eq!(catalog.complete(&id, "src/ile").await?, ["src/File.rs"]);
    for query in [
        "../",
        "src/../../",
        "nested/",
        "C:\\",
        "//server/share/",
        "link/",
    ] {
        assert!(catalog.complete(&id, query).await.is_err(), "{query}");
    }
    Ok(())
}

#[tokio::test]
async fn launch_rechecks_enabled_routes_and_uses_only_host_defaults() -> Result<()> {
    let host = Host::new()?;
    let config = host.base.join("config.toml");
    fs::write(&config, "startup_model = {agent='pi', provider='p', model='m'}\n[[runtime_models]]\nbackend='pi'\nmodel_marks=[{letter='a', provider='p', model='m'}]\nmodel_default_efforts=[{provider='p',model='m',effort='high'}]")?;
    let store = Store::open(Some(host.base.join("state"))).await?;
    store.save_detached_model_catalog(BackendId::Pi, &serde_json::from_str::<Vec<_>>(r#"[{"id":"p","name":"provider","models":[{"id":"m","name":"test","reasoning":{"efforts":[{"id":"high","name":"High"}]}}]}]"#)?).await?;
    let catalog = host.catalog().await?;
    let project = host.dir("project")?;
    let id = catalog.register(project.clone()).await?;
    store
        .save_detached_model_catalog(
            BackendId::Omp,
            &serde_json::from_str::<Vec<_>>(
                r#"[{"id":"p","name":"provider","models":[{"id":"m","name":"test"}]}]"#,
            )?,
        )
        .await?;
    let models = catalog.models(&id).await?;
    assert!(!models
        .choices
        .iter()
        .any(|choice| choice.route.backend == BackendId::Omp));
    let omp = Route {
        backend: BackendId::Omp,
        model: None,
    };
    assert!(catalog.route(&omp).await.is_err());
    assert!(catalog.new_target(&id, Some(&omp)).await.is_err());
    assert_eq!(models.choices[0].mark, Some('a'));
    let AttachTarget::NewPi {
        cwd,
        route,
        project_approval: None,
        ..
    } = catalog.new_target(&id, None).await?
    else {
        panic!("not a host Pi target")
    };
    assert_eq!(cwd, Some(project));
    assert_eq!(route.unwrap().reasoning_effort.as_deref(), Some("high"));
    let forged = Route {
        backend: BackendId::Pi,
        model: Some(ModelSelection {
            provider: "p".into(),
            model: "unlisted".into(),
            reasoning_effort: None,
        }),
    };
    assert!(catalog.new_target(&id, Some(&forged)).await.is_err());
    fs::write(config, "agents={disabled=['pi']}")?;
    assert!(catalog
        .new_target(&id, Some(&models.startup.unwrap()))
        .await
        .is_err());
    Ok(())
}
