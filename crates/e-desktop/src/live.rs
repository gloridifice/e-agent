//! Desktop subscriptions. Only this runtime owns IPC streams and storage handles.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use async_channel::{Receiver, Sender, bounded};
use e_agent_store::offline::{
    Inspection, MAX_TEXT_BYTES, WorkspaceMaintenance, resolve_state_root,
};
use e_client::{
    LocalHost,
    fleet::{self, Fleet},
};
#[cfg(test)]
use e_runtime::shared_session::{AttachMode, ClientMessage};
use e_runtime::{
    AgentLifecycle, BackendId, Binding,
    agent::{
        AgentEvent, AgentStatus, CatalogEvent, InteractionEvent, ModelProvider, ModelSelection,
        SessionEvent, TimelineEvent, TimelineFact, TokenUsage,
    },
    local_ipc::Endpoint,
    prompt_queue::PromptDelivery,
    session_client::{
        self, Attachment, Intent, PendingWrite, RequestKey, SendError, SessionClient,
    },
    shared_session::{
        Action, AttachTarget, ChildTaskStatus, Control, ObservationStatus, RecoveryState, Route,
        ServerMessage, Submission, SubmissionPhase, Update,
    },
};
#[cfg(test)]
use tokio::time::timeout;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};

use crate::port::{
    Command, Commands, Directory, Discovery, EndFence, Event, Events, Key, Queued, Session, Status,
};

mod catalog;
mod decisions;
mod remote;
use remote::{Origin, Source};
mod statistics;
#[cfg(test)]
mod tests;
mod transcript;

mod preferences;
use crate::{
    i18n::tr,
    notifications::{Kind, Source as NoticeSource},
};
use catalog::Catalog;
use decisions::Decisions;
use e_client::conversation::Transcript;
pub(crate) use preferences::Preferences;
pub(crate) use transcript::{completion_time, remote_preview, snapshot_detail};

type Models = (BackendId, Vec<ModelProvider>, Option<ModelSelection>);

mod probes;
use probes::{Probe, Probes};

#[cfg(all(windows, debug_assertions, feature = "acceptance"))]
pub(crate) async fn picker_models(
    inspection: &Inspection,
    agents: e_runtime::AgentRegistry,
) -> anyhow::Result<Vec<(Route, Vec<String>)>> {
    let mut prefs = Preferences::default();
    prefs.agents = agents;
    let catalog = Catalog::new(inspection, prefs).await?;
    let (tx, rx) = async_channel::unbounded();
    catalog.publish(&tx).await?;
    drop(tx);
    let mut routes = Vec::new();
    let mut efforts = Vec::new();
    while let Ok(event) = rx.recv().await {
        match event {
            Event::Models(rows) => routes = rows,
            Event::Efforts(rows) => efforts = rows,
            _ => {}
        }
    }
    Ok(routes
        .into_iter()
        .filter(|r| r.model.is_some())
        .map(|route| {
            let levels = efforts
                .iter()
                .find(|(r, _)| *r == route)
                .map(|(_, e)| e.clone())
                .unwrap_or_default();
            (route, levels)
        })
        .collect())
}

pub fn start(state_dir: Option<PathBuf>, first_run: bool) -> (Commands, Events) {
    let (commands, inbox) = bounded(64);
    let (out, events) = bounded(16);
    let startup_errors = out.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("desktop-ipc".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| {
                    runtime.block_on(async {
                        let root = resolve_state_root(state_dir)?;
                        let prefs = Preferences::load(|error| {
                            let _ = out.try_send(Event::local_error(
                                None,
                                format!("config.toml: {error:#}"),
                            ));
                        });
                        run(
                            root,
                            prefs,
                            inbox,
                            out.clone(),
                            std::env::current_dir().ok(),
                            first_run,
                        )
                        .await
                    })
                });
            if let Err(error) = result {
                let _ = out.send_blocking(Event::failure(
                    NoticeSource::Local,
                    Kind::Startup,
                    None,
                    format!(
                        "{}: {error:#}",
                        tr("桌面服务不可用", "Desktop service unavailable")
                    ),
                ));
            }
        })
    {
        let _ = startup_errors.try_send(Event::failure(
            NoticeSource::Local,
            Kind::Startup,
            None,
            format!(
                "{}: {error}",
                tr("启动 IPC 线程失败", "Failed to start IPC thread")
            ),
        ));
    }
    (commands, events)
}

async fn start_probes(
    prefs: &Preferences,
    host: &LocalHost,
    cwd: &Option<PathBuf>,
    out: &Sender<Event>,
) -> Result<Option<Probes>> {
    let Some(cwd) = cwd else { return Ok(None) };
    let mut probes = Probes::new(host.clone(), cwd.clone());
    prefs.agents.apply(None, &mut probes);
    for id in prefs.agents.iter().filter(|&id| probes.pending(id)) {
        out.send(Event::Discovery(id, Discovery::Checking)).await?;
    }
    Ok(Some(probes))
}

fn local_host(endpoint: Endpoint) -> LocalHost {
    LocalHost::new(
        endpoint,
        e_runtime::prompt::Frontend::Desktop,
        crate::prompts::publish,
    )
}

async fn bot_request(
    inspection: &Inspection,
    host: &LocalHost,
    request: e_runtime::bot::Request,
    out: &Sender<Event>,
) -> Result<()> {
    let result = host.bot(request.clone()).await.map_err(|e| e.to_string());
    if matches!(request, e_runtime::bot::Request::List)
        && result.as_ref().is_ok_and(|s| !s.profiles.is_empty())
    {
        match inspection.bot_index().await {
            Ok(index) => out.send(Event::BotIndex(index)).await?,
            Err(error) => {
                out.send(Event::local_error(None, format!("Bot: {error}")))
                    .await?
            }
        }
    }
    out.send(Event::Bots(request, result)).await?;
    Ok(())
}

async fn before_list(
    activity: &mut tokio::sync::watch::Receiver<e_client::activity::View>,
    workspace: Option<&e_client::directory::WorkspaceKey>,
    out: &Sender<Event>,
) -> Result<()> {
    // A missing observer must not prevent offline history from opening.
    if !activity.borrow().ready(workspace) {
        let _ = tokio::time::timeout(
            Duration::from_millis(800),
            activity.wait_for(|v| v.ready(workspace)),
        )
        .await;
    }
    activity.borrow_and_update();
    out.send(Event::Activity(activity.clone())).await?;
    Ok(())
}

