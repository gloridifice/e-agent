use super::*;

const THREAD: &str = "fixture-thread";

#[derive(Clone, Copy, Debug)]
enum History {
    Matching,
    NoRevision,
    ChangedRevision,
    UnreadMetadata,
    WrongSourceItem,
    ChangedSteer,
    MultilineSteer,
    ExtraTool,
    Compaction,
}

impl Exchange for History {
    async fn exchange(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RuntimeError> {
        assert_eq!(method, "thread/turns/list");
        assert_eq!(params["threadId"], THREAD);
        assert_eq!(params["sortDirection"], "asc");
        let view = params["itemsView"].as_str().unwrap();
        let steering = if matches!(self, Self::MultilineSteer) {
            "Task result envelope\nSynthetic result"
        } else {
            "steer text"
        };
        let text = |text| json!({"type":"text", "text":text, "text_elements":[]});
        let user = |item, client, content| {
            json!({"type":"userMessage", "id":item,
            "clientId":client, "content":[text(content)], "startedAtMs":1000, "completedAtMs":1000})
        };
        let mut items = vec![
            user("initial", "own-initial", "example input"),
            json!({"type":"agentMessage", "id":"answer", "text":"example reply",
                "startedAtMs":2000, "completedAtMs":2000}),
        ];
        let mut metadata = Value::Null;
        let mut revision = json!("correct-revision");
        if view == "notLoaded" {
            items.clear();
        } else if view == "full" {
            if matches!(self, Self::ExtraTool | Self::Compaction) {
                items.insert(1, json!({"type": if matches!(self, Self::ExtraTool) { "commandExecution" } else { "contextCompaction" },
                    "id":"extra", "startedAtMs":1000, "completedAtMs":1000}));
            } else {
                items.insert(1, user("steer-item", "own-steer", steering));
            }
            revision = Value::Null;
        } else {
            assert_eq!(view, "summary");
            if matches!(self, Self::NoRevision) {
                revision = Value::Null;
            } else if matches!(self, Self::ChangedRevision) {
                revision = json!("different-revision");
            }
            metadata = json!({"data":[{"turnId":"turn", "firstSeenOrdinal":17,
                "sourceItemId":if matches!(self, Self::WrongSourceItem) { "foreign-item" } else { "steer-item" },
                "record":{"type":"steer", "contentIndex":0, "clientId":"own-steer",
                    "input":text(if matches!(self, Self::ChangedSteer) { "different text" } else { steering })}}],
                "nextCursor":matches!(self, Self::UnreadMetadata).then_some("more-metadata")});
        }
        Ok(
            json!({"itemsRevision":revision, "nextCursor":null, "data":[{
                "id":"turn", "rootTurnId":"turn", "status":"completed", "items":items,
                "itemsView":view, "startedAt":1, "completedAt":2, "durationMs":1000,
                "metadata":metadata
            }]}),
        )
    }
}

#[tokio::test]
async fn steered_head_requires_matching_complete_persisted_projections() {
    for (mut history, matches) in [
        (History::Matching, true),
        (History::NoRevision, false),
        (History::ChangedRevision, false),
        (History::UnreadMetadata, false),
        (History::WrongSourceItem, false),
        (History::ChangedSteer, false),
        (History::MultilineSteer, false),
        (History::ExtraTool, false),
        (History::Compaction, false),
    ] {
        let result = sample(&mut history, THREAD, [0; 32]).await.unwrap();
        assert_eq!(result.is_some(), matches, "{history:?}");
    }
}
