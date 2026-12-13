use super::*;
use std::time::{Duration, Instant};

pub(crate) struct SendFlight {
    body: SharedString,
    previous: usize,
    sent: Instant,
    started: Option<Instant>,
}

pub(crate) struct BubbleFrame {
    pub index: usize,
    pub progress: f32,
}

impl SendFlight {
    pub fn new(text: &str, items: &[Item]) -> Self {
        Self {
            body: text.to_owned().into(),
            previous: items
                .iter()
                .filter(|item| matches!(item, Item::User(_)))
                .count(),
            sent: Instant::now(),
            started: None,
        }
    }

    pub fn frame(
        slot: &mut Option<Self>,
        items: &[Item],
        pending: bool,
        window: &mut Window,
    ) -> Option<BubbleFrame> {
        let flight = slot.as_mut()?;
        if flight.sent.elapsed() > Duration::from_secs(5) {
            *slot = None;
            return None;
        }
        let (index, item) = items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches!(item, Item::User(_)))
            .nth(flight.previous)?;
        // Never replay an echo that was already painted before acknowledgement.
        if pending || text(item) != flight.body.as_str() {
            *slot = None;
            return None;
        }
        let now = Instant::now();
        let start = *flight.started.get_or_insert(now);
        let t = (now - start).as_secs_f32() / 0.2;
        if t >= 1. {
            *slot = None;
            return None;
        }
        window.request_animation_frame();
        Some(BubbleFrame {
            index,
            progress: 1. - (1. - t).powi(3),
        })
    }
}
