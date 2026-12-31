use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

#[cfg(windows)]
mod job;
#[cfg(target_os = "linux")]
mod linux;

enum Input {
    Write(Vec<u8>),
    Resize(PtySize),
}

pub struct Pty {
    input: mpsc::SyncSender<Input>,
    #[cfg(windows)]
    job: job::Job,
    #[cfg(unix)]
    session: Arc<Mutex<Session>>,
    #[cfg(target_os = "linux")]
    _wake_on_close: std::os::unix::net::UnixStream,
}

#[cfg(unix)]
struct Session {
    master: Box<dyn portable_pty::MasterPty + Send>,
    shell: Option<i32>,
}

#[cfg(unix)]
impl Session {
    fn foreground(&self) -> Option<i32> {
        let shell = self.shell?;
        self.master
            .process_group_leader()
            .filter(|&group| group > 1 && group != shell)
    }

    fn running(&mut self, child: &mut dyn portable_pty::Child) -> bool {
        // Serialize reaping with close: never signal a recycled shell PID.
        if self.shell.is_some() && matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        self.shell = None;
        false
    }

    fn stop(&mut self) {
        use e_runtime::platform::process::kill_process_group;
        // portable-pty starts a new session. Job control can move the foreground
        // pipeline into a separate process group on this controlling terminal.
        if let Some(group) = self.foreground() {
            let _ = kill_process_group(group);
        }
        if let Some(shell) = self.shell.take() {
            let _ = kill_process_group(shell);
        }
    }
}

#[cfg(unix)]
impl Drop for Pty {
    fn drop(&mut self) {
        // The control thread may be blocked writing to a non-reading program.
        self.session.lock().unwrap().stop();
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        ..PtySize::default()
    }
}

