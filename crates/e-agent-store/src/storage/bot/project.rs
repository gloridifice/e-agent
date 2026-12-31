use super::*;
use crate::worktrees;
use e_runtime::bot::{Shape, Tone};

fn sample<T: Copy, const N: usize>(values: [T; N]) -> Result<T> {
    let limit = 256 - 256 % N;
    loop {
        let mut byte = [0];
        getrandom::fill(&mut byte).map_err(|_| Error::Entropy)?;
        let index = usize::from(byte[0]);
        if index < limit {
            return Ok(values[index % N]);
        }
    }
}

const INVALID_PROJECT: Error = Error::Invalid("cannot verify project directory");

pub(super) struct Project {
    pub(super) key: String,
    cwd: PathBuf,
    root: PathBuf,
    common_dir: Option<PathBuf>,
    main: Option<PathBuf>,
}

async fn directory(path: &Path) -> Result<PathBuf> {
    label(&workspace_path(path)?, 8192)?;
    let path = tokio::fs::canonicalize(path)
        .await
        .map_err(|_| INVALID_PROJECT)?;
    if !tokio::fs::metadata(&path)
        .await
        .map_err(|_| INVALID_PROJECT)?
        .is_dir()
    {
        return Err(INVALID_PROJECT);
    }
    Ok(path)
}

// A failed Git query in a checkout must not silently register a second, directory-only Bot.
fn check_non_git(cwd: &Path) -> Result<()> {
    for parent in cwd.ancestors() {
        if parent
            .join(".git")
            .try_exists()
            .map_err(|_| INVALID_PROJECT)?
            || (parent.join("HEAD").is_file() && parent.join("objects").is_dir())
        {
            return Err(INVALID_PROJECT);
        }
    }
    Ok(())
}

impl Project {
    pub(super) async fn resolve(state: &Path, path: &Path) -> Result<Self> {
        let cwd = directory(path).await?;
        let scratch = directory(state).await?.join("workspace");
        if cwd.starts_with(&scratch) {
            return Err(INVALID_PROJECT);
        }
        let Some((root, common_dir)) = worktrees::checkout(path)
            .await
            .map_err(|_| INVALID_PROJECT)?
        else {
            let dir = cwd.clone();
            access::blocking(move || check_non_git(&dir)).await?;
            // Preserve the application's execution path when canonicalization only
            // added the Windows verbatim prefix. A second spelling splits the sidebar.
            #[cfg(windows)]
            let root = cwd
                .to_str()
                .and_then(|s| s.strip_prefix(r"\\?\"))
                .map(Path::new)
                .filter(|plain| *plain == path)
                .unwrap_or(&cwd);
            #[cfg(not(windows))]
            let root = &cwd;
            return Ok(Self {
                key: format!("dir:{}", workspace_path(&cwd)?),
                root: root.to_owned(),
                cwd,
                common_dir: None,
                main: None,
            });
        };
        let common = directory(&common_dir).await?;
        if !cwd.starts_with(directory(&root).await?) || common.starts_with(&scratch) {
            return Err(INVALID_PROJECT);
        }
        Ok(Self {
            key: format!("git:{}", workspace_path(&common)?),
            cwd,
            root,
            common_dir: Some(common_dir),
            main: None,
        })
    }

    // Only registration needs a worktree list. Per-turn checks use just the common directory.
    pub(super) async fn registration(state: &Path, path: &Path) -> Result<Self> {
        let mut project = Self::resolve(state, path).await?;
        if let Some(common) = &project.common_dir {
            let main = worktrees::list(common)
                .await
                .map_err(|_| INVALID_PROJECT)?
                .into_iter()
                .next()
                .ok_or(INVALID_PROJECT)?;
            if !main.unavailable && main.path != project.root {
                let candidate = Self::resolve(state, &main.path).await?;
                if candidate.key == project.key
                    && directory(&candidate.root).await? == candidate.cwd
                {
                    project.root = candidate.root;
                }
            }
            project.main = Some(main.path);
        }
        Ok(project)
    }

    pub(super) fn check_workspace(&self, sql: &Connection) -> Result<()> {
        temporary::reject_nested(sql, &self.cwd)?;
        if self.cwd != self.root {
            temporary::reject_nested(sql, &self.root)?;
        }
        Ok(())
    }

    pub(super) fn owner(&self, sql: &Connection) -> Result<Option<ConversationId>> {
        Ok(sql
            .query_row(
                "SELECT conversation FROM workspace_bots WHERE project=?",
                [&self.key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(super) fn matches(&self, sql: &Connection, owner: &ConversationId) -> Result<bool> {
        self.check_workspace(sql)?;
        Ok(self.owner(sql)?.as_ref() == Some(owner))
    }

    pub(super) fn insert(
        &self,
        sql: &Connection,
        id: &ConversationId,
        requested: &Path,
    ) -> Result<()> {
        let name = e_runtime::bot::initial_name(requested);
        label(&name, 128)?;
        let appearance = (sample(Shape::ALL)?, sample(Tone::ALL)?);
        let root = workspace_path(&self.root)?;
        label(&root, 8192)?;
        let main = self.main.as_deref().map(workspace_path).transpose()?;
        let common = self.common_dir.as_deref().map(workspace_path).transpose()?;
        let route = Route {
            backend: BackendId::Pi,
            model: None,
        };
        sql.execute(
            "INSERT INTO conversations(id,workspace,title,project_root,git_common_dir,worktree_root,shared_route,saved)
             VALUES(?,?,?,?,?,?,?,1)",
            params![id, root, name, main, common, main.as_ref().map(|_| &root), serde_json::to_string(&route)?],
        )?;
        sql.execute(
            "INSERT INTO workspace_bots(conversation,project,root,name,appearance) VALUES(?,?,?,?,?)",
            params![id, self.key, root, name, serde_json::to_string(&appearance)?],
        )?;
        Ok(())
    }
}
