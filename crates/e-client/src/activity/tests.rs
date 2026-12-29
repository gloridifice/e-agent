use super::*;
use e_runtime::{host_catalog::WorkspaceId, session_activity::Key};

#[cfg(feature = "lan")]
#[tokio::test]
async fn switching_mounts_keeps_only_continuous_grants_until_the_snapshot() {
    use crate::directory::{Device, Directory};
    use e_runtime::{
        lan::visit::{Transport, Visit},
        local_ipc::Endpoint,
    };

    let mut directory = Directory::default();
    let device = Device {
        server: "ab".repeat(32).parse().unwrap(),
        name: "office".into(),
        address: "192.168.1.25:4400".parse().unwrap(),
        trusted: true,
    };
    let link = directory.begin(device.server.clone());
    directory
        .connected(
            &link,
            device,
            vec![
                ("abc".into(), "Alpha".into()),
                ("def".into(), "Beta".into()),
            ],
        )
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let endpoint = Arc::new(Endpoint::new(root.path().join("visitor")).unwrap());
    let connection = Transport::Local(Visit::new(endpoint.clone(), "first".into()));
    let workspace = |mount| RemoteWorkspace {
        mount,
        revision: 1,
        connection: connection.clone(),
    };
    let alpha = workspace(directory.attach(&link, "abc").unwrap());
    let beta = workspace(directory.attach(&link, "def").unwrap());
    let (mut monitor, view) = Monitor::new();
    monitor.remote([alpha.clone(), beta.clone()]);
    // Stay on the current thread before the spawned readers run. Deliver their frames explicitly.
    let monitor_sender = monitor.view.clone();
    let output = || Output {
        host: Host::Remote(link.server().clone()),
        generation: view.borrow().remote[link.server()].generation.clone(),
        view: monitor_sender.clone(),
    };
    let row = |ws: &RemoteWorkspace| {
        (
            Some(Mount {
                workspace: WorkspaceId(ws.key().workspace.clone()),
                revision: ws.revision,
            }),
            Reading {
                sample: Sample {
                    stream: "c".repeat(32),
                    state: Activity::Blocked,
                    decision: None,
                    outcome: None,
                    elapsed_ms: 8000,
                },
                received: Instant::now(),
                baseline: [0; 2],
            },
        )
    };
    use e_runtime::session_activity::{Alert, Decision, Outcome};
    let mut rows = Rows::from([("a".into(), row(&alpha)), ("b".into(), row(&beta))]);
    let decision = |revision: u64| {
        Some(Alert {
            revision: revision.try_into().unwrap(),
            kind: Decision::Approval,
        })
    };
    rows.get_mut("a").unwrap().1.sample.decision = decision(1);
    let original = output();
    original.publish(Some(&rows));
    let alpha_reading = || view.borrow().get(Some(alpha.key()), "a").unwrap().clone();
    let initial = alpha_reading();
    assert_eq!(initial.reminder_since(None), None);
    let check_alpha = || {
        let v = view.borrow();
        assert!(v.ready(Some(alpha.key())));
        let reading = v.get(Some(alpha.key()), "a").unwrap();
        assert_eq!(reading.state(), Activity::Blocked);
        assert_eq!(reading.received, rows["a"].1.received);
    };
    directory.retire(beta.key());
    monitor.remote([alpha.clone()]);
    original.publish(None);
    check_alpha();
    let replacement = workspace(directory.attach(&link, "def").unwrap());
    monitor.remote([alpha.clone(), replacement.clone()]);
    original.publish(Some(&rows));
    check_alpha();
    assert!(!view.borrow().ready(Some(beta.key())));
    assert!(view.borrow().get(Some(beta.key()), "b").is_none());
    let mut next = rows.clone();
    next.get_mut("a").unwrap().1.sample.decision = decision(2);
    next.get_mut("b").unwrap().1.sample.decision = decision(2);
    output().publish(Some(&next));
    assert!(view.borrow().ready(Some(beta.key())));
    let pending = alpha_reading();
    assert_eq!(
        pending.reminder_since(Some(&initial)),
        Some(Reminder::Decision(Decision::Approval))
    );
    assert_eq!(
        view.borrow()
            .get(Some(beta.key()), "b")
            .unwrap()
            .reminder_since(None),
        None
    );
    let row = &mut next.get_mut("a").unwrap().1.sample;
    row.decision = None;
    row.outcome = Some(Alert {
        revision: 1.try_into().unwrap(),
        kind: Outcome::Completed,
    });
    row.state = Activity::Working;
    output().publish(Some(&next));
    let result = alpha_reading();
    assert_eq!(
        result.reminder_since(Some(&pending)),
        Some(Reminder::Outcome(Outcome::Completed))
    );
    assert_eq!(result.reminder_since(Some(&result)), None);
    // A replacement can reuse revision numbers. A decision wins over a result
    // in the same frame; resolving it must not resurrect that result.
    let row = &mut next.get_mut("a").unwrap().1.sample;
    row.stream = "d".repeat(32);
    row.state = Activity::Blocked;
    row.decision = decision(1);
    row.outcome.as_mut().unwrap().kind = Outcome::Failed;
    output().publish(Some(&next));
    let replacement = alpha_reading();
    assert_eq!(
        replacement.reminder_since(Some(&pending)),
        Some(Reminder::Decision(Decision::Approval))
    );
    next.get_mut("a").unwrap().1.sample.decision = None;
    output().publish(Some(&next));
    assert_eq!(alpha_reading().reminder_since(Some(&replacement)), None);
    next.remove("a");
    output().publish(Some(&next));
    assert!(view.borrow().get(Some(alpha.key()), "a").is_none());
    output().publish(None);
    output().publish(Some(&rows));
    assert_eq!(alpha_reading().reminder_since(None), None);
    directory.retire(beta.key());
    let replacement = workspace(directory.attach(&link, "def").unwrap());
    monitor.remote([alpha.clone(), replacement.clone()]);
    check_alpha();
    assert!(!view.borrow().ready(Some(beta.key())));
    output().publish(Some(&rows));
    monitor.remote([
        alpha.clone(),
        RemoteWorkspace {
            revision: 2,
            ..replacement
        },
    ]);
    check_alpha();
    assert!(!view.borrow().ready(Some(beta.key())));
    assert!(view.borrow().get(Some(beta.key()), "b").is_none());
    monitor.remote([RemoteWorkspace {
        connection: Transport::Local(Visit::new(endpoint.clone(), "second".into())),
        ..alpha.clone()
    }]);
    assert!(!view.borrow().ready(Some(alpha.key())));
    assert!(view.borrow().get(Some(alpha.key()), "a").is_none());
}

