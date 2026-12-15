//! Opt-in, process-local timing. No diagnostic API takes application payloads.
use std::{
    fs::OpenOptions,
    io::Write as _,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Mutex, OnceLock,
    },
    time::Instant,
};

use serde::Serialize;

const MAX_SAMPLES: usize = 256;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Connect,
    Handshake,
    AttachInitial,
    AttachResume,
    AttachSnapshot,
    AttachRejected,
    StorageRead,
    Readiness,
    QueueWait,
    Dispatch,
    Admission,
    FirstContent,
    HandoffPrepare,
    HandoffCommit,
    HandoffRetire,
    Projection,
    Layout,
    FrameSubmit,
    TaskOffer,
    TaskReceipt,
}

impl Phase {
    const ALL: [Self; Self::TaskReceipt as usize + 1] = [
        Self::Connect,
        Self::Handshake,
        Self::AttachInitial,
        Self::AttachResume,
        Self::AttachSnapshot,
        Self::AttachRejected,
        Self::StorageRead,
        Self::Readiness,
        Self::QueueWait,
        Self::Dispatch,
        Self::Admission,
        Self::FirstContent,
        Self::HandoffPrepare,
        Self::HandoffCommit,
        Self::HandoffRetire,
        Self::Projection,
        Self::Layout,
        Self::FrameSubmit,
        Self::TaskOffer,
        Self::TaskReceipt,
    ];
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    AttachmentReset,
    LocalReset,
    MaterializedItem,
    Suffix,
    InvalidatedRow,
    LayoutReuse,
    LayoutRebuild,
    LayoutPatch,
    MaterializedRow,
    Frame,
}

impl Work {
    const ALL: [Self; Self::Frame as usize + 1] = [
        Self::AttachmentReset,
        Self::LocalReset,
        Self::MaterializedItem,
        Self::Suffix,
        Self::InvalidatedRow,
        Self::LayoutReuse,
        Self::LayoutRebuild,
        Self::LayoutPatch,
        Self::MaterializedRow,
        Self::Frame,
    ];
}

pub fn count(work: Work, amount: usize) {
    if let Some(collector) = COLLECTOR.get() {
        collector.work[work as usize].fetch_add(amount as u64, Relaxed);
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Connection,
    Binding,
    Submission,
    Operation,
    Storage,
    Task,
    View,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Process {
    Terminal,
    Service,
    Desktop,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Observed,
    Failed,
    Abandoned,
}

#[derive(Clone, Copy, Serialize)]
struct Handle {
    scope: Scope,
    id: u64,
}

#[derive(Serialize)]
struct Sample {
    phase: Phase,
    owner: Handle,
    outcome: Outcome,
    elapsed_ns: u64,
}

#[derive(Default)]
struct Aggregate {
    observed: AtomicU64,
    failed: AtomicU64,
    abandoned: AtomicU64,
    elapsed_ns: AtomicU64,
    max_ns: AtomicU64,
}

struct Collector {
    limit: usize,
    samples: Mutex<Vec<Sample>>,
    phases: [Aggregate; Phase::ALL.len()],
    work: [AtomicU64; Work::ALL.len()],
    owners: AtomicU64,
    next_id: AtomicU64,
    dropped: AtomicU64,
}

impl Collector {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            samples: Mutex::new(Vec::with_capacity(limit)),
            phases: std::array::from_fn(|_| Aggregate::default()),
            work: std::array::from_fn(|_| AtomicU64::new(0)),
            owners: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            dropped: AtomicU64::new(0),
        }
    }

    fn record(&self, sample: Sample) {
        let stats = &self.phases[sample.phase as usize];
        match sample.outcome {
            Outcome::Observed => &stats.observed,
            Outcome::Failed => &stats.failed,
            Outcome::Abandoned => &stats.abandoned,
        }
        .fetch_add(1, Relaxed);
        stats.elapsed_ns.fetch_add(sample.elapsed_ns, Relaxed);
        stats.max_ns.fetch_max(sample.elapsed_ns, Relaxed);
        match self.samples.try_lock() {
            Ok(mut samples) if samples.len() < self.limit => samples.push(sample),
            _ => {
                self.dropped.fetch_add(1, Relaxed);
            }
        }
    }
}

