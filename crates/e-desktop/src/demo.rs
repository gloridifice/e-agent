mod bots;
mod devices;
mod gallery;
mod statistics;

use crate::{i18n::tr, live::Preferences, port::*};
use e_runtime::{
    BackendId,
    agent::{CommandDescriptor, ModelSelection, Skill},
    shared_session::{Action, ChildTaskStatus, Route},
};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};

pub fn answer<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Answer, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Reply {
        Plain(String),
        Timed { text: String, completed: String },
    }
    Ok(match Reply::deserialize(input)? {
        Reply::Plain(text) => text.into(),
        Reply::Timed { text, completed } => Answer {
            completed: Some(completed),
            ..text.into()
        },
    })
}

pub fn tool_detail<'de, D: serde::Deserializer<'de>>(input: D) -> Result<ToolDetail, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Detail {
        Plain(String),
        Read { path: String, text: String },
        Edit { path: String, diff: String },
    }
    Ok(match Detail::deserialize(input)? {
        Detail::Plain(text) => text.into(),
        Detail::Edit { path, diff } => {
            use e_runtime::tool_observation::Operation;
            let mut detail = ToolDetail {
                succeeded: true,
                ..Default::default()
            };
            detail.facts.operation = Some(Operation::Edit);
            detail.facts.kind = Operation::Edit.kind();
            detail.facts.status = e_runtime::shared_session::ToolStatus::Completed;
            detail.push(Section::Diff { path, start: 1 }, &diff);
            detail
        }
        Detail::Read { path, text } => {
            use e_runtime::{
                agent::ActivityState,
                tool_observation::{Targets, ToolCall},
            };
            let call = ToolCall::Read {
                targets: Targets::one(Some(&path)),
                view: false,
            };
            let mut detail = crate::live::snapshot_detail(vec![
                call.invoke("demo", ActivityState::Success).fact(),
            ]);
            detail.push(detail.result.clone(), &text);
            detail
        }
    })
}

fn activity_timing<'de, D: serde::Deserializer<'de>>(input: D) -> Result<ActivityTiming, D::Error> {
    #[derive(Deserialize)]
    enum Timing {
        Running,
        Finished(u64),
    }
    Ok(match Timing::deserialize(input)? {
        Timing::Running => ActivityTiming::Running(std::time::Instant::now()),
        Timing::Finished(ms) => ActivityTiming::Finished(Duration::from_millis(ms)),
    })
}

fn thought<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Thought, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Reasoning {
        Plain(String),
        Timed {
            text: String,
            #[serde(deserialize_with = "activity_timing")]
            timing: ActivityTiming,
        },
    }
    Ok(match Reasoning::deserialize(input)? {
        Reasoning::Plain(text) => text.into(),
        Reasoning::Timed { text, timing } => Thought { text, timing },
    })
}

