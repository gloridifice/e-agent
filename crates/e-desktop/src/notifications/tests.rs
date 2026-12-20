use super::*;

fn time(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}

fn notice(source: Source, chat: Option<u64>, level: Level, text: &str) -> Notification {
    Notification::new(source, Kind::Transient, level, chat, text)
}

#[test]
fn a_card_spends_time_only_while_visible_and_not_hovered() {
    let start = Instant::now();
    let mut queue = Queue::default();
    queue.push(
        notice(Source::Local, None, Level::Error, "One"),
        None,
        start,
    );
    queue.push(
        notice(Source::Service, Some(2), Level::Success, "Two"),
        None,
        start,
    );
    queue.advance(1, start);
    let first = queue.visible().next().unwrap().id;
    assert!(queue.hover(first, true, time(start, 1000)));
    assert!(queue.deadline().is_none());
    queue.advance(1, time(start, 20_000));
    assert_eq!(queue.visible().next().unwrap().notice.text, "One");
    assert!(queue.hover(first, false, time(start, 20_000)));
    assert_eq!(queue.deadline(), Some(time(start, 29_000)));
    queue.advance(1, time(start, 29_000));
    let second = queue.visible().next().unwrap().id;
    assert_ne!(first, second);
    assert_eq!(queue.visible().next().unwrap().notice.text, "Two");
    assert_eq!(queue.deadline(), Some(time(start, 32_000)));
    queue.dismiss(first, time(start, 30_000));
    assert_eq!(queue.visible().next().unwrap().id, second);
    queue.advance(1, time(start, 32_000));
    assert_eq!(queue.visible().len(), 0);
}

#[test]
fn only_matching_bursts_refresh_and_the_oldest_waiting_message_yields_on_overflow() {
    let start = Instant::now();
    let mut queue = Queue::default();
    queue.advance(4, start);
    for (source, key) in [
        (Source::Service, 1),
        (Source::Local, 1),
        (Source::Service, 2),
    ] {
        queue.push(
            notice(source, Some(key), Level::Warning, "Busy"),
            None,
            start,
        );
    }
    queue.push(
        notice(Source::Service, Some(1), Level::Warning, "Changed"),
        None,
        start,
    );
    queue.advance(4, start);
    queue.push(
        notice(Source::Service, Some(1), Level::Warning, "Busy"),
        None,
        time(start, 1000),
    );
    assert_eq!(
        queue.visible().map(|toast| toast.count).collect::<Vec<_>>(),
        [2, 1, 1, 1]
    );
    for i in 0..26 {
        queue.push(
            Notification::new(
                Source::Local,
                Kind::Transient,
                Level::Info,
                None,
                format!("Waiting {i}"),
            ),
            None,
            time(start, 4000),
        );
    }
    queue.advance(4, time(start, 6000));
    let shown: Vec<_> = queue
        .visible()
        .map(|toast| toast.notice.text.as_str())
        .collect();
    assert_eq!(shown, ["Busy", "Waiting 2", "Waiting 3", "Waiting 4"]);
    assert_eq!(queue.deadline(), Some(time(start, 7000)));
    queue.advance(4, time(start, 7000));
    assert_eq!(
        queue
            .visible()
            .map(|toast| toast.notice.text.as_str())
            .collect::<Vec<_>>(),
        ["Waiting 2", "Waiting 3", "Waiting 4", "Waiting 5"]
    );
    assert_eq!(queue.deadline(), Some(time(start, 10_000)));
}
