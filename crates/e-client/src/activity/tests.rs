use super::*;
use e_runtime::{host_catalog::WorkspaceId, session_activity::Key};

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
