use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    process::Stdio,
};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::{
            IsProcessInJob, JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        },
        Threading::{
            GetCurrentProcess, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE,
        },
    },
};

use super::*;

#[tokio::test]
#[ignore = "requires the installed DSH 0.2.2-rc.5 launcher, Node.js, and Python"]
async fn dsh_cancellation_empties_job_with_live_stdio_mcp_helper() {
    timeout_at(Instant::now() + Duration::from_secs(45), qualify())
        .await
        .expect("native DSH qualification timed out");
}

async fn qualify() {
    let launcher =
        std::env::var_os("E_TEST_DSH_LAUNCHER").expect("set E_TEST_DSH_LAUNCHER to DSH lib/bin.js");
    let probe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/probe-dsh-acp.py");
    let mut fixture = Command::new("python")
        .arg(probe)
        .arg(launcher)
        .arg("--serve-fixture")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut fixture_out = BufReader::new(fixture.stdout.take().unwrap()).lines();
    let config: Value =
        serde_json::from_str(&fixture_out.next_line().await.unwrap().unwrap()).unwrap();
    let cwd = Path::new(config["cwd"].as_str().unwrap());
    let mut cmd = Command::new(config["node"].as_str().unwrap());
    cmd.arg(config["launcher"].as_str().unwrap())
        .args(["--profile", "acp"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("DSH_")
            || upper.starts_with("DEEPSEEK_")
            || matches!(
                upper.as_str(),
                "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NODE_USE_ENV_PROXY"
            )
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("DSH_HOME", cwd.join("home"))
        .env("HOME", cwd)
        .env("USERPROFILE", cwd)
        .env("DEEPSEEK_BASE_URL", config["baseUrl"].as_str().unwrap())
        .env("DEEPSEEK_API_KEY", "sk-local-acp-probe")
        .env("DSH_TELEMETRY_DISABLED", "1")
        .env("NO_PROXY", "127.0.0.1,localhost");
    let mut process = OwnedProcess::spawn(cmd).unwrap_or_else(|error| match error {
        ProcessError::Spawn(e) => panic!("DSH launch: {e}"),
        ProcessError::Own(e) => panic!("DSH job assignment: {e}"),
    });
    let pid = process.child.id().unwrap();
    let launcher = open_process(pid);
    let job = duplicate(process.tree.0.as_ref().unwrap());
    let mut input = process.child.stdin.take().unwrap();
    let mut output = BufReader::new(process.child.stdout.take().unwrap()).lines();
    send(&mut input, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})).await;
    assert_eq!(reply(&mut output, 1).await["protocolVersion"], 1);
    send(&mut input, json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":cwd,"mcpServers":[config["mcp"]]}})).await;
    let session = reply(&mut output, 2).await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    send(&mut input, json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":session,"prompt":[{"type":"text","text":"probe-cancel"}]}})).await;
    fixture
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"wait-slow\n")
        .await
        .unwrap();
    assert_eq!(
        fixture_out.next_line().await.unwrap().as_deref(),
        Some("true")
    );
    let helper_pid = loop {
        if let Ok(pid) = tokio::fs::read_to_string(cwd.join("mcp-helper-pid")).await {
            break pid.parse().unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let helper = open_process(helper_pid);
    for handle in [&launcher, &helper] {
        let mut member = 0;
        assert_ne!(
            unsafe { IsProcessInJob(handle.as_raw_handle(), job.as_raw_handle(), &mut member) },
            0,
            "{}",
            io::Error::last_os_error()
        );
        assert_ne!(member, 0, "fixture process escaped the ACP job");
    }
    send(
        &mut input,
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}}),
    )
    .await;
    assert_eq!(reply(&mut output, 3).await["stopReason"], "cancelled");
    let active_before = active_processes(&job);
    assert!(active_before >= 2);
    assert_eq!(wait(&launcher), WAIT_TIMEOUT);
    assert_eq!(wait(&helper), WAIT_TIMEOUT);
    // Keep stdin and a duplicate job handle open so neither EOF nor last-handle cleanup can pass the test.
    process.close().await.unwrap();
    let active_after = active_processes(&job);
    let launcher_wait = wait(&launcher);
    let helper_wait = wait(&helper);
    println!("DSH PID {pid}, helper PID {helper_pid}; matched cancelled; ActiveProcesses {active_before} -> {active_after}; launcher wait={launcher_wait}, helper wait={helper_wait}");
    assert_eq!(active_after, 0);
    assert_eq!(launcher_wait, WAIT_OBJECT_0);
    assert_eq!(helper_wait, WAIT_OBJECT_0);
    drop(fixture.stdin.take());
    assert!(fixture.wait().await.unwrap().success());
}

async fn send(input: &mut tokio::process::ChildStdin, frame: Value) {
    input
        .write_all(format!("{frame}\n").as_bytes())
        .await
        .unwrap();
}

async fn reply(
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    id: u64,
) -> Value {
    loop {
        let line = output
            .next_line()
            .await
            .unwrap()
            .expect("DSH closed stdout before reply");
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame["id"] == id && frame.get("method").is_none() {
            return frame
                .get("result")
                .unwrap_or_else(|| panic!("DSH request failed: {frame}"))
                .clone();
        }
        assert!(frame.get("id").is_none(), "unexpected ACP frame: {frame}");
    }
}

fn open_process(pid: u32) -> OwnedHandle {
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    assert!(!handle.is_null(), "{}", io::Error::last_os_error());
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

fn duplicate(handle: &OwnedHandle) -> OwnedHandle {
    let mut copy = std::ptr::null_mut();
    let owner = unsafe { GetCurrentProcess() };
    assert_ne!(
        unsafe {
            DuplicateHandle(
                owner,
                handle.as_raw_handle(),
                owner,
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        },
        0,
        "{}",
        io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(copy) }
}

fn wait(handle: &OwnedHandle) -> u32 {
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) }
}

fn active_processes(job: &OwnedHandle) -> u32 {
    let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    assert_ne!(
        unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&accounting) as u32,
                std::ptr::null_mut(),
            )
        },
        0,
        "{}",
        io::Error::last_os_error()
    );
    accounting.ActiveProcesses
}
