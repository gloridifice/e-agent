use std::io;

use crate::dispatch::{Incoming, Protocol};
use serde::Serialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    Eof,
    Unterminated,
    Oversized { observed: usize },
}

/// Static observer signal. Never derive its fields from native output.
pub fn gap<P: Protocol>() -> Incoming<P> {
    Incoming::DisplayNotice {
        namespace: "e.observation".into(),
        kind: Some("gap".into()),
        summary: "Some native output could not be read.".into(),
    }
}

/// Read through LF, excluding LF from the limit. A buffer of length limit + 1
/// records discard mode across cancelled reads. No suffix can become a frame.
/// `Oversized.observed` is a lower bound after discarding multiple chunks.
pub async fn read_frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    frame: &mut Vec<u8>,
    limit: usize,
) -> Result<(), ReadError> {
    loop {
        let bytes = reader.fill_buf().await.map_err(ReadError::Io)?;
        if bytes.is_empty() {
            let observed = frame.len();
            frame.clear();
            return Err(match observed {
                0 => ReadError::Eof,
                n if n > limit => ReadError::Oversized { observed },
                _ => ReadError::Unterminated,
            });
        }
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let n = newline.unwrap_or(bytes.len());
        let observed = frame.len().saturating_add(n);
        if observed > limit {
            reader.consume(n + usize::from(newline.is_some()));
            if newline.is_some() {
                frame.clear();
                return Err(ReadError::Oversized { observed });
            }
            if frame.len() <= limit {
                frame.reserve_exact(limit + 1 - frame.len());
                frame.resize(limit + 1, 0);
            }
            continue;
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
    async fn discard_survives_cancellation_and_never_reparses_an_oversize_suffix() {
        let (mut writer, reader) = tokio::io::duplex(64);
        let mut reader = BufReader::with_capacity(5, reader);
        let mut frame = Vec::new();
        for part in [b"aaaaa".as_slice(), b"bbbbbbbbbbbbbbbb"] {
            writer.write_all(part).await.unwrap();
            tokio::select! {
                biased;
                _ = read_frame(&mut reader, &mut frame, 4) => panic!("no boundary yet"),
                _ = std::future::ready(()) => (),
            }
            assert!(frame.len() <= 5);
        }
        writer.write_all(b"true\nnull\ntrue").await.unwrap();
        drop(writer);
        assert!(matches!(
            read_frame(&mut reader, &mut frame, 4).await,
            Err(ReadError::Oversized { .. })
        ));
        read_frame(&mut reader, &mut frame, 4).await.unwrap();
        assert_eq!(frame, b"null");
        frame.clear();
        assert!(matches!(
            read_frame(&mut reader, &mut frame, 4).await,
            Err(ReadError::Unterminated)
        ));
        assert!(matches!(
            read_frame(&mut reader, &mut frame, 4).await,
            Err(ReadError::Eof)
        ));
    }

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
