use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use crate::storage::{GitCheckout, GitProject};
use anyhow::{ensure, Context};
use tokio::{io::AsyncReadExt, time::timeout};

pub struct Worktree {
    pub(crate) path: PathBuf,
    revision: String,
    branch: Option<String>,
    pub(crate) unavailable: bool,
}

pub async fn discover(cwd: &Path) -> anyhow::Result<Option<GitCheckout>> {
    match discover_checked(cwd).await {
        Ok(project) => Ok(project),
        Err(error) => {
            eprintln!("Git discovery unavailable: {error}");
            Ok(None)
        }
    }
}

async fn discover_checked(cwd: &Path) -> anyhow::Result<Option<GitCheckout>> {
    let Some((root, common_dir)) = checkout(cwd).await? else {
        return Ok(None);
    };
    let main = list(&common_dir)
        .await?
        .into_iter()
        .next()
        .context("Git did not report a main worktree")?;
    Ok(Some(GitCheckout {
        project: GitProject {
            main: main.path,
            common_dir,
        },
        root,
    }))
}

pub async fn available(cwd: &Path, saved: Option<&GitCheckout>) -> anyhow::Result<bool> {
    if !cwd.is_dir() {
        return Ok(false);
    }
    let Some(saved) = saved else { return Ok(true) };
    Ok(match checkout(cwd).await {
        Ok(Some((root, common))) => {
            same_path(&root, &saved.root) && same_path(&common, &saved.project.common_dir)
        }
        _ => {
            eprintln!("Cannot verify Git identity; retaining the saved local workspace");
            cwd.is_dir()
        }
    })
}

pub async fn describe(project: &GitProject, root: &Path, cwd: &Path) -> anyhow::Result<String> {
    let mut lines = vec![format!("Project: {}", project.main.display())];
    let mut current = false;
    for entry in list(&project.common_dir).await? {
        let selected = same_path(&entry.path, root);
        current |= selected;
        lines.push(format!(
            "{} {} · {} · {}{}",
            if selected { "*" } else { " " },
            entry.name(),
            entry.revision,
            entry.path.display(),
            if entry.unavailable {
                " (unavailable)"
            } else {
                ""
            }
        ));
    }
    if !current {
        lines.push(format!("* {} (not listed)", cwd.display()));
    }
    Ok(lines.join("\n"))
}

pub async fn resolve(project: &GitProject, selector: &str) -> anyhow::Result<PathBuf> {
    Ok(resolve_child(Some(&project.common_dir), selector)
        .await?
        .0
        .path)
}

pub(crate) async fn delegated(
    cwd: &Path,
    saved: Option<&GitCheckout>,
    selector: &str,
) -> anyhow::Result<(PathBuf, Option<String>)> {
    // A long-lived conversation can predate `git init`.
    let common = match saved {
        Some(checkout) => Some(checkout.project.common_dir.clone()),
        None => match checkout(cwd).await {
            Ok(identity) => identity.map(|(_, common)| common),
            Err(error) => {
                eprintln!("Cannot verify parent Git identity: {error}");
                None
            }
        },
    };
    let (entry, main) = resolve_child(common.as_deref(), selector).await?;
    let main = main
        .as_deref()
        .or_else(|| saved.map(|c| c.project.main.as_path()));
    let linked = main.is_none_or(|path| !same_path(&entry.path, path));
    let label = linked.then(|| {
        entry
            .branch
            .as_deref()
            .unwrap_or_else(|| entry.name())
            .chars()
            .filter(|c| !c.is_control())
            .take(256)
            .collect()
    });
    Ok((entry.path, label))
}

async fn resolve_child(
    common_dir: Option<&Path>,
    selector: &str,
) -> anyhow::Result<(Worktree, Option<PathBuf>)> {
    ensure!(
        !selector.is_empty(),
        "Specify a worktree name or an absolute path"
    );
    let path = Path::new(selector);
    let entries = match common_dir {
        Some(common) => list(common).await,
        None => Err(anyhow::anyhow!("No saved Git metadata")),
    };
    let entries = match entries {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("Cannot list Git worktrees: {error}");
            ensure!(
                common_dir.is_some() || path.is_absolute(),
                "Selecting a worktree by name requires a saved Git project; specify an existing absolute directory instead"
            );
            ensure!(
                path.is_absolute() && path.is_dir(),
                "Specify an existing absolute directory when Git is unavailable"
            );
            if let Ok(Some((root, common))) = checkout(path).await {
                ensure!(
                    same_path(&root, path) && common_dir.is_some_and(|p| same_path(&common, p)),
                    "Worktree belongs to another Git project or is not a checkout root"
                );
            }
            return Ok((Worktree::local(path.to_owned()), None));
        }
    };
    let main = entries.first().map(|entry| entry.path.clone());
    let mut matches = entries.into_iter().filter(|entry| {
        if path.is_absolute() {
            path == entry.path || same_path(path, &entry.path)
        } else {
            selector == entry.name()
        }
    });
    let entry = matches
        .next()
        .with_context(|| format!("No existing worktree in this project matches {selector:?}"))?;
    let paths: Vec<_> = std::iter::once(entry.path.display().to_string())
        .chain(matches.map(|entry| entry.path.display().to_string()))
        .collect();
    ensure!(
        paths.len() == 1,
        "Ambiguous worktree {selector:?}; use an absolute path: {}",
        paths.join(", ")
    );
    ensure!(
        entry.path.is_dir() && entry.revision != "bare repository",
        "Worktree directory is unavailable: {}",
        entry.path.display()
    );
    if let Ok(Some((root, common))) = checkout(&entry.path).await {
        ensure!(
            same_path(&root, &entry.path) && common_dir.is_some_and(|p| same_path(&common, p)),
            "Worktree no longer belongs to this Git project: {}",
            entry.path.display()
        );
        Ok((entry, main))
    } else {
        eprintln!("Cannot verify Git metadata; using the existing worktree directory");
        Ok((Worktree::local(entry.path), main))
    }
}