#[test]
fn reordered_and_missing_deltas_cannot_replace_newer_activity() {
    let id = "a".repeat(32);
    let mount = Mount {
        workspace: WorkspaceId("b".repeat(32)),
        revision: 2,
    };
    let mounts = std::slice::from_ref(&mount);
    let frame = |sequence, revision, state| Frame {
        sequence,
        changes: vec![(
            Key {
                conversation: id.clone(),
                mount: Some(Mount {
                    revision,
                    ..mount.clone()
                }),
            },
            Some(Sample {
                stream: "c".repeat(32),
                state,
                decision: None,
                outcome: None,
                elapsed_ms: 8000,
            }),
        )],
    };
    let mut cache = Projection::default();
    assert!(cache.apply(frame(1, 2, Activity::Idle), mounts).is_err());
    assert!(cache.apply(frame(0, 1, Activity::Idle), mounts).is_err());
    assert!(cache.apply(frame(0, 2, Activity::Blocked), mounts).unwrap());
    assert!(cache
        .apply(frame(1, 2, Activity::Background), mounts)
        .unwrap());
    assert!(!cache.apply(frame(0, 2, Activity::Idle), mounts).unwrap());
    assert!(cache.apply(frame(3, 2, Activity::Failed), mounts).is_err());
    let live = &cache.rows[&id].1;
    assert_eq!(live.status(), crate::conversation::Status::ChildrenOnly);
    assert!(live.working_seconds().unwrap() >= 8);
}
