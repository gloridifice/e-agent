//! Shared bounded stream I/O. Only the local endpoint negotiates same-user authority.
use std::io::{self, Write};
#[cfg(feature = "local")]
use std::sync::Arc;

use serde::{de::DeserializeOwned, Serialize};
use tokio::io::{self as aio, AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::session_diagnostics::Owner;
#[cfg(feature = "local")]
use crate::session_diagnostics::{Phase, Span};

pub(crate) trait AsyncStream: AsyncRead + aio::AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + aio::AsyncWrite + Send + Unpin> AsyncStream for T {}
pub(crate) type Stream = Box<dyn AsyncStream>;

pub(crate) fn session_frames(io: impl AsyncStream + 'static) -> (Reader, Writer) {
    Connection::with_owner(
        Box::new(io),
        Owner::new(crate::session_diagnostics::Scope::Connection),
    )
    .negotiated()
    .split()
}

fn invalid_data(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Maximum JSON body length in bytes, not including the four-byte prefix.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_HANDSHAKE_BYTES: usize = 1024;

/// A negotiated connection. Frames are a big-endian u32 length and one UTF-8 JSON value.
pub struct Connection {
    reader: Reader,
    writer: Writer,
    #[cfg(feature = "local")]
    peer_pid: Option<u32>,
}

impl Connection {
    #[cfg(all(test, feature = "local"))]
    pub(super) fn new(stream: Stream) -> Self {
        Self::with_owner(
            stream,
            Owner::new(crate::session_diagnostics::Scope::Connection),
        )
    }

    pub(super) fn with_owner(stream: Stream, owner: Owner) -> Self {
        let (read, write) = aio::split(stream);
        Self {
            #[cfg(feature = "local")]
            peer_pid: None,
            reader: Reader {
                stream: read,
                frame: FrameDecoder::default(),
                limit: MAX_HANDSHAKE_BYTES,
                eof: false,
                failed: false,
                #[cfg(feature = "local")]
                guard: None,
                diagnostic: owner,
            },
            writer: Writer {
                stream: write,
                limit: MAX_HANDSHAKE_BYTES,
                failed: false,
                #[cfg(feature = "local")]
                guard: None,
            },
        }
    }

    pub(super) fn negotiated(mut self) -> Self {
        self.reader.limit = MAX_FRAME_BYTES;
        self.writer.limit = MAX_FRAME_BYTES;
        self
    }

    #[cfg(feature = "local")]
    pub(super) fn accepted(mut self, guard: Arc<dyn Send + Sync>, pid: Option<u32>) -> Self {
        self.peer_pid = pid;
        self.reader.guard = Some(guard.clone());
        self.writer.guard = Some(guard);
        self
    }

    /// OS-reported client PID on an accepted local connection, when available.
    #[cfg(feature = "local")]
    pub fn peer_pid(&self) -> Option<u32> {
        self.peer_pid
    }

    #[cfg(feature = "local")]
    pub(crate) fn diagnostic_span(&self, phase: Phase) -> Span {
        self.reader.diagnostic.span(phase)
    }

    #[cfg(all(feature = "lan", feature = "local"))]
    pub(crate) async fn read_resource(&mut self, length: u64) -> io::Result<Vec<u8>> {
        if length > crate::remote_resources::MAX_RESOURCE_BYTES {
            return Err(invalid_data("oversized visitor resource"));
        }
        let mut bytes = vec![0; length as usize];
        self.reader.stream.read_exact(&mut bytes).await?;
        Ok(bytes)
    }

    #[cfg(all(feature = "lan", feature = "local"))]
    pub(crate) async fn write_resource(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > crate::remote_resources::MAX_RESOURCE_BYTES {
            return Err(invalid_data("oversized visitor resource"));
        }
        self.writer.stream.write_all(bytes).await
    }

    pub fn split(self) -> (Reader, Writer) {
        (self.reader, self.writer)
    }

    #[cfg(feature = "local")]
    pub async fn recv<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        self.reader.recv().await
    }

    #[cfg(feature = "local")]
    pub async fn send<T: Serialize + ?Sized>(&mut self, message: &T) -> io::Result<()> {
        self.writer.send(message).await
    }
}

pub struct Reader {
    stream: aio::ReadHalf<Stream>,
    frame: FrameDecoder,
    limit: usize,
    eof: bool,
    failed: bool,
    #[cfg(feature = "local")]
    guard: Option<Arc<dyn Send + Sync>>,
    #[cfg_attr(
        not(feature = "local"),
        expect(dead_code, reason = "kept until reader drop")
    )]
    diagnostic: Owner,
}

