use e_runtime::host_catalog::Branch;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{Mutex, Semaphore},
    time::{timeout, Instant},
};

static PROBES: Semaphore = Semaphore::const_new(4);

#[derive(Default)]
pub(super) struct Probe(Mutex<Option<(Instant, Option<Branch>)>>);

impl Probe {
    pub(super) async fn read(&self, path: &Path) -> Option<Branch> {
        let mut last = self.0.lock().await;
        if let Some((when, status)) = &*last {
            if when.elapsed() < Duration::from_secs(3) {
                return status.clone();
            }
        }
        let status = timeout(Duration::from_secs(4), read(path))
            .await
            .ok()
            .flatten();
        *last = Some((Instant::now(), status.clone()));
        status
    }
}

async fn read(path: &Path) -> Option<Branch> {
    let _slot = PROBES.acquire().await.ok()?;
    let (0, name) = git(path, Branch::NAME).await? else {
        return None;
    };
    if name.is_empty() || crate::tool_privacy::protected(&name) {
        return None;
    }
    let (code, counts) = git(path, Branch::DIVERGENCE).await?;
    let dirty = match git(path, Branch::DIRTY).await?.0 {
        1 => true,
        0 | 128 => false, // An unborn branch has no HEAD.
        _ => return None,
    };
    let branch = Branch::from_status(name, dirty, (code == 0).then_some(counts.as_str()));
    branch.valid().then_some(branch)
}

async fn git(path: &Path, args: &[&str]) -> Option<(i32, String)> {
    let mut command = Command::from(Branch::command(path));
    if let Some(parent) = path.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
    let mut child = command
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(1025)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > 1024 {
        return None;
    }
    let status = child.wait().await.ok()?.code()?;
    Some((status, String::from_utf8(bytes).ok()?.trim().to_owned()))
}