async fn run(
    root: PathBuf,
    prefs: Preferences,
    inbox: Receiver<Command>,
    out: Sender<Event>,
    probe_cwd: Option<PathBuf>,
    mut first_run: bool,
) -> Result<()> {
    let host = local_host(Endpoint::new(&root)?);
    let inspection = Inspection::new(Some(root.clone()));
    let maintenance = WorkspaceMaintenance::new(Some(root));
    let mut paste_limit = prefs.paste_limit();
    let mut catalog = Catalog::new(&inspection, prefs).await?;
    let mut probes = if first_run {
        None
    } else {
        start_probes(&catalog.prefs, &host, &probe_cwd, &out).await?
    };
    let (models, updates) = bounded::<Models>(16);
    let mut peers: HashMap<Key, (Commands, tokio::task::AbortHandle)> = HashMap::new();
    let restores = Arc::new(Semaphore::new(3));
    let mut workers = JoinSet::new();
    let mut lists = JoinSet::new();
    let (changes, catalog_updates) = bounded(1);
    let mut start_watch = Some(changes);
    let (mut activity, mut activity_updates) = e_client::activity::Monitor::new();
    let lan = crate::lan_enabled();
    let mut fleet = if lan {
        Fleet::open(host.clone()).await.ok()
    } else {
        None
    };
    if let Some(devices) = fleet
        .as_ref()
        .map(Fleet::view)
        .filter(|d| !d.outgoing.is_empty())
    {
        remote::publish(Some(devices), fleet::Event::Changed, &out).await?;
    } else if lan && fleet.is_none() {
        remote::publish(None, fleet::Event::Failed, &out).await?;
    }
    loop {
        let command = tokio::select! {
            _ = out.closed() => break,
            Some(_) = lists.join_next(), if !lists.is_empty() => continue,
            Ok(()) = activity_updates.changed() => {
                out.send(Event::Activity(activity_updates.clone())).await?;
                continue;
            }
            Ok(()) = catalog_updates.recv() => {
                out.send(Event::ProjectMemoryChanged).await?;
                let rows = catalog::recent(&inspection).await;
                bot_request(&inspection, &host, e_runtime::bot::Request::List, &out).await?;
                if let Ok(rows) = rows {
                    before_list(&mut activity_updates, None, &out).await?;
                    out.send(Event::Sessions(rows)).await?;
                }
                continue;
            }
            Some(event) = async { Some(fleet.as_mut()?.next().await) }, if fleet.is_some() => {
                remote::publish(remote::track(fleet.as_ref(), &mut activity), event, &out).await?;
                continue;
            }
            command = inbox.recv() => match command { Ok(command) => command, Err(_) => break },
            Some(result) = workers.join_next_with_id(), if !workers.is_empty() => {
                match result {
                    Ok((id, key)) => {
                        if peers.get(&key).is_some_and(|(_, handle)| handle.id() == id) {
                            peers.remove(&key);
                        }
                    }
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => { out.send(Event::local_error(None, error.to_string())).await?; }
                }
                continue;
            }
            update = async {
                tokio::select! {
                    Some(probe) = async { probes.as_mut()?.next().await } => (probe, false, None),
                    Ok((backend, providers, current)) = updates.recv() => (Probe::Models(backend, Ok(providers)), true, current),
                }
            } => {
                let (probe, live, current) = update;
                let (backend, result) = match probe {
                    Probe::Usage(backend, windows) => {
                        out.send(Event::Usage(backend, windows)).await?;
                        continue;
                    }
                    Probe::Models(backend, result) => (backend, result),
                };
                if !catalog.prefs.agents.contains(backend) { continue; }
                let providers = match result {
                    Ok(providers) => providers,
                    Err(error) => {
                        out.send(Event::Discovery(backend, Discovery::Failed(error))).await?;
                        continue;
                    }
                };
                let empty = providers.iter().all(|p| p.models.is_empty());
                if let Some(probes) = &mut probes {
                    if live && !empty {
                        probes.cancel_models(backend);
                    }
                    if !live || !empty {
                        let status = if empty { Discovery::Empty } else { Discovery::Ready };
                        out.send(Event::Discovery(backend, status)).await?;
                    }
                }
                if let Err(error) = catalog.replace(&host, backend, providers, live, current.as_ref()).await {
                    out.send(Event::local_error(None, format!(
                        "{}: {error:#}",
                        tr("保存模型列表失败", "Failed to save model catalog")
                    ))).await?;
                }
                catalog.publish(&out).await?;
                continue;
            }
        };
        let key = match command {
            Command::UsageStatistics(scope, reply) => {
                let host = host.clone();
                lists.spawn(statistics::read(host, scope, reply));
                continue;
            }
            Command::RetryDiscovery(id) => {
                if let Some(probes) = &mut probes
                    && catalog.prefs.agents.contains(id)
                    && !probes.pending(id)
                {
                    probes.register(id);
                    if probes.pending(id) {
                        out.send(Event::Discovery(id, Discovery::Checking)).await?;
                    }
                }
                continue;
            }
            Command::ScanAgents(token) => {
                let out = out.clone();
                let fallback = catalog.prefs.agents.clone();
                let host = host.clone();
                lists.spawn(async move {
                    let scan = async {
                        let configured = tokio::task::spawn_blocking(move || {
                            Preferences::configured_agents().unwrap_or(Some(fallback))
                        })
                        .await?;
                        Ok::<_, anyhow::Error>((host.installed_agents().await?, configured))
                    };
                    let event = match tokio::time::timeout(Duration::from_secs(8), scan).await {
                        Ok(Ok((installed, configured))) => {
                            Event::SetupScan(token, installed, configured)
                        }
                        _ => Event::SetupScanFailed(token),
                    };
                    let _ = out.send(event).await;
                });
                continue;
            }
            Command::SetAgent(..) | Command::ApplySetup(..) => {
                let (changes, setup) = match command {
                    Command::SetAgent(id, enabled) => (vec![(id, enabled)], None),
                    Command::ApplySetup(changes, enabled) => (changes, Some(enabled)),
                    _ => unreachable!(),
                };
                let applied = if let Some(enabled) = setup {
                    match host
                        .project_memory_preference(
                            e_runtime::project_memory::Preference::FinishSetup {
                                enabled,
                                agents: changes.clone(),
                            },
                        )
                        .await
                    {
                        Ok(enabled) => Some(enabled),
                        Err(error) => {
                            out.send(Event::SetupSaved(Err(error.to_string()))).await?;
                            continue;
                        }
                    }
                } else {
                    None
                };
                let saved = match tokio::task::spawn_blocking(move || {
                    if changes.is_empty() || applied.is_some() {
                        Ok(Preferences::load(|error| {
                            eprintln!("config.toml: {error:#}")
                        }))
                    } else {
                        Preferences::save_agents(&changes)
                    }
                })
                .await?
                {
                    Ok(saved) => saved,
                    Err(error) => {
                        let message = format!(
                            "{}: {error:#}",
                            tr("保存 Agent 设置失败", "Failed to save agent settings")
                        );
                        out.send(Event::local_error(None, message)).await?;
                        continue;
                    }
                };
                if let Some(probes) = &mut probes {
                    saved.agents.apply(Some(&catalog.prefs.agents), probes);
                    for id in saved
                        .agents
                        .iter()
                        .filter(|&id| !catalog.prefs.agents.contains(id) && probes.pending(id))
                    {
                        out.send(Event::Discovery(id, Discovery::Checking)).await?;
                    }
                } else if first_run && applied.is_some() {
                    probes = start_probes(&saved, &host, &probe_cwd, &out).await?;
                    first_run = false;
                }
                catalog.prefs = saved;
                catalog.publish(&out).await?;
                if let Some(enabled) = applied {
                    out.send(Event::SetupSaved(Ok(enabled))).await?;
                }
                continue;
            }
            Command::ReadDictationContext(id, reply) => {
                let inspection = inspection.clone();
                lists.spawn(async move {
                    use e_agent_store::offline::{
                        ContextKind, ContextQuery, ContextRange, ConversationId,
                    };
                    let Ok(id) = ConversationId::parse(&id) else {
                        let _ = reply.send(Vec::new());
                        return;
                    };
                    let query = ContextQuery {
                        kinds: vec![ContextKind::User, ContextKind::Assistant],
                        range: ContextRange::RecentTurns(3),
                        character_budget: Some(6_000),
                    };
                    let mut reply = reply;
                    tokio::select! {
                        biased;
                        _ = reply.closed() => {}
                        result = inspection.select_context(id, query) => {
                            let _ = reply.send(result.unwrap_or_default());
                        }
                    }
                });
                continue;
            }
            Command::ReadPrompts => {
                let value = host.prompt_settings().await.map_err(|e| e.to_string());
                out.send(Event::Prompts(value)).await?;
                continue;
            }
            Command::ReadPermissions => {
                let value = host.permission_level().await;
                if let Err(error) = &value {
                    out.send(Event::failure(
                        NoticeSource::Service,
                        Kind::Transient,
                        None,
                        error.to_string(),
                    ))
                    .await?;
                }
                out.send(Event::PermissionLevel(value.ok())).await?;
                continue;
            }
            Command::PasteLimit(bytes) => {
                match tokio::task::spawn_blocking(move || Preferences::save_paste_limit(bytes))
                    .await?
                {
                    Ok(saved) => {
                        paste_limit = saved;
                        out.send(Event::PasteLimit(saved)).await?;
                    }
                    Err(error) => {
                        out.send(Event::local_error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("保存粘贴阈值失败", "Failed to save paste threshold")
                            ),
                        ))
                        .await?;
                    }
                }
                continue;
            }
            Command::Preference(route, edit) => {
                match catalog.preference(&inspection, route, edit).await {
                    Ok(()) => catalog.publish(&out).await?,
                    Err(error) => {
                        out.send(Event::local_error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("保存模型偏好失败", "Failed to save model preferences")
                            ),
                        ))
                        .await?
                    }
                }
                continue;
            }
            Command::CreateTemporary(root, route, dock) => {
                if !catalog.prefs.agents.contains(route.backend) {
                    out.send(Event::local_error(
                        None,
                        tr("Agent 已停用", "Agent is disabled"),
                    ))
                    .await?;
                    continue;
                }
                match maintenance.create_temporary(root, route.clone()).await {
                    Ok((id, cwd)) => {
                        out.send(Event::TemporaryCreated(
                            Session {
                                id: id.as_str().into(),
                                cwd,
                                route,
                                title: String::new(),
                                temporary: true,
                                bot_created_ms: None,
                                worktree_count: 0,
                            },
                            dock,
                        ))
                        .await?
                    }
                    Err(e) => {
                        out.send(Event::local_error(
                            None,
                            format!(
                                "{}: {e}",
                                tr("无法创建临时会话", "Cannot create temporary session")
                            ),
                        ))
                        .await?
                    }
                }
                continue;
            }
            Command::DeleteTemporary(key, id) => {
                if let Some((_, task)) = peers.remove(&key) {
                    task.abort();
                }
                let maintenance = maintenance.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    let result = delete_temporary(&maintenance, &id).await;
                    let _ = out.send(Event::TemporaryDeleted(key, result)).await;
                });
                continue;
            }
            Command::DeleteSession(key, path, id) => {
                let result = delete_session(&maintenance, path, &id).await;
                out.send(Event::SessionDeleted(key, result)).await?;
                continue;
            }
            Command::DeleteProject(path) => {
                use e_agent_store::offline::{ConflictReason, Error};
                let result = maintenance
                    .delete_project(path.clone())
                    .await
                    .map_err(|e| match e {
                        Error::Busy => tr("存储繁忙，请稍后重试", "Storage busy. Try again later.").into(),
                        Error::Locked => {
                            tr("会话仍被占用，请关闭相关客户端并等待任务结束后重试", "Session in use. Close connected clients and wait for tasks to finish before retrying.").into()
                        }
                        Error::Maintenance(ConflictReason::PrivateCheckpoint, _) => {
                            tr("客户端留有私有草稿记录，请先在原客户端处理草稿。", "Project history kept. Resolve private drafts in the original client first.")
                                .into()
                        }
                        Error::Maintenance(ConflictReason::CrossWorkspaceDelegation, _) => {
                            tr("此项目包含其他工作目录的子会话，无法整组删除", "Cannot delete this project because it has child sessions in other directories.").into()
                        }
                        Error::Maintenance(ConflictReason::OutstandingWork, _) => tr("请先处理未完成的任务、消息投递或草稿", "Resolve unfinished tasks, pending deliveries or drafts first.").into(),
                        Error::Maintenance(ConflictReason::WorkspaceOwnership, _) => tr("请单独删除临时会话", "Delete temporary sessions individually.").into(),
                        _ => format!("{}: {e}", tr("项目历史清理未完成，请检查存储后重试", "Project history deletion incomplete. Check storage and retry")),
                    });
                out.send(Event::ProjectDeleted(path, result)).await?;
                continue;
            }
            Command::Device(command @ e_client::devices::DeviceCommand::Visibility(_)) => {
                if let Some(fleet) = &mut fleet {
                    fleet.command(command)?;
                }
                continue;
            }
            Command::Device(command) => {
                if fleet.is_none()
                    && let e_client::devices::DeviceCommand::Pair { request, .. } = &command
                {
                    out.send(Event::PairingUnavailable(*request)).await?;
                    continue;
                }
                let event = if fleet.as_mut().is_some_and(|f| f.command(command).is_ok()) {
                    fleet::Event::Changed
                } else {
                    fleet::Event::Failed
                };
                remote::publish(remote::track(fleet.as_ref(), &mut activity), event, &out).await?;
                continue;
            }
            Command::RemoteBranch(workspace, mut reply) => {
                if let Some(mut changes) = fleet.as_ref().and_then(|f| f.workspace(&workspace))
                    && lists.len() < 24
                {
                    let Some(mount) = changes.borrow_and_update().clone() else {
                        continue;
                    };
                    lists.spawn(async move {
                        tokio::select! {
                            biased;
                            _ = reply.closed() => (),
                            _ = changes.changed() => (),
                            result = mount.branch() => if let Ok(Some((ticket, status))) = result && mount.live() {
                                let _ = reply.send(crate::port::RemoteBranch { status, mount: Some(ticket) });
                            },
                        }
                    });
                }
                continue;
            }
            Command::RemoteList(workspace, cursor, request) => {
                if let Some(updates) = fleet.as_ref().and_then(|f| f.workspace(&workspace))
                    && lists.len() < 32
                {
                    lists.spawn(remote::list(
                        updates,
                        activity_updates.clone(),
                        workspace,
                        cursor,
                        request,
                        out.clone(),
                    ));
                } else {
                    out.send(Event::RemoteList {
                        workspace,
                        request,
                        result: Err(tr("远程工作区不可用", "Remote workspace unavailable").into()),
                    })
                    .await?;
                }
                continue;
            }
            Command::ProjectMemory(token, request) => {
                out.send(Event::ProjectMemory(
                    token,
                    host.project_memory(request)
                        .await
                        .map_err(|e| e.to_string()),
                ))
                .await?;
                continue;
            }
            Command::ProjectMemoryPreference(token, request) => {
                out.send(Event::ProjectMemoryPreference(
                    token,
                    host.project_memory_preference(request)
                        .await
                        .map_err(|e| e.to_string()),
                ))
                .await?;
                continue;
            }
            Command::BotPrompts(request, reply) => {
                let _ = reply.send(host.bot_prompts(request).await.map_err(|e| e.to_string()));
                continue;
            }
            Command::Bot(request) => {
                // Serialize edits with catalog reads so an earlier List cannot undo a hide.
                bot_request(&inspection, &host, request, &out).await?;
                continue;
            }
            Command::List => {
                if let Some(changes) = start_watch.take() {
                    activity.local(host.clone());
                    lists.spawn(catalog::follow(host.clone(), changes));
                }
                catalog.publish(&out).await?;
                let rows = catalog::recent(&inspection).await;
                bot_request(&inspection, &host, e_runtime::bot::Request::List, &out).await?;
                match rows {
                    Ok(rows) => {
                        before_list(&mut activity_updates, None, &out).await?;
                        out.send(Event::Sessions(rows)).await?;
                    }
                    Err(error) => {
                        if first_run {
                            out.send(Event::Sessions(vec![])).await?;
                        }
                        out.send(Event::local_error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("读取会话失败", "Failed to read sessions")
                            ),
                        ))
                        .await?;
                    }
                }
                out.send(Event::PasteLimit(paste_limit)).await?;
                continue;
            }
            Command::Attach { key, .. } | Command::RemoteAttach { key, .. } => {
                if peers.len() >= crate::port::MAX_OPEN_SESSIONS && !peers.contains_key(&key) {
                    out.send(Event::Disconnected(
                        key,
                        tr(
                            "打开的会话过多，请先关闭其他会话",
                            "Too many sessions open. Close another session first.",
                        )
                        .into(),
                    ))
                    .await?;
                    continue;
                }
                enum Target {
                    Local(AttachTarget, OpenOptions),
                    Remote(fleet::WorkspaceUpdates, Route, Option<String>),
                }
                let target = match command {
                    Command::Attach {
                        restore,
                        bot,
                        cwd,
                        route,
                        existing,
                        ..
                    } => match catalog.target(cwd, route, existing) {
                        Ok(target) => Target::Local(
                            target,
                            OpenOptions {
                                bot,
                                restore: restore.then(|| restores.clone()),
                            },
                        ),
                        Err(error) => {
                            out.send(Event::Disconnected(key, error.to_string()))
                                .await?;
                            continue;
                        }
                    },
                    Command::RemoteAttach {
                        workspace,
                        route,
                        existing,
                        ..
                    } => {
                        let Some(updates) = fleet.as_ref().and_then(|f| f.workspace(&workspace))
                        else {
                            out.send(Event::Disconnected(
                                key,
                                tr("远程工作区不可用", "Remote workspace unavailable").into(),
                            ))
                            .await?;
                            continue;
                        };
                        Target::Remote(updates, route, existing)
                    }
                    _ => unreachable!(),
                };
                let (tx, rx) = bounded(16);
                let host = host.clone();
                let out = out.clone();
                let models = models.clone();

                let task = workers.spawn(async move {
                    let result = match target {
                        Target::Local(target, options) => {
                            subscribe(&host, target, key, &rx, &out, models, options).await
                        }
                        Target::Remote(updates, route, existing) => {
                            remote::subscribe_remote(updates, route, existing, key, &rx, &out)
                                .await
                                .map_err(|_| {
                                    anyhow::anyhow!(tr(
                                        "远程会话已断开",
                                        "Remote session disconnected"
                                    ))
                                })
                        }
                    };
                    if let Err(error) = result {
                        rx.close();
                        while let Ok(command) = rx.try_recv() {
                            reject(
                                &out,
                                key,
                                command,
                                tr("连接已关闭，未发送", "Connection closed. Not sent."),
                            )
                            .await;
                        }
                        let _ = out
                            .send(Event::Disconnected(key, format!("{error:#}")))
                            .await;
                    }
                    key
                });
                if let Some((_, old)) = peers.insert(key, (tx, task)) {
                    old.abort();
                }
                continue;
            }
            Command::Detach(key) => {
                // Closing both halves is a service detach, even mid-handshake or with a full queue.
                if let Some((_, task)) = peers.remove(&key) {
                    task.abort();
                }
                continue;
            }
            Command::Rename(key, _)
            | Command::TakeControl(key)
            | Command::Older(key)
            | Command::Resync(key, _)
            | Command::Edit(key, ..)
            | Command::RemoveQueued(key, _)
            | Command::Interrupt(key)
            | Command::StopMain(key)
            | Command::StopAssignment(key, ..)
            | Command::WithdrawAll(key, _)
            | Command::StopAll(key)
            | Command::ForceEnd(key, _)
            | Command::ResumeCallbacks(key)
            | Command::CancelChild(key, _)
            | Command::DiscardCallback(key, _)
            | Command::SavePrompts(key, _)
            | Command::SetPermissionLevel(key, _)
            | Command::SetSessionPermission(key, _)
            | Command::Decide(key, ..)
            | Command::AnswerQuestions(key, ..)
            | Command::CancelQuestions(key, ..)
            | Command::Btw(key, _)
            | Command::Native(key, ..)
            | Command::RemoteSend(key, ..)
            | Command::Send(key, ..) => key,
        };
        if let Some((tx, _)) = peers.get(&key) {
            if let Err(error) = tx.try_send(command) {
                if matches!(
                    &error,
                    async_channel::TrySendError::Full(Command::Resync(..))
                ) {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let _ = tx.send(error.into_inner()).await;
                    });
                    continue;
                }
                reject(
                    &out,
                    key,
                    error.into_inner(),
                    tr(
                        "服务繁忙或连接已关闭，未发送",
                        "Service busy or disconnected. Not sent.",
                    ),
                )
                .await;
            }
        } else {
            reject(
                &out,
                key,
                command,
                tr("未连接到此会话", "Not connected to this session"),
            )
            .await;
        }
    }
    workers.shutdown().await;
    if let Some(fleet) = fleet {
        fleet.shutdown().await;
    }
    Ok(())
}

