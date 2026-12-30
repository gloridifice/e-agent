//! Debug-only automation for an isolated local service. No listener or input injection.
use crate::{desktop::Desktop, port::Item, ui::Menu};
use anyhow::{Context, Result, ensure};
use e_runtime::{AgentSettings, BackendId};
use e_server::{
    model_probes::{ModelProbes, installed_agents},
    storage::{CatalogRefresh, Inspection, RecordContent},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use windows_sys::Win32::System::{JobObjects::*, Threading::GetCurrentProcess};
use yummy_gpui::kit::App;

fn own_process_tree() -> Result<()> {
    // The non-inheritable handle must stay open until process exit, including abnormal exit.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if job.is_null()
            || SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

fn registrations() -> Result<e_runtime::AgentRegistry> {
    let path = crate::settings::config_dir()
        .context("config root")?
        .join("config.toml");
    Ok(match fs::read_to_string(path) {
        Ok(source) => {
            toml::from_str::<AgentSettings>(&source)
                .map_err(|_| anyhow::anyhow!("invalid agent settings"))?
                .agents
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(e.into()),
    })
}

fn models(providers: &[e_runtime::agent::ModelProvider]) -> Vec<Value> {
    let mut rows = Vec::new();
    for provider in providers {
        for model in &provider.models {
            let efforts: Vec<_> = model
                .reasoning
                .iter()
                .flat_map(|r| r.efforts.iter().map(|e| &e.id))
                .collect();
            rows.push(json!({"provider":provider.id,"model":model.id,"name":model.name,"efforts":efforts}));
        }
    }
    rows
}

#[tokio::main(flavor = "current_thread")]
pub async fn inspect_model() -> Result<()> {
    own_process_tree()?;
    e_server::storage::initialize_environment()?;
    let (route, switch_to, cursor_workspace): (
        e_runtime::shared_session::Route,
        Option<e_runtime::agent::ModelSelection>,
        Option<PathBuf>,
    ) = serde_json::from_reader(std::io::stdin())?;
    let agents = registrations()?;
    let backend = route.backend;
    ensure!(agents.contains(backend), "disabled agent");
    ensure!(
        cursor_workspace
            .as_ref()
            .is_none_or(|p| route.backend == BackendId::Cursor && p.is_absolute() && p.is_dir()),
        "invalid Cursor workspace"
    );
    let temp = tempfile::tempdir()?;
    let voxel = (env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("voxel"))
        .then(|| env::var_os("EAGENT_VOXEL_WORKSPACE").map(PathBuf::from))
        .flatten();
    if let Some(workspace) = voxel.as_deref() {
        ensure!(
            cursor_workspace.is_none()
                && env::var_os("EAGENT_VOXEL_IDLE_DIR").as_deref()
                    == workspace.parent().map(Path::as_os_str),
            "inspect only the separately allocated idle QA directory"
        );
        case_root(workspace)?;
        ensure!(
            workspace.read_dir()?.next().is_none(),
            "inspect only an empty QA workspace"
        );
    }
    let cwd = voxel
        .as_deref()
        .or(cursor_workspace.as_deref())
        .unwrap_or(temp.path());
    let result = match e_server::acceptance::inspect_session(cwd, route, switch_to).await {
        Ok(observed) => {
            let mut data = json!({"models":models(&observed.providers),"current":observed.current,"switched":observed.switched});
            if voxel.is_some() {
                data["applicationTools"] = json!(observed.application_tools);
                data["playwrightTools"] = json!(observed.playwright_tools);
            }
            if backend == BackendId::Dsh && !observed.providers.is_empty() {
                let state = Some(temp.path().join("state"));
                CatalogRefresh::new(state.clone())
                    .save(backend, &observed.providers)
                    .await?;
                let mut published = Vec::new();
                for (route, efforts) in
                    crate::live::picker_models(&Inspection::new(state), agents).await?
                {
                    if route.backend == backend
                        && let Some(model) = route.model
                    {
                        published.push(json!({"provider":model.provider,"model":model.model,"efforts":efforts}));
                    }
                }
                data["mountedPicker"] = json!(published);
            }
            data
        }
        Err(reason) => json!({"error":reason}),
    };
    println!("{result}");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
pub async fn inventory(probe: bool) -> Result<()> {
    own_process_tree()?;
    e_server::storage::initialize_environment()?;
    let mut agents = registrations()?;
    e_runtime::platform::prepare_search_path().await;
    let installed = installed_agents();
    let mut rows = json!({});
    for id in BackendId::ALL {
        let found = installed.contains(&id);
        let enabled = agents.contains(id);
        let status = if !enabled {
            "disabled"
        } else if !found {
            "missing"
        } else if !probe {
            "installed"
        } else {
            "pending"
        };
        rows[id.name()] = json!({"installed":found,"enabled":enabled,"status":status,"models":[]});
        agents.set(id, enabled && found && probe);
    }
    let cwd = tempfile::tempdir()?;
    let state = Some(cwd.path().join("state"));
    let catalog = CatalogRefresh::new(state.clone());
    let mut probes = ModelProbes::for_desktop(&agents, cwd.path().into());
    while let Some((id, result)) = probes.next().await {
        let row = &mut rows[id.name()];
        match result {
            Ok(providers) => {
                row["discovered"] = json!(models(&providers));
                row["status"] = json!("empty");
                if !providers.is_empty() && catalog.save(id, &providers).await.is_err() {
                    row["status"] = json!("failed");
                    row["reason"] = json!("catalog storage");
                }
            }
            Err(err) => {
                row["status"] = json!("failed");
                row["reason"] = json!(format!("{:?}", err.kind));
            }
        }
    }
    if probe {
        for (route, efforts) in crate::live::picker_models(&Inspection::new(state), agents).await? {
            let row = &mut rows[route.backend.name()];
            if let Some(model) = route.model
                && row["status"] != "failed"
            {
                row["models"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"provider":model.provider,"model":model.model,"efforts":efforts}));
                row["status"] = json!("ready");
            }
        }
    }
    println!("{rows}");
    Ok(())
}

fn case_root(cwd: &Path) -> Result<&Path> {
    let root = cwd.parent().context("case root")?;
    ensure!(
        (cwd.ends_with("work")
            || (cwd.ends_with("driver")
                && env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("voxel")))
            && root
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("e-desktop-case-"))
            && root.canonicalize()?.parent() == Some(env::temp_dir().canonicalize()?.as_path())
            && cwd.canonicalize()?.parent() == Some(root.canonicalize()?.as_path())
            && env::var_os("EAGENT_CONFIG_DIR").map(PathBuf::from) == Some(root.join("config")),
        "expected disposable case directory"
    );
    Ok(root)
}

static VOXEL_WORKSPACE: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> =
    std::sync::OnceLock::new();
static VOXEL_EVENTS: std::sync::OnceLock<std::sync::Mutex<(fs::File, std::time::Instant)>> =
    std::sync::OnceLock::new();

pub fn voxel_folder() -> Option<PathBuf> {
    let chosen = VOXEL_WORKSPACE
        .get()?
        .lock()
        .expect("voxel workspace")
        .take();
    if chosen.is_some() {
        voxel_event("folder_picked", ());
    }
    chosen
}

fn voxel_event<T: serde::Serialize>(event: &str, data: T) {
    use std::io::Write;
    if let Some(log) = VOXEL_EVENTS.get() {
        let (file, start) = &mut *log.lock().expect("voxel Desktop audit");
        writeln!(
            file,
            "{}",
            json!({"event":event,"ms":start.elapsed().as_millis(),"data":data})
        )
        .expect("write voxel Desktop audit");
    }
}

pub fn desktop_event(event: &crate::port::Event) {
    use crate::port::Event::*;
    match event {
        Decision(k, d) => voxel_event(
            if d.is_some() {
                "decision"
            } else {
                "decision_withdrawn"
            },
            k,
        ),
        Notification(n) if n.level == crate::notifications::Level::Error => {
            voxel_event("error", ())
        }
        DecisionUnknown(k, _)
        | DecisionFailed(k, _)
        | TakeoverFailed(k, _)
        | TrustCanceled(k, _)
        | Disconnected(k, _)
        | DeliveryUnknown(k, _, _)
        | Rejected(k, _, _, _) => voxel_event("error", k),
        _ => (),
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn prepare(cwd: &Path) -> Result<PathBuf> {
    own_process_tree()?;
    let root = case_root(cwd)?;
    let policy = e_server::acceptance::Policy::load()?;
    if env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("voxel") {
        let workspace = root.join("work");
        ensure!(
            cwd.ends_with("driver")
                && workspace.canonicalize()?.parent() == Some(root.canonicalize()?.as_path())
                && workspace.read_dir()?.next().is_none(),
            "voxel workspace is not empty or isolated"
        );
        VOXEL_WORKSPACE
            .set(std::sync::Mutex::new(Some(workspace)))
            .expect("one voxel folder");
        VOXEL_EVENTS
            .set(std::sync::Mutex::new((
                fs::File::create_new(root.join("desktop.jsonl"))?,
                std::time::Instant::now(),
            )))
            .expect("one voxel audit");
    }
    let state = root.join("state");
    let config_dir = root.join("config");
    if env::var("EAGENT_ACCEPTANCE_REOPEN").as_deref() == Ok("1") {
        ensure!(
            env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("offline")
                && root.join("admissions.jsonl").is_file()
                && !root.join("admissions-reopen.jsonl").try_exists()?
                && state.canonicalize()?.parent() == Some(root.canonicalize()?.as_path())
                && config_dir.canonicalize()?.parent() == Some(root.canonicalize()?.as_path())
                && config_dir.join("config.toml").is_file(),
            "expected a previously exercised offline case"
        );
        return Ok(state);
    }
    ensure!(
        !state.try_exists()? && !config_dir.try_exists()?,
        "case root already used"
    );
    e_server::storage::ensure_private_directory(&state)?;
    e_server::storage::ensure_private_directory(&config_dir)?;
    let catalog = CatalogRefresh::new(Some(state.clone()));
    let mut scopes = Vec::new();
    let mut enabled = Vec::new();
    for route in &policy.sends {
        let id = route.backend;
        if enabled.contains(&id) {
            continue;
        }
        enabled.push(id);
        let Some(model) = &route.model else { continue };
        let letter = id.name().chars().next().unwrap();
        let letter = match id {
            BackendId::Claude => 'l',
            BackendId::Cursor => 'u',
            _ => letter,
        };
        let mut scope = json!({"backend":id,"model_marks":[{"letter":letter,"model":model.model,"provider":model.provider}]});
        let mut descriptor = json!({"id":model.model,"name":model.model});
        if let Some(effort) = &model.reasoning_effort {
            scope["model_default_efforts"] =
                json!([{"provider":model.provider,"model":model.model,"effort":effort}]);
            descriptor["reasoning"] = json!({"efforts":[{"id":effort,"name":effort}]});
        }
        let provider = serde_json::from_value(
            json!({"id":model.provider,"name":model.provider,"models":[descriptor]}),
        )?;
        catalog.save(id, &[provider]).await?;
        scopes.push(scope);
    }
    let disabled: Vec<_> = BackendId::ALL
        .into_iter()
        .filter(|id| !enabled.contains(id))
        .collect();
    let level = if env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("offline") {
        "full"
    } else {
        "manual"
    };
    let config = json!({"agents":{"disabled":disabled},"runtime_models":scopes,"permissions":{"level":level}});
    fs::write(root.join("config/config.toml"), toml::to_string(&config)?)?;
    Ok(state)
}

#[tokio::main(flavor = "current_thread")]
pub async fn ledger(closed: bool) -> Result<()> {
    let cwd = env::current_dir()?;
    let inspection = Inspection::new(Some(case_root(&cwd)?.join("state")));
    let mut tasks = Vec::new();
    let mut conversations = Vec::new();
    let recent = inspection.recent().await?;
    for info in inspection.list(None).await?.into_iter().take(8) {
        let backend = recent
            .iter()
            .find(|r| r.id == info.id)
            .and_then(|r| r.last_bound_agent.as_deref());
        let mut row = json!({"id":info.id,"bound":info.active_binding.is_some(),"backend":backend});
        if closed {
            let page = inspection
                .history(info.id.clone())
                .await?
                .page(Default::default())
                .await?;
            row["independent"] = json!(page.records.iter().any(|(_,r)| matches!(&r.content, RecordContent::Assistant {text, ..} if text.trim()=="QA_INDEPENDENT")));
            row["toolCount"] = json!(
                page.records
                    .iter()
                    .filter(|(_, r)| matches!(&r.content, RecordContent::ToolSummary { .. }))
                    .count()
            );
        }
        conversations.push(row);
        for task in inspection
            .task_list(info.id.clone())
            .await?
            .into_iter()
            .take(8)
        {
            let details = inspection
                .task_details(info.id.clone(), task.id.clone())
                .await?
                .context("missing task")?;
            let command = task
                .result_summary
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok());
            let mut row = json!({
                "agent":task.target_agent,"state":task.child_state,"delivery":task.delivery_state,
                "history":details.history?.map_or(0, |h| h.entries.len()),
                "childMarker":task.result_summary.as_deref().is_some_and(|text| text.contains("QA_CHILD_OK"))
            });
            if task.target_agent == "command" {
                let summary = command.unwrap_or_default();
                row["exit"] = json!(summary["exit_code"].as_i64());
                row["logMarker"] = json!(
                    summary["output"]
                        .as_str()
                        .is_some_and(|s| s.contains("QA_COMMAND_"))
                );
                row["timeout"] = json!(task.error_reason.as_deref() == Some("Timed out"));
            }
            tasks.push(row);
        }
    }
    println!("{}", json!({"tasks":tasks,"conversations":conversations}));
    Ok(())
}

static LAST_USAGE: std::sync::Mutex<Option<(crate::port::Key, e_runtime::agent::TokenUsage)>> =
    std::sync::Mutex::new(None);

pub fn usage(key: crate::port::Key, sample: e_runtime::agent::TokenUsage) {
    *LAST_USAGE.lock().expect("usage sample") = Some((key, sample));
}

static DENY_BUTTON: std::sync::Mutex<Option<(crate::port::Key, u64, [f32; 2])>> =
    std::sync::Mutex::new(None);

pub fn deny_button(key: crate::port::Key, nonce: u64, center: [f32; 2]) {
    *DENY_BUTTON.lock().expect("acceptance button") = Some((key, nonce, center));
}

pub fn observe(d: &Desktop, cx: &App) -> Value {
    let tab = d.layout.dock(d.layout.focused()).and_then(|dock| {
        let i = dock.tabs.iter().position(|k| *k == d.current)?;
        let center = d.tab_scroll.get(&dock.id)?.bounds_for_item(i)?.center();
        Some([f32::from(center.x), f32::from(center.y)])
    });
    let mut state = json!({
        "ok":true,"key":d.current,"tab":tab,"menu":d.menu.is_some(),
        "models":matches!(d.menu, Some((Menu::Models(_),_))),
        "modelFocus": d.picker.focused,
        "marks":d.marks,"error":d.toasts.visible().any(|toast| toast.notice.level == crate::notifications::Level::Error),"chats":d.chats.len()
    });
    if let Some(c) = d.chats.get(&d.current) {
        let s = &c.session;
        state["lastUsage"] = json!(
            LAST_USAGE
                .lock()
                .expect("usage sample")
                .filter(|(k, _)| *k == d.current)
                .map(|(_, u)| u)
        );
        let mut tools = Vec::new();
        let mut answers = Vec::new();
        let mut results = Vec::new();
        for item in c.transcript.items.iter().rev().take(64) {
            match item {
                Item::Answer(a) if !a.unfinished => answers.push(a.text.chars().take(256).collect::<String>()),
                Item::Tool { label, detail, .. } => tools.push(json!({
                    "label":label.split_whitespace().next().unwrap_or("").chars().take(40).collect::<String>(),
                    "op":detail.facts.operation.map(|o| o.key()),"success":detail.succeeded
                })),
                Item::ChildResult{succeeded,..} => results.push(*succeeded),
                _=>{}
            }
        }
        let deny = s.decision.as_ref().and_then(|(nonce, _)| {
            DENY_BUTTON
                .lock()
                .expect("acceptance button")
                .filter(|(key, id, _)| *key == d.current && id == nonce)
                .map(|(_, _, point)| point)
        });
        state["chat"] = json!({
            "id":s.info.id,"route":s.info.route,"selection":c.route(),"busy":c.busy(),
            "cwd":s.info.cwd,"permissions":s.permissions,
            "connected":s.connected,"controller":s.controller,"decision":s.decision.is_some(),"deny":deny,
            "failure":s.status == crate::port::Status::Failed || s.connection_error.is_some() || s.decision_error.is_some() || s.decision_warning.is_some()
                || c.composer.delivery_warning.is_some()
                || c.composer.feedback.as_ref().is_some_and(|feedback| feedback.notice.level == crate::notifications::Level::Error && feedback.active(std::time::Instant::now())),
            "status":s.status,"children":s.children.len(),
            "queued":s.waiting.len(),"paused":s.callbacks_paused,"responding":s.responding,
            "phase":s.waiting.first().map(|q| q.entry.phase),"atEnd":c.viewport.at_end(),
            "queuedRoute":s.waiting.first().map(|q| &q.entry.route),
            "codexRejected":c.transcript.items.iter().rev().take(4).any(|i| matches!(i, Item::Failure { text, .. } if text.contains("Codex") && text.contains("executable"))),
            "draft":c.input_editor().map(|e| e.read(cx).value().chars().take(256).collect::<String>()),
            "answers":answers,"tools":tools,"results":results,
            "preview":c.selected_index(),"collapsed":c.panels_collapsed()
        });
    }
    state
}
