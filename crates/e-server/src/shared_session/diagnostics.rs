//! Lossy service-local diagnostics. Never enqueue a request, credential or native error.
use super::Registry;
use crate::storage::TaskId;
use e_runtime::{operation::DispatchFailure, BackendId};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use tokio::sync::mpsc;

const MAX_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) enum ContinuationReason {
    Live,
    VerifiedResume,
    NoVerifiedCandidate,
    ForcedFresh,
    IncompatibleScope,
    StaleHead,
    UnsafeSuffix,
    CleanupUnconfirmed,
    PublicationFailed,
}

impl Registry {
    pub(super) fn log_subscription_overflow(&self, backend: BackendId, dropped: usize) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.log(
            &self.dispatch_log,
            "native-dispatch",
            format!(
                "{timestamp} backend={} stage=subscription reason=queue_full capacity={} dropped_peers={dropped}\n",
                backend.name(), super::SUBSCRIPTION_QUEUE
            ),
        );
    }

    pub(super) fn log_continuation(
        &self,
        backend: BackendId,
        switching: bool,
        reason: ContinuationReason,
        elapsed: std::time::Duration,
        handoff_bytes: usize,
    ) {
        let scope = if matches!(
            reason,
            ContinuationReason::Live | ContinuationReason::PublicationFailed
        ) {
            "live"
        } else if switching {
            "switch"
        } else {
            "cold"
        };
        self.log(
            &self.dispatch_log,
            "native-dispatch",
            format!(
                "backend={} stage=continuation scope={scope} reason={reason:?} elapsed_ms={} handoff_bytes={handoff_bytes}\n",
                backend.name(),
                elapsed.as_millis()
            ),
        );
    }

    pub(super) fn log_bot_gate(&self, line: String) {
        self.log(&self.bot_log, "bot-coordination", line);
    }

    pub(super) fn log_observation(
        &self,
        backend: BackendId,
        status: e_runtime::shared_session::ObservationStatus,
    ) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.log(
            &self.dispatch_log,
            "native-dispatch",
            format!(
                "{timestamp} backend={} stage=observation status={status:?}\n",
                backend.name()
            ),
        );
    }

    pub(super) fn log_dispatch_failure(
        &self,
        backend: BackendId,
        task: Option<&TaskId>,
        fault: DispatchFailure,
    ) {
        let timestamp = fault
            .at
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let number = |n: Option<u64>| n.map_or_else(|| "-".into(), |v| v.to_string());
        self.log(&self.dispatch_log, "native-dispatch", format!(
            "{timestamp} pid={} backend={} instance={} epoch={} task={} operation={} run={} slot={} stage={}\n",
            std::process::id(), backend.name(), fault.binding.instance, fault.binding.epoch,
            task.map_or("-", TaskId::as_str), number(fault.operation.map(|v| v.0)), number(fault.run.map(|v| v.0)),
            fault.slot.map_or_else(|| "-".into(), |s| format!("{s:?}")), fault.stage
        ));
    }

    fn log(
        &self,
        channel: &std::sync::OnceLock<mpsc::Sender<String>>,
        name: &'static str,
        line: String,
    ) {
        let tx = channel.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<String>(64);
            let dir = self.store.root.join("logs");
            tokio::spawn(async move {
                let mut lines = Vec::with_capacity(16);
                while rx.recv_many(&mut lines, 16).await != 0 {
                    let directory = dir.clone();
                    let batch = lines.concat();
                    lines.clear();
                    let _ = tokio::task::spawn_blocking(move || {
                        append(&directory, name, batch.as_bytes())
                    })
                    .await;
                }
            });
            tx
        });
        let _ = tx.try_send(line);
    }
}

fn append(directory: &Path, name: &str, batch: &[u8]) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    if !directory.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    let path = directory.join(format!("{name}.log"));
    if let Ok(info) = path.symlink_metadata() {
        if !info.is_file() {
            return Ok(());
        }
        if info.len().saturating_add(batch.len() as u64) > MAX_BYTES {
            fs::rename(&path, directory.join(format!("{name}.previous.log")))?;
        }
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(batch)
}