async fn delete_session(
    maintenance: &WorkspaceMaintenance,
    path: PathBuf,
    id: &str,
) -> Result<(), String> {
    use e_agent_store::offline::{ConflictReason, ConversationId, Error};
    let id = ConversationId::parse(id).map_err(|e| e.to_string())?;
    maintenance
        .delete_session(path, id)
        .await
        .map_err(|e| match e {
            Error::Busy | Error::Locked => tr(
                "会话存储仍被占用，请关闭其他连接并稍后重试",
                "Session storage is in use. Close other connections and try again later.",
            )
            .into(),
            Error::Maintenance(ConflictReason::PrivateCheckpoint, _) => tr(
                "会话留有私有草稿，请先在原客户端处理草稿",
                "Resolve private drafts in the original client before deleting this session.",
            )
            .into(),
            Error::Maintenance(ConflictReason::OutstandingWork, _) => tr(
                "请先处理此会话未完成的任务、消息投递或草稿",
                "Resolve this session's unfinished tasks, deliveries or drafts first.",
            )
            .into(),
            Error::Maintenance(ConflictReason::CrossWorkspaceDelegation, _) => tr(
                "此会话包含其他工作目录的子会话，无法删除",
                "Cannot delete a session with children in other workspaces.",
            )
            .into(),
            _ => format!(
                "{}: {e}",
                tr("删除会话历史失败", "Could not delete session history")
            ),
        })
}

