use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

mod baseline;
mod command;

use e_runtime::agent::{ActivityState, TimelineFact, ToolReference};
use rusqlite::params;
use tokio::sync::{mpsc, oneshot, watch};

use super::{ConversationId, Database, GitProject, Store, TaskId};
use crate::worktrees;

pub type Counts = HashMap<String, u32>;

pub(super) fn counts(db: &Database) -> super::Result<Counts> {
    let exists = db.sql.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='session_worktrees')",
        [], |r| r.get::<_, bool>(0),
    )?;
    if !exists {
        return Ok(Counts::new());
    }
    let mut query = db
        .sql
        .prepare("SELECT owner, count(*) FROM session_worktrees GROUP BY owner")?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone)]
pub struct Tracker {
    jobs: mpsc::Sender<Job>,
    counts: watch::Sender<Counts>,
}

enum Job {
    Begin(tokio::task::JoinHandle<Option<baseline::Window>>),
    Observe {
        store: Store,
        owner: ConversationId,
        task: Option<TaskId>,
        observation: Observation,
    },
    Drain(oneshot::Sender<()>),
}

pub struct Observation {
    ticket: Arc<()>,
    change: Change,
}

enum Change {
    Batch(command::Targets),
    Check,
    Add(PathBuf),
    Adopt(PathBuf),
    Move(PathBuf, PathBuf),
    Remove(PathBuf),
    Refresh,
}

#[derive(Clone)]
struct Claim {
    owner: ConversationId,
    task: Option<TaskId>,
    created: bool,
    observed: std::time::Instant,
}

// Even a matching path may already be a replacement checkout. Keep recent
// creation evidence for explicit same-project moves until removal or reuse.
#[derive(Default)]
struct Pending(HashMap<(String, String), Claim>);

impl Pending {
    fn resolve(
        &mut self,
        snapshot: &Snapshot,
        change: Change,
        owner: ConversationId,
        task: Option<TaskId>,
    ) -> Option<(String, Claim)> {
        self.0
            .retain(|_, claim| claim.observed.elapsed() < Duration::from_secs(30));
        let key = |path: &Path| (snapshot.project.clone(), path_key(path));
        let created = matches!(change, Change::Add(_));
        let moved = matches!(change, Change::Move(..));
        let (target, claim) = match change {
            Change::Add(path) | Change::Adopt(path) => (
                key(&path),
                Claim {
                    owner,
                    task,
                    created,
                    observed: std::time::Instant::now(),
                },
            ),
            Change::Move(from, to) => (key(&to), self.0.remove(&key(&from))?),
            Change::Remove(path) => {
                self.0.remove(&key(&path));
                return None;
            }
            Change::Check | Change::Refresh | Change::Batch(_) => return None,
        };
        let matched = snapshot.linked.iter().find(|(_, path)| **path == target.1);
        if created || moved || (matched.is_none() && !self.0.contains_key(&target)) {
            if self.0.len() >= 64 && !self.0.contains_key(&target) {
                if let Some(oldest) = self
                    .0
                    .iter()
                    .min_by_key(|(_, c)| c.observed)
                    .map(|(key, _)| key.clone())
                {
                    self.0.remove(&oldest);
                }
            }
            self.0.insert(target, claim.clone());
        }
        matched.map(|(id, _)| (id.clone(), claim))
    }
}

