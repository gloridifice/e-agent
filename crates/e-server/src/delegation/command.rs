use super::*;
use crate::{
    native_acp::{OwnedProcess, ProcessError},
    storage::{ensure_private_directory, TaskChildState as State},
};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

pub(super) struct Running {
    pub epoch: u64,
    pub cancel: watch::Sender<bool>,
    pi: Option<oneshot::Sender<Option<i32>>>,
    log: Option<fs::File>,
}

impl Running {
    pub(super) fn native_pi(&self) -> bool {
        self.pi.is_some()
    }
}

pub(crate) struct Spec {
    pub id: TaskId,
    pub cwd: PathBuf,
    pub command: String,
    pub timeout: u64,
    pub backend: BackendId,
    pub log: PathBuf,
}

impl Delegation {
    pub(crate) async fn start_command(
        &mut self,
        lease: &Conversation,
        parent: &Parent,
        spec: Spec,
    ) -> anyhow::Result<(Value, bool)> {
        let id = spec.id.clone();
        ensure!(
            (1..=86400).contains(&spec.timeout),
            "Timeout must be 1..86400 seconds"
        );
        if let Some(task) = lease.task(id.clone()).await? {
            ensure!(
                parent.owns(&task)
                    && task.target_agent == "command"
                    && task.prompt_summary == spec.command
                    && task.workspace.as_deref().map(Path::new) == Some(&spec.cwd),
                "Tool identity already used"
            );
            return Ok((status(&task), false));
        }
        let dir = spec
            .log
            .parent()
            .context("No command log directory")?
            .to_owned();
        let log = spec.log.clone();
        let file = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            ensure_private_directory(dir.parent().context("Missing command log root")?)?;
            ensure_private_directory(&dir)?;
            Ok(std::fs::File::create_new(log)?)
        })
        .await??;
        if let Err(error) = lease
            .queue_command(TaskAdmission {
                id: id.clone(),
                parent_binding: parent.binding.clone(),
                parent_epoch: parent.epoch as i64,
                parent_run: parent.run.clone(),
                target_agent: "command".into(),
                prompt_summary: spec.command.clone(),
                workspace: spec.cwd.clone(),
            })
            .await
        {
            drop(file);
            let _ = fs::remove_file(&spec.log).await;
            return Err(error.into());
        }
        let (cancel, rx) = watch::channel(false);
        let (tx, pi) = oneshot::channel();
        let backend = spec.backend;
        let (log, output) = if backend == BackendId::Pi {
            (Some(fs::File::from_std(file)), None)
        } else {
            (None, Some(file))
        };
        self.commands.insert(
            id.clone(),
            Running {
                epoch: parent.epoch,
                cancel: cancel.clone(),
                pi: (backend == BackendId::Pi).then_some(tx),
                log,
            },
        );
        let result = json!({"task_id":id,"status":"running","log":spec.log,"next":"Continue independent work. Do not poll; completion wakes this session unless paused by the user."});
        let lease = lease.clone();
        self.jobs.spawn(async move {
            let outcome = run(&lease, spec, cancel, rx, pi, output).await;
            (id, backend, outcome)
        });
        Ok((result, true))
    }

    pub(crate) fn watch_command(&self, id: &TaskId) -> anyhow::Result<watch::Receiver<bool>> {
        let job = self.commands.get(id).context("Command is not running")?;
        ensure!(job.pi.is_some(), "Not a Pi command");
        Ok(job.cancel.subscribe())
    }

    pub(crate) async fn pi_output(
        &mut self,
        id: &TaskId,
        output: String,
        replace: bool,
        finished: bool,
        exit_code: Option<i32>,
    ) -> anyhow::Result<()> {
        let job = self
            .commands
            .get_mut(id)
            .context("Command is not running")?;
        ensure!(job.pi.is_some(), "Command already settled");
        let file = job.log.as_mut().context("Missing command log")?;
        if replace {
            file.set_len(0).await?;
            file.rewind().await?;
        }
        file.write_all(output.as_bytes()).await?;
        file.flush().await?;
        if finished {
            let _ = job.pi.take().expect("Pi sender").send(exit_code);
        }
        Ok(())
    }
}

pub(crate) fn log_path(
    root: &Path,
    conversation: &crate::storage::ConversationId,
    id: &TaskId,
) -> PathBuf {
    root.join("command-logs")
        .join(conversation.as_str())
        .join(format!("{}.log", id.as_str()))
}

