macro_rules! zone {
    ($name:literal) => {
        #[cfg(feature = "tracy")]
        let _zone = tracy_client::Client::running()
            .map(|client| client.span(tracy_client::span_location!($name), 0));
    };
}

macro_rules! plot {
    ($name:literal, $value:expr) => {
        #[cfg(feature = "tracy")]
        if let Some(client) = tracy_client::Client::running() {
            client.plot(tracy_client::plot_name!($name), $value as f64);
        }
    };
}

#[cfg(feature = "tracy")]
pub mod switch {
    use crate::port::Key;
    use std::{cell::RefCell, time::Instant};
    use tracy_client::Client;

    #[derive(Default)]
    struct Probe {
        generation: u64,
        pending: Option<Activation>,
    }

    struct Activation {
        key: Key,
        start: Instant,
        ready: bool,
        built: bool,
        feedback: bool,
    }

    thread_local! { static PROBE: RefCell<Probe> = RefCell::default(); }

    pub fn begin(key: Key, cold: bool) {
        let Some(client) = Client::running() else {
            return;
        };
        PROBE.with_borrow_mut(|p| {
            if p.pending.is_some() {
                client.message(&format!("switch {} superseded", p.generation), 0);
            }
            p.generation += 1;
            p.pending = Some(Activation {
                key,
                start: Instant::now(),
                ready: !cold,
                built: false,
                feedback: false,
            });
            let kind = if cold { "cold" } else { "warm" };
            client.message(&format!("switch {} {kind} {key}", p.generation), 0);
        });
    }

    pub fn snapshot(key: Key) {
        PROBE.with_borrow_mut(|p| {
            if let Some(a) = &mut p.pending
                && a.key == key
            {
                a.ready = true;
            }
        });
    }

    pub fn built(key: Key) {
        PROBE.with_borrow_mut(|p| {
            if let Some(a) = &mut p.pending
                && a.key == key
            {
                a.built = true;
            }
        });
    }

    // The existing root canvas observes paint, not swap-chain presentation.
    pub fn paint() {
        let Some(client) = Client::running() else {
            return;
        };
        client.frame_mark();
        PROBE.with_borrow_mut(|p| {
            let Some(a) = &mut p.pending else { return };
            if !std::mem::take(&mut a.built) {
                return;
            }
            let us = a.start.elapsed().as_micros();
            if !a.feedback {
                client.message(&format!("switch {} feedback {us}", p.generation), 0);
                a.feedback = true;
            }
            if a.ready {
                client.message(&format!("switch {} content {us}", p.generation), 0);
                p.pending = None;
            }
        });
    }
}
