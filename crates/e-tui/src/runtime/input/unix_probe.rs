//! Split the input lifetime at a sequence boundary; never poll stdin and EventStream concurrently.

use super::{
    graphics::{ControlReply, GraphicsProbe, MAX_PROBE_BYTES},
    vt::{VtInputParser, SEQUENCE_TIMEOUT},
};
use crossterm::event::{Event, EventStream, KeyCode, KeyModifiers};
use futures_util::StreamExt;
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

fn read_ready(buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    let stdin = io::stdin();
    let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
    if poll(&mut fds, Some(&Timespec::try_from(timeout).unwrap()))? == 0 {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(rustix::io::read(stdin, buf)?)
}

#[derive(Default)]
pub(super) struct UnixEvents {
    startup: Option<VtInputParser>,
    stream: Option<EventStream>,
    filter_probe_replies: bool,
    candidate: Option<(ControlReply, Vec<Event>)>,
    reply: Option<ControlReply>,
    replay: VecDeque<Event>,
    last_byte: Option<Instant>,
}

impl UnixEvents {
    pub(super) fn can_probe(&self) -> bool {
        self.stream.is_none() && self.startup.is_none()
    }

    pub(super) fn probe(&mut self, probe: GraphicsProbe, deadline: Instant) -> GraphicsProbe {
        let mut parser = VtInputParser::default();
        parser.begin_probe(probe);
        let mut bytes = 0;
        let mut buf = [0; 4096];
        while parser.collecting_probe() && Instant::now() < deadline && bytes < MAX_PROBE_BYTES {
            let wait_until = self
                .pending_deadline(&parser)
                .map_or(deadline, |d| d.min(deadline));
            match read_ready(
                &mut buf,
                wait_until.saturating_duration_since(Instant::now()),
            ) {
                Ok(0) => break,
                Ok(n) => {
                    parser.feed(&buf[..n]);
                    bytes += n;
                    self.last_byte = Some(Instant::now());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::TimedOut && wait_until < deadline => {
                    parser.flush_timeout()
                }
                Err(_) => break,
            }
        }
        let result = parser.finish_probe();
        self.filter_probe_replies = true;
        self.startup = Some(parser);
        result
    }

    fn pending_deadline(&self, parser: &VtInputParser) -> Option<Instant> {
        self.last_byte
            .zip(parser.pending().timeout())
            .map(|(last, delay)| last + delay)
    }

    pub(super) async fn next(&mut self) -> Option<io::Result<Event>> {
        while let Some(parser) = self.startup.as_ref() {
            let deadline = self.pending_deadline(parser);
            let parser = self.startup.as_mut().unwrap();
            if let Some(event) = parser.pop() {
                return Some(Ok(event));
            }
            if parser.between_sequences() {
                self.startup = None;
                break;
            }
            let mut buf = [0; 4096];
            match read_ready(&mut buf, Duration::ZERO) {
                Ok(0) => return None,
                Ok(n) => {
                    parser.feed(&buf[..n]);
                    self.last_byte = Some(Instant::now());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    if deadline.is_some_and(|deadline| deadline <= Instant::now()) {
                        parser.flush_timeout();
                    } else {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }
                Err(e) => return Some(Err(e)),
            }
        }
        loop {
            if let Some(event) = self.replay.pop_front() {
                return Some(Ok(event));
            }
            let stream = self.stream.get_or_insert_with(EventStream::new);
            let event = if self.candidate.is_none() && self.reply.is_none() {
                stream.next().await?
            } else {
                let deadline = self.last_byte.unwrap() + SEQUENCE_TIMEOUT;
                match tokio::time::timeout_at(deadline.into(), stream.next()).await {
                    Ok(Some(e)) => e,
                    _ => {
                        self.reply = None;
                        self.replay_candidate();
                        continue;
                    }
                }
            };
            match event {
                Ok(event) if self.filter_probe_replies => self.filter_event(event),
                result => return Some(result),
            }
        }
    }

    fn replay_candidate(&mut self) {
        if let Some((_, events)) = self.candidate.take() {
            self.replay.extend(events);
        }
    }

    fn filter_event(&mut self, event: Event) {
        // Crossterm handles CSI reports, but presents APC and OSC as Alt keys
        // followed by ordinary keys. Paste events are never inspected.
        if matches!(event, Event::Resize(..)) {
            self.replay.push_back(event);
            return;
        }
        let key = match &event {
            Event::Key(k) => Some((k.code, k.modifiers)),
            _ => None,
        };
        let plain = match key {
            Some((KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT)) => Some(c),
            _ => None,
        };
        if let Some(kind) = self.reply.take() {
            let st = key == Some((KeyCode::Char('\\'), KeyModifiers::ALT));
            let bel = kind == ControlReply::Background
                && key == Some((KeyCode::Char('g'), KeyModifiers::CONTROL));
            if st || bel {
                return;
            }
            if plain.is_some() {
                self.reply = Some(kind);
                self.last_byte = Some(Instant::now());
                return;
            }
        }
        if let Some((kind, events)) = &mut self.candidate {
            let prefix = kind.prefix();
            let index = events.len() + 1;
            if plain.is_some_and(|c| c == char::from(prefix[index])) {
                self.last_byte = Some(Instant::now());
                if index + 1 == prefix.len() {
                    self.reply = Some(*kind);
                    self.candidate = None;
                } else {
                    events.push(event);
                }
                return;
            }
            self.replay_candidate();
        }
        if let Some((KeyCode::Char(c), KeyModifiers::ALT)) = key {
            if let Some(kind) = u8::try_from(c).ok().and_then(ControlReply::from_introducer) {
                self.candidate = Some((kind, vec![event]));
                self.last_byte = Some(Instant::now());
                return;
            }
        }
        self.replay.push_back(event);
    }
}
