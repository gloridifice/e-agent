use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
};

use e_runtime::{agent::MODEL_DISCOVERY_TIMEOUT, RuntimeError, RuntimeErrorKind};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

use crate::native_acp::{OwnedProcess, ProcessError, Transport};

use super::error;

const MAX_QUERY_OUTPUT: u64 = 64 * 1024;

pub(crate) fn discover() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let name = format!("agy{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&paths)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(&name))
        .find(|path| path.is_file())
}

pub(super) async fn query(
    program: &Path,
    cwd: &Path,
    args: &[&'static str],
) -> Result<Vec<u8>, RuntimeError> {
    let mut cmd = Command::new(program);
    crate::backends::detach_pane_context(&mut cmd);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = OwnedProcess::spawn(cmd).map_err(|err| launch_error(err, args[0]))?;
    let child = &mut process.child;
    let result = timeout(MODEL_DISCOVERY_TIMEOUT, async {
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .expect("piped stdout")
            .take(MAX_QUERY_OUTPUT + 1)
            .read_to_end(&mut output)
            .await
            .map_err(|_| {
                error(
                    RuntimeErrorKind::Transport,
                    "Could not read agy query output",
                )
            })?;
        if output.len() as u64 > MAX_QUERY_OUTPUT {
            return Err(error(
                RuntimeErrorKind::Transport,
                "agy query exceeded the output limit",
            ));
        }
        let status = child.wait().await.map_err(|_| {
            error(
                RuntimeErrorKind::Transport,
                "Could not read agy query exit status",
            )
        })?;
        if !status.success() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "agy query failed; check native Antigravity sign-in and CLI support",
            ));
        }
        Ok(output)
    })
    .await
    .unwrap_or_else(|_| {
        Err(error(
            RuntimeErrorKind::Transport,
            "agy query deadline elapsed",
        ))
    });
    process.close().await.map_err(cleanup_error)?;
    result
}

pub(super) fn spawn(
    program: &Path,
    cwd: &Path,
    full_access: bool,
) -> Result<Transport, RuntimeError> {
    let mut cmd = Command::new(program);
    crate::backends::detach_pane_context(&mut cmd);
    cmd.arg("acp").current_dir(cwd);
    if full_access {
        cmd.arg("--dangerously-skip-permissions");
    }
    Transport::spawn(cmd, "Antigravity", 64 * 1024 * 1024).map_err(|err| launch_error(err, "acp"))
}

fn launch_error(err: ProcessError, subcommand: &str) -> RuntimeError {
    let message = match err {
        ProcessError::Spawn(err) => format!(
            "Cannot start agy {subcommand}: {err}. Install and sign in to Antigravity separately."
        ),
        ProcessError::Own(err) => format!("Cannot own agy process tree: {err}"),
    };
    error(RuntimeErrorKind::Transport, message)
}

pub(super) fn cleanup_error(_: io::Error) -> RuntimeError {
    error(
        RuntimeErrorKind::CleanupUnconfirmed,
        "Could not confirm agy process cleanup",
    )
}
