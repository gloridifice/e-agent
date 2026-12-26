use super::*;
use e_runtime::bot::{Fact, Profile, Request, Snapshot};

pub(super) struct Bots {
    snapshot: Snapshot,
    facts: HashMap<String, Vec<Fact>>,
    next: u64,
}

impl Bots {
    pub(super) fn new(mut snapshot: Snapshot) -> Self {
        let mut facts = HashMap::new();
        if let Some(id) = snapshot.selected.take() {
            facts.insert(id, std::mem::take(&mut snapshot.facts));
        }
        Self {
            snapshot,
            facts,
            next: 0,
        }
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
                    let mut id = format!("demo-bot-{}", rows.len());
                    while rows.iter().any(|r| r.info.id == id) {
                        id.push('_');
                    }
                    let info = Session {
                        id: id.clone(),
                        cwd: cwd.clone(),
                        title: "Bot".into(),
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
                        observer: false,
                        approval: None,
                        questions: None,
                        status: Status::Idle,
                        context: None,
                        children: Vec::new(),
                        callbacks_paused: false,
                        waiting: Vec::new(),
                    });
                    self.snapshot.profiles.push(Profile {
                        id: id.clone(),
                        root: cwd.clone(),
                        name: "Bot".into(),
                        shape: Default::default(),
                        tone: Default::default(),
                        hidden: false,
                    });
                    Some(id)
                }
            }
            Request::Get { id } | Request::Recall { id, .. } => Some(id.clone()),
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
            Request::Remember { id, text, pinned } => {
                self.next += 1;
                self.facts.entry(id.clone()).or_default().insert(
                    0,
                    Fact {
                        id: format!("demo-fact-{}", self.next),
                        text: text.clone(),
                        pinned: *pinned,
                    },
                );
                Some(id.clone())
            }
            Request::Update { id, fact } => {
                if let Some(value) = self
                    .facts
                    .get_mut(id)
                    .and_then(|items| items.iter_mut().find(|f| f.id == fact.id))
                {
                    value.clone_from(fact);
                }
                Some(id.clone())
            }
            Request::Forget { id, fact_id } => {
                if let Some(items) = self.facts.get_mut(id) {
                    items.retain(|f| &f.id != fact_id);
                }
                Some(id.clone())
            }
        };
        let mut snapshot = self.snapshot.clone();
        snapshot.facts = selected
            .as_ref()
            .and_then(|id| self.facts.get(id))
            .cloned()
            .unwrap_or_default();
        snapshot.facts.sort_by_key(|f| !f.pinned);
        snapshot.selected = selected;
        Event::Bots(request, Ok(snapshot))
    }
}
