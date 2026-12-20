use super::*;
use crate::lan::visit::Transport;
#[cfg(feature = "local")]
use crate::{
    lan::visit::{Operation, Visit},
    local_ipc,
};
use crate::{
    remote_resources::{
        Occurrence, Resource, ResourceKind, Upload, UploadKind, UploadSource, MAX_RESOURCE_BYTES,
        MAX_UPLOADS,
    },
    Binding,
};
#[cfg(feature = "local")]
use anyhow::Context;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::{io::Read, sync::Arc};

pub(super) const CONTENT: u8 = 3;
const BULK_TIMEOUT: Duration = Duration::from_secs(60);
static BULK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub enum TransferRequest {
    Upload {
        session: u64,
        id: u64,
        generation: u64,
        binding: Option<Binding>,
        count: u8,
    },
    Download {
        session: u64,
        occurrence: Occurrence,
        kind: ResourceKind,
    },
}

pub struct Transfer {
    pub request: TransferRequest,
    pub body: RecvStream,
    send: SendStream,
}

async fn header<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T> {
    let len = recv.read_u16().await? as usize;
    ensure!(len <= 1024, "oversized content header");
    let mut bytes = vec![0; len];
    recv.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn put(send: &mut SendStream, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 1024, "oversized content header");
    send.write_all(&(bytes.len() as u16).to_be_bytes()).await?;
    send.write_all(&bytes).await?;
    Ok(())
}

fn priority(request: &TransferRequest) -> i32 {
    match request {
        TransferRequest::Download {
            kind: ResourceKind::ImagePng,
            ..
        } => -3,
        TransferRequest::Upload { .. } => -2,
        _ => -1,
    }
}

impl Transfer {
    pub(super) async fn receive(send: SendStream, mut body: RecvStream) -> Result<Self> {
        let request = header(&mut body).await?;
        send.set_priority(priority(&request))?;
        Ok(Self {
            request,
            body,
            send,
        })
    }

    pub async fn file(&mut self) -> Result<Upload> {
        header(&mut self.body).await
    }

    pub async fn finish(mut self, result: Option<(Resource, Vec<u8>)>) -> Result<()> {
        if let Some((descriptor, bytes)) = result {
            put(&mut self.send, &descriptor).await?;
            self.send.write_all(&bytes).await?;
        } else {
            self.send.write_all(&[1]).await?;
        }
        self.send.finish()?;
        Ok(())
    }
}

async fn start(
    connection: &Connection,
    request: TransferRequest,
) -> Result<(SendStream, RecvStream)> {
    let (mut send, recv) = connection.open_bi().await?;
    send.set_priority(priority(&request))?;
    send.write_all(&[CONTENT]).await?;
    put(&mut send, &request).await?;
    Ok((send, recv))
}

pub(crate) async fn upload(
    connection: &Transport,
    session: u64,
    id: u64,
    generation: u64,
    binding: Option<Binding>,
    files: Vec<(u64, UploadKind, UploadSource)>,
) -> Result<u64> {
    ensure!(
        (1..=MAX_UPLOADS).contains(&files.len()),
        "invalid upload count"
    );
    let _slot = BULK.try_acquire()?;
    timeout(BULK_TIMEOUT, async {
        let request = TransferRequest::Upload {
            session,
            id,
            generation,
            binding,
            count: files.len() as u8,
        };
        enum Target {
            Direct(SendStream, RecvStream),
            #[cfg(feature = "local")]
            Local(local_ipc::Connection),
        }
        let mut target = match connection {
            Transport::Direct(link) => {
                let (send, recv) = start(link, request).await?;
                Target::Direct(send, recv)
            }
            #[cfg(feature = "local")]
            Transport::Local(visit) => {
                Target::Local(visit.open(Operation::Content(request)).await?)
            }
        };
        for (index, kind, source) in files {
            let (meta, data) = tokio::task::spawn_blocking(move || -> Result<_> {
                let data: Arc<[u8]> = match source {
                    UploadSource::Bytes(bytes) => bytes,
                    UploadSource::File(path) => {
                        ensure!(
                            std::fs::symlink_metadata(&path)?.is_file(),
                            "not a regular file"
                        );
                        let file = std::fs::File::open(path)?;
                        ensure!(file.metadata()?.is_file(), "not a regular file");
                        let mut data = Vec::new();
                        file.take(MAX_RESOURCE_BYTES + 1).read_to_end(&mut data)?;
                        ensure!(data.len() as u64 <= MAX_RESOURCE_BYTES, "oversized file");
                        data.into()
                    }
                };
                let length = data.len() as u64;
                ensure!(length <= MAX_RESOURCE_BYTES, "oversized file");
                let sha256 = Sha256::digest(&data).into();
                Ok((
                    Upload {
                        index,
                        kind,
                        length,
                        sha256,
                    },
                    data,
                ))
            })
            .await??;
            match &mut target {
                Target::Direct(send, _) => {
                    put(send, &meta).await?;
                    send.write_all(&data).await?;
                }
                #[cfg(feature = "local")]
                Target::Local(ipc) => {
                    ipc.send(&meta).await?;
                    ipc.write_resource(&data).await?;
                }
            }
        }
        match target {
            Target::Direct(send, recv) => finish_upload(send, recv).await,
            #[cfg(feature = "local")]
            Target::Local(mut ipc) => ipc.recv().await?.context("upload rejected"),
        }
    })
    .await?
}

