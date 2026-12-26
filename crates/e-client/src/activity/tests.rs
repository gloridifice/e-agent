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
                    elapsed_ms: 8000,
                },
                received: Instant::now(),
            },
        )
    };
    let rows = Rows::from([("a".into(), row(&alpha)), ("b".into(), row(&beta))]);
    let original = output();
    original.publish(Some(&rows));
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
    output().publish(Some(&rows));
    assert!(view.borrow().ready(Some(beta.key())));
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
