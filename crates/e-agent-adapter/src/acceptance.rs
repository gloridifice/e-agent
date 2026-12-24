//! Loopback-only external MCP registration for the opt-in Windows QA build.
use serde_json::{json, Value};

pub const PLAYWRIGHT_SERVER: &str = "e_voxel_playwright";
use std::{
    env,
    path::{Path, PathBuf},
};

pub(crate) fn workspace(cwd: &Path) -> Option<PathBuf> {
    if env::var("EAGENT_ACCEPTANCE_MODE").as_deref() != Ok("voxel")
        || env::var_os("EAGENT_ACCEPTANCE").is_none()
    {
        return None;
    }
    let expected = PathBuf::from(env::var_os("EAGENT_VOXEL_WORKSPACE")?);
    (expected.is_absolute()
        && expected.ends_with("work")
        && cwd.canonicalize().ok()? == expected.canonicalize().ok()?)
    .then_some(expected)
}

pub fn playwright_url(cwd: &Path) -> Option<String> {
    workspace(cwd)?;
    let url = env::var("EAGENT_VOXEL_MCP").ok()?;
    let (port, path) = url.strip_prefix("http://127.0.0.1:")?.split_once('/')?;
    if port.parse::<u16>().ok()? == 0
        || path.strip_prefix("mcp/")?.len() != 32
        || !path[4..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(url)
}

pub fn playwright_acp(cwd: &Path) -> Option<Value> {
    Some(json!({"type":"http", "name":PLAYWRIGHT_SERVER, "url":playwright_url(cwd)?, "headers":[]}))
}

pub fn pi_mcp_extension(cwd: &Path) -> Option<PathBuf> {
    playwright_url(cwd)?;
    let file = workspace(cwd)?.parent()?.join("pi-voxel-mcp.mjs");
    file.is_file().then_some(file)
}

pub fn reserve_launch(cwd: &Path, trusted: bool) -> std::io::Result<()> {
    use std::{io, sync::Mutex};
    static STARTS: Mutex<usize> = Mutex::new(0);
    if workspace(cwd).is_none() {
        return Ok(());
    }
    let is_cursor = env::var("EAGENT_ACCEPTANCE")
        .ok()
        .and_then(|p| serde_json::from_str::<Value>(&p).ok())
        .is_some_and(|p| p["sends"][0]["backend"] == "cursor");
    let mut starts = STARTS.lock().expect("acceptance launch budget");
    if !((*starts == 0 && !trusted) || (*starts == 1 && is_cursor && trusted)) {
        return Err(io::Error::other("voxel native launch budget exhausted"));
    }
    *starts += 1;
    Ok(())
}

pub fn spawned(cwd: &Path, program: &std::ffi::OsStr, pid: Option<u32>, trusted: bool) {
    use std::io::Write;
    let Some(workspace) = workspace(cwd) else {
        return;
    };
    let Some(parent) = workspace.parent() else {
        return;
    };
    let epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(parent.join("launch.jsonl"))
    {
        let _ = writeln!(
            file,
            "{}",
            json!({"event":"owned_process_spawned","epochMs":epoch_ms,
            "pid":pid,"program":Path::new(program).file_name(),"trusted":trusted})
        );
    }
}
