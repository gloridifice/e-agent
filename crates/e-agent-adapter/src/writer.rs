//! Single-frame JSONL writer. Re-polling after a competing read preserves both
//! the committed prefix and the original deadline. A failed stream cannot be reused.
use std::io;
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::{timeout_at, Instant},
};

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

    pub fn stage(&mut self, bytes: Vec<u8>, deadline: Instant) -> io::Result<()> {
        match self.state {
            State::Idle => {
                self.state = State::Writing {
                    bytes,
                    offset: 0,
                    deadline,
                }
            }
            State::Writing { .. } => return Err(io::ErrorKind::WouldBlock.into()),
            State::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
        }
        Ok(())
    }

    pub async fn finish(&mut self) -> io::Result<()> {
        let (bytes, offset, deadline) = match &mut self.state {
            State::Idle => return Ok(()),
            State::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
            State::Writing {
                bytes,
                offset,
                deadline,
            } => (bytes, offset, *deadline),
        };
        let result = timeout_at(deadline, async {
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
        writer.stage(b"first\n".to_vec(), deadline).unwrap();
        let mut buf = [0; 6];
        tokio::select! {
            biased;
            _ = writer.finish() => panic!("frame cannot fit"),
            read = rx.read_exact(&mut buf[..3]) => { read.unwrap(); }
        }
        assert_eq!(
            writer
                .stage(b"stop\n".to_vec(), deadline)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        writer.finish().await.unwrap();
        rx.read_exact(&mut buf[3..]).await.unwrap();
        assert_eq!(&buf, b"first\n");
        writer.stage(b"expired\n".to_vec(), Instant::now()).unwrap();
        assert_eq!(
            writer.finish().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            writer
                .stage(b"next\n".to_vec(), deadline)
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