impl Tracker {
    pub(super) fn new(initial: Counts) -> Self {
        let (jobs, mut rx) = mpsc::channel::<Job>(64);
        let counts = watch::channel(initial).0;
        tokio::spawn(async move {
            let mut pending = Pending::default();
            let mut windows = baseline::Windows::default();
            while let Some(job) = rx.recv().await {
                match job {
                    Job::Begin(capture) => {
                        if let Ok(Some(window)) = capture.await {
                            windows.begin(window);
                        }
                    }
                    Job::Observe {
                        store,
                        owner,
                        task,
                        observation,
                    } => {
                        let before = windows.finish(&observation.ticket);
                        if let Err(error) = store
                            .reconcile(owner, task, observation.change, before, &mut pending)
                            .await
                        {
                            eprintln!("Worktree tracking skipped: {error}");
                        }
                    }
                    Job::Drain(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Self { jobs, counts }
    }

    pub async fn drain(&self) {
        let (tx, rx) = oneshot::channel();
        let drain = async {
            self.jobs.send(Job::Drain(tx)).await.ok()?;
            rx.await.ok()
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), drain).await,
            Ok(Some(()))
        ) {
            eprintln!("Worktree tracking did not finish before shutdown");
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Counts> {
        self.counts.subscribe()
    }
}

impl Store {
    pub fn begin_command(
        &self,
        owner: &ConversationId,
        command: &str,
        cwd: &Path,
    ) -> Option<Observation> {
        let change = command::parse(command, cwd)?;
        let ticket = Arc::new(());
        if matches!(change, Change::Add(_) | Change::Batch(_)) {
            // Start the read immediately, not behind an earlier Git query.
            let slot = match self.tracking.jobs.try_reserve() {
                Ok(slot) => slot,
                Err(err) => {
                    eprintln!("Worktree baseline skipped: {err}");
                    return Some(Observation { ticket, change });
                }
            };
            let store = self.clone();
            let owner = owner.clone();
            let weak = Arc::downgrade(&ticket);
            let needs_baseline = matches!(change, Change::Batch(_));
            slot.send(Job::Begin(tokio::spawn(async move {
                let project = store.tracking_project(owner).await.ok()??;
                tokio::task::spawn_blocking(move || {
                    baseline::Window::capture(weak, &project.common_dir, needs_baseline)
                })
                .await
                .ok()
            })));
        }
        Some(Observation { ticket, change })
    }

    pub fn finish_command(
        &self,
        owner: &ConversationId,
        task: Option<&TaskId>,
        mut observation: Observation,
        success: bool,
    ) {
        if !success && !matches!(observation.change, Change::Batch(_)) {
            observation.change = Change::Refresh;
        }
        self.track(owner, task, observation);
    }

    fn track(&self, owner: &ConversationId, task: Option<&TaskId>, observation: Observation) {
        let job = Job::Observe {
            store: self.clone(),
            owner: owner.clone(),
            task: task.cloned(),
            observation,
        };
        if let Err(err) = self.tracking.jobs.try_send(job) {
            eprintln!("Worktree tracking skipped: {err}");
        }
    }

    pub fn adopt_worktree(&self, owner: &ConversationId, path: PathBuf) {
        self.track(
            owner,
            None,
            Observation {
                ticket: Arc::new(()),
                change: Change::Adopt(path),
            },
        );
    }

    pub fn refresh_worktrees(&self, owner: &ConversationId) {
        if self.tracking.counts.borrow().contains_key(owner.as_str()) {
            self.track(
                owner,
                None,
                Observation {
                    ticket: Arc::new(()),
                    change: Change::Check,
                },
            );
        }
    }

    async fn tracking_project(&self, owner: ConversationId) -> anyhow::Result<Option<GitProject>> {
        let Some(info) = self.conversation_info(owner).await? else {
            return Ok(None);
        };
        let checkout = match info.checkout {
            Some(checkout) => Some(checkout),
            None => worktrees::discover(&info.workspace).await?,
        };
        Ok(checkout.map(|checkout| checkout.project))
    }

    async fn registrations_intact(&self, project: &GitProject) -> anyhow::Result<bool> {
        let key = path_key(&project.common_dir);
        let paths = self
            .request(move |db| {
                let mut query = db
                    .sql
                    .prepare("SELECT registration,path FROM session_worktrees WHERE project=?")?;
                let rows = query.query_map([key], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        let admin = project.common_dir.join("worktrees");
        Ok(tokio::task::spawn_blocking(move || {
            paths.iter().all(|(id, path)| {
                let file = Path::new(path).join(".git");
                let expected = admin.join(id);
                expected.is_dir()
                    && gitdir(&file).is_ok_and(|actual| worktrees::same_path(&actual, &expected))
            })
        })
        .await?)
    }

    async fn reconcile(
        &self,
        owner: ConversationId,
        task: Option<TaskId>,
        change: Change,
        before: Option<baseline::Window>,
        pending: &mut Pending,
    ) -> anyhow::Result<()> {
        let Some(project) = self.tracking_project(owner.clone()).await? else {
            return Ok(());
        };
        if matches!(change, Change::Check) && self.registrations_intact(&project).await? {
            return Ok(());
        }
        let snapshot = Snapshot::load(project).await?;
        let removed = match &change {
            Change::Remove(path) => Some(path_key(path)),
            _ => None,
        };
        let claims = match (change, before) {
            (Change::Batch(targets), Some(window)) => window
                .additions(&snapshot, targets)
                .into_iter()
                .map(|(id, created)| {
                    (
                        id,
                        Claim {
                            owner: owner.clone(),
                            task: task.clone(),
                            created,
                            observed: std::time::Instant::now(),
                        },
                    )
                })
                .collect(),
            (change, _) => pending
                .resolve(&snapshot, change, owner, task)
                .into_iter()
                .collect(),
        };
        let next = self
            .request(move |db| snapshot.apply(db, claims, removed))
            .await?;
        self.tracking.counts.send_if_modified(|counts| {
            if *counts == next {
                return false;
            }
            *counts = next;
            true
        });
        Ok(())
    }
}

fn gitdir(file: &Path) -> anyhow::Result<PathBuf> {
    let metadata = file.symlink_metadata()?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= 8192,
        "Invalid worktree metadata"
    );
    let mut text = String::new();
    std::fs::File::open(file)?
        .take(8193)
        .read_to_string(&mut text)?;
    let target = text
        .trim_end()
        .strip_prefix("gitdir: ")
        .ok_or_else(|| anyhow::anyhow!("Invalid Git directory pointer"))?;
    Ok(file.with_file_name(target))
}

struct Snapshot {
    project: String,
    // The administrative directory survives moves, even if intermediate paths were never observed.
    linked: HashMap<String, String>,
}

impl Snapshot {
    async fn load(project: GitProject) -> anyhow::Result<Self> {
        let entries = worktrees::list(&project.common_dir).await?;
        anyhow::ensure!(
            entries
                .first()
                .is_some_and(|entry| worktrees::same_path(&entry.path, &project.main)),
            "Git project identity changed"
        );
        tokio::task::spawn_blocking(move || {
            let mut linked = HashMap::new();
            let admin = project.common_dir.join("worktrees");
            for entry in entries.into_iter().skip(1) {
                if !entry.path.try_exists()? {
                    continue;
                }
                let dir = gitdir(&entry.path.join(".git"))?;
                anyhow::ensure!(
                    dir.parent()
                        .is_some_and(|p| worktrees::same_path(p, &admin))
                        && dir.is_dir(),
                    "Worktree registration changed"
                );
                let id = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| anyhow::anyhow!("Invalid registration name"))?;
                anyhow::ensure!(
                    linked
                        .insert(id.to_owned(), path_key(&entry.path))
                        .is_none(),
                    "Duplicate Git registration"
                );
            }
            Ok(Self {
                project: path_key(&project.common_dir),
                linked,
            })
        })
        .await?
    }

    fn apply(
        self,
        db: &mut Database,
        claims: Vec<(String, Claim)>,
        removed: Option<String>,
    ) -> super::Result<Counts> {
        let tx = db.sql.transaction()?;
        // Optional metadata must not gate opening or migrating a conversation.
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS session_worktrees (
                project TEXT NOT NULL, registration TEXT NOT NULL, path TEXT NOT NULL,
                owner TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                creator_task TEXT, PRIMARY KEY(project, registration)
            ) STRICT;
            CREATE INDEX IF NOT EXISTS worktree_owner ON session_worktrees(owner);",
        )?;
        if let Some(path) = removed {
            tx.execute(
                "DELETE FROM session_worktrees WHERE project=? AND path=?",
                params![self.project, path],
            )?;
        }
        let saved = {
            let mut query =
                tx.prepare("SELECT registration,path FROM session_worktrees WHERE project=?")?;
            let rows = query.query_map([&self.project], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, old) in saved {
            match self.linked.get(&id) {
                Some(path) if path != &old => {
                    tx.execute(
                        "UPDATE session_worktrees SET path=? WHERE project=? AND registration=?",
                        params![path, self.project, id],
                    )?;
                }
                None => {
                    tx.execute(
                        "DELETE FROM session_worktrees WHERE project=? AND registration=?",
                        params![self.project, id],
                    )?;
                }
                _ => {}
            }
        }
        for (id, claim) in claims {
            // Git may reuse an administrative name after removal. Only a verified
            // creation starts a new lifetime; a delegation never replaces an owner.
            tx.execute(
                "INSERT INTO session_worktrees(project,registration,path,owner,creator_task)
                        VALUES(?,?,?,?,?) ON CONFLICT(project,registration) DO UPDATE SET
                        owner=excluded.owner, creator_task=excluded.creator_task WHERE ?",
                params![
                    self.project,
                    id,
                    self.linked[&id],
                    claim.owner.as_str(),
                    claim.task.as_ref().map(TaskId::as_str),
                    claim.created
                ],
            )?;
        }
        tx.commit()?;
        counts(db)
    }
}

fn path_key(path: &Path) -> String {
    use std::path::Component;
    // Git expands Windows short names and symlinked parents, even when
    // the checkout itself has already moved by the time we observe it.
    let resolved = path
        .canonicalize()
        .ok()
        .or_else(|| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?)));
    let path = resolved.as_deref().unwrap_or(path);
    let mut normalized = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            normalized.pop();
        } else {
            normalized.push(part);
        }
    }
    let text = normalized.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
            .trim_start_matches("//?/")
            .to_lowercase()
    } else {
        text.into_owned()
    }
}

#[derive(Default)]
pub struct Commands(HashMap<String, Observation>);

impl Commands {
    pub fn observe(
        &mut self,
        fact: &TimelineFact,
        cwd: &Path,
        store: &Store,
        owner: &ConversationId,
        task: Option<&TaskId>,
    ) {
        match fact {
            TimelineFact::ToolCall(call) => {
                let Some(ToolReference::Command { command }) = &call.reference else {
                    return;
                };
                if self.0.contains_key(&call.id) || self.0.len() >= 64 {
                    return;
                }
                let dir = call
                    .metadata
                    .as_ref()
                    .and_then(|m| m.command_cwd.as_deref())
                    .map(|dir| cwd.join(dir));
                if let Some(observation) =
                    store.begin_command(owner, command, dir.as_deref().unwrap_or(cwd))
                {
                    self.0.insert(call.id.clone(), observation);
                }
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                if let Some(observation) = self.0.remove(activity_id) {
                    store.finish_command(
                        owner,
                        task,
                        observation,
                        *state == ActivityState::Success,
                    );
                }
            }
            TimelineFact::ToolSnapshot { fact, .. } => self.observe(fact, cwd, store, owner, task),
            _ => {}
        }
    }
}
