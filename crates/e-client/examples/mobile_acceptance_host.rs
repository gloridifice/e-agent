//! Disposable iOS acceptance host. Loopback unless explicitly bound to a private LAN.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("mobile_acceptance_host requires macOS");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    macos::run().await
}

#[cfg(target_os = "macos")]
#[path = "../../e-agent/tests/support/reply_gate.rs"]
mod reply_gate;

#[cfg(target_os = "macos")]
mod macos {
    use super::reply_gate::ReplyGate;
    use anyhow::{bail, ensure, Context, Result};
    use e_runtime::{
        local_catalog::{Reply, Request},
        local_ipc::{Connection, Endpoint},
        remote::{HostCommand, HostEvent, HostStatus},
        shared_session::ClientMessage,
        BackendId,
    };
    use std::{
        env, fs,
        io::{self, BufRead, Write},
        net::{Ipv4Addr, SocketAddrV4},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        path::{Path, PathBuf},
        process::Stdio,
        time::Duration,
    };
    use tokio::{process::Command, sync::mpsc, time};

    pub async fn run() -> Result<()> {
        const USAGE: &str =
            "usage: mobile_acceptance_host <path/to/e-server> [--bind-private <RFC1918 IPv4>]";
        let args: Vec<_> = env::args_os().skip(1).collect();
        let (binary, bind) = match args.as_slice() {
            [binary] => (binary, Ipv4Addr::LOCALHOST),
            [binary, flag, ip] if flag == "--bind-private" => {
                let ip = ip
                    .to_str()
                    .context(USAGE)?
                    .parse::<Ipv4Addr>()
                    .context(USAGE)?;
                ensure!(
                    ip.is_private(),
                    "--bind-private requires an RFC1918 IPv4 address"
                );
                (binary, ip)
            }
            _ => bail!(USAGE),
        };
        let binary = PathBuf::from(binary).canonicalize()?;
        ensure!(
            binary.file_name().is_some_and(|name| name == "e-server"),
            USAGE
        );
        let temp = tempfile::Builder::new()
            .prefix("emh.")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")?;
        let root = temp.path();
        let project = root.join("Synthetic Project");
        let endpoint = Endpoint::new(root.join("state"))?;
        for dir in [
            &project,
            &root.join("home"),
            &root.join("config"),
            &root.join("tmp"),
        ] {
            fs::create_dir(dir)?;
        }
        fs::write(project.join("example.txt"), "synthetic workspace file\n")?;
        fs::write(
            project.join("sample.png"),
            include_bytes!("../tests/fixtures/sample.png"),
        )?;
        fs::write(
            root.join("config/config.toml"),
            "[permissions]\nlevel = 'manual'\n",
        )?;
        let peer = root.join("pi");
        fs::write(&peer, include_bytes!("../tests/fixtures/pi.py"))?;
        fs::set_permissions(&peer, fs::Permissions::from_mode(0o700))?;
        let server_log = fs::File::create(root.join("server.log"))?;
        let mut server = Command::new(binary)
            .arg("--state-dir")
            .arg(endpoint.state_dir())
            .current_dir(&project)
            .env_clear()
            .env("HOME", root.join("home"))
            .env("TMPDIR", root.join("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("EAGENT_CONFIG_DIR", root.join("config"))
            .env("EAGENT_PI_EXECUTABLE", &peer)
            .stdin(Stdio::null())
            .stdout(server_log.try_clone()?)
            .stderr(server_log)
            .kill_on_drop(true)
            .spawn()?;
        println!("Host run: {}", root.display());
        let result = async {
            let manager = time::timeout(Duration::from_secs(10), async {
                loop {
                    if server.try_wait()?.is_some() {
                        bail!("e-server exited; see server.log");
                    }
                    if let Ok(connection) = endpoint.connect().await {
                        break Ok(connection);
                    }
                    time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await
            .context("e-server never became ready")??;
            time::timeout(Duration::from_secs(10), seed(&endpoint)).await??;
            manage(manager, root, project, bind).await
        }
        .await;
        let _ = fs::remove_file(root.join("invitation.json"));
        let _ = fs::remove_file(root.join("invitation.tmp"));
        if server.try_wait()?.is_none() {
            let _ = Command::new("/bin/kill")
                .args(["-TERM", &server.id().unwrap().to_string()])
                .status()
                .await;
            if time::timeout(Duration::from_secs(6), server.wait())
                .await
                .is_err()
            {
                server.kill().await?;
            }
        }
        println!("Evidence (delete when done): {}", temp.keep().display());
        result
    }

    async fn seed(endpoint: &Endpoint) -> Result<()> {
        let mut catalog = endpoint.connect().await?;
        catalog
            .send(&ClientMessage::LocalCatalog {
                request: Request::Save {
                    backend: BackendId::Pi,
                    providers: serde_json::from_value(serde_json::json!([
                        {"id":"fixture", "name":"Fixture", "models":[
                            {"id":"sample", "name":"Sample", "reasoning":{"efforts":[
                                {"id":"low", "name":"Low"}, {"id":"medium", "name":"Medium"},
                                {"id":"high", "name":"High"}
                            ]}},
                            {"id":"alternate", "name":"Alternate"}
                        ]},
                        {"id":"lab", "name":"Lab", "models":[{"id":"sample", "name":"Sample"}]}
                    ]))?,
                },
            })
            .await?;
        match catalog.recv().await? {
            Some(Reply::Saved(Ok(()))) => Ok(()),
            Some(Reply::Saved(Err(message))) => bail!("catalog save: {message}"),
            _ => bail!("missing catalog save reply"),
        }
    }

    async fn manage(
        mut connection: Connection,
        root: &Path,
        project: PathBuf,
        bind: Ipv4Addr,
    ) -> Result<()> {
        connection.send(&ClientMessage::ManageHost).await?;
        connection
            .send(&HostCommand::Register {
                paths: vec![project.clone()],
            })
            .await?;
        connection
            .send(&HostCommand::Start {
                name: "Mobile QA Host".into(),
                address: SocketAddrV4::new(bind, 0),
            })
            .await?;
        let (mut reader, mut writer) = connection.split();
        let (events, mut event_rx) = mpsc::channel(8);
        let receiver = tokio::spawn(async move {
            while let Some(event) = reader.recv::<HostEvent>().await? {
                if events.send(event).await.is_err() {
                    break;
                }
            }
            Ok::<_, io::Error>(())
        });
        let (commands, mut command_rx) = mpsc::channel(8);
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if commands.blocking_send(line).is_err() {
                    break;
                }
            }
        });
        let mut status = HostStatus::default();
        let mut gate = None;
        let mut request = 0;
        let startup = time::sleep(Duration::from_secs(10));
        tokio::pin!(startup);
        let result = loop {
            let command = tokio::select! {
                signal = tokio::signal::ctrl_c() => break signal.map_err(Into::into),
                _ = &mut startup, if request == 0 => break Err(anyhow::anyhow!("host sharing did not start")),
                event = event_rx.recv() => match event.context("host management disconnected")? {
                    HostEvent::Status { mut state } => {
                        if state.listening.is_none() { state.identity = None; }
                        status = state;
                        println!("Status: {}", serde_json::to_string(&status)?);
                        if request == 0 && status.listening.is_some()
                            && status.projects.iter().any(|(workspace, enabled)| *enabled && Path::new(&workspace.path) == project)
                        {
                            request = 1;
                            let listener = status.listening.context("missing listener")?;
                            ensure!(*listener.ip() == bind && listener.port() != 0, "unexpected host listener");
                            let faults = if bind.is_loopback() {
                                gate = Some(ReplyGate::open(listener).await?);
                                " | drop-replies | restore-replies"
                            } else {
                                println!("Direct LAN host: discovery broadcasts enabled; no fault relay");
                                ""
                            };
                            println!("Commands: issue | allow ID | deny ID | disconnect FINGERPRINT | revoke FINGERPRINT{faults} | quit");
                            HostCommand::Issue { request, password: None }
                        } else { continue; }
                    }
                    HostEvent::Issued { code: Some(code), .. } => {
                        let (path, staging) = (root.join("invitation.json"), root.join("invitation.tmp"));
                        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&staging)?;
                        let address = match &gate {
                            Some(gate) => gate.address,
                            None => status.listening.context("missing listener")?,
                        };
                        serde_json::to_writer(&mut file, &serde_json::json!({"address": address, "code": code}))?;
                        file.write_all(b"\n")?;
                        fs::rename(staging, &path)?;
                        println!("Invitation ready in {} (private; do not log contents)", path.display());
                        continue;
                    }
                    _ => { eprintln!("Host rejected a management operation"); continue; }
                },
                line = command_rx.recv() => {
                    let Some(line) = line else { break Ok(()); };
                    match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                        ["quit"] => break Ok(()),
                        [mode @ ("drop-replies" | "restore-replies")] => {
                            if let Some(gate) = &gate {
                                gate.block(*mode == "drop-replies");
                                println!("Relay: {mode}");
                            } else {
                                eprintln!("reply faults require loopback mode");
                            }
                            continue;
                        }
                        ["issue"] if request != 0 => {
                            request += 1;
                            HostCommand::Issue { request, password: None }
                        }
                        [decision @ ("allow" | "deny"), id] => match id.parse() {
                            Ok(request) if status.pending.iter().any(|p| p.request == request) =>
                                HostCommand::Decide { request, allow: *decision == "allow" },
                            _ => { eprintln!("not a current consent request"); continue; }
                        },
                        ["disconnect", fingerprint] => HostCommand::Disconnect { fingerprint: (*fingerprint).into() },
                        ["revoke", fingerprint] => HostCommand::Revoke { fingerprint: (*fingerprint).into() },
                        _ => { eprintln!("unknown or incomplete host command"); continue; }
                    }
                }
            };
            writer.send(&command).await?;
        };
        receiver.abort();
        result
    }
}
