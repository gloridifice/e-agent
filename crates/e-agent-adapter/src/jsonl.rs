use std::io;

use serde::Serialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    Eof,
    Unterminated,
    Oversized { observed: usize },
}

/// Read one LF-delimited frame, excluding LF from the byte limit. Keep partial
/// bytes in the caller's buffer so cancelling a read cannot lose stream data.
pub async fn read_frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    frame: &mut Vec<u8>,
    limit: usize,
) -> Result<(), ReadError> {
    loop {
        let bytes = reader.fill_buf().await.map_err(ReadError::Io)?;
        if bytes.is_empty() {
            return Err(if frame.is_empty() {
                ReadError::Eof
            } else {
                ReadError::Unterminated
            });
        }
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let n = newline.unwrap_or(bytes.len());
        let observed = frame.len().saturating_add(n);
        if observed > limit {
            return Err(ReadError::Oversized { observed });
        }
        frame.extend_from_slice(&bytes[..n]);
        reader.consume(n + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(());
        }
    }
}

pub fn encode_frame(
    value: &(impl Serialize + ?Sized),
    limit: usize,
) -> serde_json::Result<Vec<u8>> {
    let mut writer = BoundedWriter {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value)?;
    writer.bytes.push(b'\n');
    Ok(writer.bytes)
}

struct BoundedWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl io::Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("frame limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn a_cancelled_read_retains_partial_bytes_without_consuming_the_next_frame() {
        let (mut writer, reader) = tokio::io::duplex(32);
        let mut reader = BufReader::new(reader);
        let mut frame = Vec::new();
        writer.write_all(b"ab").await.unwrap();
        tokio::select! {
            biased;
            _ = read_frame(&mut reader, &mut frame, 4) => panic!("unfinished frame returned"),
            _ = std::future::ready(()) => (),
        }
        writer.write_all(b"cd\nnext\n").await.unwrap();
        read_frame(&mut reader, &mut frame, 4).await.unwrap();
        assert_eq!(frame, b"abcd");
        frame.clear();
        read_frame(&mut reader, &mut frame, 4).await.unwrap();
        assert_eq!(frame, b"next");
    }
}