async fn delete_temporary(maintenance: &WorkspaceMaintenance, id: &str) -> Result<(), String> {
    use e_agent_store::offline::{ConflictReason, ConversationId, Error};
    let id = ConversationId::parse(id).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match maintenance.delete_temporary(id.clone()).await {
            Ok(()) => return Ok(()),
            Err(Error::Locked) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(Error::Busy) => {
                return Err(tr("存储繁忙，请稍后重试", "Storage busy. Try again later.").into());
            }
            Err(Error::Maintenance(ConflictReason::CrossWorkspaceDelegation, _)) => {
                return Err(tr(
                    "此会话包含其他工作目录的子会话，无法删除",
                    "Cannot delete a session with children in other workspaces.",
                )
                .into());
            }
            Err(Error::Maintenance(ConflictReason::WorkspaceOwnership, _)) => {
                return Err(tr(
                    "无法独占临时工作目录，未删除会话",
                    "Temporary workspace not exclusively owned. Session kept.",
                )
                .into());
            }
            Err(e @ (Error::Locked | Error::Maintenance(ConflictReason::OutstandingWork, _))) => {
                return Err(format!(
                    "{}: {e}",
                    tr(
                        "请先停止任务并关闭其他连接，再重试删除",
                        "Stop pending work and close other connections before retrying"
                    )
                ));
            }
            Err(e) => {
                return Err(format!(
                    "{}: {e}",
                    tr(
                        "删除失败，请检查文件占用、权限或目录归属后重试",
                        "Deletion failed. Check open files, permissions and workspace ownership, then retry"
                    )
                ));
            }
        }
    }
}

async fn reject(out: &Sender<Event>, key: Key, command: Command, reason: &str) {
    let event = match command {
        Command::Older(_) => return,
        Command::Send(_, text, ..)
        | Command::RemoteSend(_, text, ..)
        | Command::Btw(_, text)
        | Command::Native(_, text, ..) => {
            Event::Rejected(key, text, reason.into(), NoticeSource::Local)
        }
        Command::AnswerQuestions(_, nonce, _) | Command::CancelQuestions(_, nonce) => {
            Event::QuestionsFailed(key, nonce, reason.into())
        }
        Command::SavePrompts(..) => Event::Prompts(Err(reason.into())),
        Command::Edit(..) => Event::Edited(key, Err(reason.into())),
        Command::TakeControl(_) => Event::TakeoverFailed(key, reason.into()),
        Command::StopAll(_)
        | Command::StopMain(_)
        | Command::StopAssignment(..)
        | Command::ForceEnd(..) => {
            Event::failure(NoticeSource::Local, Kind::Stop, Some(key), reason)
        }
        _ => Event::local_error(Some(key), reason),
    };
    let _ = out.send(event).await;
}

#[derive(Default)]
struct OpenOptions {
    bot: bool,
    restore: Option<Arc<Semaphore>>,
}

async fn subscribe(
    host: &LocalHost,
    target: AttachTarget,
    key: Key,
    rx: &Receiver<Command>,
    out: &Sender<Event>,
    models: Sender<Models>,
    options: OpenOptions,
) -> Result<()> {
    let slot = match options.restore {
        Some(limit) => Some(limit.acquire_owned().await?),
        None => None,
    };
    let opened = host
        .attach(target)
        .await
        .context(tr("打开会话失败", "Failed to open session"))?;
    drive(
        Source::Local(host, models, options.bot),
        opened,
        key,
        rx,
        out,
        slot,
    )
    .await
}

async fn drive(
    mut source: Source<'_>,
    (mut subscription, attachment): (SessionClient, Attachment),
    key: Key,
    rx: &Receiver<Command>,
    out: &Sender<Event>,
    mut restore: Option<OwnedSemaphorePermit>,
) -> Result<()> {
    let mut client = Client::attach(attachment, key, out.clone(), source.origin()?, None).await?;
    loop {
        let connected = std::time::Instant::now();
        let result = client.listen(&mut subscription, rx, restore.take()).await;
        if let Some(text) = client.uploading.take() {
            client.staging.shutdown().await;
            out.send(Event::Rejected(
                key,
                text,
                tr("上传中断，未发送", "Upload interrupted. Not sent.").into(),
                NoticeSource::Local,
            ))
            .await?;
        }
        let mut resume = subscription.resume_point();
        if client
            .pending
            .as_ref()
            .is_some_and(|r| r.prompt_edit.is_some())
        {
            out.send(Event::Prompts(Err(tr(
                "保存结果未知，请重新打开设置确认",
                "Save outcome unknown. Reopen settings to check.",
            )
            .into())))
                .await?;
        }
        if matches!(source, Source::Visitor(_))
            || client.decisions.blocked()
            || client
                .pending
                .as_ref()
                .is_some_and(|r| r.deciding || r.question.is_some())
        {
            resume.require_snapshot();
        }
        if client
            .pending
            .as_ref()
            .is_some_and(|r| r.deciding || r.permission_edit || r.question.is_some())
        {
            let warning = tr(
                "连接中断，决定是否送达未知；不会重试，正在同步",
                "Disconnected. Decision delivery unknown; syncing without retry.",
            );
            out.send(Event::DecisionUnknown(key, warning.into()))
                .await?;
        }
        drop(subscription);
        client.publish_enqueue().await?;
        if client.transcript.deadline.is_some() {
            client.flush().await?;
        }
        if client.decisions.blocked() {
            out.send(Event::Decision(key, None)).await?;
            out.send(Event::Questions(key, None)).await?;
        }
        for request in client
            .pending
            .take()
            .into_iter()
            .chain(client.main_stop.take())
        {
            if request.stopping {
                out.send(Event::failure(NoticeSource::Local, Kind::Stop, Some(key), tr(
                    "连接中断，无法确认停止结果。请检查会话，不会自动重试。",
                    "Disconnected. The stop outcome is unknown. Check the session; the request will not be retried.",
                ))).await?;
            } else if let Some(text) = request.text {
                let warning = tr(
                    "连接中断，送达情况未知；请先检查会话，勿重复发送",
                    "Disconnected. Delivery unknown. Check the session before resending.",
                );
                out.send(if request.edit {
                    Event::Edited(key, Err(warning.into()))
                } else {
                    Event::DeliveryUnknown(key, text, warning.into())
                })
                .await?;
            }
        }
        if !result.as_ref().is_err_and(|e| {
            matches!(source, Source::Visitor(_))
                || e.downcast_ref::<std::io::Error>()
                    .is_some_and(session_client::reconnectable)
        }) {
            return result;
        }
        out.send(Event::Directory(key, None)).await?;
        out.send(Event::Control(key, false)).await?;
        out.send(Event::ModelProgress(key, None)).await?;
        out.send(Event::Recovery(key, client.recovery_state(), None))
            .await?;
        client.published_recovery = None;
        if connected.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let (replacement, attachment) = source
            .resume(&client.origin, resume)
            .await
            .context(tr("重新连接失败", "Reconnection failed"))?;
        subscription = replacement;
        while let Ok(command) = rx.try_recv() {
            reject(
                out,
                key,
                command,
                tr("连接已重置，未发送", "Connection reset. Not sent."),
            )
            .await;
        }
        client =
            Client::attach(attachment, key, out.clone(), source.origin()?, Some(client)).await?;
    }
}

struct Request {
    ordinary: bool,
    enqueue: Option<(u64, Vec<Submission>)>,
    cancel_trust: Option<u64>,
    key: RequestKey,
    text: Option<String>,
    takeover: bool,
    edit: bool,
    deciding: bool,
    question: Option<u64>,
    stopping: bool,
    permission_edit: bool,
    prompt_edit: Option<e_runtime::prompt::Settings>,
}

const HISTORY_BATCH: usize = 50;

struct Client {
    key: Key,
    out: Sender<Event>,
    origin: Origin,
    session: Session,
    control: Control,
    binding: Option<Binding>,
    directory: Arc<Directory>,
    pending: Option<Request>,
    main_stop: Option<Request>,
    uploading: Option<String>,
    staging: JoinSet<std::io::Result<session_client::StagedFiles>>,
    history_remaining: usize,
    history_times: std::collections::BTreeMap<u64, Option<Duration>>,
    transcript: Transcript,
    waiting: Vec<Arc<Queued>>,
    decisions: Decisions,
    published_question: Option<crate::port::QuestionPrompt>,
    context_window: Option<u64>,
    usage: Option<TokenUsage>,
    published_context: Option<(u64, Option<u64>)>,
    tasks: Vec<ChildTaskStatus>,
    tasks_changed: bool,
    status: Option<Status>,
    published_mode: Option<e_runtime::composer::ComposerMode>,
    agent: AgentStatus,
    barrier: bool,
    recovery: Option<RecoveryState>,
    published_recovery: Option<(RecoveryState, Option<EndFence>)>,
}