impl Pty {
    pub fn open(
        program: OsString,
        args: Vec<OsString>,
        cwd: PathBuf,
        cols: u16,
        rows: u16,
        exited: async_channel::Sender<portable_pty::ExitStatus>,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Result<(Self, async_channel::Receiver<Vec<u8>>)> {
        // portable-pty silently substitutes HOME for a missing working directory.
        anyhow::ensure!(
            cwd.is_dir(),
            "Terminal directory unavailable: {}",
            cwd.display()
        );
        let pair = native_pty_system().openpty(size(cols, rows))?;
        #[cfg(target_os = "linux")]
        let (mut reader, mut writer, wake_on_close) = linux::streams(&*pair.master)?;
        #[cfg(not(target_os = "linux"))]
        let (mut reader, mut writer) =
            (pair.master.try_clone_reader()?, pair.master.take_writer()?);
        // cmd.exe parses a forward slash in its own path as a command switch.
        #[cfg(windows)]
        let program = std::path::Path::new(&program)
            .components()
            .collect::<PathBuf>()
            .into_os_string();
        let mut cmd = CommandBuilder::new(&program);
        cmd.args(args);
        cmd.cwd(&cwd);
        cmd.env("PATH", e_runtime::platform::search_path());
        #[cfg(unix)]
        cmd.env("SHELL", &program);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if std::env::var_os("LANG").is_none_or(|value| value.is_empty()) {
            #[cfg(target_os = "macos")]
            cmd.env("LANG", "en_US.UTF-8");
            #[cfg(target_os = "linux")]
            cmd.env("LANG", "C.UTF-8");
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Git Bash's login profile otherwise changes to the user's home directory.
        #[cfg(windows)]
        if PathBuf::from(&program).ends_with("bash.exe") {
            cmd.env("CHERE_INVOKING", "1");
        }
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("{} ({})", program.to_string_lossy(), cwd.display()))?;
        drop(pair.slave);
        #[cfg(windows)]
        let job = match job::Job::attach(&*child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.context("Could not supervise terminal process"));
            }
        };
        #[cfg(unix)]
        let session = Arc::new(Mutex::new(Session {
            master: pair.master,
            shell: child.process_id().map(|pid| pid as i32),
        }));
        let (input, commands) = mpsc::sync_channel(256);
        let pty = Self {
            input,
            #[cfg(windows)]
            job,
            #[cfg(unix)]
            session: session.clone(),
            #[cfg(target_os = "linux")]
            _wake_on_close: wake_on_close,
        };
        let (output, receiver) = async_channel::bounded(32);
        thread::Builder::new()
            .name("terminal-read".into())
            .spawn(move || {
                let mut buffer = [0; 16384];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => {
                            if output.send_blocking(buffer[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
        // ClosePseudoConsole and pipe writes can block. Keep both off the UI thread.
        thread::Builder::new()
            .name("terminal-control".into())
            .spawn(move || {
                loop {
                    #[cfg(unix)]
                    let running = session.lock().unwrap().running(&mut *child);
                    #[cfg(windows)]
                    let running = matches!(child.try_wait(), Ok(None));
                    if !running {
                        break;
                    }
                    match commands.recv_timeout(Duration::from_millis(100)) {
                        Ok(Input::Write(bytes)) => {
                            if writer.write_all(&bytes).is_err() {
                                break;
                            }
                        }
                        Ok(Input::Resize(size)) => {
                            #[cfg(unix)]
                            let _ = session.lock().unwrap().master.resize(size);
                            #[cfg(windows)]
                            let _ = pair.master.resize(size);
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                #[cfg(unix)]
                session.lock().unwrap().stop();
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                }
                // Descendants can keep the output pipe open after the shell exits.
                if let Ok(status) = child.wait() {
                    let _ = exited.try_send(status);
                }
            })?;
        Ok((pty, receiver))
    }

    pub fn busy(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.busy()
        }
        #[cfg(unix)]
        {
            self.session.lock().unwrap().foreground().is_some()
        }
    }

    pub fn write(&self, bytes: Vec<u8>) -> Result<()> {
        self.input
            .try_send(Input::Write(bytes))
            .map_err(|e| anyhow::anyhow!("Terminal input: {e}"))
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.input.try_send(Input::Resize(size(cols, rows)));
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn unix_preset_runs_in_the_workspace_with_terminal_environment() {
    use crate::shell::{ShellConfig, ShellKind};
    let dir = tempfile::Builder::new()
        .prefix("terminal workspace ")
        .tempdir()
        .unwrap();
    let (exited, exit) = async_channel::bounded(1);
    let (program, args) = ShellConfig {
        shell: ShellKind::Sh,
        ..Default::default()
    }
    .command()
    .unwrap();
    let (pty, output) = Pty::open(
        program.clone(),
        args,
        dir.path().into(),
        83,
        27,
        exited,
        &Default::default(),
    )
    .unwrap();
    pty.write(b"printf 'tty=%s/%s/%s\\n' \"$SHELL\" \"$TERM\" \"$COLORTERM\"; pwd -P; stty size; exit 7\r".to_vec()).unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(chunk) = output.recv().await {
            bytes.extend(chunk);
        }
        assert_eq!(exit.recv().await.unwrap().exit_code(), 7);
    })
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains(&format!(
            "tty={}/xterm-256color/truecolor",
            program.to_string_lossy()
        )),
        "{text}"
    );
    assert!(
        text.contains(&dir.path().canonicalize().unwrap().display().to_string()),
        "{text}"
    );
    assert!(text.contains("27 83"), "{text}");
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn closing_terminal_stops_foreground_job_even_with_blocked_input() {
    let dir = tempfile::tempdir().unwrap();
    let (exited, exit) = async_channel::bounded(1);
    let (pty, output) = Pty::open(
        "/bin/sh".into(),
        vec![
            "-c".into(),
            "set -m; stty raw -echo; /bin/sh -c 'trap \"\" HUP TERM; echo $$ > job; echo ready; exec sleep 15'; :".into(),
        ],
        dir.path().into(),
        80,
        24,
        exited,
        &Default::default(),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut bytes = Vec::new();
        while !bytes.windows(5).any(|s| s == b"ready") {
            bytes.extend(output.recv().await.unwrap());
        }
        while !pty.busy() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let pid = std::fs::read_to_string(dir.path().join("job")).unwrap();
        let alive = || {
            std::process::Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(alive());
        pty.write(vec![b'x'; 1024 * 1024]).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(pty);
        exit.recv().await.unwrap();
        while output.recv().await.is_ok() {}
        while alive() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn cmd_with_mixed_path_separators_stays_interactive() {
    let dir = tempfile::tempdir().unwrap();
    let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe");
    let (exited, exit) = async_channel::bounded(1);
    let (pty, output) = Pty::open(
        program.into_os_string(),
        vec!["/d".into(), "/q".into()],
        dir.path().into(),
        80,
        24,
        exited,
        &std::collections::BTreeMap::from([("ACTION_FLAG".into(), "ok".into())]),
    )
    .unwrap();
    pty.write(b"echo test-%TERM%-%ACTION_FLAG%\rexit 7\r".to_vec())
        .unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        assert_eq!(exit.recv().await.unwrap().exit_code(), 7);
        while let Ok(chunk) = output.recv().await {
            bytes.extend(chunk);
        }
    })
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("test-xterm-256color-ok"));
}
