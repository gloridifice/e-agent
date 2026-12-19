use super::*;

fn device(byte: &str, trusted: bool) -> Device {
    Device {
        server: byte.repeat(32).parse().unwrap(),
        name: "office".into(),
        address: "192.168.1.25:4400".parse().unwrap(),
        trusted,
    }
}

fn projects() -> Vec<(String, String)> {
    vec![
        ("abc".into(), "common".into()),
        ("def".into(), "other".into()),
    ]
}

#[test]
fn same_named_hosts_have_independent_mounts_and_restore_only_bookmarks() {
    let (a, b) = (device("ab", true), device("cd", false));
    let mut d = Directory::default();
    let first = d.begin(a.server.clone());
    let second = d.begin(b.server.clone());
    assert!(d.connected(&first, b.clone(), projects()).is_err());
    assert!(d.attach(&first, "abc").is_err());
    d.connected(&first, a.clone(), projects()).unwrap();
    d.connected(&second, b.clone(), projects()).unwrap();
    assert_eq!(d.connected_count(), 2);
    assert!(d.bookmarks().projects().is_empty());
    let left = d.attach(&first, "abc").unwrap();
    let right = d.attach(&second, "abc").unwrap();
    assert_ne!(
        left.conversation("same".into()),
        right.conversation("same".into())
    );
    assert!(d.disconnected(&first));
    assert!(!d.accepts(&left));
    assert!(d.accepts(&right));
    let state = tempfile::tempdir().unwrap();
    d.bookmarks().save(state.path()).unwrap();
    let bytes = std::fs::read(state.path().join(BOOKMARKS_FILE)).unwrap();
    assert!(
        !String::from_utf8_lossy(&bytes).contains("other"),
        "unmounted directory entry leaked into bookmarks"
    );
    let mut restored = Directory::load(state.path()).unwrap();
    assert_eq!(restored.connected_count(), 0);
    assert_eq!(restored.bookmarks().projects().len(), 2);
    assert!(restored.mount(right.key()).is_none());
    assert_eq!(restored.automatic_connections().collect::<Vec<_>>(), [&a]);
    let new = restored.begin(a.server.clone());
    restored.connected(&new, a, projects()).unwrap();
    assert!(restored.mount(left.key()).is_some());
    assert!(!restored.accepts(&left));
    assert!(restored.mount(right.key()).is_none());
    assert!(restored.automatic_connections().next().is_none());
}

#[test]
fn old_disconnect_and_delayed_content_cannot_restore_removed_or_revoked_access() {
    let a = device("ba", true);
    let mut d = Directory::default();
    let old = d.begin(a.server.clone());
    let link = d.begin(a.server.clone());
    assert!(d.connected(&old, a.clone(), projects()).is_err());
    d.connected(&link, a.clone(), projects()).unwrap();
    let one = d.attach(&link, "abc").unwrap();
    let two = d.attach(&link, "def").unwrap();
    d.remove(one.key());
    let replacement = d.attach(&link, "abc").unwrap();
    assert!(!d.disconnected(&old));
    assert!(!d.accepts(&one) && !one.live());
    assert!(d.accepts(&replacement) && replacement.live());
    assert!(d.accepts(&two));
    d.refresh(&link, vec![("def".into(), "other".into())])
        .unwrap();
    assert!(!d.accepts(&replacement));
    assert!(d.attach(&link, "abc").is_err());
    d.refresh(&link, projects()).unwrap();
    assert!(!d.accepts(&replacement));
    assert!(d.accepts(&two));
    d.forget(&a.server);
    assert!(!d.accepts(&two) && !two.live());
    assert!(d.refresh(&link, projects()).is_err());
    assert!(d.bookmarks().projects().is_empty());
    assert!(d.bookmarks().devices().is_empty());
}

#[test]
fn tampered_bookmarks_cannot_redirect_an_automatic_connection_outside_the_lan() {
    let mut d = Directory::default();
    let host = device("aa", true);
    let link = d.begin(host.server.clone());
    d.connected(&link, host, projects()).unwrap();
    d.attach(&link, "abc").unwrap();
    let mut json = serde_json::to_value(d.bookmarks()).unwrap();
    json["devices"][0]["address"] = "203.0.113.2:4400".into();
    assert!(Directory::restore(serde_json::from_value(json).unwrap()).is_err());
}

#[test]
fn retries_back_off_but_never_restart_the_recovery_deadline() {
    let loss = Instant::now();
    let mut retry = RetryWindow::new(loss);
    let mut now = loss;
    for second in [1, 3, 7, 15, 23] {
        now = retry.next_attempt(now).unwrap();
        assert_eq!(now.duration_since(loss), Duration::from_secs(second));
    }
    assert!(retry.next_attempt(now).is_none());
    let mut stalled = RetryWindow::new(loss);
    assert!(stalled
        .next_attempt(loss + Duration::from_secs(29))
        .is_none());
}