async fn finish_upload(mut send: SendStream, mut recv: RecvStream) -> Result<u64> {
    send.finish()?;
    ensure!(recv.read_to_end(1).await? == [1], "upload rejected");
    Ok(send.id().index())
}

fn validate_download(resource: &Resource, kind: ResourceKind) -> Result<()> {
    let limit = if kind == ResourceKind::Preview {
        crate::remote_resources::MAX_PREVIEW_BYTES as u64
    } else {
        MAX_RESOURCE_BYTES
    };
    ensure!(
        resource.kind == kind && resource.length <= limit,
        "invalid resource"
    );
    Ok(())
}

#[cfg(feature = "local")]
impl Visit {
    pub async fn download(
        &self,
        session: u64,
        occurrence: Occurrence,
        kind: ResourceKind,
    ) -> Result<(Resource, Vec<u8>)> {
        let _slot = BULK.try_acquire()?;
        timeout(BULK_TIMEOUT, async {
            let mut ipc = self
                .open(Operation::Content(TransferRequest::Download {
                    session,
                    occurrence,
                    kind,
                }))
                .await?;
            let meta: Resource = ipc.recv().await?.context("download unavailable")?;
            validate_download(&meta, kind)?;
            let bytes = ipc.read_resource(meta.length).await?;
            Ok((meta, bytes))
        })
        .await?
    }
}

/// The caller owns the admitted link and fences this transfer to its live session.
#[cfg(feature = "local")]
pub async fn relay_content(
    connection: &Connection,
    mut ipc: local_ipc::Connection,
    request: TransferRequest,
) -> Result<()> {
    timeout(BULK_TIMEOUT, async {
        match request {
            TransferRequest::Upload { count, .. } => {
                ensure!(
                    (1..=MAX_UPLOADS).contains(&(count as usize)),
                    "invalid upload count"
                );
                let (mut send, recv) = start(connection, request).await?;
                for _ in 0..count {
                    let meta: Upload = ipc.recv().await?.context("missing upload")?;
                    let bytes = ipc.read_resource(meta.length).await?;
                    put(&mut send, &meta).await?;
                    send.write_all(&bytes).await?;
                }
                let batch = tokio::select! {
                    _ = ipc.recv::<()>() => anyhow::bail!("upload cancelled"),
                    result = finish_upload(send, recv) => result?,
                };
                ipc.send(&batch).await?;
            }
            TransferRequest::Download {
                session,
                occurrence,
                kind,
            } => {
                let (meta, bytes) = tokio::select! {
                    _ = ipc.recv::<()>() => anyhow::bail!("download cancelled"),
                    result = download(connection, session, occurrence, kind) => result?,
                };
                ipc.send(&meta).await?;
                ipc.write_resource(&bytes).await?;
            }
        }
        Ok(())
    })
    .await?
}

pub async fn download(
    connection: &Connection,
    session: u64,
    occurrence: Occurrence,
    kind: ResourceKind,
) -> Result<(Resource, Vec<u8>)> {
    let _slot = BULK.try_acquire()?;
    timeout(BULK_TIMEOUT, async {
        let (mut send, mut recv) = start(
            connection,
            TransferRequest::Download {
                session,
                occurrence,
                kind,
            },
        )
        .await?;
        send.finish()?;
        let resource: Resource = header(&mut recv).await?;
        validate_download(&resource, kind)?;
        let bytes = recv.read_to_end(resource.length as usize).await?;
        ensure!(bytes.len() as u64 == resource.length, "truncated resource");
        tokio::task::spawn_blocking(move || {
            ensure!(
                Sha256::digest(&bytes)[..] == resource.key.sha256,
                "changed resource"
            );
            Ok((resource, bytes))
        })
        .await?
    })
    .await?
}
