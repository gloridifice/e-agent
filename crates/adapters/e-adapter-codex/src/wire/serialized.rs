use std::{
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use tokio::{
    io::AsyncWrite,
    sync::{Mutex, OwnedMutexGuard},
};

use super::*;

type Guard = OwnedMutexGuard<ChildStdin>;
type Acquire = Pin<Box<dyn Future<Output = Guard> + Send>>;

pub(crate) enum SerializedWriter {
    Direct(ChildStdin),
    Shared(SharedWriter),
}

pub(crate) struct SharedWriter {
    pipe: Arc<Mutex<ChildStdin>>,
    acquiring: Option<Acquire>,
    guard: Option<Guard>,
}

impl SerializedWriter {
    pub(crate) fn new(pipe: ChildStdin, qualify: bool) -> (Self, Option<ProofWriter>) {
        if !qualify {
            return (Self::Direct(pipe), None);
        }
        let pipe = Arc::new(Mutex::new(pipe));
        let proof = ProofWriter(pipe.clone());
        (
            Self::Shared(SharedWriter {
                pipe,
                acquiring: None,
                guard: None,
            }),
            Some(proof),
        )
    }

    fn poll_pipe(&mut self, cx: &mut Context<'_>) -> Poll<&mut ChildStdin> {
        let shared = match self {
            Self::Direct(pipe) => return Poll::Ready(pipe),
            Self::Shared(shared) => shared,
        };
        if shared.guard.is_none() {
            let acquire = shared
                .acquiring
                .get_or_insert_with(|| Box::pin(shared.pipe.clone().lock_owned()));
            shared.guard = Some(std::task::ready!(acquire.as_mut().poll(cx)));
            shared.acquiring = None;
        }
        Poll::Ready(shared.guard.as_deref_mut().expect("locked Codex writer"))
    }
}

impl AsyncWrite for SerializedWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(std::task::ready!(self.poll_pipe(cx))).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result =
            std::task::ready!(Pin::new(std::task::ready!(self.poll_pipe(cx))).poll_flush(cx));
        if let Self::Shared(shared) = &mut *self {
            shared.guard = None;
        }
        Poll::Ready(result)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(std::task::ready!(self.poll_pipe(cx))).poll_shutdown(cx)
    }
}

pub(crate) struct ProofWriter(Arc<Mutex<ChildStdin>>);

impl ProofWriter {
    pub(crate) async fn try_send(
        &self,
        value: Value,
        deadline: time::Instant,
    ) -> Result<(), RuntimeError> {
        let bytes = encode(&value)?;
        let unavailable = || fault("Codex continuation read could not be written");
        // Fit an atomic POSIX pipe write (including LF), or one Tokio Windows
        // ChildStdin write buffer. Never leave a partial frame on cancellation.
        if bytes.len() > 512 || deadline <= time::Instant::now() {
            return Err(unavailable());
        }
        let mut writer = self.0.try_lock().map_err(|_| unavailable())?;
        // The SDK owns ordinary frames through flush. This read never waits for
        // the writer or retries, and a native reply (not flush) confirms delivery.
        std::future::poll_fn(|cx| {
            Poll::Ready(match Pin::new(&mut *writer).poll_write(cx, &bytes) {
                Poll::Ready(Ok(n)) if n == bytes.len() => Ok(()),
                _ => Err(unavailable()),
            })
        })
        .await
    }
}
