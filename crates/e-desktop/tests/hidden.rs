#![cfg(windows)]

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

fn hidden(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_e-desktop"));
    cmd.creation_flags(CREATE_NO_WINDOW)
        .arg("--hidden")
        .env("EAGENT_CONFIG_DIR", root.join("config"))
        .env("TMP", root)
        .env("TEMP", root);
    cmd
}

fn wait_for_exit(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("hidden desktop did not exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn rejects_live_and_ambiguous_sources_before_opening_storage() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    for args in [&[][..], &["--mock", "--fixture", "src/demo.json"]] {
        let output = hidden(root.path())
            .args(args)
            .arg("--state-dir")
            .arg(&state)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--hidden requires"));
        assert!(!state.exists());
    }
}

#[test]
#[ignore = "requires an interactive Windows session and DirectX"]
fn captures_keep_up_with_input_on_both_fixture_sources() {
    for mock in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let mut cmd = hidden(tmp.path());
        if mock {
            cmd.arg("--mock");
        } else {
            let file = tmp.path().join("custom 会话.json");
            let fixture = json!([{
                "id": "hidden-test", "title": "表格", "cwd": tmp.path(),
                "route": {"backend": "codex", "model": null}
            }]);
            fs::write(&file, fixture.to_string()).unwrap();
            cmd.arg("--fixture")
                .arg(file)
                .arg("--state-dir")
                .arg(&state);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut input = child.stdin.take().unwrap();
        let requests = r#"{"op":"resize","width":1080,"height":760}
{"op":"wait","ms":300}
{"op":"screenshot"}
{"op":"click","x":9999,"y":4}
{"op":"key","key":"ctrl-k"}
{"op":"text","text":"表格"}
{"op":"screenshot"}
{"op":"drag","x":2,"y":100,"to_x":2,"to_y":120}
{"op":"click","x":2,"y":91,"modifiers":{"shfit":true}}
{"op":"click","x":2,"y":91,"modifiers":{"shift":true}}
"#;
        input.write_all(requests.as_bytes()).unwrap();
        if mock {
            writeln!(input, r#"{{"op":"quit"}}"#).unwrap();
        } else {
            drop(input);
        }

        let output = wait_for_exit(child);
        assert!(output.status.success());
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 11 + usize::from(mock), "{replies:?}");
        assert_eq!(replies[0]["event"], "ready");
        assert_eq!(replies[0]["pid"], pid);
        assert_eq!(replies[0]["hidden"], true);
        for (index, reply) in replies.iter().enumerate() {
            assert_eq!(reply["ok"], !matches!(index, 4 | 9), "{reply}");
        }
        let frame = |reply: &Value| {
            assert_eq!(reply["hidden"], true);
            let path = Path::new(reply["path"].as_str().unwrap());
            assert_eq!(
                path.parent().unwrap().canonicalize().unwrap(),
                tmp.path().canonicalize().unwrap()
            );
            let image = image::open(path).unwrap().into_rgb8();
            assert_eq!(replies[1]["width"], image.width());
            assert_eq!(replies[1]["height"], image.height());
            assert!(image.pixels().any(|p| p != image.get_pixel(0, 0)));
            image
        };
        let before = frame(&replies[3]);
        let after = frame(&replies[7]);
        assert!(before != after, "search input left the frame unchanged");
        if !mock {
            let layout = fs::read(state.join("desktop-demo-v1.json")).unwrap();
            let saved: Value = serde_json::from_slice(&layout).unwrap();
            let tabs = saved["tabs"].as_object().unwrap();
            assert_eq!(tabs.len(), 1);
            assert!(tabs.values().any(|id| id == "hidden-test"));
        }
    }
}

#[test]
#[ignore = "requires an interactive Windows session and DirectX"]
fn broken_reply_pipe_does_not_leave_an_unclaimed_screenshot() {
    let tmp = tempfile::tempdir().unwrap();
    let mut child = hidden(tmp.path())
        .arg("--mock")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ready).unwrap()["event"],
        "ready"
    );
    let mut input = child.stdin.take().unwrap();
    writeln!(input, r#"{{"op":"screenshot"}}"#).unwrap();
    let output = wait_for_exit(child);
    assert_eq!(output.status.code(), Some(1));
    assert!(!output.stderr.is_empty());
    for entry in tmp.path().read_dir().unwrap() {
        let path = entry.unwrap().path();
        assert!(
            !path.extension().is_some_and(|ext| ext == "png"),
            "unclaimed output: {path:?}"
        );
    }
}
