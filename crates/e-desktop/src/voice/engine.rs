use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{ChildStdin, ChildStdout, Command, Stdio},
};

pub(super) struct Engine {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    shutdown: mpsc::Sender<()>,
}

impl Engine {
    pub(super) fn start(
        dir: &Path,
        model: &Model,
        words: &str,
        control: Arc<Control>,
    ) -> Result<Self> {
        let exe = downloads::verified_binary(dir, model)?;
        let mut command = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        ensure!(!control.cancel.load(Relaxed), "Cancelled");
        let mut child = command
            .arg(model.path(dir).canonicalize()?)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (shutdown, rx) = mpsc::channel();
        let mut engine = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            shutdown,
        };
        // A blocked pipe read must not leave the recognizer running after Escape.
        std::thread::spawn(move || {
            let start = Instant::now();
            while !control.cancel.load(Relaxed) && start.elapsed() < Duration::from_secs(300) {
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        engine.send(words.as_bytes())?;
        Ok(engine)
    }
    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.input
            .write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
        self.input.write_all(bytes)?;
        Ok(())
    }
    pub(super) fn transcribe(&mut self, samples: &[f32]) -> Result<String> {
        self.send(
            &samples
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<_>>(),
        )?;
        let mut line = String::new();
        self.output.by_ref().take(262144).read_line(&mut line)?;
        ensure!(line.ends_with('\n'), "Speech engine stopped unexpectedly");
        Ok(serde_json::from_str(&line)?)
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.shutdown.send(());
    }
}
