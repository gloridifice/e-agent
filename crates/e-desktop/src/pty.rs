use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
#[cfg(unix)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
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

enum Input {
    Write(Vec<u8>),
    Resize(PtySize),
}

pub struct Pty {
    input: mpsc::SyncSender<Input>,
    #[cfg(windows)]
    job: job::Job,
    #[cfg(unix)]
    foreground: Arc<AtomicBool>,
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
        exited: async_channel::Sender<()>,
    ) -> Result<(Self, async_channel::Receiver<Vec<u8>>)> {
        let pair = native_pty_system().openpty(size(cols, rows))?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        // cmd.exe parses a forward slash in its own path as a command switch.
        #[cfg(windows)]
        let program = std::path::Path::new(&program)
            .components()
            .collect::<PathBuf>()
            .into_os_string();
        let mut cmd = CommandBuilder::new(&program);
        cmd.args(args);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Git Bash's login profile otherwise changes to the user's home directory.
        #[cfg(windows)]
        if PathBuf::from(&program).ends_with("bash.exe") {
            cmd.env("CHERE_INVOKING", "1");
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
        let foreground = Arc::new(AtomicBool::new(false));
        let (input, commands) = mpsc::sync_channel(256);
        let pty = Self {
            input,
            #[cfg(windows)]
            job,
            #[cfg(unix)]
            foreground: foreground.clone(),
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
                while let Ok(None) = child.try_wait() {
                    #[cfg(unix)]
                    foreground.store(
                        pair.master.process_group_leader().is_some_and(|group| {
                            group > 0 && Some(group as u32) != child.process_id()
                        }),
                        Ordering::Relaxed,
                    );
                    match commands.recv_timeout(Duration::from_millis(100)) {
                        Ok(Input::Write(bytes)) => {
                            if writer.write_all(&bytes).is_err() {
                                break;
                            }
                        }
                        Ok(Input::Resize(size)) => {
                            let _ = pair.master.resize(size);
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                }
                // Descendants can keep the output pipe open after the shell exits.
                if child.wait().is_ok() {
                    let _ = exited.try_send(());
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
            self.foreground.load(Ordering::Relaxed)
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
    )
    .unwrap();
    pty.write(b"echo test-%TERM%\rexit\r".to_vec()).unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        exit.recv().await.unwrap();
        while let Ok(chunk) = output.recv().await {
            bytes.extend(chunk);
        }
    })
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("test-xterm-256color"));
}
