use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

pub fn run() {
    let cwd = std::env::current_dir().unwrap();
    let thread = format!("codex-{}", std::process::id());
    let mut managed = false;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &request["params"];
        let reply = |result: Value| println!("{}", json!({"id":request["id"],"result":result}));
        let notice =
            |method: &str, params: Value| println!("{}", json!({"method":method,"params":params}));
        match request["method"].as_str().unwrap() {
            "initialize" => reply(json!({"userAgent":"codex-fixture"})),
            "initialized" => {}
            "model/list" => reply(json!({"data":[]})),
            "config/read" => reply(json!({"config":{},"origins":{}})),
            "configRequirements/read" => reply(json!({"requirements":null})),
            "thread/start" => {
                managed = params["config"].get("mcp_servers.e-agent").is_some();
                let restricted = params["sandbox"] == "read-only";
                if restricted {
                    assert_eq!(params["approvalPolicy"], "on-request");
                }
                reply(json!({
                    "cwd":cwd,"model":"fixture-model","modelProvider":"test",
                    "approvalPolicy":if restricted {"on-request"} else {"never"},"approvalsReviewer":"user","sandbox":{"type":if restricted {"readOnly"} else {"dangerFullAccess"}},
                    "thread":{"id":thread,"cwd":cwd,"preview":"","createdAt":0,"status":{"type":"idle"}}
                }));
            }
            "turn/start" => {
                let prompt = params["input"][0]["text"].as_str().unwrap();
                let side = prompt.contains("private question");
                assert_ne!(managed, side);
                if side {
                    assert!(
                        prompt.contains("Inspect only") && prompt.contains("first ordinary turn")
                    );
                } else {
                    assert!(matches!(prompt, "first ordinary turn" | "independent"));
                }
                reply(json!({"turn":{"id":"ordinary","status":"inProgress","items":[]}}));
                notice(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"ordinary","item":{"id":"reply","type":"agentMessage","text":if side {"side answer"}else{"ordinary answer"}}}),
                );
                notice(
                    "turn/completed",
                    json!({"threadId":thread,"turn":{"id":"ordinary","status":"completed","items":[]}}),
                );
            }
            other => panic!("unexpected method {other}"),
        }
        io::stdout().flush().unwrap();
    }
}
