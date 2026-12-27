pub mod workspace;
use anyhow::{Result, ensure};
use e_client::{
    devices::{VisitorCommand, VisitorState},
    fleet::{Event, Visitors},
};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf};
use tokio::sync::mpsc;

pub enum Command {
    Device(VisitorCommand),
    Open(Box<workspace::Open>),
}

pub enum Update {
    Devices(VisitorState),
    Activity(e_client::activity::View),
    Error(&'static str),
}

pub fn start() -> (mpsc::Sender<Command>, mpsc::Receiver<Update>) {
    let (send, commands) = mpsc::channel(16);
    let (ui, updates) = mpsc::channel(32);
    std::thread::spawn(move || {
        let result = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)
            .and_then(|runtime| runtime.block_on(run(commands, &ui)));
        if result.is_err() {
            let _ = ui.blocking_send(Update::Error(
                "Private storage or Keychain unavailable. Unlock and restart.",
            ));
        }
    });
    (send, updates)
}

fn private_root() -> Result<PathBuf> {
    let home =
        PathBuf::from(std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("missing sandbox"))?);
    ensure!(home.is_absolute() && home.parent().is_some());
    let root = home.join("Library/Application Support/e-mobile");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    Ok(root)
}

async fn run(mut commands: mpsc::Receiver<Command>, ui: &mpsc::Sender<Update>) -> Result<()> {
    let root = tokio::task::spawn_blocking(private_root).await??;
    let mut fleet = Visitors::direct(root.clone(), root).await?;
    let (mut monitor, mut changes) = e_client::activity::Monitor::new();
    let output = ui.clone();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let view = changes.borrow_and_update().clone();
            if output.send(Update::Activity(view)).await.is_err() {
                break;
            }
        }
    });
    loop {
        let devices = fleet.view();
        monitor.remote(
            devices
                .projects
                .iter()
                .filter_map(|project| fleet.workspace(&project.key)?.borrow().clone()),
        );
        if ui.send(Update::Devices(devices)).await.is_err() {
            break;
        }
        let error = tokio::select! {
            command = commands.recv() => match command {
                None => break,
                Some(Command::Open(open)) => {
                    let mount = fleet.workspace(&open.key);
                    tokio::spawn(open.run(mount));
                    None
                },
                Some(Command::Device(device)) => fleet.command(device).err().map(|_| "Request rejected. Check the address or reconnect."),
            },
            event = fleet.next() => match event {
                Event::Failed => Some("Host request failed. Check access and retry."),
                Event::Incompatible => Some("Incompatible host version."),
                _ => None,
            }
        };
        if let Some(text) = error {
            let _ = ui.send(Update::Error(text)).await;
        }
    }
    drop(monitor);
    fleet.shutdown().await;
    Ok(())
}
