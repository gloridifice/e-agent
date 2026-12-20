use e_runtime::local_ipc::Endpoint;
use e_server::{shared_session::Service, storage::Store};
use tokio::{
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};

pub struct VisitorService {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl VisitorService {
    pub async fn close(self) {
        let _ = self.stop.send(());
        self.task.await.unwrap();
    }
}

/// Keep the visiting endpoint isolated even when no sibling binary is installed.
pub async fn start(root: &std::path::Path) -> anyhow::Result<VisitorService> {
    let mut listener = Endpoint::new(root)?.listen()?;
    let service = Service::new(Store::open(Some(root.to_owned())).await?);
    let (stop, mut closed) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut closed => break,
                Some(_) = tasks.join_next() => (),
                incoming = listener.accept() => {
                    let service = service.clone();
                    tasks.spawn(async move { service.serve(incoming?.negotiate().await?).await });
                }
            }
        }
        tasks.shutdown().await;
        service.shutdown().await;
    });
    Ok(VisitorService { stop, task })
}
