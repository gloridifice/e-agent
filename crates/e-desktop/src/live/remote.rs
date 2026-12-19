use super::*;
use e_client::{
    directory::WorkspaceKey,
    fleet::{self, Fleet, WorkspaceUpdates},
    visitor::RemoteWorkspace,
};
use e_runtime::{host_catalog::ConversationCursor, session_client::ResumePoint};

pub(super) async fn publish(
    fleet: Option<&Fleet>,
    event: fleet::Event,
    out: &Sender<Event>,
) -> Result<()> {
    if let Some(fleet) = fleet {
        out.send(Event::Devices(Box::new(fleet.view()))).await?;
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
            out.send(Event::Error(
                None,
                tr(
                    "局域网协议版本不兼容。请在两台设备上使用匹配的版本。",
                    "Incompatible LAN protocol. Use matching builds on both devices.",
                )
                .into(),
            ))
            .await?
        }
        fleet::Event::Failed => {
            let message = if cfg!(target_os = "macos") {
                tr(
                    "设备操作失败，请检查钥匙串访问权限、地址与主机状态",
                    "Device operation failed. Check Keychain access, address and host status.",
                )
            } else {
                tr(
                    "设备操作失败，请检查地址与主机状态",
                    "Device operation failed. Check address and host status.",
                )
            };
            out.send(Event::Error(None, message.into())).await?;
        }
        fleet::Event::Changed => (),
    }
    Ok(())
}

pub(super) async fn list(
    mut changes: WorkspaceUpdates,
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
    },
    Visitor(RemoteWorkspace),
}

pub(super) enum Source<'a> {
    Local(&'a LocalHost, Sender<Models>),
    Visitor(WorkspaceUpdates),
}

impl Source<'_> {
    pub(super) fn origin(&self) -> Result<Origin> {
        match self {
            Self::Local(host, models) => Ok(Origin::Local {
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
            (Self::Local(host, _), _) => Ok(host.resume(&point).await?),
            (Self::Visitor(changes), Origin::Visitor(mount)) => {
                let saved = mount.checkpoint(point);
                let current = changes
                    .wait_for(|next| next.as_ref().is_some_and(RemoteWorkspace::live))
                    .await?
                    .clone()
                    .context("workspace retired")?;
                current.resume(&saved).await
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
    drive(Source::Visitor(changes), opened, key, rx, out).await
}
