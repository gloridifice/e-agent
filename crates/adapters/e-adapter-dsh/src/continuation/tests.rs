use super::*;

const SESSION: &str = "ca03fe3a-e341-4913-8f3e-f161e137e154";

struct Log {
    cwd: tempfile::TempDir,
    rows: Vec<Value>,
}

impl Log {
    fn new() -> Self {
        let cwd = tempfile::tempdir().unwrap();
        let header = json!({"type":"session", "version":4, "id":SESSION,
            "cwd":cwd.path(), "createdAt":1, "isSeeded":false, "delegationDepth":0});
        Self {
            cwd,
            rows: vec![header],
        }
    }

    fn add(&mut self, kind: &str, data: Value) {
        let mut row = json!({"seq": self.rows.len() - 1, "time":1, "type":kind, "data":data});
        if matches!(kind, "user/message" | "assistant/message") {
            row["surfaceOp"] = "append".into();
        }
        self.rows.push(row);
    }

    fn turn(&mut self, turn: u64, suffix: &str, wire: &str) {
        let user = json!({"id":format!("2ba53a84-a47b-4430-9a65-c3d9c753222{suffix}"),
            "role":"user", "source":{"kind":"user"}, "content":[{"type":"text", "text":wire}]});
        self.add(
            "agent/inbox/spliced",
            json!({"target":"next-turn", "start":0, "inserted":[user.clone()]}),
        );
        self.add("turn/start", json!({"turn":turn}));
        self.add(
            "agent/inbox/spliced",
            json!({"target":"next-turn", "start":0, "removedCount":1, "inserted":[]}),
        );
        self.add("step/start", json!({"turn":turn, "step":1}));
        self.add("user/message", user);
        if turn == 1 {
            self.add("request/context", json!({"provider":"deepseek-official", "model":"deepseek-v4-flash", "contextWindow":1000000}));
        }
        self.add(
            "assistant/message",
            json!({"turn":turn, "step":1,"message":{
            "id":format!("434dfed9-a5ce-47a6-9e9b-9260c355666{suffix}"), "role":"assistant",
            "source":{"kind":"model"}, "content":[{"type":"text","text":"test reply"}]}}),
        );
        self.add("step/end", json!({"turn":turn, "step":1}));
        self.add(
            "turn/end",
            json!({"turn":turn, "reason":{"kind":"completed"}}),
        );
    }

    fn read(&self) -> Option<ReadHead> {
        let mut data = Vec::new();
        for row in &self.rows {
            serde_json::to_writer(&mut data, row).unwrap();
            data.push(b'\n');
        }
        read_head(&data, [1, 2], self.cwd.path(), SESSION)
    }
}

#[test]
fn settled_prefix_reopens_and_advances_only_on_the_next_owned_input() {
    let mut log = Log::new();
    log.turn(1, "1", "same text as next turn");
    let settled = log.read().unwrap();
    log.add("session/end-seed", json!({}));
    assert_eq!(log.read().unwrap().head.digest, settled.head.digest);
    // A resume that changed the route but failed before sending may leave another marker.
    log.add(
        "model/selection",
        json!({"provider":"deepseek-official", "model":"deepseek-v4-pro", "reasoningEffort":"off"}),
    );
    log.add("session/end-seed", json!({}));
    let reopened = log.read().unwrap().head;
    assert_eq!(reopened.digest, settled.head.digest);
    assert_eq!(reopened.resident, settled.head.resident);
    log.turn(2, "2", "same text as next turn");
    let next = log.read().unwrap();
    assert_ne!(next.head.digest, settled.head.digest);
    assert_eq!(next.previous, Some(settled.head.digest));
    assert_eq!(next.head.turns, 2);
    log.rows[1]["data"]["inserted"][0]["content"][0]["text"] = "injected".into();
    assert!(
        log.read().is_none(),
        "inbox and claimed input no longer agree"
    );
}

#[test]
fn metadata_tail_cannot_conceal_context_changes_or_an_open_turn() {
    let mut log = Log::new();
    log.turn(1, "1", "read only");
    assert!(log.read().is_some());
    log.add("session/end-seed", json!({"inherited":true}));
    assert!(log.read().is_none());
    log.rows.pop();
    log.add("context/compacted", json!({}));
    assert!(log.read().is_none());
    log.rows.pop();
    log.turn(2, "2", "another input");
    log.rows.pop();
    assert!(log.read().is_none());
}
