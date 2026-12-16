use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};

use e_runtime::{
    agent::{ModelDescriptor, ModelProvider},
    RuntimeError, RuntimeErrorKind as Kind,
};
use tokio::{io::AsyncReadExt, time::timeout};

use super::{
    catalog::MAX_MODELS, configured_launcher, error, identity, Launcher, MISSING, PROVIDER,
};
use crate::native_process::OwnedProcess;

const MAX_BYTES: u64 = 512 * 1024;

pub(crate) async fn discover_models(cwd: &Path) -> Result<Vec<ModelProvider>, RuntimeError> {
    let path = configured_launcher(None)?;
    let launcher = timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || Launcher::resolve(path)),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
    .ok_or_else(|| error(Kind::Rejected, MISSING))?;
    let mut cmd = launcher.base_command(cwd);
    cmd.arg("--list-models")
        .env("NO_OPEN_BROWSER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = OwnedProcess::spawn(cmd).map_err(|_| error(Kind::Rejected, MISSING))?;
    let mut pipe = process
        .child
        .stdout
        .take()
        .expect("piped stdout")
        .take(MAX_BYTES + 1);
    let mut bytes = Vec::new();
    let read = timeout(Duration::from_secs(20), async {
        pipe.read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > MAX_BYTES {
            return Ok(false);
        }
        process.child.wait().await.map(|status| status.success())
    })
    .await;
    process.close().await.map_err(|_| {
        error(
            Kind::CleanupUnconfirmed,
            "Cursor model probe cleanup failed",
        )
    })?;
    if !matches!(read, Ok(Ok(true))) {
        return Err(error(
            Kind::Transport,
            "Cursor could not list models; check native CLI login",
        ));
    }
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(parse)
        .map(|p| vec![p])
        .ok_or_else(|| error(Kind::Unsupported, "Unrecognized Cursor model listing"))
}

// Even --output-format json returns the CLI's human-readable directory.
fn parse(output: &str) -> Option<ModelProvider> {
    let mut lines = output.lines();
    if lines.next()? != "Available models" || !lines.next()?.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for line in lines.by_ref() {
        if line.is_empty() {
            break;
        }
        let (id, name) = line.split_once(" - ")?;
        if models.len() == MAX_MODELS
            || !identity(id)
            || !seen.insert(id)
            || name.trim().is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return None;
        }
        models.push(ModelDescriptor {
            id: id.into(),
            name: name.into(),
            description: None,
            context_window: None,
            reasoning: None,
        });
    }
    if models.is_empty()
        || lines.any(|line| !line.is_empty() && !line.starts_with("Tip: use --model "))
    {
        return None;
    }
    Some(ModelProvider {
        id: PROVIDER.into(),
        name: "Cursor".into(),
        models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_listing_requires_a_complete_unambiguous_directory() {
        let listing = "Available models\r\n\r\nauto - Auto (current, default)\r\nfast - Fast\r\n";
        let provider = parse(&format!("{listing}\r\nTip: use --model <id>\r\n")).unwrap();
        assert_eq!(
            provider
                .models
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["auto", "fast"]
        );
        for extra in [
            "fast - Other",
            "Login required",
            "\nunknown trailer",
            "bad id - Bad",
        ] {
            assert!(parse(&format!("{listing}{extra}")).is_none());
        }
        assert!(parse("Available models\n\n").is_none());
    }
}
