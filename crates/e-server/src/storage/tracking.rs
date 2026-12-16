use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use e_runtime::agent::{ActivityState, TimelineFact, ToolReference};
use rusqlite::params;
use tokio::sync::{mpsc, oneshot, watch};

use super::{ConversationId, Database, GitProject, Store, TaskId};
use crate::worktrees;

#[cfg(test)]
mod tests;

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
pub(crate) struct Tracker {
    jobs: mpsc::Sender<Job>,
    counts: watch::Sender<Counts>,
}

enum Job {
    Observe {
        store: Store,
        owner: ConversationId,
        task: Option<TaskId>,
        change: Change,
    },
    Drain(oneshot::Sender<()>),
}

enum Change {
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
            Change::Add(path) | Change::Adopt(path) => {
                let target = key(&path);
                if created {
                    self.0.remove(&target);
                }
                (
                    target,
                    Claim {
                        owner,
                        task,
                        created,
                        observed: std::time::Instant::now(),
                    },
                )
            }
            Change::Move(from, to) => {
                let mut claim = self.0.remove(&key(&from))?;
                claim.created = false;
                (key(&to), claim)
            }
            Change::Remove(path) => {
                self.0.remove(&key(&path));
                return None;
            }
            Change::Refresh => return None,
        };
        let matched = snapshot.linked.iter().find(|(_, path)| **path == target.1);
        if created || moved || matched.is_none() {
            if self.0.len() >= 64 {
                if let Some(oldest) = self
                    .0
                    .iter()
                    .min_by_key(|(_, c)| c.observed)
                    .map(|(key, _)| key.clone())
                {
                    self.0.remove(&oldest);
                }
            }
            self.0.entry(target).or_insert_with(|| claim.clone());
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
            while let Some(job) = rx.recv().await {
                match job {
                    Job::Observe {
                        store,
                        owner,
                        task,
                        change,
                    } => {
                        if let Err(error) = store.reconcile(owner, task, change, &mut pending).await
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

    pub(crate) async fn drain(&self) {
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

    pub(crate) fn subscribe(&self) -> watch::Receiver<Counts> {
        self.counts.subscribe()
    }
}

impl Store {
    fn track(&self, owner: &ConversationId, task: Option<&TaskId>, change: Change) {
        let job = Job::Observe {
            store: self.clone(),
            owner: owner.clone(),
            task: task.cloned(),
            change,
        };
        if let Err(err) = self.tracking.jobs.try_send(job) {
            eprintln!("Worktree tracking skipped: {err}");
        }
    }

    pub(crate) fn completed_command(&self, owner: &ConversationId, command: &str, cwd: &Path) {
        if let Some(change) = operation(command, cwd, true) {
            self.track(owner, None, change);
        }
    }

    pub(crate) fn adopt_worktree(&self, owner: &ConversationId, path: PathBuf) {
        self.track(owner, None, Change::Adopt(path));
    }

    pub(crate) fn refresh_worktrees(&self, owner: &ConversationId) {
        if self.tracking.counts.borrow().contains_key(owner.as_str()) {
            self.track(owner, None, Change::Refresh);
        }
    }

    async fn reconcile(
        &self,
        owner: ConversationId,
        task: Option<TaskId>,
        change: Change,
        pending: &mut Pending,
    ) -> anyhow::Result<()> {
        let Some(info) = self.conversation_info(owner.clone()).await? else {
            return Ok(());
        };
        let checkout = match info.checkout {
            Some(checkout) => Some(checkout),
            None => worktrees::discover(&info.workspace).await?,
        };
        let Some(checkout) = checkout else {
            return Ok(());
        };
        let snapshot = Snapshot::load(checkout.project).await?;
        let removed = match &change {
            Change::Remove(path) => Some(path_key(path)),
            _ => None,
        };
        let claim = pending.resolve(&snapshot, change, owner, task);
        let next = self
            .request(move |db| snapshot.apply(db, claim, removed))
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
                let file = entry.path.join(".git");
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
                let dir = entry.path.join(target);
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
        claim: Option<(String, Claim)>,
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
        if let Some((id, claim)) = claim {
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
pub(crate) struct Commands(HashMap<String, Change>);

impl Commands {
    pub(crate) fn observe(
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
                self.0.remove(&call.id);
                if !command.contains("worktree") || self.0.len() >= 64 {
                    return;
                }
                let dir = call
                    .metadata
                    .as_ref()
                    .and_then(|m| m.command_cwd.as_deref())
                    .map(|dir| cwd.join(dir));
                if let Some(change) = operation(command, dir.as_deref().unwrap_or(cwd), true) {
                    self.0.insert(call.id.clone(), change);
                }
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                if let Some(change) = self
                    .0
                    .remove(activity_id)
                    .filter(|_| *state == ActivityState::Success)
                {
                    store.track(owner, task, change);
                }
            }
            TimelineFact::ToolSnapshot { fact, .. } => self.observe(fact, cwd, store, owner, task),
            _ => {}
        }
    }
}

// Only a direct Git invocation has a result that proves `add` actually ran.
fn operation(command: &str, cwd: &Path, allow_shell: bool) -> Option<Change> {
    if !command.contains("worktree") || command.contains(['$', '`', '%', '!']) {
        return None;
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for ch in command.trim().chars().chain([' ']) {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ";&|\n<>#*?[]{}~()^".contains(ch) {
            return None;
        } else if ch.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if quote.is_some() {
        return None;
    }
    let mut args = words.iter().map(String::as_str);
    let program = args
        .next()?
        .rsplit(['/', '\\'])
        .next()?
        .to_ascii_lowercase();
    match program.trim_end_matches(".exe") {
        "git" => (),
        "bash" | "sh" | "zsh" | "pwsh" | "powershell" | "cmd" if allow_shell => {
            let script = args.next_back()?;
            let flag = args.next_back()?.to_ascii_lowercase();
            if !matches!(flag.as_str(), "-c" | "-lc" | "-command" | "/c")
                || !args.all(|a| {
                    matches!(
                        a.to_ascii_lowercase().as_str(),
                        "-noprofile" | "-noninteractive" | "-nologo" | "/d" | "/s"
                    )
                })
            {
                return None;
            }
            return operation(script, cwd, false);
        }
        _ => return None,
    }
    let mut dir = cwd.to_owned();
    loop {
        match args.next()? {
            "worktree" => break,
            "-C" => dir.push(args.next()?),
            "-c" => {
                args.next()?;
            }
            "--no-pager" | "--no-optional-locks" => continue,
            _ => return None,
        }
    }
    let verb = args.next()?;
    match verb {
        "prune" | "list" => return Some(Change::Refresh),
        "add" | "move" | "remove" => (),
        _ => return None,
    }
    let target = loop {
        match args.next()? {
            "-b" | "-B" | "--reason" => {
                args.next()?;
            }
            "--" => break args.next()?,
            arg if arg.starts_with('-') => continue,
            path => break path,
        }
    };
    let path = dir.join(target);
    Some(match verb {
        "move" => Change::Move(path, dir.join(args.next()?)),
        "remove" => Change::Remove(path),
        _ => Change::Add(path),
    })
}
