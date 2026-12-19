use std::{
    env, fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{self, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) const SESSION_ENV: &str = "EAGENT_FILE_OPENER_SESSION";
pub(super) const SPEC_ENV: &str = "EAGENT_FILE_OPENER_SPEC";
pub(super) const BINARY_ENV: &str = "EAGENT_FILE_OPENER_BINARY";
const SPEC_MAX: u64 = 128 * 1024;
const POLL: Duration = Duration::from_millis(15);

pub(super) struct Session {
    pub id: String,
    pub dir: PathBuf,
    pub endpoint: String,
    pub source: String,
    secret: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Launch {
    id: String,
    pane: String,
    shell: u32,
    cwd: PathBuf,
    program: PathBuf,
    args: Vec<String>,
    secret: [u8; 32],
    expires_ms: u128,
}

#[derive(Copy, Clone)]
pub(super) struct Identity {
    pub shell: u32,
    pub helper: u32,
    pub editor: u32,
    pub terminal_ready: bool,
}

impl Session {
    pub fn new() -> Result<Self> {
        let secret = random()?;
        let id = format!(
            "e{}",
            random::<12>()?
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        #[cfg(unix)]
        let dir = {
            use std::os::unix::fs::DirBuilderExt;
            // A short path is needed for AF_UNIX editor sockets.
            let dir = Path::new("/tmp").join(&id);
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            dir
        };
        #[cfg(windows)]
        let dir = {
            let local = directories::BaseDirs::new().context("no local application directory")?;
            let dir = local.data_local_dir().join(&id);
            windows::create_private_directory(&dir)?;
            dir
        };
        #[cfg(not(any(unix, windows)))]
        bail!("Private editor sessions are unsupported on this platform");
        #[cfg(unix)]
        let endpoint = dir
            .join("server.sock")
            .to_str()
            .context("invalid editor endpoint")?
            .to_owned();
        #[cfg(windows)]
        let endpoint = format!(r"\\.\pipe\{id}");
        Ok(Self {
            id,
            dir,
            endpoint,
            source: String::new(),
            secret,
        })
    }

    pub fn remove(&self) {
        let _ = fs::remove_dir_all(&self.dir);
    }

    pub fn spec(&self) -> PathBuf {
        self.dir.join("launch.json")
    }

    pub fn prepare(
        &self,
        pane: &str,
        shell: u32,
        cwd: &Path,
        program: PathBuf,
        args: Vec<String>,
        deadline: Instant,
    ) -> Result<()> {
        let record = Launch {
            id: self.id.clone(),
            pane: pane.into(),
            shell,
            cwd: cwd.into(),
            program,
            args,
            secret: self.secret,
            expires_ms: now_ms()?
                + deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
        };
        let data = serde_json::to_vec(&record)?;
        ensure!(
            data.len() as u64 <= SPEC_MAX,
            "Editor launch arguments are too large"
        );
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.spec())?
            .write_all(&data)?;
        Ok(())
    }

    pub fn identity(&self, deadline: Instant) -> Option<Identity> {
        let port = read_limited(&self.dir.join("port"), 5).ok()?;
        let port = std::str::from_utf8(&port).ok()?.parse::<u16>().ok()?;
        let deadline = deadline.min(Instant::now() + Duration::from_millis(200));
        let timeout = || {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
        };
        let mut socket =
            TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout()?)
                .ok()?;
        let nonce = random::<16>().ok()?;
        socket.set_write_timeout(Some(timeout()?)).ok()?;
        socket.write_all(&nonce).ok()?;
        let mut reply = [0_u8; 45];
        // Reapply the remaining deadline rather than resetting it for each read.
        let mut filled = 0;
        while filled < reply.len() {
            socket.set_read_timeout(Some(timeout()?)).ok()?;
            let read = socket.read(&mut reply[filled..]).ok()?;
            if read == 0 {
                return None;
            }
            filled += read;
        }
        let (data, proof) = reply.split_at(13);
        if digest(&self.secret, &nonce, data) != proof {
            return None;
        }
        Some(Identity {
            shell: u32::from_le_bytes(data[..4].try_into().ok()?),
            helper: u32::from_le_bytes(data[4..8].try_into().ok()?),
            editor: u32::from_le_bytes(data[8..12].try_into().ok()?),
            terminal_ready: data[12] == 1,
        })
    }
}

fn now_ms() -> Result<u128> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("Cannot create editor session identity: {e}"))?;
    Ok(bytes)
}

fn digest(secret: &[u8; 32], nonce: &[u8; 16], identity: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(secret)
        .chain_update(nonce)
        .chain_update(identity)
        .finalize()
        .into()
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Oversized editor session record");
    Ok(data)
}

