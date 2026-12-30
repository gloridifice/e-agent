//! Strict LF-delimited JSONL decoding for Pi RPC stdout.

use std::fmt;

use serde_json::Value;

pub const DEFAULT_MAX_RECORD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    Oversized { observed: usize, limit: usize },
    InvalidUtf8,
    InvalidJson(String),
    UnterminatedRecord,
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Oversized { observed, limit } => write!(
                formatter,
                "Pi RPC inbound record: at least {observed} bytes (limit {limit} bytes)"
            ),
            Self::InvalidUtf8 => formatter.write_str("Pi RPC record is not valid UTF-8"),
            Self::InvalidJson(error) => write!(formatter, "invalid Pi RPC JSON: {error}"),
            Self::UnterminatedRecord => formatter.write_str("unterminated Pi RPC JSON record"),
        }
    }
}

impl std::error::Error for FrameError {}

#[derive(Debug)]
pub struct JsonlDecoder {
    buffer: Vec<u8>,
    max_record_bytes: usize,
    discarding: bool,
}

impl JsonlDecoder {
    pub fn new(max_record_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_record_bytes,
            discarding: false,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Value, FrameError>> {
        let mut records = Vec::new();
        for chunk in bytes.split_inclusive(|b| *b == b'\n') {
            let part = chunk.strip_suffix(b"\n");
            if self.discarding {
                self.discarding = part.is_none();
                continue;
            }
            let observed = self
                .buffer
                .len()
                .saturating_add(part.unwrap_or(chunk).len());
            if observed > self.max_record_bytes {
                self.discarding = part.is_none();
                self.buffer = Vec::new();
                records.push(Err(FrameError::Oversized {
                    observed,
                    limit: self.max_record_bytes,
                }));
                continue;
            }
            self.buffer.extend_from_slice(part.unwrap_or(chunk));
            if part.is_none() {
                continue;
            }
            let line = self.buffer.strip_suffix(b"\r").unwrap_or(&self.buffer);
            if !line.is_empty() {
                records.push(
                    std::str::from_utf8(line)
                        .map_err(|_| FrameError::InvalidUtf8)
                        .and_then(|text| {
                            serde_json::from_str(text)
                                .map_err(|e| FrameError::InvalidJson(e.to_string()))
                        }),
                );
            }
            self.buffer.clear();
            if self.buffer.capacity() > 1024 * 1024 {
                self.buffer = Vec::new();
            }
        }
        records
    }

    pub fn finish(&mut self) -> Option<Result<Value, FrameError>> {
        if self.buffer.is_empty() {
            return None;
        }
        self.buffer.clear();
        Some(Err(FrameError::UnterminatedRecord))
    }
}

impl Default for JsonlDecoder {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_RECORD_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_on_lf_and_preserves_unicode_separators() {
        let mut decoder = JsonlDecoder::new(1024);
        let input = "{\"text\":\"a\u{2028}b\u{2029}c\"}\n{\"ok\":true}\r\n";
        let records = decoder.push(input.as_bytes());
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].as_ref().unwrap()["text"], "a\u{2028}b\u{2029}c");
        assert_eq!(records[1].as_ref().unwrap()["ok"], true);
    }

    #[test]
    fn handles_chunked_records() {
        let mut decoder = JsonlDecoder::new(1024);
        assert!(decoder.push(br#"{"type":"agent_"#).is_empty());
        let records = decoder.push(b"start\"}\n{\"ok\":");
        assert_eq!(records[0].as_ref().unwrap()["type"], "agent_start");
        let records = decoder.push(b"true}\n");
        assert_eq!(records[0].as_ref().unwrap()["ok"], true);
    }

    #[test]
    fn accepts_multi_image_turn_and_history_records() {
        let message = serde_json::json!({
            "role": "toolResult",
            "toolName": "imagegen",
            "content": [{
                "type": "image",
                "mimeType": "image/png",
                "data": "A".repeat(4 * 1024 * 1024),
            }],
        });
        let messages = vec![message; 6];
        for kind in ["turn_end", "get_messages"] {
            let record = if kind == "turn_end" {
                serde_json::json!({
                    "type": "turn_end",
                    "message": {"role": "assistant", "stopReason": "toolUse"},
                    "toolResults": &messages,
                })
            } else {
                serde_json::json!({
                    "type": "response",
                    "command": "get_messages",
                    "success": true,
                    "data": {"messages": &messages},
                })
            };
            let mut wire = serde_json::to_vec(&record).unwrap();
            wire.extend_from_slice(b"\n{\"type\":\"agent_settled\"}\n");
            let mut decoder = JsonlDecoder::default();
            let mut records = Vec::new();
            for chunk in wire.chunks(8192) {
                for result in decoder.push(chunk) {
                    records.push(result.expect("multi-image RPC record must fit"));
                }
            }
            assert_eq!(records.len(), 2);
            assert_eq!(records[0], record);
            assert_eq!(records[1]["type"], "agent_settled");
            assert!(decoder.finish().is_none());
        }
    }

    #[test]
    fn accepts_records_at_the_limit_with_a_split_delimiter() {
        let mut decoder = JsonlDecoder::new(4);
        assert!(decoder.push(b"null").is_empty());
        assert_eq!(
            decoder.push(b"\ntrue\n"),
            vec![Ok(Value::Null), Ok(Value::Bool(true))]
        );
        assert!(decoder.finish().is_none());
    }

    #[test]
    fn rejects_only_the_bad_record_and_never_decodes_an_unterminated_tail() {
        let mut decoder = JsonlDecoder::new(4);
        let mut records = decoder.push(b"false");
        records.extend(decoder.push(b"true\n\xff\n{\nfalse\nnull\n"));
        assert!(matches!(
            records.as_slice(),
            [
                Err(FrameError::Oversized { limit: 4, .. }),
                Err(FrameError::InvalidUtf8),
                Err(FrameError::InvalidJson(_)),
                Err(FrameError::Oversized {
                    observed: 5,
                    limit: 4
                }),
                Ok(Value::Null)
            ]
        ));
        assert!(decoder.finish().is_none());

        let mut decoder = JsonlDecoder::new(32);
        decoder.push(b"{\"a\":1}");
        assert_eq!(decoder.finish(), Some(Err(FrameError::UnterminatedRecord)));
    }
}
