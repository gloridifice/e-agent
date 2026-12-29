use super::*;
use e_client::{
    directory::WorkspaceKey,
    fleet::{self, WorkspaceUpdates},
    visitor::RemoteWorkspace,
};
use e_runtime::{host_catalog::ConversationCursor, session_client::ResumePoint};

pub(super) fn track(
    fleet: Option<&Fleet>,
    activity: &mut e_client::activity::Monitor,
) -> Option<e_client::devices::Devices> {
    let fleet = fleet?;
    let devices = fleet.view();
    activity.remote(
        devices
            .projects
            .iter()
            .filter_map(|project| fleet.workspace(&project.key)?.borrow().clone()),
    );
    Some(devices)
}

pub(super) async fn publish(
    devices: Option<e_client::devices::Devices>,
    event: fleet::Event,
    out: &Sender<Event>,
) -> Result<()> {
    if let Some(devices) = devices {
        out.send(Event::Devices(Box::new(devices))).await?;
    }
    match event {
        fleet::Event::Issued {
            request,
            generation,
            code,
        } => {
            out.send(Event::PairingIssued {
                request,
                generation,
                code,
            })
            .await?
        }
        fleet::Event::IssueFailed(request) => out.send(Event::PairingIssueFailed(request)).await?,
        fleet::Event::Incompatible => {
            out.send(Event::failure(
                NoticeSource::Service,
                Kind::Device,
                None,
                tr(
                    "局域网协议版本不兼容。请在两台设备上使用匹配的版本。",
                    "Incompatible LAN protocol. Use matching builds on both devices.",
                ),
            ))
            .await?
        }
        fleet::Event::BlocklistFailed => {
            out.send(Event::failure(
                NoticeSource::Service,
                Kind::Device,
                None,
                tr(
                    "黑名单更新失败。请检查设备状态、黑名单容量和本机存储权限。",
                    "Could not update the blocklist. Check device status, list capacity and local storage permissions.",
                ),
            ))
            .await?
        }
        fleet::Event::HostFailed => {
            out.send(Event::failure(
                NoticeSource::Service,
                Kind::Device,
                None,
                tr(
                    "共享操作失败。请在「共享本机」中检查本机 IP 与端口，必要时重新选择。",
                    "Sharing failed. Check the local IP and port in Share this PC and change them if needed.",
                ),
            ))
            .await?
        }
        fleet::Event::Failed => {
            let message = if cfg!(any(target_os = "macos", target_os = "linux")) {
                tr(
                    "设备操作失败，请检查设备身份存储、地址与主机状态",
                    "Device operation failed. Check identity storage, address and host status.",
                )
            } else {
                tr(
                    "设备操作失败，请检查地址与主机状态",
                    "Device operation failed. Check address and host status.",
                )
            };
            out.send(Event::failure(
                NoticeSource::Local,
                Kind::Device,
                None,
                message,
            ))
            .await?;
        }
        fleet::Event::Changed => (),
    }
    Ok(())
}

pub(super) async fn list(
    mut changes: WorkspaceUpdates,
    mut activity: tokio::sync::watch::Receiver<e_client::activity::View>,
    workspace: WorkspaceKey,
    cursor: Option<ConversationCursor>,
    request: u64,
    out: Sender<Event>,
) {
    let Some(mount) = changes.borrow_and_update().clone() else {
        return;
    };
    tokio::select! {
        biased;
        _ = changes.changed() => (),
        _ = async {
            let result = tokio::try_join!(mount.conversations(cursor), mount.models())
                .map_err(|_| tr("无法读取远程会话", "Cannot read remote sessions").into());
            if result.is_ok() {
                let _ = super::before_list(&mut activity, Some(&workspace), &out).await;
            }
            if mount.live() {
                let _ = out.send(Event::RemoteList { workspace, request, result }).await;
            }
        } => (),
    }
}

#[derive(Clone)]
pub(super) enum Origin {
    Local {
        models: Sender<Models>,
        snapshots: Arc<std::path::Path>,
        bot: bool,
    },
    Visitor(RemoteWorkspace),
}

pub(super) enum Source<'a> {
    Local(&'a LocalHost, Sender<Models>, bool),
    Visitor(WorkspaceUpdates),
}

impl Source<'_> {
    pub(super) fn origin(&self) -> Result<Origin> {
        match self {
            Self::Local(host, models, bot) => Ok(Origin::Local {
                bot: *bot,
                models: models.clone(),
                snapshots: host.state_dir().into(),
            }),
            Self::Visitor(changes) => Ok(Origin::Visitor(
                changes.borrow().clone().context("workspace offline")?,
            )),
        }
    }

    pub(super) async fn resume(
        &mut self,
        previous: &Origin,
        point: ResumePoint,
    ) -> Result<(SessionClient, Attachment)> {
        match (self, previous) {
            (Self::Local(host, ..), _) => Ok(host.resume(&point).await?),
            (Self::Visitor(changes), Origin::Visitor(mount)) => {
                let saved = mount.checkpoint(point);
                let current = changes
                    .wait_for(|next| next.as_ref().is_some_and(RemoteWorkspace::live))
                    .await?
                    .clone()
                    .context("workspace retired")?;
                let result = current.resume(&saved).await;
                // A session pipe can close just before its separate owner pipe
                // reports transport loss. Only retry the read on a new mount.
                if result.is_err() && current.live() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), changes.changed()).await;
                }
                if result.is_err() && !current.live() {
                    let replacement = changes
                        .wait_for(|next| next.as_ref().is_some_and(RemoteWorkspace::live))
                        .await?
                        .clone()
                        .context("workspace retired")?;
                    return replacement.resume(&saved).await;
                }
                result
            }
            _ => bail!("execution host changed"),
        }
    }
}

pub(super) async fn subscribe_remote(
    mut changes: WorkspaceUpdates,
    route: Route,
    existing: Option<String>,
    key: Key,
    rx: &Receiver<Command>,
    out: &Sender<Event>,
) -> Result<()> {
    let mount = changes
        .borrow_and_update()
        .clone()
        .context("workspace offline")?;
    let opened = mount.attach(existing, route).await?;
    drive(Source::Visitor(changes), opened, key, rx, out, None).await
}