static EDIT_OVERVIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_edit_overview(enabled: bool) {
    EDIT_OVERVIEW.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

impl Client {
    async fn attach(
        attachment: Attachment,
        key: Key,
        out: Sender<Event>,
        origin: Origin,
        previous: Option<Self>,
    ) -> Result<Self> {
        let Attachment {
            conversation,
            stream,
            backend,
            route,
            cwd,
            title,
            control,
            binding,
            page,
            events,
            children,
            child_tasks,
            callbacks_paused,
            worktree_count,
            submissions,
            ..
        } = attachment;
        let Some(session_client::HistoryPage { before, entries }) = page else {
            let mut client = previous.context(tr("未请求续传", "Resume not requested"))?;
            client.published_mode = None;
            client.control = control;
            client
                .out
                .send(Event::SessionPermissions(key, attachment.permissions))
                .await?;
            client.origin = origin;
            if client.session.worktree_count != worktree_count {
                client.session.worktree_count = worktree_count;
                client
                    .out
                    .send(Event::WorktreeCount(key, worktree_count))
                    .await?;
            }
            client.decisions.control_changed();
            client.renew_directory().await?;
            client
                .out
                .send(Event::Control(key, control.controller))
                .await?;
            return Ok(client);
        };
        let mut transcript = match &origin {
            Origin::Local { snapshots, bot, .. } => {
                let mut transcript = Transcript::new(&conversation, &stream, binding);
                if *bot {
                    transcript.enable_inline_steering();
                }
                transcript.source(snapshots.clone(), conversation.clone());
                transcript
            }
            Origin::Visitor(_) => Transcript::remote(&conversation, &stream, binding),
        };
        transcript.presentation = transcript::presentation();
        let mut client = Self {
            key,
            out,
            origin,
            session: Session {
                bot_created_ms: None,
                temporary: false,
                worktree_count,
                id: conversation.clone(),
                cwd,
                title,
                route: Route {
                    backend,
                    model: route,
                },
            },
            control,
            binding,
            directory: Arc::default(),
            pending: None,
            main_stop: None,
            uploading: None,
            staging: JoinSet::new(),
            history_remaining: HISTORY_BATCH.saturating_sub(entries.len()),
            history_times: Default::default(),
            transcript,
            waiting: vec![],
            decisions: Decisions::default(),
            published_question: None,
            context_window: None,
            usage: entries.is_empty().then(TokenUsage::default),
            published_context: None,
            tasks: Vec::new(),
            tasks_changed: previous.is_some(),
            status: None,
            published_mode: None,
            agent: AgentStatus::Idle,
            barrier: false,
            recovery: None,
            published_recovery: None,
        };
        if let Some(old) = previous {
            client.published_context = old.published_context;
            if old.binding == client.binding {
                client.context_window = old.context_window;
                client.usage = old.usage;
            }
            if !old.waiting.is_empty() {
                client.out.send(Event::Queue(key, vec![])).await?;
            }
            client.decisions = old.decisions;
            client.decisions.retire();
        }
        if matches!(client.origin, Origin::Visitor(_)) {
            client.session.cwd.clear();
        }
        client.history(entries, before.is_some()).await;
        client.transcript.restoring = true;
        for event in events {
            client.agent_event(event).await?;
        }
        client.decisions.children(children);
        client.tasks_changed |= !child_tasks.is_empty();
        client.tasks = child_tasks;
        client
            .out
            .send(Event::CallbacksPaused(key, callbacks_paused))
            .await?;
        client.transcript.submissions(submissions);
        client
            .out
            .send(Event::Attached(key, client.session.clone()))
            .await?;
        client
            .out
            .send(Event::Control(key, control.controller))
            .await?;
        client
            .out
            .send(Event::SessionPermissions(key, attachment.permissions))
            .await?;
        client.publish_directory().await?;
        client.publish_queue().await?;
        client.transcript.finish_restore();
        client.flush().await?;
        Ok(client)
    }

    async fn listen(
        &mut self,
        subscription: &mut SessionClient,
        rx: &Receiver<Command>,
        mut restore: Option<OwnedSemaphorePermit>,
    ) -> Result<()> {
        let (tx, mut media) = tokio::sync::mpsc::channel(16);
        let mut transfers = JoinSet::new();
        if matches!(self.origin, Origin::Visitor(_)) {
            self.out
                .send(Event::RemoteMedia(self.key, crate::port::Media(tx)))
                .await?;
        }
        let mut batch = 0;
        let mut since = Instant::now();
        let mut synchronized = false;
        let mut input_generation = None;
        let mut assignment_input = None;
        let mut palette = crate::theme::SVG_THEME.subscribe();
        let mut publish_palette = true;
        loop {
            if publish_palette {
                publish_palette = false;
                let current = *palette.borrow_and_update();
                if let Some((light, colors)) = current {
                    subscription.svg_palette(light, &colors.svg_roles()).await?;
                }
            }
            // A fresh latest-value lane per local control grant. Neither command queue
            // can discard a change, and a retired sender cannot reach a new grant.
            let generation = (self.control.controller
                && matches!(self.origin, Origin::Local { .. }))
            .then_some(self.control.generation);
            if generation != input_generation {
                input_generation = generation;
                assignment_input = if generation.is_some() {
                    let (signal, input) = tokio::sync::watch::channel(false);
                    self.out
                        .send(Event::AssignmentInput(self.key, signal))
                        .await?;
                    Some(input)
                } else {
                    None
                };
            }
            self.publish_state().await?;
            if !synchronized && let Some(stream) = subscription.synchronized_stream() {
                self.out
                    .send(Event::Synchronized(self.key, stream.to_owned()))
                    .await?;
                synchronized = true;
            }
            if self.history_remaining == 0 || !self.transcript.has_older {
                restore.take();
            } else if subscription.can_page() {
                subscription.older().await?;
            }
            if batch >= 64 || since.elapsed() >= Duration::from_millis(2) {
                plot!("Live.BatchSize", batch);
                tokio::task::yield_now().await;
                since = Instant::now();
                batch = 0;
            }
            batch += 1;
            tokio::select! {
                Ok(()) = palette.changed() => publish_palette = true,
                _ = e_runtime::wait_for_deadline(self.transcript.deadline) => self.flush().await?,
                Some(staged) = self.staging.join_next(), if !self.staging.is_empty() => {
                    self.finish_upload(subscription, staged.ok().and_then(Result::ok)).await?;
                }
                Some(_) = transfers.join_next(), if !transfers.is_empty() => (),
                Some(request) = media.recv(), if transfers.len() < 3 => {
                    if let Origin::Visitor(mount) = &self.origin {
                        use crate::port::ResourceRequest;
                        match request {
                            ResourceRequest::Read { occurrence, kind, mut reply } => {
                                let fetch = mount.resource(subscription, occurrence, kind);
                                transfers.spawn(async move {
                                    tokio::select! {
                                        biased;
                                        _ = reply.closed() => (),
                                        result = fetch => if let Ok((_, bytes)) = result { let _ = reply.send(bytes); },
                                    }
                                });
                            }
                            ResourceRequest::Complete { query, mut reply } => {
                                let mount = mount.clone();
                                transfers.spawn(async move {
                                    tokio::select! {
                                        biased;
                                        _ = reply.closed() => (),
                                        result = mount.complete(query) => if let Ok(rows) = result { let _ = reply.send(rows); },
                                    }
                                });
                            }
                        }
                    }
                }
                pending = async {
                    if let Some(input) = &mut assignment_input
                        && input.changed().await.is_ok()
                    {
                        return *input.borrow_and_update();
                    }
                    std::future::pending().await
                } => subscription.assignment_input(pending).await?,
                Ok(command) = rx.recv() => self.command(subscription, command).await?,
                delivery = subscription.next() => {
                    let delivery = delivery?;
                    self.transcript.replaying = delivery.replayed;
                    if delivery.request.as_ref().is_some_and(|owner| self.main_stop.as_ref().is_some_and(|stop| &stop.key == owner)) {
                        let ServerMessage::Reply { error, .. } = delivery.message else { bail!("unexpected stop reply") };
                        self.main_stop = None;
                        if let Some(error) = error {
                            self.out.send(Event::failure(NoticeSource::Service, Kind::Stop, Some(self.key), error)).await?;
                        }
                    } else {
                        if let Some(owner) = &delivery.request {
                            anyhow::ensure!(self.pending.as_ref().is_some_and(|request| &request.key == owner), "unmatched desktop reply");
                        }
                        self.inbound(delivery.message).await?;
                    }
                    subscription.commit(delivery.token)?;
                },
            }
        }
    }

    fn native_available(&self) -> bool {
        matches!(self.origin, Origin::Local { .. })
            && self.control.controller
            && self.binding.is_some()
    }

    async fn publish_directory(&self) -> Result<()> {
        let directory = self.native_available().then(|| self.directory.clone());
        self.out.send(Event::Directory(self.key, directory)).await?;
        Ok(())
    }

    async fn renew_directory(&mut self) -> Result<()> {
        // A queued invocation may not follow a new connection or control generation.
        self.waiting.clear();
        self.publish_queue().await?;
        self.directory = Arc::new((*self.directory).clone());
        self.publish_directory().await
    }

    async fn publish_queue(&mut self) -> Result<()> {
        let waiting = self.transcript.waiting(&self.waiting);
        if !waiting.is_empty() || !self.waiting.is_empty() {
            self.out
                .send(Event::Queue(self.key, waiting.clone()))
                .await?;
        }
        self.waiting = waiting;
        Ok(())
    }

    fn batch(&mut self, reset: bool) -> e_client::conversation::Batch {
        zone!("Live.Publish");
        self.transcript.publish(reset)
    }

    async fn flush(&mut self) -> Result<()> {
        let batch = self.batch(false);
        self.out
            .send(Event::Responding(self.key, self.transcript.responding()))
            .await?;
        self.out.send(Event::Transcript(self.key, batch)).await?;
        Ok(())
    }

    fn child_rows(&self) -> Vec<crate::port::ChildRow> {
        self.tasks
            .iter()
            .map(|task| crate::port::ChildRow {
                waiting: !task.returning() && self.decisions.waiting_for(&task.task),
                task: task.clone(),
            })
            .collect()
    }

    async fn publish_state(&mut self) -> Result<()> {
        let context = self
            .context_window
            .map(|window| (window, self.usage.map(|u| u.context_percent(window))));
        if self.published_context != context {
            self.published_context = context;
            let label = context.map(|(window, percent)| e_frontend::context_label(percent, window));
            self.out.send(Event::ContextUsage(self.key, label)).await?;
        }
        let questions_changed = std::mem::take(&mut self.decisions.questions_changed);
        if self.tasks_changed || questions_changed {
            let questions = self
                .decisions
                .publish_questions(self.control.controller, &self.tasks);
            let reopened = std::mem::take(&mut self.decisions.question_reopened);
            if questions != self.published_question || reopened {
                self.published_question.clone_from(&questions);
                self.out.send(Event::Questions(self.key, questions)).await?;
            }
        }
        if self.tasks_changed || (questions_changed && !self.tasks.is_empty()) {
            self.out
                .send(Event::Children(self.key, self.child_rows()))
                .await?;
            self.tasks_changed = false;
        }
        if self.decisions.changed {
            let review = self.decisions.publish(self.control.controller);
            self.out.send(Event::Decision(self.key, review)).await?;
        }
        let recovery = self.recovery_state();
        let projection = (recovery, self.end_fence());
        if self.published_recovery.replace(projection) != Some(projection) {
            self.out
                .send(Event::Recovery(self.key, projection.0, projection.1))
                .await?;
        }
        let status = if self.decisions.blocked()
            || (self.agent == AgentStatus::Waiting && recovery == RecoveryState::Ready)
        {
            Status::Blocked
        } else if recovery != RecoveryState::Ready {
            Status::Failed
        } else if !matches!(self.agent, AgentStatus::Idle | AgentStatus::Error)
            || self.barrier
            || self.transcript.busy()
        {
            Status::Working
        } else if self.tasks.iter().any(|task| !task.returning()) {
            Status::ChildrenOnly
        } else if self.agent == AgentStatus::Error {
            Status::Failed
        } else {
            self.transcript.result
        };
        let mode = self.transcript.composer.mode();
        if self.published_mode != Some(mode) {
            self.published_mode = Some(mode);
            self.out.send(Event::InputMode(self.key, mode)).await?;
        }
        if self.status.replace(status) != Some(status) {
            // Deliver the last coalesced edits and reply before the UI closes its live card.
            if !matches!(status, Status::Working | Status::Blocked)
                && self.transcript.deadline.is_some()
                && EDIT_OVERVIEW.load(std::sync::atomic::Ordering::Relaxed)
            {
                self.flush().await?;
            }
            self.out.send(Event::State(self.key, status)).await?;
        }
        Ok(())
    }

    fn recovery_state(&self) -> RecoveryState {
        self.recovery.unwrap_or_else(|| {
            if self.transcript.blocked() {
                if self.binding.is_some() {
                    RecoveryState::NeedsEnd
                } else {
                    RecoveryState::CleanupUnconfirmed
                }
            } else {
                RecoveryState::Ready
            }
        })
    }

    fn end_fence(&self) -> Option<EndFence> {
        (self.control.controller
            && self.recovery.is_some()
            && matches!(self.origin, Origin::Local { .. }))
        .then_some(EndFence {
            generation: self.control.generation,
            binding: self.binding,
        })
    }

    async fn command(&mut self, subscription: &mut SessionClient, command: Command) -> Result<()> {
        if let Command::Resync(_, view) = command {
            if view == self.transcript.view() {
                let batch = self.batch(true);
                self.out.send(Event::Transcript(self.key, batch)).await?;
            }
            return Ok(());
        }
        if matches!(command, Command::Older(_)) {
            if self.history_remaining == 0 {
                self.history_remaining = HISTORY_BATCH;
            }
            return Ok(());
        }
        if matches!(command, Command::StopAssignment(..)) && self.uploading.is_some() {
            reject(
                &self.out,
                self.key,
                command,
                tr("请等待文件上传完成", "Wait for the upload to finish"),
            )
            .await;
            return Ok(());
        }
        if let Some(text) = self.uploading.take() {
            self.staging.shutdown().await;
            self.out
                .send(Event::Rejected(
                    self.key,
                    text,
                    tr("上传已取消，未发送", "Upload canceled. Not sent.").into(),
                    NoticeSource::Local,
                ))
                .await?;
        }
        let main_stop = matches!(command, Command::StopMain(_));
        let deciding = matches!(command, Command::Decide(..));
        let question = match &command {
            Command::AnswerQuestions(_, nonce, _) | Command::CancelQuestions(_, nonce) => {
                Some(*nonce)
            }
            _ => None,
        };
        let stopping = matches!(
            command,
            Command::StopAll(_)
                | Command::StopMain(_)
                | Command::StopAssignment(..)
                | Command::ForceEnd(..)
        );
        let failure_kind = if stopping {
            Kind::Stop
        } else {
            Kind::Transient
        };
        let prompt_edit = match &command {
            Command::SavePrompts(_, edit) => Some(edit.after.clone()),
            _ => None,
        };
        let permission_edit = matches!(
            command,
            Command::SetPermissionLevel(..) | Command::SetSessionPermission(..)
        );
        let blocked = if matches!(&command, Command::ForceEnd(_, fence) if self.end_fence() != Some(*fence))
        {
            Some(tr(
                "会话或控制权已变更，请重新确认",
                "Session or control changed. Confirm again.",
            ))
        } else if matches!(&self.origin, Origin::Visitor(mount) if !mount.live())
            || matches!(
                (&self.origin, &command),
                (Origin::Local { .. }, Command::RemoteSend(..))
                    | (
                        Origin::Visitor(_),
                        Command::SavePrompts(..)
                            | Command::SetPermissionLevel(..)
                            | Command::SetSessionPermission(..)
                            | Command::StopAssignment(..)
                            | Command::Btw(..)
                            | Command::Native(..)
                    )
            )
        {
            Some(tr(
                "当前主机不支持此请求",
                "Request unavailable on this host",
            ))
        } else if matches!(&command, Command::Send(_, text, ..) | Command::RemoteSend(_, text, ..) | Command::Native(_, text, ..) | Command::Btw(_, text) | Command::Edit(_, _, text) if text.len() > MAX_TEXT_BYTES)
        {
            Some(tr(
                "消息超过服务允许的长度，未发送",
                "Message exceeds server length limit. Not sent.",
            ))
        } else if matches!(&command,
            Command::Native(_, _, directory, _) | Command::StopAssignment(_, _, directory)
            if !self.native_available() || !Arc::ptr_eq(directory, &self.directory))
        {
            Some(tr(
                "命令目录或会话已切换，请重新确认",
                "Commands or session changed. Confirm again.",
            ))
        } else if matches!(&command, Command::Edit(_, target, _) | Command::RemoveQueued(_, target) if (matches!(command, Command::Edit(..)) && !target.entry.editable()) || !self.waiting.iter().any(|row| row.same_revision(target)))
        {
            Some(tr(
                "排队消息已变更，操作未执行",
                "Queued message changed. Action not applied.",
            ))
        } else if !self.control.controller && !matches!(command, Command::TakeControl(_)) {
            Some(tr(
                "当前只读，请先接管会话",
                "Read-only. Take control of this session first.",
            ))
        } else if self.main_stop.is_some() || (!main_stop && self.pending.is_some()) {
            Some(tr(
                "请等待上一个请求确认",
                "Wait for the previous request to be acknowledged.",
            ))
        } else {
            None
        };
        if let Some(reason) = blocked {
            reject(&self.out, self.key, command, reason).await;
            return Ok(());
        }
        let edit = matches!(command, Command::Edit(..));
        let mut text = None;
        let delivery = |requested| {
            if self.transcript.composer.mode().compacting() {
                PromptDelivery::AfterTurn
            } else {
                requested
            }
        };
        let mut uploads = Vec::new();
        let command = match command {
            Command::RemoteSend(key, body, files, route, delivery) => {
                use e_runtime::remote_resources::UploadKind;
                for (index, file) in files {
                    let kind = if file.image {
                        UploadKind::Image
                    } else if file.lines.is_some() {
                        UploadKind::Text
                    } else {
                        UploadKind::File
                    };
                    uploads.push((index, kind, file.upload_source()));
                }
                Command::Send(key, body, route, delivery)
            }
            other => other,
        };
        let action = match command {
            Command::Btw(_, original) => {
                let question = original
                    .trim_start()
                    .strip_prefix("/btw")
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                text = Some(original);
                Some(Action::Btw { question })
            }
            Command::Native(_, original, directory, requested) => {
                let action = match directory.action(
                    self.session.route.backend,
                    &original,
                    delivery(requested),
                ) {
                    Ok(action) => action,
                    Err(reason) => {
                        self.out
                            .send(Event::Rejected(
                                self.key,
                                original,
                                reason.into(),
                                NoticeSource::Local,
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                text = Some(original);
                Some(action)
            }
            Command::Send(_, original, route, requested) => {
                text = Some(original.clone());
                Some(Action::Submit {
                    text: original,
                    route,
                    delivery: delivery(requested),
                })
            }
            Command::Edit(_, target, replacement) => {
                text = Some(replacement.clone());
                Some(Action::EditQueuedPrompt {
                    submission: target.entry.id,
                    expected: target.entry.text.clone(),
                    text: replacement,
                })
            }
            Command::RemoveQueued(_, target) => Some(target.entry.withdrawal()),
            Command::WithdrawAll(_, review) => Some(Action::WithdrawAsap {
                submission: review.submission,
                confirmation: Some(review.token),
            }),
            Command::CancelChild(_, task) => {
                if !self.tasks.iter().any(|row| row.task == task) {
                    return Ok(());
                }
                Some(Action::CancelChild { task })
            }
            Command::DiscardCallback(_, task) => Some(Action::DiscardCallback { task }),
            Command::StopMain(_) => Some(Action::StopMain),
            Command::StopAssignment(_, task, _) => Some(Action::StopAssignment { task }),
            Command::StopAll(_) => Some(Action::StopAll),
            Command::ForceEnd(..) => Some(Action::ForceEnd),
            Command::ResumeCallbacks(_) => Some(Action::ResumeCallbacks),
            Command::Interrupt(_) => {
                // A dispatched prompt already owns a transcript row; a native steer
                // can also be Dispatched but stays queued until consumption.
                let mut queued = self.transcript.queue.iter().rev().filter(|entry| {
                    entry.display.is_none()
                        || entry.phase != e_runtime::shared_session::SubmissionPhase::Dispatched
                });
                Some(
                    queued
                        .clone()
                        .find(|entry| entry.delivery == PromptDelivery::Asap)
                        .or_else(|| queued.next())
                        .map_or(Action::Interrupt, |entry| entry.withdrawal()),
                )
            }
            Command::Rename(_, title) => Some(Action::Rename { title }),
            Command::TakeControl(_) => None,
            Command::AnswerQuestions(_, nonce, answers) => {
                self.decisions.answer_questions(nonce, Some(answers))
            }
            Command::CancelQuestions(_, nonce) => self.decisions.answer_questions(nonce, None),
            Command::SavePrompts(_, edit) => Some(Action::SavePrompts { edit }),
            Command::SetPermissionLevel(_, level) => Some(Action::SetPermissionLevel { level }),
            Command::SetSessionPermission(_, level) => Some(Action::SetSessionPermission { level }),
            Command::Decide(_, nonce, allow) => {
                let Some(action) = self.decisions.answer(nonce, allow) else {
                    reject(
                        &self.out,
                        self.key,
                        command,
                        tr("此请求已失效", "This request has expired"),
                    )
                    .await;
                    return Ok(());
                };
                Some(action)
            }
            _ => unreachable!(),
        };
        if let Some(nonce) = question.filter(|_| action.is_none()) {
            self.out
                .send(Event::QuestionsFailed(
                    self.key,
                    nonce,
                    tr("此请求已失效", "This request has expired").into(),
                ))
                .await?;
            return Ok(());
        }
        let cancel_trust = match &action {
            Some(Action::DecideWorkspaceTrust { key, trust: false }) => Some(key.submission),
            _ => None,
        };
        let ordinary = matches!(action, Some(Action::Submit { .. }));
        let intent = action.map_or(Intent::TakeControl, Intent::Act);
        if let Origin::Visitor(mount) = &self.origin
            && !uploads.is_empty()
        {
            self.uploading = text;
            self.staging
                .spawn(mount.stage_files(subscription, intent, uploads));
            return Ok(());
        }
        let takeover = matches!(intent, Intent::TakeControl);
        let PendingWrite { key, failure } =
            match PendingWrite::track(subscription.request(intent).await) {
                Ok(write) => write,
                Err(error) => {
                    let reason = tr(
                        "请求未发送，请检查会话状态",
                        "Request not sent. Check session state.",
                    );
                    let event = if takeover {
                        Event::TakeoverFailed(self.key, reason.into())
                    } else if prompt_edit.is_some() {
                        Event::Prompts(Err(reason.into()))
                    } else if permission_edit {
                        Event::local_error(None, reason)
                    } else if let Some(nonce) = question {
                        Event::QuestionsFailed(self.key, nonce, reason.into())
                    } else if deciding {
                        self.decisions.changed = true;
                        self.publish_state().await?;
                        Event::DecisionFailed(self.key, reason.into())
                    } else if edit {
                        Event::Edited(self.key, Err(reason.into()))
                    } else if let Some(text) = text {
                        Event::Rejected(
                            self.key,
                            text,
                            format!("{}: {error}", tr("请求未发送", "Request not sent")),
                            NoticeSource::Local,
                        )
                    } else {
                        Event::failure(NoticeSource::Local, failure_kind, Some(self.key), reason)
                    };
                    self.out.send(event).await?;
                    return Ok(());
                }
            };
        if deciding {
            self.decisions.sent();
        }
        let slot = if main_stop {
            &mut self.main_stop
        } else {
            &mut self.pending
        };
        *slot = Some(Request {
            ordinary,
            enqueue: None,
            cancel_trust,
            key,
            deciding,
            question,
            stopping,
            permission_edit,
            prompt_edit,
            text,
            takeover,
            edit,
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        Ok(())
    }

    async fn finish_upload(
        &mut self,
        subscription: &mut SessionClient,
        staged: Option<session_client::StagedFiles>,
    ) -> Result<()> {
        let text = self.uploading.take().context("missing upload owner")?;
        let result = match staged {
            Some(staged) if matches!(&self.origin, Origin::Visitor(mount) if mount.live()) => {
                subscription.commit_files(staged).await
            }
            _ => Err(SendError::Unsent(std::io::Error::other(
                "upload unavailable",
            ))),
        };
        let PendingWrite { key, failure } = match PendingWrite::track(result) {
            Ok(write) => write,
            Err(_) => {
                self.out
                    .send(Event::Rejected(
                        self.key,
                        text,
                        tr(
                            "附件上传失败或会话已切换，未发送",
                            "Attachment upload failed or session changed. Not sent.",
                        )
                        .into(),
                        NoticeSource::Local,
                    ))
                    .await?;
                return Ok(());
            }
        };
        self.pending = Some(Request {
            ordinary: true,
            enqueue: None,
            key,
            text: Some(text),
            deciding: false,
            question: None,
            stopping: false,
            takeover: false,
            edit: false,
            permission_edit: false,
            prompt_edit: None,
            cancel_trust: None,
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        Ok(())
    }

    async fn history(
        &mut self,
        entries: Vec<e_runtime::shared_session::HistoryEntry>,
        older: bool,
    ) {
        use e_runtime::shared_session::HistoryFact;
        let Origin::Local { snapshots, bot, .. } = &self.origin else {
            self.transcript.history(entries, older);
            return;
        };
        let mut failed = Vec::new();
        let inspection = Inspection::new(Some(snapshots.to_path_buf()));
        // A wire page can split a run. Keep only the unconsumed observations.
        for entry in entries.iter().rev() {
            let (HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. }) =
                &entry.fact
            else {
                continue;
            };
            if *bot && facts.status == e_runtime::shared_session::ToolStatus::Failed {
                failed.push(entry.sequence);
            }
            if !self.history_times.contains_key(&entry.sequence)
                && let Ok(times) = inspection
                    .tool_durations(&self.session.id, entry.sequence)
                    .await
            {
                self.history_times.extend(times);
            }
        }
        let first = entries.first().map(|entry| entry.sequence);
        self.transcript
            .history_with_durations(entries, older, |seq| {
                self.history_times.get(&seq).copied().flatten()
            });
        if !failed.is_empty()
            && let Ok(tails) = inspection.bot_tool_tails(&self.session.id, failed).await
        {
            self.transcript.restore_bot_failures(tails).await;
        }
        if !older {
            self.history_times.clear();
        } else if let Some(first) = first {
            self.history_times.retain(|seq, _| *seq < first);
        }
    }

    async fn inbound(&mut self, message: ServerMessage) -> Result<()> {
        match message {
            ServerMessage::History { before, entries } => {
                self.history_remaining = self.history_remaining.saturating_sub(entries.len());
                self.history(entries, before.is_some()).await;
            }
            ServerMessage::HistoryUnavailable { busy, .. } => {
                self.history_remaining = 0;
                let message = if busy {
                    tr(
                        "历史加载繁忙，请稍后向上滚动重试",
                        "History is busy. Scroll up to retry later.",
                    )
                } else {
                    tr(
                        "无法加载更早的消息，向上滚动重试",
                        "Could not load earlier messages. Scroll up to retry.",
                    )
                };
                self.out
                    .send(Event::failure(
                        NoticeSource::Service,
                        Kind::Transient,
                        Some(self.key),
                        message,
                    ))
                    .await?;
            }
            ServerMessage::Update { update, .. } => {
                self.update(update).await?;
            }
            ServerMessage::WithdrawalRequired { review, .. } => {
                self.pending.take().context("missing withdrawal request")?;
                if self.main_stop.is_none() {
                    self.out
                        .send(Event::ConfirmWithdrawal(self.key, review))
                        .await?;
                }
            }
            ServerMessage::WorkspaceTrustRequired { review } => {
                self.decisions.workspace_trust(review)
            }
            ServerMessage::WorkspaceTrustWithdrawn { key } => {
                self.decisions.withdraw_workspace_trust(key)
            }
            ServerMessage::Reply { error, .. } => {
                let request = self.pending.take().context("missing desktop request")?;
                if request.deciding && error.is_some() {
                    self.decisions.changed = true;
                }
                if let Some(settings) = request.prompt_edit {
                    self.out
                        .send(Event::Prompts(error.map_or(Ok(settings), Err)))
                        .await?;
                } else if request.permission_edit {
                    if let Some(error) = error {
                        self.out
                            .send(Event::failure(
                                NoticeSource::Service,
                                Kind::Transient,
                                None,
                                error,
                            ))
                            .await?;
                    }
                } else if request.edit {
                    let result = match error {
                        Some(error) => Err(error),
                        None => Ok(request.text.context("Missing edited text")?),
                    };
                    self.out.send(Event::Edited(self.key, result)).await?;
                } else if let Some(error) = error {
                    let event = match request.text {
                        Some(text) => Event::Rejected(self.key, text, error, NoticeSource::Service),
                        None if request.takeover => Event::TakeoverFailed(self.key, error),
                        None if let Some(nonce) = request.question => {
                            Event::QuestionsFailed(self.key, nonce, error)
                        }
                        None if request.deciding => {
                            self.publish_state().await?;
                            Event::DecisionFailed(self.key, error)
                        }
                        None => Event::failure(
                            NoticeSource::Service,
                            if request.stopping {
                                Kind::Stop
                            } else {
                                Kind::Transient
                            },
                            Some(self.key),
                            error,
                        ),
                    };
                    self.out.send(event).await?;
                } else if let Some(id) = request.cancel_trust {
                    if let Some(text) = self.transcript.cancel_trust(id) {
                        self.out.send(Event::TrustCanceled(self.key, text)).await?;
                    }
                } else if request.text.is_some() {
                    let submission = request.enqueue.as_ref().map(|(id, _)| *id);
                    self.out.send(Event::Accepted(self.key, submission)).await?;
                }
                if let Some((_, entries)) = request.enqueue {
                    self.transcript.submissions(entries);
                    self.publish_queue().await?;
                }
            }
            _ => bail!(tr("意外的会话消息", "Unexpected session message")),
        }
        Ok(())
    }

    async fn publish_enqueue(&mut self) -> Result<()> {
        if let Some((_, entries)) = self.pending.as_mut().and_then(|r| r.enqueue.take()) {
            self.transcript.submissions(entries);
            self.publish_queue().await?;
        }
        Ok(())
    }

    async fn update(&mut self, update: Update) -> Result<()> {
        let key = self.key;
        match update {
            Update::Control(control) => {
                if control.generation != self.control.generation {
                    self.decisions.control_changed();
                }
                if control.controller != self.control.controller {
                    self.out
                        .send(Event::Control(key, control.controller))
                        .await?;
                }
                let changed = self.control.generation != control.generation
                    || self.control.controller != control.controller;
                self.control = control;
                if changed {
                    self.renew_directory().await?;
                }
            }
            Update::Binding(binding) => {
                if self.binding != binding {
                    self.binding = binding;
                    self.context_window = None;
                    self.usage = None;
                    self.directory = Arc::default();
                    self.publish_directory().await?;
                    self.agent = AgentStatus::Idle;
                    self.barrier = false;
                    self.decisions.retire_parent();
                    self.transcript.rebind(binding);
                    self.out.send(Event::ModelProgress(key, None)).await?;
                }
            }
            Update::Route(route) => {
                let switched = self.session.route.backend != route.backend;
                self.session.route = route.clone();
                if switched {
                    self.directory = Arc::default();
                    self.publish_directory().await?;
                }
                self.out.send(Event::Route(key, route)).await?;
            }
            Update::WorktreeCount(count) => {
                self.session.worktree_count = count;
                self.out.send(Event::WorktreeCount(key, count)).await?;
            }
            Update::Title(title) => {
                self.session.title.clone_from(&title);
                self.out.send(Event::Title(key, title)).await?;
            }
            Update::Permissions(value) => {
                self.out.send(Event::SessionPermissions(key, value)).await?
            }
            Update::Workspace(cwd) => {
                if matches!(self.origin, Origin::Visitor(_)) {
                    return Ok(());
                }
                self.session.cwd = cwd;
                self.out
                    .send(Event::Attached(key, self.session.clone()))
                    .await?;
            }
            Update::BotDispatch { sequence, link } => self.transcript.bot_dispatch(sequence, link),
            Update::Btw { sequence, exchange } => self.transcript.btw(sequence, exchange),
            Update::Agent(event) => self.agent_event(event).await?,
            Update::SubmissionEcho { submission, record } => {
                self.publish_enqueue().await?;
                self.transcript.echo(submission, record)
            }
            Update::Submissions(entries) => {
                self.publish_enqueue().await?;
                // The actor broadcasts the insertion before replying, without scheduling
                // another submission in between. Bind only on the private success reply.
                if let Some(request) = self.pending.as_mut().filter(|r| r.ordinary)
                    && let Some(entry) = entries.iter().find(|e| {
                        e.phase == SubmissionPhase::Queued
                            && e.record.is_none()
                            && !self.transcript.queue.iter().any(|old| old.id == e.id)
                    })
                {
                    request.enqueue = Some((entry.id, entries));
                } else {
                    self.transcript.submissions(entries);
                    self.publish_queue().await?;
                }
            }
            Update::SessionCreated(_) => (),
            Update::Notice(message)
                if message == e_runtime::shared_session::LOCAL_COMPACT_NOTICE =>
            {
                self.transcript.notice(
                    tr(
                        "已保存本地压缩边界。下次发送时将启用新上下文，原始记录仍可查看。",
                        e_runtime::shared_session::LOCAL_COMPACT_NOTICE,
                    )
                    .into(),
                )
            }
            Update::ContextRecovery(recovery) => self
                .transcript
                .notice(crate::i18n::context_recovery(recovery)),
            Update::Notice(message) => self.transcript.notice(message),
            Update::Failure(message) => self.failure(message),
            Update::ChildDecisions(decisions) => self.decisions.children(decisions),
            Update::ChildTask(task) => {
                if let Some(old) = self.tasks.iter_mut().find(|old| old.task == task.task) {
                    *old = task;
                } else {
                    self.tasks.push(task);
                }
                self.tasks_changed = true;
            }
            Update::CallbacksPaused(paused) => {
                self.out
                    .send(Event::CallbacksPaused(self.key, paused))
                    .await?;
            }
            Update::ChildSettled {
                task,
                finished_unix_ms,
                ..
            } => {
                if finished_unix_ms.is_some() {
                    if let Some(row) = self.tasks.iter_mut().find(|row| row.task == task) {
                        row.finished_unix_ms = finished_unix_ms;
                        row.retrying = false;
                    }
                } else {
                    self.tasks.retain(|row| row.task != task);
                }
                self.tasks_changed = true;
            }
            Update::CallbackEntered(results) => {
                let returned: Vec<_> = results.iter().map(|result| result.task.clone()).collect();
                let entered = self.transcript.callback(results, &self.tasks);
                self.tasks.retain(|row| !returned.contains(&row.task));
                let rows = self.child_rows();
                let batch = self.batch(false);
                self.out
                    .send(Event::Responding(key, self.transcript.responding()))
                    .await?;
                self.out
                    .send(Event::Callback(key, rows, batch, entered))
                    .await?;
                self.tasks_changed = false;
            }
            Update::CallbackSilence { remove, add } => {
                self.transcript.callback_silence(remove, add)
            }
            Update::CallbackDiscarded(tasks) => {
                self.tasks.retain(|row| !tasks.contains(&row.task));
                self.tasks_changed = true;
            }
        }
        Ok(())
    }

    fn failure(&mut self, message: String) {
        if !self.transcript.reports_failure(&message) {
            self.transcript
                .failure(crate::i18n::session_failure(&message).into_owned());
        }
    }

    async fn agent_event(&mut self, event: AgentEvent) -> Result<()> {
        self.transcript.composer.observe_live(&event);
        match event {
            AgentEvent::Session(SessionEvent::Attached(session)) => {
                if session.status == AgentStatus::Running {
                    self.transcript.running();
                }
                self.agent = session.status;
                self.decisions.session = Some(session.id);
            }
            AgentEvent::Session(SessionEvent::Status(status)) => {
                match status {
                    AgentStatus::Running => self.transcript.running(),
                    AgentStatus::Idle | AgentStatus::Error => self.transcript.idle(),
                    _ => {}
                }
                self.agent = status;
            }
            AgentEvent::Session(SessionEvent::ControlPending(pending)) => self.barrier = pending,
            AgentEvent::Session(SessionEvent::ExtensionStatus { key, text }) => {
                if key == e_runtime::agent::progress::KEY
                    && self.session.route.backend == e_runtime::BackendId::Claude
                {
                    let progress = text
                        .as_deref()
                        .and_then(e_runtime::agent::progress::Progress::parse);
                    self.out
                        .send(Event::ModelProgress(self.key, progress))
                        .await?;
                } else if key == ObservationStatus::KEY {
                    if matches!(self.origin, Origin::Local { .. })
                        && let Some(status) = ObservationStatus::from_status(text.as_deref())
                    {
                        if status.is_preview_omission() {
                            self.transcript.preview_unavailable();
                        } else {
                            self.transcript
                                .extension(key, transcript::observation(status));
                        }
                    }
                } else if key == RecoveryState::KEY {
                    let recovery = RecoveryState::from_status(text.as_deref());
                    self.recovery = Some(recovery);
                    let guide = (recovery == RecoveryState::FreshSend
                        && !self.transcript.has_uncertain_delivery())
                    .then(|| {
                        tr(
                            "队列已暂停。发送新消息即可沿用当前会话的历史继续。",
                            "Queued work is paused. Send a new message to continue with this history.",
                        )
                        .into()
                    });
                    self.transcript.extension(key, guide);
                } else {
                    self.transcript.extension(key, text);
                }
            }
            AgentEvent::Session(SessionEvent::Title(title)) => {
                self.session.title = title;
                self.out
                    .send(Event::Attached(self.key, self.session.clone()))
                    .await?;
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                match &record.fact {
                    TimelineFact::AssistantChunk {
                        usage: Some(sample),
                        ..
                    }
                    | TimelineFact::AssistantMessage {
                        usage: Some(sample),
                        ..
                    } if *sample != TokenUsage::default() => {
                        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
                        crate::acceptance::usage(self.key, *sample);
                        self.usage = Some(*sample);
                    }
                    TimelineFact::CompactionFinished { error: None, .. }
                    | TimelineFact::AutoCompactionFinished { error: None, .. } => self.usage = None,
                    _ => {}
                }
                if let Some(sequence) = self.transcript.append_local(record).await {
                    self.flush().await?;
                    self.out.send(Event::BotReply(self.key, sequence)).await?;
                }
            }
            AgentEvent::Catalog(CatalogEvent::Commands(commands)) => {
                Arc::make_mut(&mut self.directory).commands = commands;
                self.publish_directory().await?;
            }
            AgentEvent::Catalog(CatalogEvent::Skills(skills)) => {
                Arc::make_mut(&mut self.directory).skills = skills;
                self.publish_directory().await?;
            }
            AgentEvent::Catalog(CatalogEvent::Models { providers, current }) => {
                self.context_window = current
                    .as_ref()
                    .or(self.session.route.model.as_ref())
                    .and_then(|model| {
                        providers
                            .iter()
                            .find(|p| p.id == model.provider)?
                            .models
                            .iter()
                            .find(|m| m.id == model.model)?
                            .context_window
                            .filter(|n| *n > 0)
                    });
                if let Origin::Local { models, .. } = &self.origin {
                    models
                        .send((self.session.route.backend, providers, current))
                        .await?;
                }
            }
            AgentEvent::Interaction(InteractionEvent::Error { message, .. }) => {
                self.failure(message)
            }
            AgentEvent::Interaction(InteractionEvent::CommandResult { outcome, text, .. }) => {
                match outcome.as_str() {
                    "unconfirmed" => self.failure(
                        tr(
                            "命令是否结束尚未确认，后续请求仍在等待",
                            "Command completion unconfirmed. Later requests are waiting.",
                        )
                        .into(),
                    ),
                    "error" => self.failure(
                        text.unwrap_or_else(|| tr("命令执行失败", "Command failed").into()),
                    ),
                    _ => {
                        if let Some(text) = text {
                            self.transcript.notice(text);
                        }
                    }
                }
            }
            AgentEvent::Interaction(event) => {
                self.decisions
                    .observe(event, self.binding, self.session.route.backend)?
            }
            // Native history and editor replacements do not own shared history or a private draft.
            _ => {}
        }
        Ok(())
    }
}