pub async fn command_log(
    root: &Path,
    task: &AppTask,
    offset: Option<u64>,
) -> anyhow::Result<Value> {
    ensure!(task.target_agent == "command", "Not a command");
    read_log(&log_path(root, &task.conversation, &task.id), offset).await
}

async fn read_log(path: &Path, offset: Option<u64>) -> anyhow::Result<Value> {
    let mut file = fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let start = offset.unwrap_or(size.saturating_sub(8192)).min(size);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut bytes = Vec::new();
    file.take(8192).read_to_end(&mut bytes).await?;
    Ok(
        json!({"path":path,"offset":start,"next_offset":start+bytes.len() as u64,"size":size,"output":String::from_utf8_lossy(&bytes)}),
    )
}

async fn run(
    lease: &Conversation,
    spec: Spec,
    signal: watch::Sender<bool>,
    mut cancel: watch::Receiver<bool>,
    mut pi: oneshot::Receiver<Option<i32>>,
    output: Option<std::fs::File>,
) -> anyhow::Result<ChildOutcome> {
    let started = Instant::now();
    lease
        .transition_task_child(spec.id.clone(), State::Queued, State::Running, None, None)
        .await?;
    let mut owned = None;
    let status = tokio::select! {
        biased;
        _ = cancel.wait_for(|v| *v) => Err((State::Cancelled, "Cancelled".to_string())),
        _ = tokio::time::sleep(Duration::from_secs(spec.timeout)) => Err((State::Failed, "Timed out".to_string())),
        status = async {
            let Some(file) = output else { return Ok::<_,anyhow::Error>((&mut pi).await?) };
            let process = owned.insert(spawn(&spec,file)?);
            Ok(process.child.wait().await?.code())
        } => Ok(status),
    };
    let interrupted = status.is_err();
    let mut result = status.and_then(|s| s.map_err(|e| (State::Failed, e.to_string())));
    if let Some(mut process) = owned {
        if let Err(err) = process.close().await {
            result = Err((State::Uncertain, err.to_string()));
        }
    } else if spec.backend == BackendId::Pi && interrupted {
        signal.send_replace(true);
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), pi).await,
            Ok(Ok(_))
        ) {
            result = Err((
                State::Uncertain,
                "Pi did not confirm command termination".into(),
            ));
        }
    }
    let (state, code, reason) = match result {
        Ok(Some(0)) => (State::Completed, Some(0), None),
        Ok(code) => (State::Failed, code, None),
        Err((state, error)) => (state, None, Some(truncate(&error, 1800).to_string())),
    };
    if state == State::Completed {
        lease
            .store()
            .completed_command(lease.id(), &spec.command, &spec.cwd);
    }
    let elapsed = started.elapsed().as_millis() as u64;
    let tail = read_log(&spec.log, None).await.unwrap_or(Value::Null);
    let mut summary = json!({"exit_code":code,"elapsed_ms":elapsed,"log":spec.log,"bytes":tail["size"],"output":tail["output"]});
    if summary.to_string().len() > MAX_SUMMARY_BYTES {
        summary["output"] = json!("Output exceeds callback limit; read the log");
    }
    let preview = format!(
        "{} · {} · {}",
        code.map_or_else(|| state.as_str().to_owned(), |n| format!("exit {n}")),
        e_runtime::format_duration_ms(elapsed),
        spec.log.display()
    );
    delivery::SessionCallback {
        state,
        result: Some(summary.to_string()),
        reason,
    }
    .enqueue(lease, spec.id, State::Running)
    .await?;
    Ok(ChildOutcome {
        state,
        first_line: Some(preview),
    })
}

fn spawn(spec: &Spec, file: std::fs::File) -> anyhow::Result<OwnedProcess> {
    ensure!(
        spec.backend == BackendId::Codex,
        "Unsupported command owner"
    );
    #[cfg(windows)]
    let mut cmd = {
        let system = std::env::var_os("SystemRoot").context("Missing Windows system root")?;
        let mut c = tokio::process::Command::new(
            PathBuf::from(system).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
        );
        c.args(["-NoProfile", "-NonInteractive", "-Command"]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c");
        c
    };
    cmd.current_dir(&spec.cwd)
        .arg(&spec.command)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    Ok(OwnedProcess::spawn(cmd).map_err(|e| match e {
        ProcessError::Own(e) | ProcessError::Spawn(e) => e,
    })?)
}