fn fixture_items<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<Item>, D::Error> {
    #[derive(Deserialize)]
    #[serde(remote = "Item")]
    enum Row {
        BotDispatch(e_runtime::bot::SessionLink),
        Btw(e_runtime::shared_session::BtwExchange),
        User(String),
        Skill {
            name: String,
            message: String,
            original: String,
        },
        Answer(#[serde(deserialize_with = "answer")] Answer),
        Thinking(#[serde(deserialize_with = "thought")] Thought),
        Tool {
            label: String,
            #[serde(deserialize_with = "tool_detail")]
            detail: ToolDetail,
            #[serde(skip)]
            snapshot: Option<std::sync::Arc<Snapshot>>,
            #[serde(default, deserialize_with = "activity_timing")]
            timing: ActivityTiming,
        },
        Notice(String),
        CallbackSilent,
        Failure {
            text: String,
            code: Option<String>,
        },
        Progress(String),
        Status(status::Status),
        TurnOutcome(String),
        ChildResult {
            #[serde(skip)]
            task: Option<String>,
            #[serde(default)]
            batch: Option<String>,
            #[serde(default)]
            watch: bool,
            #[serde(default)]
            command: bool,
            #[serde(skip)]
            command_log: Option<std::path::PathBuf>,
            label: String,
            succeeded: bool,
            summary: String,
        },
    }
    #[derive(Deserialize)]
    struct Entry(#[serde(with = "Row")] Item);
    Ok(Vec::<Entry>::deserialize(input)?
        .into_iter()
        .map(|entry| entry.0)
        .collect())
}

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    info: Session,
    #[serde(default, deserialize_with = "fixture_items")]
    items: Vec<Item>,
    #[serde(default)]
    gallery: bool,
    #[serde(default)]
    live: bool,
    #[serde(default)]
    observer: bool,
    approval: Option<DemoApproval>,
    questions: Option<DemoQuestions>,
    #[serde(default)]
    status: Status,
    #[serde(default)]
    recovery: e_runtime::shared_session::RecoveryState,
    context: Option<String>,
    #[serde(default)]
    children: Vec<ChildTaskStatus>,
    #[serde(default)]
    callbacks_paused: bool,
    #[serde(default)]
    waiting: Vec<e_runtime::shared_session::Submission>,
}

#[derive(Deserialize)]
struct DemoApproval {
    label: String,
    reason: String,
    #[serde(flatten)]
    tool: ToolReview,
}

#[derive(Deserialize)]
struct DemoQuestions {
    source: Option<String>,
    #[serde(default = "questions_cancellable")]
    cancellable: bool,
    questions: Vec<e_runtime::agent::Question>,
}

fn questions_cancellable() -> bool {
    true
}

impl Fixture {
    fn question_prompt(&self) -> Option<QuestionPrompt> {
        self.questions
            .as_ref()
            .filter(|_| !self.observer)
            .map(|batch| QuestionPrompt {
                nonce: 1,
                source: batch.source.clone(),
                questions: batch.questions.clone(),
                cancellable: batch.cancellable,
            })
    }

    fn activity(&self) -> Status {
        if self.questions.is_some() {
            Status::Blocked
        } else if self.status == Status::Idle && self.children.iter().any(|task| !task.returning())
        {
            Status::ChildrenOnly
        } else {
            self.status
        }
    }

    fn queue(&self, key: Key) -> Event {
        Event::Queue(
            key,
            self.waiting
                .iter()
                .map(|entry| Queued::project(entry, None))
                .collect(),
        )
    }

    fn child_rows(&self) -> Vec<ChildRow> {
        self.children
            .iter()
            .cloned()
            .map(|task| ChildRow {
                task,
                waiting: false,
            })
            .collect()
    }
}

#[derive(Default)]
struct View {
    scope: e_runtime::transcript_key::Scope,
    rows: Vec<transcript::Stamp>,
    publisher: transcript::Publisher,
}

impl View {
    fn insert(&mut self, at: usize) {
        self.rows.insert(
            at,
            transcript::Stamp {
                key: self.scope.local(),
                revision: 1,
            },
        );
    }

    fn publish(&mut self, key: Key, row: &Fixture, origin: TranscriptOrigin, reset: bool) -> Event {
        while self.rows.len() < row.items.len() {
            self.insert(self.rows.len());
        }
        let last = row
            .items
            .iter()
            .enumerate()
            .rfind(|(i, item)| {
                (row.status != Status::Working || *i + 1 < row.items.len())
                    && matches!(item, Item::Answer(s) if !s.unfinished && !s.text.trim().is_empty())
            })
            .map(|(i, _)| i);
        Event::Transcript(
            key,
            self.publisher.publish(
                self.scope.view(),
                self.rows
                    .iter()
                    .zip(&row.items)
                    .map(|(stamp, item)| (&stamp.key, stamp.revision, item)),
                origin,
                false,
                last,
                reset,
            ),
        )
    }
}

struct Demo {
    bots: bots::Bots,
    project_memory: bool,
    permission_level: e_runtime::PermissionLevel,
    permission_overrides: HashMap<String, e_runtime::PermissionLevel>,
    devices: e_client::devices::Devices,
    prompts: e_runtime::prompt::Settings,
    views: HashMap<Key, View>,
    rows: Vec<Fixture>,
    samples: gallery::Samples,
    bundled_usage: bool,
    prefs: Preferences,
    active: HashMap<Key, usize>,
    pending: HashMap<usize, usize>,
    asides: HashMap<(String, usize), usize>,
}

type Driver = (Commands, Events, HashMap<String, Status>);

pub fn bundled() -> anyhow::Result<Driver> {
    let mut rows: Vec<Fixture> = serde_json::from_str(include_str!("demo.json"))?;
    rows.push(serde_json::from_str(include_str!(
        "demo/edit-overview.json"
    ))?);
    run(rows, None, DeviceScene::Available, Default::default(), true)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DeviceScene {
    #[default]
    Empty,
    Available,
    Manage,
    Request,
}

pub fn start(source: &str) -> anyhow::Result<Driver> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Source {
        Rows(Vec<Fixture>),
        Scenario {
            sessions: Vec<Fixture>,
            dictation: Option<crate::correction::Fixture>,
            #[serde(default)]
            devices: DeviceScene,
            #[serde(default)]
            bots: e_runtime::bot::Snapshot,
        },
    }
    match serde_json::from_str(source)? {
        Source::Rows(rows) => run(rows, None, DeviceScene::Empty, Default::default(), false),
        Source::Scenario {
            sessions,
            dictation,
            devices,
            bots,
        } => run(sessions, dictation, devices, bots, false),
    }
}

fn run(
    mut rows: Vec<Fixture>,
    dictation: Option<crate::correction::Fixture>,
    devices: DeviceScene,
    bots: e_runtime::bot::Snapshot,
    bundled_usage: bool,
) -> anyhow::Result<Driver> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64;
    for row in &mut rows {
        for task in &mut row.children {
            if task.started_unix_ms == 0 {
                task.started_unix_ms = now;
            }
        }
        if !row.live {
            row.items.iter_mut().for_each(Item::mark_restored);
        }
    }
    let status: HashMap<_, _> = rows
        .iter()
        .map(|r| (r.info.id.clone(), r.activity()))
        .collect();
    anyhow::ensure!(
        status.len() == rows.len() && !status.contains_key(""),
        tr(
            "模拟会话 id 必须唯一且不能为空",
            "Demo session IDs must be unique and nonempty"
        )
    );
    let (tx, rx) = async_channel::bounded(64);
    let (out, events) = async_channel::bounded(128);
    if let Some(fixture) = dictation {
        out.try_send(Event::DictationFixture(fixture))?;
    }
    let devices = if !matches!(devices, DeviceScene::Empty)
        && cfg!(any(debug_assertions, feature = "device-entry"))
    {
        let mut sample = devices::sample(&rows);
        if matches!(devices, DeviceScene::Manage) {
            out.try_send(Event::Devices(Box::new(sample.clone())))?;
            out.try_send(Event::ManageDevicesFixture)?;
        }
        if matches!(devices, DeviceScene::Manage | DeviceScene::Request) {
            sample.host.pending.push(e_runtime::remote::Consent {
                request: 1,
                peer: e_runtime::remote::Peer {
                    name: "Studio Laptop".into(),
                    fingerprint: "f65193cd".repeat(8),
                },
                remember: matches!(devices, DeviceScene::Request),
            });
        }
        out.try_send(Event::Devices(Box::new(sample.clone())))?;
        sample
    } else {
        Default::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    std::thread::Builder::new()
        .name("desktop-fixture".into())
        .spawn(move || {
            let mut demo = Demo {
                bots: bots::Bots::new(bots),
                project_memory: true,
                permission_level: Default::default(),
                permission_overrides: HashMap::new(),
                devices,
                prompts: Default::default(),
                rows,
                samples: Default::default(),
                bundled_usage,
                prefs: Preferences::default(),
                active: HashMap::new(),
                views: HashMap::new(),
                pending: HashMap::new(),
                asides: HashMap::new(),
            };
            runtime.block_on(async move {
                let consent_deadline = tokio::time::Instant::now() + e_runtime::lan::admission::CONSENT;
                let mut timer = tokio::time::interval(Duration::from_millis(330));
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    let batch = tokio::select! {
                        cmd = rx.recv() => match cmd {
                            Err(_) => break,
                            Ok(cmd)=>demo.command(cmd),
                        },
                        _ = tokio::time::sleep_until(consent_deadline), if !demo.devices.host.pending.is_empty() => {
                            demo.devices.host.pending.clear();
                            vec![Event::Devices(Box::new(demo.devices.clone()))]
                        }
                        _ = timer.tick(), if !demo.pending.is_empty() || !demo.asides.is_empty() => demo.advance(),
                    };
                    for event in batch {
                        if let Event::State(key, status) = &event {
                            use e_runtime::composer::ComposerMode;
                            let mode = if *status == Status::Working { ComposerMode::FollowUp } else { ComposerMode::Ordinary };
                            if out.send(Event::InputMode(*key, mode)).await.is_err() { return; }
                        }
                        if out.send(event).await.is_err() {
                            return;
                        }
                    }
                }
            });
        })?;
    Ok((tx, events, status))
}

fn directory(key: Key) -> Event {
    Event::Directory(
        key,
        Some(
            Directory {
                commands: vec![CommandDescriptor {
                    name: "plan".into(),
                    description: tr("模拟生成工作计划", "Generate a demo work plan").into(),
                    input_hint: None,
                }],
                skills: [
                    ("code-review", tr("检查代码", "Review code")),
                    ("doco", tr("维护项目文档", "Maintain project documentation")),
                    ("debug", tr("排查问题", "Troubleshoot issues")),
                ]
                .into_iter()
                .map(|(name, description)| Skill {
                    name: name.into(),
                    description: description.into(),
                })
                .collect(),
            }
            .into(),
        ),
    )
}

impl Demo {
    fn command(&mut self, command: Command) -> Vec<Event> {
        let mut batch = Vec::new();
        match command {
            Command::Bot(request) => batch.push(self.bots.apply(request, &mut self.rows)),
            Command::ProjectMemory(token, request) => {
                batch.push(Event::ProjectMemory(token, self.bots.memory(request)))
            }
            Command::ProjectMemoryPreference(token, preference) => {
                if let e_runtime::project_memory::Preference::Save { enabled } = preference {
                    self.project_memory = enabled;
                }
                batch.push(Event::ProjectMemoryPreference(
                    token,
                    Ok(self.project_memory),
                ));
            }
            Command::BotPrompts(request, reply) => {
                let _ = reply.send(self.bots.prompts(request));
            }
            Command::UsageStatistics(scope, reply) => {
                let _ = reply.send(Ok(statistics::sample(self, scope)));
            }
            Command::Rename(key, Some(title)) => batch.push(Event::Title(key, title)),
            Command::Rename(_, None) => {}
            Command::ReadDictationContext(_, reply) => {
                let _ = reply.send(Vec::new());
            }
            Command::CreateTemporary(root, route, dock) => {
                let mut id = format!("demo-temp-{}", self.rows.len());
                while self.rows.iter().any(|r| r.info.id == id) {
                    id.push('_');
                }
                let info = Session {
                    cwd: root.unwrap_or_default().join(&id),
                    id,
                    title: String::new(),
                    route,
                    temporary: true,
                    bot_created_ms: None,
                    worktree_count: 0,
                };
                self.rows.push(Fixture {
                    approval: None,
                    questions: None,
                    info: info.clone(),
                    gallery: false,
                    live: false,
                    observer: false,
                    items: vec![],
                    status: Status::Idle,
                    recovery: Default::default(),
                    context: None,
                    children: vec![],
                    callbacks_paused: false,
                    waiting: vec![],
                });
                batch.push(Event::TemporaryCreated(info, dock));
            }
            Command::DeleteTemporary(key, id) => {
                self.views.remove(&key);
                self.active.remove(&key);
                if let Some(index) = self
                    .rows
                    .iter()
                    .position(|r| r.info.temporary && r.info.id == id)
                {
                    self.rows.remove(index);
                    for i in self.active.values_mut() {
                        if *i > index {
                            *i -= 1;
                        }
                    }
                }
                batch.push(Event::TemporaryDeleted(key, Ok(())));
            }
            Command::DeleteSession(key, path, id) => {
                let index = self
                    .rows
                    .iter()
                    .position(|r| !r.info.temporary && r.info.id == id && r.info.cwd == path);
                let result = match index {
                    Some(i)
                        if !self.active.values().any(|&active| active == i)
                            && !self.pending.contains_key(&i)
                            && self.rows[i].children.is_empty()
                            && !matches!(
                                self.rows[i].status,
                                Status::Working | Status::Blocked
                            ) =>
                    {
                        self.rows.remove(i);
                        for index in self.active.values_mut() {
                            *index -= usize::from(*index > i);
                        }
                        self.pending = self
                            .pending
                            .drain()
                            .map(|(index, value)| (index - usize::from(index > i), value))
                            .collect();
                        Ok(())
                    }
                    _ => Err(tr("模拟会话不可删除", "Demo session cannot be deleted").into()),
                };
                batch.push(Event::SessionDeleted(key, result));
            }
            Command::DeleteProject(path) => {
                if self.rows.iter().enumerate().any(|(i, row)| {
                    row.info.cwd == path
                        && (self.active.values().any(|&index| index == i)
                            || self.pending.contains_key(&i)
                            || !row.children.is_empty()
                            || matches!(row.status, Status::Working | Status::Blocked))
                }) {
                    return vec![Event::ProjectDeleted(
                        path,
                        Err(tr(
                            "模拟会话仍在使用，请先处理任务并关闭标签页",
                            "Demo session in use. Finish tasks and close tabs first.",
                        )
                        .into()),
                    )];
                }
                let mut indices = Vec::with_capacity(self.rows.len());
                let mut next = 0;
                self.rows.retain(|row| {
                    indices.push(next);
                    let keep = row.info.cwd != path;
                    next += usize::from(keep);
                    keep
                });
                for i in self.active.values_mut() {
                    *i = indices[*i];
                }
                self.pending = self.pending.drain().map(|(i, n)| (indices[i], n)).collect();
                batch.push(Event::ProjectDeleted(path, Ok(())));
            }
            Command::ReadPermissions => {
                batch.push(Event::PermissionLevel(Some(self.permission_level)))
            }
            Command::Device(command) => self.device_command(command, &mut batch),
            Command::RemoteBranch(workspace, reply) => {
                if self
                    .devices
                    .projects
                    .iter()
                    .any(|p| p.key == workspace && p.path.is_some())
                {
                    let _ = reply.send(crate::port::RemoteBranch {
                        status: e_runtime::host_catalog::Branch::from_status(
                            "main".into(),
                            true,
                            Some("1 2"),
                        ),
                        mount: None,
                    });
                }
            }
            Command::RemoteList(workspace, _, request) => batch.push(Event::RemoteList {
                workspace,
                request,
                result: Err(tr(
                    "模拟模式仅展示设备和项目",
                    "Demo shows devices and projects only",
                )
                .into()),
            }),
            Command::RemoteAttach { .. } | Command::RemoteSend(..) => (),
            Command::ReadPrompts => batch.push(Event::Prompts(Ok(self.prompts.clone()))),
            Command::SavePrompts(_, edit) => {
                self.prompts = edit.after;
                batch.push(Event::Prompts(Ok(self.prompts.clone())));
            }
            Command::SetPermissionLevel(_, level) => {
                self.permission_level = level;
                batch.push(Event::PermissionLevel(Some(level)));
            }
            Command::SetSessionPermission(key, session) => {
                if let Some(&index) = self.active.get(&key) {
                    let id = &self.rows[index].info.id;
                    if let Some(level) = session {
                        self.permission_overrides.insert(id.clone(), level);
                    } else {
                        self.permission_overrides.remove(id);
                    }
                    batch.push(Event::SessionPermissions(
                        key,
                        e_runtime::Permissions {
                            global: self.permission_level,
                            session,
                        },
                    ));
                }
            }
            Command::PasteLimit(bytes) => {
                if let Err(error) = self.prefs.set_paste_limit(bytes) {
                    return vec![Event::local_error(None, error.to_string())];
                }
                batch.push(Event::PasteLimit(bytes));
            }
            Command::RetryDiscovery(_) => {}
            Command::ScanAgents(token) => batch.push(Event::SetupScan(
                token,
                vec![BackendId::Codex, BackendId::Claude, BackendId::Pi],
                Some(self.prefs.agents.clone()),
            )),
            Command::List
            | Command::Preference(..)
            | Command::SetAgent(..)
            | Command::ApplySetup(..) => {
                let setup = matches!(command, Command::ApplySetup(..));
                if let Command::ApplySetup(changes, memory) = &command {
                    self.project_memory = *memory;
                    for &(id, enabled) in changes {
                        self.prefs.agents.set(id, enabled);
                    }
                }
                if let Command::SetAgent(id, enabled) = command {
                    self.prefs.agents.set(id, enabled);
                }
                let list = matches!(command, Command::List);
                if let Command::Preference(route, edit) = command
                    && let Err(error) = self.prefs.toggle(&route, &edit)
                {
                    return vec![Event::local_error(None, error.to_string())];
                }
                let mut models = Vec::new();
                let defaults = self.prefs.agents.iter().map(|backend| Route {
                    backend,
                    model: None,
                });
                let examples = [
                    (BackendId::Pi, "openai", "gpt-5.4"),
                    (BackendId::Pi, "anthropic", "claude-sonnet-4-6"),
                    (BackendId::Codex, "openai", "gpt-5.4"),
                    (BackendId::Codex, "openai", "gpt-5.3-codex"),
                    (BackendId::Antigravity, "google", "gemini-3-pro"),
                ]
                .map(|(backend, provider, model)| Route {
                    backend,
                    model: Some(ModelSelection {
                        provider: provider.into(),
                        model: model.into(),
                        reasoning_effort: None,
                    }),
                });
                for route in self
                    .rows
                    .iter()
                    .map(|r| r.info.route.clone())
                    .chain(defaults)
                    .chain(examples)
                {
                    if !self.prefs.agents.contains(route.backend) {
                        continue;
                    }
                    if !models.iter().any(|r| same_model(r, &route)) {
                        models.push(route);
                    }
                }
                for route in &mut models {
                    if let Some(model) = &mut route.model {
                        model.reasoning_effort = self
                            .prefs
                            .effort(route.backend, &model.provider, &model.model)
                            .map(str::to_owned);
                    }
                }
                let efforts = models
                    .iter()
                    .filter(|r| r.model.is_some())
                    .map(|r| {
                        (
                            r.clone(),
                            ["low", "medium", "high", "xhigh"]
                                .map(str::to_owned)
                                .to_vec(),
                        )
                    })
                    .collect();
                let prefs = self.prefs.project(&mut models, None);
                batch.push(Event::Models(models));
                for (id, remaining) in e_runtime::local_catalog::USAGE_AGENTS
                    .into_iter()
                    .zip([100, 48, 5])
                {
                    if self.prefs.agents.contains(id) {
                        let window = |minutes, remaining, hours| e_runtime::local_catalog::Window {
                            group: String::new(),
                            minutes,
                            remaining,
                            reset_unix_ms: Some(
                                (chrono::Utc::now() + chrono::Duration::hours(hours))
                                    .timestamp_millis(),
                            ),
                        };
                        let mut windows = vec![window(10080, remaining.max(73), 57)];
                        if id != e_runtime::BackendId::Codex {
                            windows.insert(0, window(300, remaining, 2));
                        }
                        batch.push(Event::Usage(id, Some(windows)));
                    }
                }
                batch.push(Event::Efforts(efforts));
                batch.push(prefs);
                if setup {
                    batch.push(Event::SetupSaved(Ok(self.project_memory)));
                }
                if list {
                    batch.push(
                        self.bots
                            .apply(e_runtime::bot::Request::List, &mut self.rows),
                    );
                    batch.push(Event::Sessions(
                        self.rows.iter().map(|r| r.info.clone()).collect(),
                    ));
                    batch.push(Event::PasteLimit(self.prefs.paste_limit()));
                }
            }
            Command::Attach {
                key,
                cwd,
                route,
                existing,
                ..
            } => {
                let i = if let Some(id) = existing {
                    let Some(index) = self.rows.iter().position(|r| r.info.id == id) else {
                        return vec![Event::Disconnected(
                            key,
                            tr("未找到此模拟会话", "Demo session not found").into(),
                        )];
                    };
                    index
                } else {
                    let mut id = format!("debug-{key}");
                    while self.rows.iter().any(|r| r.info.id == id) {
                        id.push('_');
                    }
                    self.rows.push(Fixture {
                        info: Session {
                            temporary: false,
                            bot_created_ms: None,
                            worktree_count: 0,
                            id,
                            cwd,
                            title: tr("新会话", "New session").into(),
                            route,
                        },
                        gallery: false,
                        live: false,
                        observer: false,
                        approval: None,
                        questions: None,
                        items: vec![],
                        status: Status::Idle,
                        recovery: Default::default(),
                        context: None,
                        children: vec![],
                        callbacks_paused: false,
                        waiting: vec![],
                    });
                    self.rows.len() - 1
                };
                let r = &mut self.rows[i];
                let origin = if r.gallery && r.items.is_empty() {
                    self.samples.reply(&mut r.items, "6");
                    TranscriptOrigin::Live
                } else if r.live {
                    TranscriptOrigin::Live
                } else {
                    TranscriptOrigin::History
                };
                self.active.insert(key, i);
                let mut view = View::default();
                batch.extend([
                    Event::Attached(key, r.info.clone()),
                    Event::SessionPermissions(
                        key,
                        e_runtime::Permissions {
                            global: self.permission_level,
                            session: self.permission_overrides.get(&r.info.id).copied(),
                        },
                    ),
                    Event::Control(key, !r.observer),
                    Event::Recovery(key, r.recovery, None),
                    Event::ContextUsage(key, r.context.clone()),
                    directory(key),
                    view.publish(key, r, origin, false),
                    Event::State(key, r.activity()),
                ]);
                if !r.waiting.is_empty() {
                    batch.push(r.queue(key));
                }
                self.views.insert(key, view);
                if r.status == Status::Working
                    && matches!(
                        r.items.last(),
                        Some(Item::Tool {
                            timing: ActivityTiming::Finished(_),
                            ..
                        })
                    )
                {
                    batch.push(Event::Responding(key, true));
                }
                if !r.children.is_empty() {
                    batch.push(Event::Children(key, r.child_rows()));
                }
                if r.callbacks_paused {
                    batch.push(Event::CallbacksPaused(key, true));
                }
                if let Some(prompt) = r.question_prompt() {
                    batch.push(Event::Questions(key, Some(prompt)));
                }
                if r.status == Status::Blocked {
                    let review = match &r.approval {
                        Some(request) => ReviewText {
                            heading: request.label.clone(),
                            details: request.reason.clone(),
                            tool: Some(request.tool.clone()),
                        },
                        None => tr(
                            "模拟确认：保留键盘焦点所在面板的滚动位置吗？",
                            "Demo confirmation: Keep the focused panel's scroll position?",
                        )
                        .into(),
                    };
                    batch.push(Event::Decision(
                        key,
                        Some((1, DecisionReview::Standard(review))),
                    ));
                }
            }
            Command::Resync(key, id) => {
                if let Some(view) = self.views.get_mut(&key)
                    && view.scope.view() == id
                {
                    batch.push(view.publish(
                        key,
                        &self.rows[self.active[&key]],
                        TranscriptOrigin::History,
                        true,
                    ));
                }
            }
            Command::Detach(key) => {
                self.views.remove(&key);
                if let Some(i) = self.active.remove(&key)
                    && self.rows[i].gallery
                {
                    self.rows[i].items.iter_mut().for_each(Item::mark_restored);
                }
            }
            Command::Btw(key, text) => {
                use e_runtime::shared_session::{BtwExchange, BtwState};
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                let count = self
                    .asides
                    .keys()
                    .filter(|(id, _)| *id == r.info.id)
                    .count();
                if count >= 3 {
                    return vec![Event::Rejected(
                        key,
                        text,
                        tr(
                            "已有三个旁问在运行",
                            "Three side questions are already running",
                        )
                        .into(),
                        crate::notifications::Source::Service,
                    )];
                }
                self.asides
                    .insert((r.info.id.clone(), r.items.len()), 9 - count * 3);
                r.items.push(Item::Btw(BtwExchange {
                    question: text.trim_start().trim_start_matches("/btw").trim().into(),
                    state: BtwState::Pending,
                }));
                batch.extend([
                    Event::Accepted(key, None),
                    self.views.get_mut(&key).unwrap().publish(
                        key,
                        r,
                        TranscriptOrigin::Live,
                        false,
                    ),
                ]);
            }
            Command::Native(key, text, catalog, delivery) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                if matches!(r.status, Status::Working | Status::Blocked) {
                    return vec![Event::Rejected(
                        key,
                        text,
                        tr(
                            "请等待当前操作完成",
                            "Wait for the current operation to finish",
                        )
                        .into(),
                        crate::notifications::Source::Service,
                    )];
                }
                match catalog.action(e_runtime::BackendId::Pi, &text, delivery) {
                    Ok(Action::SubmitRecord { text, .. }) => {
                        let route = r.info.route.clone();
                        return self.command(Command::Send(key, text, route, delivery));
                    }
                    Ok(Action::NativeControl { .. }) => {
                        r.items.push(Item::Notice(format!(
                            "{}: {text}",
                            tr("模拟执行完成", "Demo completed")
                        )));
                        batch.extend([
                            Event::Accepted(key, None),
                            directory(key),
                            self.views.get_mut(&key).unwrap().publish(
                                key,
                                r,
                                TranscriptOrigin::Live,
                                false,
                            ),
                        ]);
                    }
                    Err(reason) => batch.push(Event::Rejected(
                        key,
                        text,
                        reason.into(),
                        crate::notifications::Source::Local,
                    )),
                    _ => unreachable!(),
                }
            }
            Command::Send(key, text, route, _) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                if matches!(r.status, Status::Working | Status::Blocked) {
                    batch.push(Event::Rejected(
                        key,
                        text,
                        tr(
                            "请等待当前操作完成",
                            "Wait for the current operation to finish",
                        )
                        .into(),
                        crate::notifications::Source::Service,
                    ));
                    return batch;
                }
                let view = self.views.get_mut(&key).unwrap();
                let id = view.rows.len() as u64 + 1;
                view.rows.push(transcript::Stamp {
                    key: view.scope.submission(id),
                    revision: 1,
                });
                r.info.route = route;
                if r.gallery {
                    self.samples.reply(&mut r.items, &text);
                    batch.push(Event::Accepted(key, Some(id)));
                    batch.push(view.publish(key, r, TranscriptOrigin::Live, false));
                } else {
                    r.recovery = Default::default();
                    batch.push(Event::Recovery(key, r.recovery, None));
                    r.status = Status::Working;
                    r.items.extend([
                        Item::submitted(text),
                        Item::Answer(Answer::streaming(String::new())),
                    ]);
                    self.pending.insert(i, 0);
                    batch.extend([
                        Event::Accepted(key, Some(id)),
                        Event::Responding(key, true),
                        view.publish(key, r, TranscriptOrigin::Live, false),
                        Event::State(key, r.status),
                    ]);
                }
            }
            Command::AnswerQuestions(key, nonce, _) | Command::CancelQuestions(key, nonce) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let row = &mut self.rows[i];
                let cancel = matches!(command, Command::CancelQuestions(..));
                let Some(questions) = row
                    .questions
                    .take_if(|q| nonce == 1 && !row.observer && (!cancel || q.cancellable))
                else {
                    return batch;
                };
                if let Command::AnswerQuestions(_, _, answers) = command {
                    let mut lines = vec![tr("我的回答：", "My answers:").to_owned()];
                    for (i, (question, answer)) in
                        questions.questions.iter().zip(answers).enumerate()
                    {
                        let value = answer
                            .selected
                            .into_iter()
                            .chain(answer.custom)
                            .collect::<Vec<_>>()
                            .join(tr("；", "; "));
                        lines.push(format!(
                            "{}. {}: {value}",
                            i + 1,
                            question.header.as_ref().unwrap_or(&question.question)
                        ));
                    }
                    row.items.extend([
                        Item::submitted(lines.join("\n")),
                        Item::Answer(Answer::streaming(String::new())),
                    ]);
                    row.status = Status::Working;
                    self.pending.insert(i, 0);
                    batch.push(Event::Responding(key, true));
                } else {
                    row.items
                        .push(Item::Notice(tr("已取消回答", "Questions cancelled").into()));
                }
                batch.extend([
                    Event::Questions(key, None),
                    self.views.get_mut(&key).unwrap().publish(
                        key,
                        row,
                        TranscriptOrigin::Live,
                        false,
                    ),
                    Event::State(key, row.activity()),
                ]);
            }
            Command::Edit(key, ref target, _) | Command::RemoveQueued(key, ref target) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                let index = r
                    .waiting
                    .iter()
                    .position(|entry| entry.editable() && entry == &target.entry);
                if let Command::Edit(_, _, text) = command {
                    let result = index
                        .map(|i| {
                            r.waiting[i].text = text.clone();
                            text
                        })
                        .ok_or_else(|| tr("消息不在队列中", "Message no longer queued").into());
                    batch.push(Event::Edited(key, result));
                } else if let Some(i) = index {
                    r.waiting.remove(i);
                }
                batch.push(r.queue(key));
            }
            Command::ResumeCallbacks(key) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                r.callbacks_paused = false;
                batch.push(Event::CallbacksPaused(key, false));
                let mut entered = Vec::new();
                r.children.retain(|task| {
                    if task.returning() {
                        entered.push(task.task.clone());
                        r.items.push(Item::ChildResult {
                            task: Some(task.task.clone()),
                            batch: None,
                            watch: task.watch_target.is_some(),
                            command: task.command,
                            command_log: task.command_log.clone(),
                            label: task.label.clone(),
                            succeeded: true,
                            summary: tr("模拟结果", "Fixture result").into(),
                        });
                    }
                    !task.returning()
                });
                if !entered.is_empty() {
                    let view = self.views.get_mut(&key).unwrap();
                    if let Event::Transcript(_, transcript) =
                        view.publish(key, r, TranscriptOrigin::Live, false)
                    {
                        batch.push(Event::Callback(key, r.child_rows(), transcript, entered));
                    }
                }
            }
            Command::DiscardCallback(key, id) => {
                if let Some(&i) = self.active.get(&key) {
                    let row = &mut self.rows[i];
                    row.children
                        .retain(|task| task.task != id || !task.returning());
                    batch.push(Event::Children(key, row.child_rows()));
                }
            }
            Command::CancelChild(key, id) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                let Some(index) = r.children.iter().position(|t| t.task == id) else {
                    return batch;
                };
                let task = r.children.remove(index);
                if task.watch_target.is_some() {
                    batch.extend([
                        Event::Children(key, r.child_rows()),
                        Event::State(key, r.activity()),
                    ]);
                    return batch;
                }
                let streaming_tail =
                    matches!(r.items.last(), Some(Item::Answer(a)) if a.unfinished);
                let position = r.items.len() - usize::from(streaming_tail);
                r.items.insert(
                    position,
                    Item::ChildResult {
                        task: None,
                        batch: None,
                        watch: false,
                        command: task.command,
                        command_log: task.command_log,
                        label: task.label,
                        succeeded: false,
                        summary: tr("已停止", "Stopped").into(),
                    },
                );
                let view = self.views.get_mut(&key).unwrap();
                view.insert(position);
                batch.extend([
                    Event::Children(key, r.child_rows()),
                    view.publish(key, r, TranscriptOrigin::Live, false),
                    Event::State(key, r.activity()),
                ]);
            }
            Command::ForceEnd(key, _) => batch.push(Event::local_error(
                Some(key),
                tr(
                    "模拟会话不支持强制结束",
                    "Force End is unavailable in fixture conversations.",
                ),
            )),
            Command::WithdrawAll(..) => {}
            Command::StopAll(key)
            | Command::StopMain(key)
            | Command::StopAssignment(key, ..)
            | Command::Interrupt(key)
            | Command::Decide(key, _, _) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let row = &mut self.rows[i];
                if let Command::StopAssignment(_, task, _) = &command {
                    let Some(event) = self.bots.stopped(&row.info.id, Some(&task.task)) else {
                        return batch;
                    };
                    batch.push(event);
                }
                if matches!(command, Command::Interrupt(_)) && !row.waiting.is_empty() {
                    let index = row
                        .waiting
                        .iter()
                        .rposition(|entry| {
                            entry.delivery == e_runtime::prompt_queue::PromptDelivery::Asap
                        })
                        .unwrap_or(row.waiting.len() - 1);
                    row.waiting.remove(index);
                    batch.push(row.queue(key));
                    return batch;
                }
                if matches!(
                    command,
                    Command::StopMain(_) | Command::StopAll(_) | Command::Interrupt(_)
                ) {
                    batch.extend(self.bots.stopped(&row.info.id, None));
                }
                if matches!(command, Command::StopMain(_)) {
                    row.waiting.clear();
                    batch.push(row.queue(key));
                }
                if matches!(command, Command::StopAll(_)) {
                    self.rows[i].children.clear();
                    batch.push(Event::Children(key, self.rows[i].child_rows()));
                }
                self.pending.remove(&i);
                self.rows[i].status = Status::Idle;
                let view = self.views.get_mut(&key).unwrap();
                for (stamp, item) in view.rows.iter_mut().zip(&mut self.rows[i].items) {
                    if let Item::Tool { timing, .. } | Item::Thinking(Thought { timing, .. }) = item
                        && let ActivityTiming::Running(start) = *timing
                    {
                        *timing = ActivityTiming::Finished(start.elapsed());
                        stamp.revision += 1;
                    }
                }
                batch.extend([
                    view.publish(key, &self.rows[i], TranscriptOrigin::Live, false),
                    Event::State(key, self.rows[i].activity()),
                    Event::Decision(key, None),
                ]);
            }
            Command::TakeControl(key) => {
                if let Some(&i) = self.active.get(&key) {
                    self.rows[i].observer = false;
                    batch.push(Event::Control(key, true));
                    if let Some(prompt) = self.rows[i].question_prompt() {
                        batch.push(Event::Questions(key, Some(prompt)));
                    }
                }
            }
            Command::Older(_) => {}
        }
        batch
    }
    fn advance(&mut self) -> Vec<Event> {
        let parts = [
            tr("已收到。", "Received. "),
            tr("这是模拟回复，", "This demo reply lets you test "),
            tr("可用于检查流式显示、", "streaming, session switching, "),
            tr(
                "切换会话和后台完成提示。",
                "and background completion notifications.",
            ),
        ];
        let mut batch = Vec::new();
        self.asides.retain(|(id, at), ticks| {
            *ticks -= 1;
            if *ticks > 0 {
                return true;
            }
            let Some((i, r)) = self
                .rows
                .iter_mut()
                .enumerate()
                .find(|(_, row)| row.info.id == *id)
            else {
                return false;
            };
            let at = *at;
            let Some(Item::Btw(exchange)) = r.items.get_mut(at) else {
                return false;
            };
            let message = tr(
                "**模拟回复**：旁问不会打断当前任务。",
                "**Demo reply**: Side questions leave the main task running.",
            );
            exchange.state = e_runtime::shared_session::BtwState::Answered(format!(
                "{message}\n\n```rust\nlet shared = Arc::new(value);\n```"
            ));
            for (&key, _) in self.active.iter().filter(|(_, idx)| **idx == i) {
                let view = self.views.get_mut(&key).unwrap();
                view.rows[at].revision += 1;
                batch.push(view.publish(key, r, TranscriptOrigin::Live, false));
            }
            false
        });
        self.pending.retain(|i, step| {
            let r = &mut self.rows[*i];
            let Some(at) = r
                .items
                .iter()
                .rposition(|item| matches!(item, Item::Answer(a) if a.unfinished))
            else {
                return false;
            };
            if let Item::Answer(answer) = &mut r.items[at] {
                answer.text.push_str(parts[*step]);
                if *step + 1 == parts.len() {
                    answer.finish(crate::live::completion_time(
                        chrono::Utc::now().timestamp_millis().cast_unsigned(),
                    ));
                }
            }
            *step += 1;
            let done = *step == parts.len();
            if done {
                r.status = Status::Idle;
            }
            for (&key, _) in self.active.iter().filter(|(_, idx)| **idx == *i) {
                if *step == 1 {
                    batch.push(Event::Responding(key, false));
                }
                let view = self.views.get_mut(&key).unwrap();
                let stamp = &mut view.rows[at];
                stamp.revision += 1;
                if !done
                    && let Some(suffix) = view.publisher.suffix(
                        view.scope.view(),
                        &stamp.key,
                        stamp.revision,
                        parts[*step - 1].to_owned(),
                        false,
                    )
                {
                    batch.push(Event::Transcript(key, suffix));
                } else {
                    batch.push(view.publish(key, r, TranscriptOrigin::Live, false));
                }
                if done {
                    batch.push(Event::State(
                        key,
                        if r.children.is_empty() {
                            Status::Unread
                        } else {
                            r.activity()
                        },
                    ));
                }
            }
            !done
        });
        batch
    }
}
