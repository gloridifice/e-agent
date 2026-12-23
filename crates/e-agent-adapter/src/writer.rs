//! Single-frame JSONL writer. Re-polling after a competing read preserves both
//! the committed prefix and the original deadline. A failed stream cannot be reused.
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::{timeout_at, Instant},
};

/// One revoker and one writer compete for the only transition out of queued.
pub struct WriteLease(Arc<AtomicBool>);
pub struct WriteTicket(Arc<AtomicBool>);

impl WriteLease {
    pub fn pair() -> (Self, WriteTicket) {
        let queued = Arc::new(AtomicBool::new(true));
        (Self(queued.clone()), WriteTicket(queued))
    }

    /// False is deliberately conservative: the frame may have reached stdin.
    pub fn revoke(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

impl Drop for WriteLease {
    fn drop(&mut self) {
        self.revoke();
    }
}

pub struct FrameWriter<W> {
    output: W,
    state: State,
}

enum State {
    Idle,
    Writing {
        bytes: Vec<u8>,
        offset: usize,
        deadline: Instant,
        ticket: Option<WriteTicket>,
    },
    Failed,
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub fn new(output: W) -> Self {
        Self {
            output,
            state: State::Idle,
        }
    }

    pub fn pending(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn stage(
        &mut self,
        bytes: Vec<u8>,
        deadline: Instant,
        ticket: Option<WriteTicket>,
    ) -> io::Result<()> {
        match self.state {
            State::Idle => {
                self.state = State::Writing {
                    bytes,
                    offset: 0,
                    deadline,
                    ticket,
                }
            }
            State::Writing { .. } => return Err(io::ErrorKind::WouldBlock.into()),
            State::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
        }
        Ok(())
    }

    pub async fn finish(&mut self) -> io::Result<()> {
        let (bytes, offset, deadline, ticket) = match &mut self.state {
            State::Idle => return Ok(()),
            State::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
            State::Writing {
                bytes,
                offset,
                deadline,
                ticket,
            } => (bytes, offset, *deadline, ticket),
        };
        let result = timeout_at(deadline, async {
            if ticket
                .take()
                .is_some_and(|ticket| !ticket.0.swap(false, Ordering::AcqRel))
            {
                return Ok(());
            }
            while *offset < bytes.len() {
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let count = self.output.write(&bytes[*offset..]).await?;
                if count == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                *offset += count;
            }
            self.output.flush().await
        })
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        self.state = if result.is_ok() {
            State::Idle
        } else {
            State::Failed
        };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn partial_frame_survives_cancelled_wait_and_excludes_another_frame() {
        let (tx, mut rx) = tokio::io::duplex(3);
        let mut writer = FrameWriter::new(tx);
        let deadline = Instant::now() + Duration::from_secs(5);
        let (discard, ticket) = WriteLease::pair();
        writer
            .stage(b"discard\n".to_vec(), deadline, Some(ticket))
            .unwrap();
        assert!(discard.revoke());
        writer.finish().await.unwrap();
        let (committed, ticket) = WriteLease::pair();
        writer
            .stage(b"first\n".to_vec(), deadline, Some(ticket))
            .unwrap();
        let mut buf = [0; 6];
        tokio::select! {
            biased;
            _ = writer.finish() => panic!("frame cannot fit"),
            read = rx.read_exact(&mut buf[..3]) => { read.unwrap(); }
        }
        assert!(!committed.revoke());
        assert_eq!(
            writer
                .stage(b"stop\n".to_vec(), deadline, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        writer.finish().await.unwrap();
        rx.read_exact(&mut buf[3..]).await.unwrap();
        assert_eq!(&buf, b"first\n");
        writer
            .stage(b"expired\n".to_vec(), Instant::now(), None)
            .unwrap();
        assert_eq!(
            writer.finish().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            writer
                .stage(b"next\n".to_vec(), deadline, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
