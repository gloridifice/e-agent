use super::*;

#[test]
fn gaps_request_one_local_reset_and_reject_retired_or_partly_invalid_changes() {
    let mut publisher = Publisher::default();
    let mut index = Index::default();
    let mut items = Vec::new();
    let scope = e_runtime::transcript_key::Scope::default();
    let view = scope.view();
    let keys = [scope.history(1), scope.history(2)];
    let send = |driver: &mut Publisher, view, text: &str, revision, reset| {
        let answer = Item::Answer(text.into());
        driver.publish(
            view,
            keys.iter().map(|key| (key, revision, &answer)),
            TranscriptOrigin::History,
            false,
            Some(1),
            reset,
        )
    };
    let check = |items: &[Item], expected: &str| {
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|i| matches!(i, Item::Answer(a) if a.text == expected))
        );
    };
    assert!(matches!(
        index.apply(&mut items, send(&mut publisher, view, "one", 1, false)),
        Applied::Changed {
            last_answer: Some(1),
            ..
        }
    ));
    let mut duplicate = Publisher::default();
    let _ = send(&mut duplicate, view, "one", 1, false);
    for (driver, expected) in [(&mut publisher, true), (&mut duplicate, false)] {
        let delta = driver.suffix(view, &keys[1], 2, "!".into(), false).unwrap();
        assert_eq!(
            matches!(index.apply(&mut items, delta), Applied::Suffix(1)),
            expected
        );
    }
    assert!(matches!(&items[1], Item::Answer(a) if a.text == "one!"));
    let dropped = send(&mut publisher, view, "three", 3, false);
    let next = send(&mut publisher, view, "four", 4, false);
    assert!(matches!(index.apply(&mut items, next), Applied::Resync(v) if v == view));
    assert!(matches!(index.apply(&mut items, dropped), Applied::Ignore));
    assert!(matches!(&items[1], Item::Answer(a) if a.text == "one!"));
    index.apply(&mut items, send(&mut publisher, view, "four", 4, true));
    check(&items, "four");
    let mut wrong = send(&mut publisher, view, "five", 5, false);
    wrong.patches[1].expected.revision = 3;
    assert!(matches!(index.apply(&mut items, wrong), Applied::Resync(_)));
    check(&items, "four");
    index.apply(
        &mut items,
        send(&mut Publisher::default(), view + 1, "replacement", 1, true),
    );
    assert!(matches!(
        index.apply(&mut items, send(&mut publisher, view, "late", 6, true)),
        Applied::Ignore
    ));
    check(&items, "replacement");
}