impl Reader {
    /// Relay only complete, bounded frames between dedicated visitor streams.
    #[cfg(all(feature = "lan", feature = "local"))]
    pub(crate) async fn relay(mut self, mut output: Writer) -> io::Result<()> {
        let mut bytes = Vec::new();
        loop {
            let length = self.stream.read_u32().await? as usize;
            if length == 0 || length > self.limit.min(output.limit) {
                return Err(invalid_data("invalid visitor frame length"));
            }
            bytes.resize(length, 0);
            self.stream.read_exact(&mut bytes).await?;
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                output.stream.write_u32(length as u32).await?;
                output.stream.write_all(&bytes).await
            })
            .await??;
        }
    }

    /// Returns `None` only at a frame boundary. A partial frame survives a
    /// cancelled wait; discard the connection after a receive error.
    pub async fn recv<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        if self.failed {
            return Err(invalid_data("session reader no longer usable"));
        }
        if self.eof {
            return Ok(None);
        }
        let result = self.frame.read(&mut self.stream, self.limit).await;
        self.eof = matches!(result, Ok(None));
        self.failed = result.is_err();
        result
    }
}

#[derive(Default)]
struct FrameDecoder {
    prefix: [u8; 4],
    prefix_read: usize,
    body: Vec<u8>,
    body_read: usize,
}

impl FrameDecoder {
    async fn read<T: DeserializeOwned>(
        &mut self,
        input: &mut (impl AsyncRead + Unpin),
        limit: usize,
    ) -> io::Result<Option<T>> {
        while self.prefix_read < self.prefix.len() {
            let count = input.read(&mut self.prefix[self.prefix_read..]).await?;
            if count == 0 {
                return if self.prefix_read == 0 {
                    Ok(None)
                } else {
                    Err(truncated())
                };
            }
            self.prefix_read += count;
        }
        if self.body.is_empty() {
            let length = u32::from_be_bytes(self.prefix) as usize;
            if length == 0 || length > limit {
                return Err(invalid_data(format!(
                    "invalid session frame length {length} (limit {limit})"
                )));
            }
            self.body.resize(length, 0);
        }
        while self.body_read < self.body.len() {
            let count = input.read(&mut self.body[self.body_read..]).await?;
            if count == 0 {
                return Err(truncated());
            }
            self.body_read += count;
        }
        let decoded = serde_json::from_slice(&self.body).map_err(invalid_data)?;
        self.prefix_read = 0;
        self.body_read = 0;
        self.body.clear();
        Ok(Some(decoded))
    }
}

pub struct Writer {
    stream: aio::WriteHalf<Stream>,
    limit: usize,
    failed: bool,
    #[cfg(feature = "local")]
    guard: Option<Arc<dyn Send + Sync>>,
}

impl Writer {
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// A serialization failure writes nothing. After I/O fails or a send is
    /// cancelled, discard the connection; the peer may have received part of it.
    pub async fn send<T: Serialize + ?Sized>(&mut self, message: &T) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "session writer no longer usable",
            ));
        }
        let mut output = BoundedJson {
            body: Vec::new(),
            limit: self.limit,
        };
        serde_json::to_writer(&mut output, message)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.failed = true;
        self.stream
            .write_all(&(output.body.len() as u32).to_be_bytes())
            .await?;
        self.stream.write_all(&output.body).await?;
        self.failed = false;
        Ok(())
    }
}

struct BoundedJson {
    body: Vec<u8>,
    limit: usize,
}

impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.body.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "session JSON exceeds frame limit",
            ));
        }
        self.body.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn truncated() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "truncated session frame")
}
