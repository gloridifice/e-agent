use super::*;
use e_runtime::{
    bot::{Profile, Request, Snapshot, prompts},
    project_memory::{self, Fact, Operation, Target},
};
use std::path::PathBuf;

pub(super) struct Bots {
    snapshot: Snapshot,
    facts: HashMap<PathBuf, Vec<Fact>>,
    global: prompts::Layer,
    local: HashMap<String, prompts::Layer>,
    next: u64,
}

impl Bots {
    pub(super) fn new(mut snapshot: Snapshot) -> Self {
        snapshot.selected = None;
        Self {
            snapshot,
            facts: Default::default(),
            global: Default::default(),
            local: Default::default(),
            next: 0,
        }
    }

    pub(super) fn memory(&mut self, request: project_memory::Request) -> Result<Vec<Fact>, String> {
        let path = match request.target {
            Target::Workspace(path) => path,
            Target::Bot(id) => self
                .snapshot
                .profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or("Bot not found")?
                .root
                .clone(),
        };
        let facts = self.facts.entry(path).or_default();
        let fact = match request.operation {
            Some(Operation::Remember { text, pinned }) => {
                if facts.len() >= usize::from(project_memory::FACT_LIMIT) {
                    return Err("Project memory is full".into());
                }
                self.next += 1;
                let fact = Fact {
                    id: format!("demo-fact-{}", self.next),
                    text,
                    pinned,
                };
                facts.insert(0, fact.clone());
                Some(fact)
            }
            Some(Operation::Update {
                fact_id,
                text,
                pinned,
            }) => {
                let saved = facts
                    .iter_mut()
                    .find(|f| f.id == fact_id)
                    .ok_or("Fact not found")?;
                saved.text = text;
                saved.pinned = pinned;
                Some(saved.clone())
            }
            Some(Operation::Forget { fact_id }) => {
                facts.retain(|f| f.id != fact_id);
                return Ok(vec![]);
            }
            Some(Operation::Recall { query }) => {
                let mut result: Vec<_> = facts
                    .iter()
                    .filter(|f| f.text.contains(&query))
                    .cloned()
                    .collect();
                result.sort_by_key(|f| !f.pinned);
                result.truncate(usize::from(project_memory::RECALL_LIMIT));
                return Ok(result);
            }
            None => None,
        };
        Ok(fact.map_or_else(
            || {
                let mut result = facts.clone();
                result.sort_by_key(|f| !f.pinned);
                result
            },
            |fact| vec![fact],
        ))
    }

    pub(super) fn prompts(&mut self, request: prompts::Request) -> Result<prompts::Page, String> {
        use prompts::{Action, Group, Module, Page, Settings};
        let local = self.local.entry(request.id).or_default();
        let settings = match request.action {
            Action::Load => Settings {
                global: self.global.clone(),
                local: local.clone(),
            },
            Action::Preview(draft) => draft,
            Action::Save(edit) => {
                self.global.clone_from(&edit.after.global);
                local.clone_from(&edit.after.local);
                edit.after
            }
        };
        let modules: Vec<_> = [
            (
                "identity",
                "Identity",
                Group::Fixed,
                "You are a demo Workspace Bot.",
            ),
            (
                "communication",
                "Communication style",
                Group::Behavior,
                "Lead with the conclusion.",
            ),
            (
                "delegation",
                "Task execution and delegation",
                Group::Assignments,
                "Handle straightforward tasks directly. Delegate independent work when useful.",
            ),
            ("custom", "Custom instructions", Group::Custom, ""),
        ]
        .into_iter()
        .map(|(id, title, group, text)| Module {
            id: id.into(),
            title: title.into(),
            group,
            builtin: text.into(),
        })
        .collect();
        let preview = modules
            .iter()
            .filter_map(|m| {
                let value = settings.effective(&m.id);
                let text = value.and_then(|v| v.text.as_deref()).unwrap_or(&m.builtin);
                (!text.is_empty() && value.is_none_or(|v| v.enabled)).then_some(text)
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok(Page {
            modules,
            settings,
            preview,
        })
    }

    pub(super) fn stopped(&mut self, id: &str, task_id: Option<&str>) -> Option<Event> {
        use e_runtime::bot::TaskState;
        let task = self.snapshot.tasks.iter_mut().find(|t| {
            t.target == id
                && t.state == TaskState::Running
                && task_id.is_none_or(|expected| t.id == expected)
        })?;
        task.state = TaskState::Stopped;
        self.snapshot.live.remove(id);
        Some(Event::Bots(Request::List, Ok(self.snapshot.clone())))
    }

    pub(super) fn apply(&mut self, request: Request, rows: &mut Vec<Fixture>) -> Event {
        let mut created = false;
        let selected = match &request {
            Request::List => None,
            Request::Routes { routes } => {
                self.snapshot.routes.clone_from(routes);
                None
            }
            Request::Create { cwd } => {
                if let Some(profile) = self.snapshot.profiles.iter().find(|p| &p.root == cwd) {
                    Some(profile.id.clone())
                } else {
                    created = true;
                    let name = e_runtime::bot::initial_name(cwd);
                    let mut id = format!("demo-bot-{}", rows.len());
                    while rows.iter().any(|r| r.info.id == id) {
                        id.push('_');
                    }
                    let info = Session {
                        id: id.clone(),
                        cwd: cwd.clone(),
                        title: name.clone(),
                        temporary: false,
                        bot_created_ms: None,
                        worktree_count: 0,
                        route: Route {
                            backend: BackendId::Pi,
                            model: None,
                        },
                    };
                    rows.push(Fixture {
                        info,
                        items: Vec::new(),
                        gallery: false,
                        live: false,
                        observer: false,
                        approval: None,
                        questions: None,
                        status: Status::Idle,
                        recovery: Default::default(),
                        context: None,
                        children: Vec::new(),
                        callbacks_paused: false,
                        waiting: Vec::new(),
                    });
                    self.snapshot.profiles.push(Profile {
                        id: id.clone(),
                        root: cwd.clone(),
                        name,
                        shape: Default::default(),
                        tone: Default::default(),
                        hidden: false,
                    });
                    Some(id)
                }
            }
            Request::Get { id } => Some(id.clone()),
            Request::Visibility { id, hidden } => {
                if let Some(profile) = self.snapshot.profiles.iter_mut().find(|p| &p.id == id) {
                    profile.hidden = *hidden;
                }
                Some(id.clone())
            }
            Request::Profile {
                id,
                name,
                shape,
                tone,
            } => {
                if let Some(profile) = self.snapshot.profiles.iter_mut().find(|p| &p.id == id) {
                    profile.name.clone_from(name);
                    profile.shape = *shape;
                    profile.tone = *tone;
                }
                Some(id.clone())
            }
        };
        let mut snapshot = self.snapshot.clone();
        snapshot.created = created;
        snapshot.selected = selected;
        Event::Bots(request, Ok(snapshot))
    }
}