pub(super) fn run() -> Result<()> {
    ensure!(
        env::args_os().count() == 2 && env::var("HERDR_ENV").as_deref() == Ok("1"),
        "Not an authorized editor pane launch"
    );
    let id = env::var(SESSION_ENV)?;
    let pane = env::var("HERDR_PANE_ID")?;
    let spec = PathBuf::from(env::var_os(SPEC_ENV).context("missing editor launch record")?);
    let dir = spec.parent().context("invalid editor launch record")?;
    ensure!(
        dir.file_name().and_then(|value| value.to_str()) == Some(&id)
            && spec.file_name().is_some_and(|name| name == "launch.json"),
        "Invalid editor session directory"
    );
    let launch: Launch = serde_json::from_slice(&read_limited(&spec, SPEC_MAX)?)?;
    ensure!(
        launch.id == id && launch.pane == pane && launch.expires_ms >= now_ms()?,
        "Unmatched or expired editor launch"
    );
    #[cfg(windows)]
    ensure!(
        windows::parent_pid()? == launch.shell,
        "Mismatched Herdr editor shell"
    );
    #[cfg(unix)]
    // SAFETY: querying the calling process IDs and process group has no pointer or lifetime requirements.
    ensure!(
        unsafe {
            libc::getpid() == launch.shell as libc::pid_t
                || libc::getppid() == launch.shell as libc::pid_t
        },
        "Mismatched Herdr editor shell"
    );
    // Only the authorized foreground helper can consume this record, once.
    fs::remove_file(&spec)?;
    let _cleanup = Cleanup(dir.to_owned());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let mut editor = Command::new(&launch.program)
        .args(&launch.args)
        .current_dir(&launch.cwd)
        .env_remove(SPEC_ENV)
        .env_remove(SESSION_ENV)
        .env_remove(BINARY_ENV)
        .spawn()
        .context("Could not launch the configured editor")?;
    let result = (|| -> Result<ExitStatus> {
        let port = listener.local_addr()?.port();
        let editor_pid = editor.id();
        thread::Builder::new()
            .name("editor-identity".into())
            .spawn(move || {
                respond(listener, &launch.secret, launch.shell, editor_pid);
            })?;
        fs::write(dir.join("port"), port.to_string())?;
        editor.wait().map_err(Into::into)
    })();
    match result {
        Ok(exit) if exit.success() => Ok(()),
        Ok(exit) => bail!("Editor exited with {exit}"),
        Err(error) => {
            let _ = editor.kill();
            let _ = editor.wait();
            Err(error)
        }
    }
}

fn respond(listener: TcpListener, secret: &[u8; 32], shell: u32, editor: u32) {
    let helper = process::id();
    let mut reply = [0; 45];
    reply[..4].copy_from_slice(&shell.to_le_bytes());
    reply[4..8].copy_from_slice(&helper.to_le_bytes());
    reply[8..12].copy_from_slice(&editor.to_le_bytes());
    for mut socket in listener.incoming().map_while(std::io::Result::ok) {
        let mut nonce = [0; 16];
        let wait = Some(Duration::from_millis(25));
        if socket.set_read_timeout(wait).is_err()
            || socket.set_write_timeout(wait).is_err()
            || socket.read_exact(&mut nonce).is_err()
        {
            continue;
        }
        #[cfg(windows)]
        let ready = windows::editor_console_ready(shell, helper, editor);
        #[cfg(unix)]
        let ready = unix_tty_ready();
        #[cfg(not(any(windows, unix)))]
        let ready = false;
        reply[12] = u8::from(ready);
        let proof = digest(secret, &nonce, &reply[..13]);
        reply[13..].copy_from_slice(&proof);
        let _ = socket.write_all(&reply);
    }
}

#[cfg(unix)]
fn unix_tty_ready() -> bool {
    let mut modes = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: Query fd 0 and initialize the supplied termios buffer on success.
    unsafe {
        libc::tcgetpgrp(0) == libc::getpgrp()
            && libc::tcgetattr(0, modes.as_mut_ptr()) == 0
            && modes.assume_init().c_lflag & (libc::ICANON | libc::ECHO) == 0
    }
}

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn resolve_executable(program: &str, cwd: &Path) -> Result<PathBuf> {
    fn executable(path: &Path) -> bool {
        if !e_runtime::platform::is_executable(path) {
            return false;
        }
        #[cfg(unix)]
        {
            true
        }
        #[cfg(windows)]
        // Rust launches batch files through cmd.exe, which is not an argv transport.
        {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        }
        #[cfg(not(any(unix, windows)))]
        {
            false
        }
    }
    let path = Path::new(program);
    let bins = if path.is_absolute() {
        vec![path.to_owned()]
    } else if path.components().count() > 1 {
        vec![cwd.join(path)]
    } else {
        env::split_paths(&e_runtime::platform::search_path())
            .map(|entry| entry.join(program))
            .collect()
    };
    for path in bins {
        #[cfg(windows)]
        let path = if path.extension().is_none() {
            path.with_extension("exe")
        } else {
            path
        };
        if executable(&path) {
            return Ok(path);
        }
    }
    bail!("Configured executable not available: {program}")
}

pub(super) fn bounded(mut command: Command, deadline: Instant) -> Result<(ExitStatus, Vec<u8>)> {
    const MAX_OUTPUT: u64 = 512 * 1024;
    ensure!(Instant::now() < deadline, "Editor command deadline expired");
    let mut output = tempfile::tempfile()?;
    command
        .stdin(Stdio::null())
        .stderr(output.try_clone()?)
        .stdout(output.try_clone()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(winapi::um::winbase::CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .context("Could not run editor control command")?;
    let result = (|| loop {
        if let Some(status) = child.try_wait()? {
            use std::io::Seek;
            output.rewind()?;
            let mut bytes = Vec::new();
            output.take(MAX_OUTPUT + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_OUTPUT,
                "Editor command output limit exceeded"
            );
            return Ok((status, bytes));
        }
        ensure!(
            Instant::now() < deadline,
            "Editor command timed out; its outcome is unconfirmed"
        );
        ensure!(
            output.metadata()?.len() <= MAX_OUTPUT,
            "Editor command output limit exceeded"
        );
        thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) fn descends_from(child: u32, ancestor: u32) -> bool {
    windows::descends_from(child, ancestor)
}