impl Worktree {
    fn local(path: PathBuf) -> Self {
        let revision = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self {
            path,
            revision,
            branch: None,
            unavailable: true,
        }
    }

    fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

async fn checkout(cwd: &Path) -> anyhow::Result<Option<(PathBuf, PathBuf)>> {
    if !cwd.is_dir() {
        return Ok(None);
    }
    let Some(output) = git([
        "-C".as_ref(),
        cwd.as_os_str(),
        "rev-parse".as_ref(),
        "--path-format=absolute".as_ref(),
        "--show-toplevel".as_ref(),
        "--git-common-dir".as_ref(),
    ])
    .await?
    else {
        return Ok(None);
    };
    let mut lines = output.lines().map(PathBuf::from);
    let root = lines
        .next()
        .context("Git did not report the checkout root")?;
    let common = lines
        .next()
        .context("Git did not report the common directory")?;
    ensure!(
        lines.next().is_none() && root.is_absolute() && common.is_absolute(),
        "Invalid Git checkout paths"
    );
    Ok(Some((root, common)))
}

pub(crate) async fn list(common_dir: &Path) -> anyhow::Result<Vec<Worktree>> {
    ensure!(
        common_dir.is_dir(),
        "Saved Git project is unavailable: {}",
        common_dir.display()
    );
    let text = git([
        "--git-dir".as_ref(),
        common_dir.as_os_str(),
        "worktree".as_ref(),
        "list".as_ref(),
        "--porcelain".as_ref(),
        "-z".as_ref(),
    ])
    .await?
    .context("Could not list worktrees for the saved Git project")?;
    text.split("\0\0")
        .filter(|record| !record.is_empty())
        .map(|record| {
            let mut fields = record.split('\0');
            let path = PathBuf::from(
                fields
                    .next()
                    .and_then(|line| line.strip_prefix("worktree "))
                    .context("Invalid Git worktree listing")?,
            );
            ensure!(
                path.is_absolute(),
                "Git returned a non-absolute worktree path"
            );
            let mut unavailable = !path.is_dir();
            let mut revision = "detached HEAD".to_owned();
            let mut branch_name = None;
            let mut head = None;
            for field in fields {
                if let Some(branch) = field.strip_prefix("branch refs/heads/") {
                    revision = branch.into();
                    branch_name = Some(branch.to_owned());
                } else if let Some(oid) = field.strip_prefix("HEAD ") {
                    head = oid.get(..8);
                } else if field == "bare" {
                    revision = "bare repository".into();
                    unavailable = true;
                } else if field == "prunable" || field.starts_with("prunable ") {
                    unavailable = true;
                }
            }
            if let Some(head) = head.filter(|_| revision == "detached HEAD") {
                revision.push(' ');
                revision.push_str(head);
            }
            Ok(Worktree {
                path,
                revision,
                branch: branch_name,
                unavailable,
            })
        })
        .collect()
}

async fn git<const N: usize>(args: [&std::ffi::OsStr; N]) -> anyhow::Result<Option<String>> {
    let mut command = e_runtime::background_process::async_command("git");
    // Resolve the saved checkout, not a repository or index inherited from the caller.
    command
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_PREFIX")
        .env_remove("GIT_NAMESPACE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Could not start Git"),
    };
    timeout(Duration::from_secs(3), async {
        const LIMIT: u64 = 1024 * 1024;
        let mut buffer = Vec::new();
        child
            .stdout
            .take()
            .context("Missing Git stdout")?
            .take(LIMIT + 1)
            .read_to_end(&mut buffer)
            .await?;
        ensure!(
            buffer.len() as u64 <= LIMIT,
            "Git worktree metadata exceeds the read limit"
        );
        if !child.wait().await?.success() {
            return Ok(None);
        }
        Ok(Some(
            String::from_utf8(buffer).context("Git worktree paths must be UTF-8")?,
        ))
    })
    .await
    .context("Git worktree query timed out")?
}
