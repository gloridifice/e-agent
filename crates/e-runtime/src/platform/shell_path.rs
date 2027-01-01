//! Only native agent hosts initialize the shell path. Synchronous lookups, UI
//! renders and the service launcher must never start a shell or wait for one.
use std::{
    env,
    ffi::OsString,
    io,
    path::PathBuf,
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::watch,
    time::{timeout_at, Instant},
};

#[cfg(windows)]
mod windows;

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);
const BUDGET: Duration = Duration::from_secs(2);
const BASH_BUDGET: Duration = Duration::from_secs(3);
const RETRY_AFTER: Duration = Duration::from_secs(15);
const PROBING: &str = "EAGENT_SHELL_PATH_PROBE";

#[derive(Default)]
struct Cache {
    snapshot: Option<Snapshot>,
    running: Option<watch::Receiver<()>>,
}

struct Snapshot {
    path: OsString,
    sources: Sources,
    finished: Instant,
    complete: bool,
}

#[derive(Clone, Default)]
struct Sources {
    interactive: Option<OsString>,
    profile: Option<OsString>,
    persisted: Vec<PathBuf>,
}

pub(super) fn cached() -> Option<OsString> {
    CACHE
        .lock()
        .unwrap()
        .snapshot
        .as_ref()
        .map(|s| s.path.clone())
}

pub async fn prepare_search_path() {
    ensure(None).await;
}

/// A zero maximum age forces a new scan, including during failure cooldown.
pub async fn refresh_search_path(max_age: Duration) {
    ensure(Some(max_age)).await;
}

async fn ensure(max_age: Option<Duration>) {
    if env::var_os(PROBING).is_some() {
        return;
    }
    let done = CACHE.lock().unwrap().scan(max_age);
    if let Some(mut done) = done {
        let _ = done.changed().await;
    }
}

impl Cache {
    fn scan(&mut self, max_age: Option<Duration>) -> Option<watch::Receiver<()>> {
        if let Some(running) = self.running.as_ref().filter(|rx| rx.has_changed().is_ok()) {
            return Some(running.clone());
        }
        let sources = match &self.snapshot {
            Some(last) => {
                let limit = match (last.complete, max_age) {
                    (true, age) => age?,
                    (false, Some(Duration::ZERO)) => Duration::ZERO,
                    (false, _) => RETRY_AFTER,
                };
                if last.finished.elapsed() < limit {
                    return None;
                }
                last.sources.clone()
            }
            None => Sources::default(),
        };
        // The task owns the signal so cancelling a caller only drops its receiver.
        let (signal, done) = watch::channel(());
        self.running = Some(done.clone());
        tokio::spawn(async move {
            let snapshot = Snapshot::refresh(sources).await;
            let mut cache = CACHE.lock().unwrap();
            cache.snapshot = Some(snapshot);
            cache.running = None;
            drop(signal);
        });
        Some(done)
    }
}

impl Snapshot {
    async fn refresh(mut sources: Sources) -> Self {
        let complete = discover(&mut sources).await;
        let recovered = sources
            .interactive
            .iter()
            .chain(&sources.profile)
            .flat_map(env::split_paths);
        let path = super::compose_path(recovered.chain(sources.persisted.iter().cloned()));
        Self {
            path,
            sources,
            finished: Instant::now(),
            complete,
        }
    }
}

#[derive(Default)]
struct Plan {
    interactive: Option<Command>,
    profile: Option<Command>,
    persisted: Vec<PathBuf>,
}

async fn discover(sources: &mut Sources) -> bool {
    let start = Instant::now();
    let deadline = start + BUDGET;
    let Ok(Ok(plan)) = timeout_at(deadline, tokio::task::spawn_blocking(bootstrap)).await else {
        return false;
    };
    sources.persisted = plan.persisted;
    let Some(profile) = plan.profile else {
        return false;
    };
    let mut complete = true;
    let deadline = if let Some(interactive) = plan.interactive {
        match probe(interactive, deadline).await {
            Ok(path) => sources.interactive = Some(path),
            Err(_) => complete = false,
        }
        (start + BASH_BUDGET).min(Instant::now() + BUDGET)
    } else {
        deadline
    };
    match probe(profile, deadline).await {
        Ok(path) => sources.profile = Some(path),
        Err(_) => complete = false,
    }
    complete
}

#[cfg(unix)]
fn bootstrap() -> Plan {
    use nix::unistd::{Uid, User};
    let shell = env::var_os("SHELL").map(PathBuf::from).or_else(|| {
        User::from_uid(Uid::current())
            .ok()
            .flatten()
            .map(|user| user.shell)
    });
    let Some(shell) = shell.filter(|path| super::is_executable(path)) else {
        return Plan::default();
    };
    let command = |flags: &str| {
        let mut cmd = Command::new(&shell);
        cmd.current_dir("/")
            .env("PATH", super::ordered_path([]))
            .args([flags, r#"printf '\000%s\000' "$PATH""#]);
        super::process::new_session(&mut cmd);
        cmd
    };
    // Login Bash need not source .bashrc, unlike a regular Linux terminal.
    let bash = cfg!(target_os = "linux") && shell.file_name().is_some_and(|name| name == "bash");
    Plan {
        interactive: bash.then(|| command("-ic")),
        profile: Some(command("-ilc")),
        ..Plan::default()
    }
}

#[cfg(windows)]
fn bootstrap() -> Plan {
    let (persisted, profile) = windows::bootstrap();
    Plan {
        persisted,
        profile,
        ..Plan::default()
    }
}

async fn probe(mut command: Command, deadline: Instant) -> io::Result<OsString> {
    let mut child = command
        .env(PROBING, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    #[cfg(windows)]
    let job = windows::job(&child);
    let result = timeout_at(deadline, read_path(&mut child)).await;
    if !matches!(result, Ok(Ok(_))) {
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            let _ = super::process::kill_process_group(pid as i32);
        }
        #[cfg(windows)]
        windows::stop(job);
        let _ = child.start_kill();
    }
    result?
}

async fn read_path(child: &mut Child) -> io::Result<OsString> {
    // Profiles can print banners, even without a trailing newline. Only accept
    // a complete NUL-delimited value, never lines from profile output.
    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout).take(128 * 1024);
    let mut bytes = Vec::new();
    reader.read_until(0, &mut bytes).await?;
    bytes.clear();
    reader.read_until(0, &mut bytes).await?;
    if bytes.pop() != Some(0) || !child.wait().await?.success() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes))
    }
    #[cfg(windows)]
    String::from_utf8(bytes)
        .map(OsString::from)
        .map_err(io::Error::other)
}