static COLLECTOR: OnceLock<Collector> = OnceLock::new();

/// The executable owns the report. Nothing writes to the filesystem until it exits normally.
pub fn start(process: Process) -> Option<Report> {
    let directory = PathBuf::from(std::env::var_os("EAGENT_SESSION_DIAGNOSTICS")?);
    if !directory.is_absolute() {
        return None;
    }
    let limit = std::env::var("EAGENT_SESSION_DIAGNOSTIC_SAMPLES")
        .ok()
        .and_then(|limit| limit.parse::<usize>().ok())
        .unwrap_or(MAX_SAMPLES)
        .min(MAX_SAMPLES);
    COLLECTOR.set(Collector::new(limit)).ok()?;
    Some(Report { directory, process })
}

pub struct Report {
    directory: PathBuf,
    process: Process,
}

impl Drop for Report {
    fn drop(&mut self) {
        let Some(collector) = COLLECTOR.get() else {
            return;
        };
        let samples = collector.samples.try_lock().ok();
        let phases: Vec<_> = Phase::ALL
            .into_iter()
            .zip(&collector.phases)
            .filter_map(|(phase, stats)| {
                let observed = stats.observed.load(Relaxed);
                let failed = stats.failed.load(Relaxed);
                let abandoned = stats.abandoned.load(Relaxed);
                (observed != 0 || failed != 0 || abandoned != 0).then(|| serde_json::json!({
                "phase": phase, "observed": observed, "failed": failed, "abandoned": abandoned,
                "elapsed_ns": stats.elapsed_ns.load(Relaxed), "max_ns": stats.max_ns.load(Relaxed),
            }))
            })
            .collect();
        let work: Vec<_> = Work::ALL
            .into_iter()
            .zip(&collector.work)
            .filter_map(|(kind, count)| {
                let count = count.load(Relaxed);
                (count != 0).then(|| serde_json::json!({ "kind": kind, "count": count }))
            })
            .collect();
        let owners_started = collector.next_id.load(Relaxed).saturating_sub(1);
        let owners_active = collector.owners.load(Relaxed);
        let document = serde_json::json!({
            "version": 1, "process": self.process, "sample_limit": collector.limit,
            "owners_started": owners_started, "owners_active": owners_active,
            "owners_released": owners_started.saturating_sub(owners_active),
            "samples_dropped": collector.dropped.load(Relaxed),
            "phases": phases, "work": work, "samples": samples.as_deref().map(Vec::as_slice),
        });
        drop(samples);
        let path = self
            .directory
            .join(format!("session-{}.json", std::process::id()));
        if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) {
            let _ = serde_json::to_writer(&mut file, &document);
            let _ = file.write_all(b"\n");
        }
    }
}

/// A run-local identity, allocated only when diagnostics are enabled. Drop with the owner.
pub struct Owner(Option<Handle>);

impl Owner {
    pub fn new(scope: Scope) -> Self {
        Self(COLLECTOR.get().map(|collector| {
            collector.owners.fetch_add(1, Relaxed);
            Handle {
                scope,
                id: collector.next_id.fetch_add(1, Relaxed),
            }
        }))
    }

    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub fn span(&self, phase: Phase) -> Span {
        Span {
            phase,
            start: self.0.map(|owner| (owner, Instant::now())),
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let (Some(_), Some(collector)) = (self.0, COLLECTOR.get()) {
            collector.owners.fetch_sub(1, Relaxed);
        }
    }
}

/// Records an abandoned observation on drop unless the scoped owner finished it.
pub struct Span {
    phase: Phase,
    start: Option<(Handle, Instant)>,
}

impl Span {
    pub fn finish(mut self, observed: bool) {
        self.record(if observed {
            Outcome::Observed
        } else {
            Outcome::Failed
        });
    }

    pub fn finish_as(mut self, phase: Phase, observed: bool) {
        self.phase = phase;
        self.finish(observed);
    }

    fn record(&mut self, outcome: Outcome) {
        if let (Some((owner, start)), Some(collector)) = (self.start.take(), COLLECTOR.get()) {
            collector.record(Sample {
                phase: self.phase,
                owner,
                outcome,
                elapsed_ns: start.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            });
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        self.record(Outcome::Abandoned);
    }
}
