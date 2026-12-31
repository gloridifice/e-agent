use super::*;

pub(super) fn http(descriptor: &Value) -> impl Fn(u64, &str, Value) -> Value {
    assert_eq!(descriptor["type"], "http");
    let address: std::net::SocketAddr = descriptor["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap()
        .parse()
        .unwrap();
    assert!(address.ip().is_loopback());
    let mut bridge = TaskBridge {
        address,
        token: "wrong".into(),
        session: String::new(),
    };
    assert_eq!(
        bridge
            .http("mcp", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .0,
        401
    );
    bridge.token = descriptor["headers"][0]["value"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap()
        .into();
    move |id: u64, method: &str, params: Value| {
        let (status, packet) = bridge.http(
            "mcp",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        );
        assert_eq!(status, 200);
        assert_eq!(packet["id"], id);
        packet["result"].clone()
    }
}

pub(super) fn exercise(text: &str, rpc: &dyn Fn(u64, &str, Value) -> Value) {
    let inventory = rpc(1, "tools/list", json!({}));
    let tools = inventory["tools"].as_array().unwrap();
    assert!(tools
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("e_command")));
    let call = |id: u64, name: &str, args: Value| {
        assert!(tools.iter().any(|t| t["name"] == name));
        let reply = rpc(id, "tools/call", json!({"name":name,"arguments":args}));
        let text = reply["content"][0]["text"].as_str().unwrap();
        if reply["isError"] == true {
            Err(text.to_string())
        } else {
            Ok(serde_json::from_str::<Value>(text).unwrap())
        }
    };
    let caps = call(2, "e_tool_help", json!({"name":"e_spawn_session"})).unwrap();
    assert_eq!(caps["session_targets"], json!(["pi", "codex"]));
    assert!(caps.get("commands").is_none());
    assert_eq!(
        rpc(3, "tools/call", json!({"name":"e_command","arguments":{}}))["isError"],
        true
    );
    let until = Instant::now() + Duration::from_secs(5);
    let history = loop {
        match call(
            4,
            "e_history_search",
            json!({"kind":"user","keyword":"first ordinary turn"}),
        ) {
            Err(e) if e.contains("active parent run") && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10))
            }
            result => break result.unwrap(),
        }
    };
    if text == "interrupt me" {
        for (id, label) in [(20, "Resume"), (21, "Retire")] {
            call(
                id,
                "e_delegate",
                json!({"agent":"dsh","prompt":format!("child check {label}"),"label":label}),
            )
            .unwrap();
        }
        return;
    }
    let record = &history["records"][0]["id"];
    let page = call(5, "e_history_read", json!({"id":record,"bytes":5})).unwrap();
    assert_eq!(page["message"]["text"], "first");
    let page = call(
        6,
        "e_history_read",
        json!({"id":record,"offset":page["message"]["next_offset"]}),
    )
    .unwrap();
    assert_eq!(page["message"]["text"], " ordinary turn");
    assert!(call(7, "resolve_model_alias", json!({"letter":"Q"})).is_err());
    assert_eq!(
        call(8, "resolve_model_alias", json!({"letter":"q"})).unwrap(),
        json!({"agent":"codex","model":"test/fixture-model","thinking":null})
    );
    let launch = json!({"workspace":"codex","model":"q","prompt":"independent"});
    let session = call(9, "e_spawn_session", launch.clone()).unwrap();
    assert_eq!(session["submitted"], true);
    assert_eq!(session, call(9, "e_spawn_session", launch).unwrap());
    assert!(call(
        10,
        "e_delegate",
        json!({"agent":"dsh","execution":"read_only","prompt":"blocked"})
    )
    .is_err());
    let cancel = call(
        14,
        "e_delegate",
        json!({"agent":"dsh","prompt":"child check cancel","label":"Cancel"}),
    )
    .unwrap();
    wait_for_file("child-started");
    let cancelled = call(15, "e_task_cancel", json!({"task_id":cancel["task_id"]})).unwrap();
    assert_eq!(cancelled["status"], "cancellation_requested");
    assert_eq!(cancelled["task_id"], cancel["task_id"]);
    let brief = json!({"agent":"dsh","prompt":"child check","label":"Probe"});
    let task = call(11, "e_delegate", brief.clone()).unwrap()["task_id"].clone();
    assert!(task.is_string());
    assert_eq!(task, call(11, "e_delegate", brief).unwrap()["task_id"]);
    assert_eq!(
        task,
        call(12, "e_task_status", json!({"task_id":task})).unwrap()["task_id"]
    );
    assert!(call(
        13,
        "e_task_cancel",
        json!({"task_id":"00000000000000000000000000000000"})
    )
    .is_err());
}
