use super::*;
use e_runtime::bot::{Choice, Request, Task, TaskState};
use shared_children::{mcp, request, tool};

#[path = "bot/continuation.rs"]
mod continuation;
#[path = "bot/control.rs"]
pub(super) mod control;
#[path = "bot/delivery.rs"]
mod delivery;
#[path = "bot/reconnect.rs"]
pub(super) mod reconnect;

pub(super) fn native_start(id: &Value, p: &Value, thread: &str, bridge: &Value, results: &mut i32) {
    let text = p["input"][0]["text"].as_str().unwrap();
    let coordinator = text.contains("<e_bot_data>");
    let managing = coordinator && text.ends_with("take over and recover");
    let text = match text.split_once("\n\n<historical-reference>\n") {
        Some((brief @ "continue working", history)) => {
            assert!(
                history.contains("manual work") && history.ends_with("</historical-reference>")
            );
            brief
        }
        _ => text,
    };
    let (_, list) = mcp(bridge, 1, "tools/list", json!({})).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.iter().any(|t| t["name"] == "e_bot"), coordinator);
    let mut gate = None;
    let mut review = match text {
        "peer prompt" => Some("review success"),
        "wait for review" => Some("hold review"),
        "uncertain review" => Some("lose review"),
        "fail this task" => Some("review failure"),
        _ => None,
    };
    let mut number = "turn".to_owned();
    if std::path::Path::new("outbox").exists() {
        return delivery::native_start(id, text, thread, results);
    }
    if std::path::Path::new("continuation").exists() {
        if coordinator {
            if text.contains("<e_bot_result>") {
                *results += 1;
                assert!(*results <= 8);
                assert!(text.contains("\"work\":\"parser\""));
                let state = if *results == 8 {
                    "uncertain"
                } else {
                    "completed"
                };
                assert!(text.contains(&format!("\"state\":\"{state}\"")));
            }
            number = if text.ends_with("human handover") {
                assert_eq!(*results, 0, "callback overtook queued user input");
                "priority".into()
            } else {
                format!("resume-{results}")
            };
            gate = Some(number.clone());
        } else {
            assert!(!p["additionalContext"].to_string().contains("Workspace Bot"));
            let step = text.lines().next().unwrap();
            match step {
                "cold follow" => {
                    assert!(text.contains("visible peer output"), "lost context: {text}");
                    gate = Some("complete-detached".into());
                }
                "switch model" | "inherit route" => {
                    assert!(std::path::Path::new("live-settings").exists())
                }
                "human handover" => (),
                "change effort" => {
                    assert!(std::path::Path::new("effort-change").exists());
                    gate = Some("release-high".into());
                }
                "model default" => (),
                "back to Codex" => assert!(text.contains("Pi peer settled")),
                _ => panic!("unexpected input {text}"),
            }
            if step == "inherit route" {
                gate = Some("handover".into());
            }
            number = format!("peer-{id}");
        }
    } else if coordinator {
        assert!(!tools
            .iter()
            .any(|t| t["name"] == "e_spawn_session" || t["name"] == "e_delegate"));
        assert!(text.contains("fixture-model"));
        if let Some((_, tail)) = text.split_once("<e_bot_result>") {
            *results += 1;
            assert!(*results <= 7, "duplicate result delivery");
            let result: Value =
                serde_json::from_str(tail.split_once("</e_bot_result>").unwrap().0).unwrap();
            assert_eq!(
                result["state"],
                [
                    "completed",
                    "stopped",
                    "failed",
                    "stopped",
                    "stopped",
                    "completed",
                    "uncertain"
                ][*results as usize - 1]
            );
            let cancelled = matches!(*results, 4 | 5);
            assert_eq!(result["user_cancelled"], cancelled);
            assert_eq!(
                text.contains("The user cancelled this assignment"),
                cancelled
            );
            if *results == 1 {
                assert_eq!(result["summary"], "visible peer output");
            }
            assert!(text.contains("updated-note") && !text.contains("first-note"));
            number = format!("callback-{results}");
            gate = Some(format!("release-{results}"));
        } else {
            let guidance = p["additionalContext"].to_string().to_ascii_lowercase();
            assert!(guidance.contains("e_bot") && !guidance.contains("e_delegate"));
            assert!(guidance.contains("explicit consent") && !guidance.contains("user_confirmed"));
            assert!(guidance.contains("lead with the conclusion"));
            assert!(
                guidance.contains("when to work directly")
                    && guidance.contains("delegation never expands authorization")
                    && guidance.contains("follow_up")
            );
            assert!(!guidance.contains("never delegate"));
            assert!(guidance.contains("e_tool_help"));
            let (ok, help) = tool(
                bridge,
                301,
                "e_tool_help",
                json!({"name":"e_bot","operation":"follow_up"}),
            );
            assert!(ok, "{help}");
            assert_eq!(help["operations"].as_object().unwrap().len(), 1);
            let fields = &help["operations"]["follow_up"]["fields"];
            assert_eq!(fields["prompt"]["required"], true);
            assert_eq!(fields["management_id"]["required"], false);
            assert!(fields.get("work").is_none());
            let (ok, help) = tool(
                bridge,
                303,
                "e_tool_help",
                json!({"name":"e_bot","operation":"takeover"}),
            );
            assert!(ok, "{help}");
            let consent = &help["operations"]["takeover"]["fields"]["user_confirmed"];
            assert_eq!(consent["required"], true);
            assert_eq!(consent["type"], "boolean");
            assert!(
                !tool(
                    bridge,
                    302,
                    "e_tool_help",
                    json!({"name":"e_bot","operation":"invalid"})
                )
                .0
            );
            if !managing {
                assert!(text.contains("first-note") && text.ends_with("coordinate"));
                gate = Some("release-owner".into());
            }
        }
    } else if let Some((_, tail)) = text.split_once("<e_task_result>") {
        let result: Value =
            serde_json::from_str(tail.split_once("</e_task_result>").unwrap().0).unwrap();
        if result["status"] == "Completed" {
            assert_eq!(result["result"], "independent findings");
            if result["label"] == "Review" {
                review = Some("cross check");
            }
        } else {
            assert_eq!(result["status"], "Failed");
        }
        number = format!("reviewed-{id}");
    } else {
        let guidance = p["additionalContext"].to_string().to_ascii_lowercase();
        assert!(
            !guidance.contains("e_bot:")
                && !guidance.contains("lead with the conclusion")
                && !guidance.contains("when to work directly")
        );
        assert!(matches!(
            text,
            "peer prompt"
                | "view while working"
                | "continue working"
                | "fail this task"
                | "wait for review"
                | "uncertain review"
                | "finish during stop"
                | "manual work"
        ));
        assert!(!tool(bridge, 2, "e_bot", json!({"operation":"status"})).0);
        if text == "peer prompt" {
            number = "initial".into();
        } else if text == "view while working" {
            number = "view".into();
            gate = Some("viewer-left".into());
        } else if text == "finish during stop" {
            number = "race".into();
        } else if text == "manual work" {
            number = "manual".into();
        }
    }
    if coordinator && std::path::Path::new("hold-admission").exists() {
        fs::write("awaiting-admission", []).unwrap();
        wait_for_gate("admit-bot");
    }
    let state = |status: &str| json!({"id":number,"status":status,"items":[]});
    reply(id, json!({"turn":state("inProgress")}));
    notify(
        "turn/started",
        json!({"threadId":thread,"turn":state("inProgress")}),
    );
    if text == "peer prompt" {
        let (ok, caps) = tool(bridge, 3, "e_tool_help", json!({"name":"e_delegate"}));
        assert!(
            ok && caps["targets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["agent"] == "codex" && t["available"] == true),
            "{caps}"
        );
        assert!(
            caps.get("session_targets").is_none() && caps.get("delegate_batch_limit").is_none()
        );
        assert_eq!(caps["fields"]["model"]["required"], true);
        assert!(caps["fields"].get("profile").is_none());
        assert!(!tool(bridge, 4, "e_spawn_session", json!({"workspace":".","agent":"codex","model":"test/fixture-model","prompt":"illegal"})).0);
        for (index, fields) in [
            json!({}),
            json!({"model":"wrong/fixture-model"}),
            json!({"model":"test/fixture-model","reasoning_effort":"high"}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut args = json!({"agent":"codex","prompt":"not authorized"});
            args.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            assert!(!tool(bridge, 10 + index as u32, "e_delegate", args).0);
        }
    }
    if let Some(brief) = review {
        let label = if brief == "cross check" {
            "Check"
        } else {
            "Review"
        };
        let (ok, task) = tool(
            bridge,
            5,
            "e_delegate",
            json!({"agent":"codex","model":"test/fixture-model","prompt":brief,"label":label}),
        );
        assert!(ok, "{task}");
        assert!(
            tool(
                bridge,
                6,
                "e_task_status",
                json!({"task_id":task["task_id"]})
            )
            .0
        );
        if text == "fail this task" {
            wait_for_gate("review-queued");
        }
    }
    if let Some(gate) = gate {
        wait_for_gate(&gate);
        notify(
            "item/completed",
            json!({"threadId":thread,"turnId":number,"item":{"id":format!("answer-{number}"),"type":"agentMessage","text":format!("reply {number}")}}),
        );
    } else if managing
        || matches!(
            text,
            "continue working" | "finish during stop" | "manual work"
        )
    {
        return;
    } else {
        notify(
            "item/completed",
            json!({"threadId":thread,"turnId":number,"item":{"id":"output","type":"agentMessage","text":if review.is_some() {"review pending"} else {"visible peer output"}}}),
        );
    }
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":state("completed")}),
    );
}

async fn admitted(client: &mut Connection) {
    loop {
        match shared_message(client).await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                        expects_run: true,
                        ..
                    })),
                ..
            } => return,
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } => {
                if let TimelineFact::UserMessage { text, .. } = record.fact {
                    assert!(matches!(
                        text.as_str(),
                        "coordinate"
                            | "Coordinate the review. When it finishes, remember: confirmed Pi callback."
                            | "coordinate next"
                            | "human handover"
                            | "resume review"
                            | "take over and recover"
                    ));
                }
            }
            _ => (),
        }
    }
}

async fn settled(client: &mut Connection) {
    loop {
        if matches!(
            shared_message(client).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                )),
                ..
            }
        ) {
            return;
        }
    }
}

async fn wait_running(bridge: &Value, request: u32, job: &Value) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (ok, status) = tool(
            bridge,
            request,
            "e_bot",
            json!({"operation":"status","task_id":job["task_id"]}),
        );
        assert!(ok && Instant::now() < deadline, "{status}");
        if status["live"]["status"] == "Running" && status["live"]["main_run"] == true {
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

// Opt-in because this scenario executes the actual materialized Pi companion with Node.
async fn recovered_dispatch(client: &mut Connection, root: &std::path::Path, owner: &str) {
    use e_client::conversation::{Index, Item, Transcript};
    use e_runtime::shared_session::ToolStatus;
    let mut views = [false, true].map(|restoring| {
        let mut t = Transcript::new(owner, "local", None);
        t.enable_inline_steering();
        t.source(root.into(), owner.into());
        t.restoring = restoring;
        t
    });
    let mut ended = false;
    loop {
        let ServerMessage::Update { update, .. } = shared_message(client).await else {
            continue;
        };
        match update {
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                ended |= matches!(&record.fact, TimelineFact::TurnEnd { reason: Some(reason), .. } if reason == "stop");
                for view in &mut views {
                    view.append_local(record.clone()).await;
                }
            }
            Update::BotDispatch { sequence, link } => {
                for view in &mut views {
                    view.bot_dispatch(sequence, link.clone());
                }
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => break,
            _ => (),
        }
    }
    assert!(ended);
    for mut view in views {
        view.finish_restore();
        let mut items = Vec::new();
        Index::default().apply(&mut items, view.publish(true));
        let mut cards = items.iter().filter(|i| matches!(i, Item::BotDispatch(_)));
        assert!(cards.next().is_some() && cards.next().is_none());
        let tools = items.iter().filter_map(|i| match i {
            Item::Tool { detail, .. } => Some(detail.facts.status),
            _ => None,
        });
        use ToolStatus::{Completed, Failed};
        assert!(tools.eq([Completed, Failed, Completed, Completed]));
        assert!(!items.iter().any(|i| matches!(i, Item::Failure { .. })));
    }
}

pub(super) async fn pi() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    init_project(&cwd);
    fs::write(cwd.join("bot-pi"), []).unwrap();
    fs::write(cwd.join("workspace-bot"), []).unwrap();
    fs::write(cwd.join("fail-first-start"), []).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let id = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    let mut routes = Vec::new();
    for (backend, model, effort) in [
        (BackendId::Pi, "pi-fixture", "off"),
        (BackendId::Codex, "fixture-model", "high"),
    ] {
        let mut choice = continuation::choice(backend, model, effort);
        choice.bot_decides = true;
        choice.route.model.as_mut().unwrap().reasoning_effort = None;
        routes.push(choice);
        let directory = json!([{"id":"test","name":"Test","models":[{"id":model,"name":model,"reasoning":{"efforts":[{"id":effort,"name":effort}]}}]}]);
        store
            .save_detached_model_catalog(
                backend,
                &serde_json::from_value::<Vec<_>>(directory).unwrap(),
            )
            .await
            .unwrap();
    }
    store.bot_request(Request::Routes { routes }).await.unwrap();
    let (mut server, mut client) =
        start_shared_server(&endpoint, &temp.path().join("server.log")).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: id.clone(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!()
    };
    let action = |text: &str| Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    request(
        &mut client,
        control,
        None,
        1,
        action("Coordinate the review. When it finishes, remember: confirmed Pi callback."),
        None,
    )
    .await;
    let binding = shared_routes::binding(&mut client).await;
    for n in 0..5 {
        if n == 3 {
            request(
                &mut client,
                control,
                Some(binding),
                2,
                action("resume review"),
                None,
            )
            .await;
        }
        admitted(&mut client).await;
        if n == 3 {
            recovered_dispatch(&mut client, endpoint.state_dir(), &id).await;
        } else {
            settled(&mut client).await;
        }
    }
    use e_runtime::project_memory::{Request as MemoryRequest, Target as MemoryTarget};
    let facts = store
        .project_memory(MemoryRequest {
            target: MemoryTarget::Bot(id.clone()),
            operation: None,
        })
        .await
        .unwrap();
    assert_eq!(facts[0].text, "confirmed Pi callback");
    let state = store.bot_request(Request::Get { id }).await.unwrap();
    assert_eq!(state.tasks.len(), 3);
    assert_eq!(state.tasks[0].state, TaskState::Completed);
    for task in &state.tasks {
        assert!(task.delivered && !task.user_cancelled);
        assert_eq!(task.target, state.tasks[0].target);
        assert_eq!(task.role.as_deref(), Some("review"));
    }
    assert!(state.tasks[1..]
        .iter()
        .all(|t| t.state == TaskState::Failed));
    assert_eq!(
        fs::read_to_string(cwd.join("peer-wire"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["new brief", "finish review"]
    );

    let children = Store::read_task_list(
        endpoint.state_dir().into(),
        ConversationId::parse(&state.tasks[0].target).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(
        children[0].delivery_state,
        e_server::storage::TaskDeliveryState::Consumed
    );
    server.kill().await.unwrap();
}

pub(super) fn pi_prompt(hook: &str, session: &std::path::Path, text: &Value) {
    let text = text.as_str().unwrap();
    let bot = text.contains("<e_bot_data>");
    let wake = text.contains("<e_bot_result>");
    let watch = text
        .lines()
        .find_map(|line| line.strip_prefix("Watch peer "));
    let role = if bot && text.ends_with("control reconnect") {
        "reconnect"
    } else if bot && text.contains("<e_session_watch_result>") {
        let (_, tail) = text.split_once("<e_session_watch_result>").unwrap();
        let result: Value =
            serde_json::from_str(tail.split_once("</e_session_watch_result>").unwrap().0).unwrap();
        assert_eq!(result["outcome"], "completed");
        "watch-return"
    } else if bot && watch.is_some() {
        "watch"
    } else if wake {
        let (_, tail) = text.split_once("<e_bot_result>").unwrap();
        let result: Value =
            serde_json::from_str(tail.split_once("</e_bot_result>").unwrap().0).unwrap();
        assert_eq!(result["user_cancelled"], false);
        match result["state"].as_str().unwrap() {
            "failed" if result["summary"] == "partial review" => "continue-run",
            "failed" => "continue-start",
            "completed" => {
                assert_eq!(result["summary"], "Pi peer settled");
                "wake"
            }
            _ => panic!("unexpected outcome"),
        }
    } else if bot && text.ends_with("resume review") {
        "requested"
    } else if bot {
        "owner"
    } else {
        "peer"
    };
    if !bot && std::path::Path::new("continuation").exists() {
        assert!(
            text.starts_with("switch to Pi") && text.contains("switch model"),
            "{text}"
        );
    } else if !bot {
        let mut wire = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open("peer-wire")
            .unwrap();
        writeln!(wire, "{text}").unwrap();
        assert!(matches!(text, "new brief" | "finish review"));
    }
    emit(json!({"type":"agent_start"}));
    emit(
        json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":text}]}}),
    );
    emit(json!({"type":"turn_start"}));
    let mut node = std::process::Command::new("node").args(["--input-type=module","-e",r#"
        import assert from 'node:assert/strict';
        import { pathToFileURL } from 'node:url';
        const [path,session,role,phase] = process.argv.slice(1);
        const { registerManagedDelegation } = await import(pathToFileURL(path));
        const tools = new Map();
        const handlers = new Map();
        const emit = event => console.log(JSON.stringify(event));
        function finish(text) {
            const message = {role:'assistant',content:[{type:'text',text}],stopReason:'stop'};
            emit({type:'message_end',message});
            emit({type:'turn_end',message});
            emit({type:'agent_settled'});
        }
        let file = session;
        const ctx = {
            sessionManager:{getSessionFile:()=>file,getSessionId:()=> 'routed-fixture'},isIdle:()=>true,
            tools:[{name:'bash'}],executeTool(){assert.fail('unexpected command')},
            ui:{setStatus(statusKey,statusText){if (!statusKey.endsWith('-bridge')) emit({type:'extension_ui_request',id:'notice',method:'setStatus',statusKey,statusText})}}
        };
        registerManagedDelegation({on(name,fn){handlers.set(name,[...handlers.get(name)??[],fn])},registerCommand(){},registerTool(t){tools.set(t.name,t)},
            sendMessage(message){
                assert.match(message.content,/independent findings/);
                emit({type:'agent_start'});
                emit({type:'message_start',message:{...message,role:'custom'}});
                emit({type:'turn_start'});
                finish('Pi peer settled');
                for (const end of handlers.get('agent_end')) end({messages:[message]},ctx);
                file = 'closed';
            }
        });
        assert.equal(tools.has('e_bot'),role !== 'peer');
        if (role === 'reconnect') {
            const { existsSync, writeFileSync } = await import('node:fs');
            const gate = async name => {
                writeFileSync(`${name}-ready`, '');
                const deadline = Date.now()+10000;
                while (!existsSync(name)) {
                    assert(Date.now()<deadline, `timeout waiting for ${name}`);
                    await new Promise(resolve=>setTimeout(resolve,10));
                }
            };
            const remember = key => tools.get('e_memory').execute(key,{operation:'remember',text:key},undefined,null,ctx);
            await remember('pi-first');
            await gate('disconnect');
            await remember('pi-second');
            await gate('takeover');
            await assert.rejects(remember('pi-forbidden'), /bot_grant_revoked/);
            writeFileSync('takeover-denied', '');
        } else if (phase === 'delegate') {
            const call = async (name, args) => JSON.parse((await tools.get(name).execute(name,args,undefined,null,ctx)).content[0].text);
            const {results} = await call('e_tool_help',{tools:['e_delegate','e_command','e_spawn_session','e_delegate_batch'].map(name=>({name}))});
            const caps = results[0].help;
            assert(results.slice(1).every(r=>r.error && !r.help));
            assert(!caps.commands && !caps.session_targets && !caps.delegate_batch_limit);
            const route = caps.enabled_routes.find(r=>r.agent==='codex' && r.model==='test/fixture-model');
            assert.equal(route.effort_policy,'bot_decides');
            assert.deepEqual(route.supported_reasoning_efforts,['high']);
            await assert.rejects(call('e_command',{command:'echo forbidden'}), /unavailable/);
            const {agent,model,supported_reasoning_efforts:[reasoning_effort]} = route;
            const task = await call('e_delegate',{agent,model,reasoning_effort,prompt:'review success',label:'Review'});
            assert.equal(task.status,'running');
            for (const start of handlers.get('session_start')) start({},ctx);
            finish('Pi review pending');
        } else if (role !== 'peer') {
            for (const forbidden of ['e_spawn_session','e_delegate','e_command']) assert(!tools.has(forbidden));
            const describe = args => tools.get('e_tool_help').execute('help', args, undefined, null, ctx);
            await assert.rejects(describe({name:'e_delegate'}), /not registered/);
            const details = JSON.parse((await describe({name:'e_memory',operation:'remember'})).content[0].text);
            const {content} = await describe({tools:[{name:'e_memory',operation:'remember'},{name:'e_delegate'},{name:'e_memory',operation:'recall'},{name:'e_bot',operation:'status'}]});
            assert.equal(content.length, 1);
            const {results} = JSON.parse(content[0].text);
            assert.deepEqual(results[0], {name:'e_memory',operation:'remember',help:details});
            assert(results[1].error && !results[1].help);
            assert.equal(results[2].operation,'recall');
            assert.deepEqual(Object.keys(results[2].help.operations), ['recall']);
            assert(results[3].help.operations.status);
            assert.equal(details.operations.remember.fields.text.required, true);
            assert.equal(details.operations.remember.fields.pinned.required, false);
            if (role === 'watch' || role === 'watch-return') {
                const call = async (name, args) => JSON.parse((await tools.get(name).execute(name,args,undefined,null,ctx)).content[0].text);
                if (role === 'watch') {
                    const result = await call('e_session_watch',{conversation_id:phase,purpose:'check progress'});
                    assert.equal(result.status,'watching');
                } else {
                    const list = await call('e_session_watches',{});
                    assert.equal(list.watches.find(w=>w.status==='offered').outcome,'completed');
                }
                process.exit(0);
            }
            if (role === 'owner') {
                const status = await tools.get('e_bot').execute('lookup',{operation:'status'},undefined,null,ctx);
                const route = JSON.parse(status.content[0].text).enabled_routes.find(r=>r.agent==='pi');
                assert.equal(route.effort_policy,'bot_decides');
                assert.deepEqual(route.supported_reasoning_efforts,['off']);
            }
            const botCall = async (toolCallId,args) => {
                const tool = tools.get('e_bot');
                if (role !== 'requested') return tool.execute(toolCallId,args,undefined,null,ctx);
                const toolName = 'e_bot';
                const content = [{type:'toolCall',id:toolCallId,name:toolName,arguments:args}];
                if (toolCallId === 'lookup') content.unshift({type:'text',text:'Starting review'});
                const message = {role:'assistant',content,stopReason:'toolUse'};
                emit({type:'message_end',message});
                emit({type:'tool_execution_start',toolCallId,toolName,args});
                let result, error;
                try { result = await tool.execute(toolCallId,args,undefined,null,ctx); }
                catch (e) { error = e; result = {content:[{type:'text',text:e.message}]}; }
                emit({type:'tool_execution_end',toolCallId,toolName,result,isError:!!error});
                emit({type:'turn_end',message});
                emit({type:'turn_start'});
                if (error) throw error;
                return result;
            };
            let args = role === 'wake' ? {operation:'remember',text:'confirmed Pi callback'} :
                {operation:'launch',agent:'pi',provider:'test',model:'pi-fixture',reasoning_effort:'off',work:'parser',role:'review',title:'Pi peer',prompt:'inspect peer'};
            if (role !== 'owner') {
                const status = await botCall('lookup',{operation:'status',work:'parser',role:'review'});
                const tasks = JSON.parse(status.content[0].text).tasks;
                assert.equal(tasks.length,1);
                assert.equal(tasks[0].role,'review');
                if (role !== 'wake') {
                    assert.equal(tasks[0].state,'failed');
                    args = {operation:'follow_up',task_id:tasks[0].task_id,prompt:role==='continue-start'?'new brief':'finish review'};
                    if (role === 'continue-run') {
                        await assert.rejects(tools.get('e_bot').execute('repeat',args,undefined,null,ctx), /user direction/);
                        process.exit(0);
                    }
                    assert.match(tasks[0].next,/follow_up/);
                    if (role === 'requested') {
                        await assert.rejects(botCall('bad-labels',{...args,work:'private-value',role:'review'}),
                            error => /follow_up.*work.*role/.test(error.message) && !error.message.includes('private-value'));
                        const check = await botCall('check',{operation:'status',task_id:args.task_id});
                        assert.equal(JSON.parse(check.content[0].text).task.id,args.task_id);
                    }
                }
            }
            if (role === 'wake') {
                const result = await tools.get('e_memory').execute('call-1',args,undefined,null,ctx);
                assert(JSON.parse(result.content[0].text).saved);
            } else {
                const result = await botCall('call-1',args);
                assert(JSON.parse(result.content[0].text).queued);
            }
        }
    "#]).arg(std::path::Path::new(hook).with_file_name("pie-subagents.mjs")).arg(session)
        .arg(role).arg(if text == "finish review" { "delegate" } else { watch.unwrap_or("direct") }).spawn().unwrap();
    if text == "finish review" {
        std::thread::spawn(move || assert!(node.wait().unwrap().success()));
        return;
    }
    assert!(node.wait().unwrap().success());
    let partial = text == "new brief";
    let answer = json!({"role":"assistant","content":[{"type":"text","text":if role == "requested" {""} else if bot {"Pi coordinator"} else if partial {"partial review"} else {"Pi peer settled"}}],"stopReason":if partial {"length"} else {"stop"}});
    emit(json!({"type":"message_end","message":answer}));
    emit(json!({"type":"turn_end","message":answer}));
    emit(json!({"type":"agent_settled"}));
}

async fn dispatch(client: &mut Connection, owner: &str, target: &str) -> u64 {
    loop {
        if let ServerMessage::Update {
            update: Update::BotDispatch { sequence, link },
            ..
        } = shared_message(client).await
        {
            assert_eq!(link.owner, owner);
            assert_eq!(link.target, target);
            return sequence;
        }
    }
}

async fn expect_activity(
    endpoint: &Endpoint,
    bot: &str,
    target: &str,
    state: e_runtime::session_activity::Activity,
) {
    let mut reader = endpoint.connect().await.unwrap();
    reader.send(&ClientMessage::WatchActivity).await.unwrap();
    let mut observed = None;
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let frame = reader
                .recv::<e_runtime::session_activity::Frame>()
                .await
                .unwrap()
                .unwrap();
            assert!(frame.valid_for(&[]));
            assert!(frame.changes.iter().all(|(key, _)| key.conversation != bot));
            for (key, sample) in &frame.changes {
                if key.conversation == target {
                    observed = sample.as_ref().map(|s| s.state);
                    if observed == Some(state) {
                        return;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected {state:?} for {target}, last activity: {observed:?}"));
}

async fn catalog_target(endpoint: &Endpoint, id: &str) -> e_runtime::bot::Target {
    use e_runtime::local_catalog;
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::LocalCatalog {
            request: local_catalog::Request::Bot(Request::List),
        })
        .await
        .unwrap();
    let Some(local_catalog::Reply::Bot(Ok(snapshot))) = client.recv().await.unwrap() else {
        panic!("missing Bot catalog")
    };
    assert!(snapshot.tasks.iter().all(|task| task.summary.is_empty()));
    snapshot.live[id].clone()
}

async fn restored(endpoint: &Endpoint, log: &std::path::Path, owner: &str, live: &[u64]) {
    let (mut server, mut client) = start_shared_server(endpoint, log).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: owner.into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let mut rows = Vec::new();
    loop {
        let ServerMessage::History { before, entries } = shared_message(&mut client).await else {
            continue;
        };
        for entry in entries.into_iter().rev() {
            match entry.fact {
                HistoryFact::BotDispatch(link) => {
                    assert_eq!(link.owner, owner);
                    rows.push(format!("link {}", entry.sequence));
                }
                HistoryFact::User(text) | HistoryFact::Assistant { text, .. } => rows.push(text),
                _ => (),
            }
        }
        let Some(before) = before else { break };
        client.send(&ClientMessage::Older { before }).await.unwrap();
    }
    rows.reverse();
    let card = |i: usize| format!("link {}", live[i]);
    assert_eq!(
        rows,
        vec![
            "coordinate".to_string(),
            card(0),
            "reply turn".into(),
            card(1),
            card(2),
            "reply callback-1".into(),
            card(3),
            card(4),
            "reply callback-2".into(),
            card(5),
            "reply callback-3".into(),
            card(6),
            card(7),
            card(8),
            "reply callback-4".into(),
            card(9),
            "reply callback-5".into(),
            card(10),
            "reply callback-6".into(),
            "reply callback-7".into()
        ]
    );
    server.kill().await.unwrap();
}

fn init_project(cwd: &std::path::Path) {
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(cwd)
        .status()
        .unwrap()
        .success());
}

pub(super) async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    init_project(&cwd);
    for file in ["managed-fixture", "workspace-bot"] {
        fs::write(cwd.join(file), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let id = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    let owner = ConversationId::parse(&id).unwrap();
    use e_runtime::project_memory::{
        Operation as MemoryOp, Request as MemoryRequest, Target as MemoryTarget,
    };
    store
        .project_memory(MemoryRequest {
            target: MemoryTarget::Bot(id.clone()),
            operation: Some(MemoryOp::Remember {
                text: "first-note".into(),
                pinned: true,
            }),
        })
        .await
        .unwrap();
    store
        .bot_request(Request::Visibility {
            id: id.clone(),
            hidden: true,
        })
        .await
        .unwrap();
    let route = Route {
        backend: BackendId::Codex,
        model: Some(ModelSelection {
            provider: "test".into(),
            model: "fixture-model".into(),
            reasoning_effort: None,
        }),
    };
    let mut disabled = route.clone();
    disabled.model.as_mut().unwrap().reasoning_effort = Some("high".into());
    store
        .bot_request(Request::Routes {
            routes: vec![
                Choice {
                    route: route.clone(),
                    bot_decides: false,
                    note: "qa".into(),
                    enabled: true,
                },
                continuation::choice(BackendId::Pi, "pi-fixture", "off"),
                Choice {
                    route: disabled,
                    bot_decides: false,
                    note: "disabled".into(),
                    enabled: false,
                },
            ],
        })
        .await
        .unwrap();
    let abandoned = Task {
        id: ConversationId::random().unwrap().as_str().into(),
        owner: id.clone(),
        target: ConversationId::random().unwrap().as_str().into(),
        title: "old".into(),
        work: None,
        role: None,
        cwd: cwd.clone(),
        route,
        state: TaskState::Running,
        delivered: false,
        user_cancelled: false,
        summary: String::new(),
    };
    assert!(store
        .reserve_bot_task(
            abandoned.clone(),
            e_server::storage::BotScope::random().unwrap()
        )
        .await
        .unwrap());
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    init_project(&other);
    let foreign_owner = store
        .bot_request(Request::Create { cwd: other.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    let foreign = Task {
        id: ConversationId::random().unwrap().as_str().into(),
        target: ConversationId::random().unwrap().as_str().into(),
        cwd: other,
        owner: foreign_owner.clone(),
        ..abandoned.clone()
    };
    assert!(store
        .reserve_bot_task(
            foreign.clone(),
            e_server::storage::BotScope::random().unwrap()
        )
        .await
        .unwrap());
    let (mut server, mut client) =
        start_shared_server(&endpoint, &temp.path().join("server.log")).await;
    assert_eq!(
        store.bot_tasks(owner.clone()).await.unwrap()[0].state,
        TaskState::Uncertain
    );
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: id.clone(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!()
    };
    assert!(!cwd.join("managed-endpoint.json").exists());
    request(
        &mut client,
        control,
        None,
        1,
        submit("coordinate", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    admitted(&mut client).await;
    let bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let bot = |id, args| tool(&bridge, id, "e_bot", args);
    assert!(
        !tool(
            &bridge,
            2,
            "e_spawn_session",
            json!({"workspace":".","agent":"codex","model":"test/fixture-model","prompt":"illegal"})
        )
        .0
    );
    assert!(
        !tool(
            &bridge,
            3,
            "e_delegate",
            json!({"agent":"codex","prompt":"illegal"})
        )
        .0
    );
    assert!(!tool(&bridge, 4, "e_session_list", json!({"all_workspaces":true})).0);
    let memory = |id, args| tool(&bridge, id, "e_memory", args);
    let (ok, recall) = memory(5, json!({"operation":"recall","query":"first"}));
    assert!(ok, "{recall}");
    let change = json!({"operation":"update","fact_id":recall["facts"][0]["id"],"text":"updated-note","pinned":true});
    assert!(memory(6, change).0);
    assert!(memory(26, json!({"operation":"remember", "text":"temporary"})).0);
    let (_, remembered) = memory(27, json!({"operation":"recall", "query":"temporary"}));
    assert!(
        memory(
            28,
            json!({"operation":"forget", "fact_id":remembered["facts"][0]["id"]})
        )
        .0
    );
    assert!(
        !bot(
            7,
            json!({"operation":"follow_up","task_id":abandoned.id,"prompt":"illegal"})
        )
        .0
    );
    assert!(!bot(23, json!({"operation":"status","task_id":foreign.id})).0);
    assert!(!bot(24, json!({"operation":"stop","task_id":foreign.id})).0);
    assert!(
        !tool(
            &bridge,
            25,
            "e_session_status",
            json!({"conversation_id":foreign_owner})
        )
        .0
    );
    let launch = json!({"operation":"launch","agent":"codex","provider":"test","model":"fixture-model","title":"Visible assignment","prompt":"peer prompt"});
    for (index, (field, value)) in [
        ("reasoning_effort", "high"),
        ("workspace", ".."),
        ("provider", "other"),
        ("prompt", "/command"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut invalid = launch.clone();
        invalid[field] = json!(value);
        assert!(
            !bot(index as u32 + 8, invalid).0,
            "accepted invalid {field}"
        );
    }
    let mut owned = launch.clone();
    owned["work"] = json!("parser");
    owned["role"] = json!("implementation");
    let (ok, task) = bot(12, owned);
    assert!(ok, "{task}");
    assert!(!bot(12, launch.clone()).0);
    for field in ["work", "role"] {
        let (ok, reason) = bot(
            412,
            json!({"operation":"follow_up", "task_id":task["task_id"],
            "prompt":"private-value", field:"private-label"}),
        );
        let reason = reason.as_str().unwrap();
        assert!(!ok && reason.contains("follow_up") && reason.contains(field));
        assert!(!reason.contains("private"));
    }
    let target = task["conversation"].as_str().unwrap();
    assert_ne!(target, id);
    let mut live = vec![dispatch(&mut client, &id, target).await];
    fs::write(cwd.join("release-owner"), []).unwrap();
    admitted(&mut client).await;
    let target_id = ConversationId::parse(target).unwrap();
    assert!(store
        .recent()
        .await
        .unwrap()
        .iter()
        .any(|s| s.id == target_id));
    assert!(
        Store::read_task_list(endpoint.state_dir().into(), owner.clone())
            .await
            .unwrap()
            .is_empty()
    );
    let children = Store::read_task_list(endpoint.state_dir().into(), target_id)
        .await
        .unwrap();
    let (ok, refusal) = bot(
        401,
        json!({"operation":"takeover", "conversation":target, "task_id":task["task_id"], "user_confirmed":true}),
    );
    assert!(
        !ok && refusal.as_str().unwrap().contains("not a callback"),
        "{refusal}"
    );
    assert_eq!(children.len(), 2);
    assert!(children
        .iter()
        .all(|c| c.delivery_state == e_server::storage::TaskDeliveryState::Consumed));
    let (ok, next) = bot(
        13,
        json!({"operation":"follow_up","task_id":task["task_id"],"prompt":"continue working"}),
    );
    assert!(ok, "{next}");
    assert_ne!(next["task_id"], task["task_id"]);
    assert_eq!(next["conversation"], target);
    live.push(dispatch(&mut client, &id, target).await);
    wait_running(&bridge, 14, &next).await;
    let (ok, error) = tool(
        &bridge,
        65,
        "e_session_watch",
        json!({"conversation_id":target,"purpose":"await assignment"}),
    );
    assert!(
        !ok && error.as_str().unwrap().contains("Already waiting"),
        "{error}"
    );
    let current = catalog_target(&endpoint, target).await;
    assert_eq!(current.activity, e_runtime::bot::Activity::Working);
    expect_activity(&endpoint, &id, target, current.activity).await;
    assert_eq!(current.stop.unwrap().task, next["task_id"]);
    assert!(!bot(15, json!({"operation":"stop","task_id":task["task_id"]})).0);
    assert!(
        !bot(
            51,
            json!({"operation":"stop","task_id":next["task_id"],"dispatch_id":task["task_id"]})
        )
        .0
    );
    let (ok, reason) = bot(
        52,
        json!({"operation":"follow_up","task_id":next["task_id"],"prompt":"illegal","agent":"pi","provider":"test","model":"pi-fixture","reasoning_effort":"off"}),
    );
    assert!(
        !ok && reason.as_str().unwrap().contains("safe idle"),
        "{reason}"
    );
    let (ok, waiting) = bot(
        29,
        json!({"operation":"follow_up","task_id":next["task_id"],"prompt":"cancel before admission"}),
    );
    assert!(ok && waiting["task_id"] == next["task_id"], "{waiting}");
    live.push(dispatch(&mut client, &id, target).await);
    let (ok, stopped) = bot(16, json!({"operation":"stop","task_id":next["task_id"]}));
    assert!(ok, "{stopped}");
    fs::write(cwd.join("release-1"), []).unwrap();
    admitted(&mut client).await;
    let mut peer = endpoint.connect().await.unwrap();
    peer.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: target.into(),
            cursor: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        control, binding, ..
    } = shared_message(&mut peer).await
    else {
        panic!()
    };
    assert!(control.controller);
    let binding = match binding {
        Some(b) => b,
        None => shared_routes::binding(&mut peer).await,
    };
    request(
        &mut peer,
        control,
        Some(binding),
        1,
        Action::Submit {
            text: "manual work".into(),
            route: abandoned.route.clone(),
            delivery: PromptDelivery::AfterTurn,
        },
        None,
    )
    .await;
    wait_running(&bridge, 53, &next).await;
    let (ok, reason) = bot(
        17,
        json!({"operation":"follow_up","task_id":next["task_id"],"prompt":"illegal"}),
    );
    assert!(
        !ok && reason.as_str().unwrap().contains("safe idle"),
        "{reason}"
    );
    assert!(!bot(54, json!({"operation":"stop","task_id":next["task_id"]})).0);
    request(&mut peer, control, Some(binding), 2, Action::StopMain, None).await;
    settled(&mut peer).await;
    let mut failing = launch.clone();
    failing["prompt"] = json!("fail this task");
    let (ok, failed) = bot(19, failing);
    assert!(ok, "{failed}");
    live.push(dispatch(&mut client, &id, failed["conversation"].as_str().unwrap()).await);
    wait_running(&bridge, 58, &failed).await;
    let (ok, queued) = bot(
        59,
        json!({"operation":"follow_up","task_id":failed["task_id"],"prompt":"must not run after a failed review"}),
    );
    assert!(ok, "{queued}");
    live.push(dispatch(&mut client, &id, failed["conversation"].as_str().unwrap()).await);
    fs::write(cwd.join("review-queued"), []).unwrap();
    fs::write(cwd.join("release-2"), []).unwrap();
    admitted(&mut client).await;
    expect_activity(
        &endpoint,
        &id,
        failed["conversation"].as_str().unwrap(),
        e_runtime::session_activity::Activity::Failed,
    )
    .await;
    let mut manual = launch;
    manual["prompt"] = json!("wait for review");
    let (ok, active) = bot(30, manual.clone());
    assert!(ok, "{active}");
    live.push(dispatch(&mut client, &id, active["conversation"].as_str().unwrap()).await);
    let active_id = active["conversation"].as_str().unwrap();
    let current = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if cwd.join("review-started").exists() {
                let target = catalog_target(&endpoint, active_id).await;
                if target.activity == e_runtime::bot::Activity::Background {
                    break target;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("assignment should wait for its child after the first turn");
    let stop = current.stop.unwrap();
    assert_eq!(stop.owner, id);
    assert_eq!(stop.task, active["task_id"]);
    let mut controller = endpoint.connect().await.unwrap();
    controller
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: active["conversation"].as_str().unwrap().into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control, binding, ..
    } = shared_message(&mut controller).await
    else {
        panic!()
    };
    assert!(control.controller);
    assert!(!bot(55, json!({"operation":"stop","task_id":active["task_id"]})).0);
    assert!(
        !bot(
            56,
            json!({"operation":"follow_up","task_id":active["task_id"],"prompt":"illegal"})
        )
        .0
    );
    let binding = match binding {
        Some(current) => Some(current),
        None => Some(shared_routes::binding(&mut controller).await),
    };
    let stop_card = |job: &Value| Action::StopAssignment {
        task: e_runtime::bot::Stop {
            owner: id.clone(),
            task: job["task_id"].as_str().unwrap().into(),
            dispatch: job["task_id"].as_str().unwrap().into(),
        },
    };
    request(
        &mut controller,
        control,
        binding,
        1,
        stop_card(&next),
        Some("Assignment changed"),
    )
    .await;
    request(
        &mut controller,
        Control {
            generation: control.generation - 1,
            ..control
        },
        binding,
        2,
        stop_card(&active),
        Some("Stale control generation"),
    )
    .await;
    let mut stale = stop_card(&active);
    if let Action::StopAssignment { task } = &mut stale {
        task.dispatch = next["task_id"].as_str().unwrap().into();
    }
    request(
        &mut controller,
        control,
        binding,
        3,
        stale,
        Some("Assignment changed"),
    )
    .await;
    request(
        &mut controller,
        control,
        binding,
        4,
        Action::StopAssignment { task: stop },
        None,
    )
    .await;
    fs::write(cwd.join("release-3"), []).unwrap();
    admitted(&mut client).await;
    let (ok, status) = bot(
        32,
        json!({"operation":"status","task_id":failed["task_id"]}),
    );
    assert!(ok, "{status}");
    assert_eq!(status["task"]["state"], "failed");
    assert_eq!(status["task"]["delivered"], true);
    let (ok, refusal) = bot(
        402,
        json!({"operation":"follow_up", "task_id":active["task_id"], "prompt":"do not resume cancelled work"}),
    );
    assert!(
        !ok && refusal.as_str().unwrap().contains("not a callback"),
        "{refusal}"
    );
    let stopped = Store::read_task_list(
        endpoint.state_dir().into(),
        ConversationId::parse(active_id).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        stopped[0].child_state,
        e_server::storage::TaskChildState::Cancelled
    );
    manual["prompt"] = json!("view while working");
    let (ok, direct) = bot(33, manual.clone());
    assert!(ok, "{direct}");
    let direct_id = direct["conversation"].as_str().unwrap();
    live.push(dispatch(&mut client, &id, direct_id).await);
    wait_running(&bridge, 34, &direct).await;
    let open_target = async || {
        let mut viewer = endpoint.connect().await.unwrap();
        viewer
            .send(&ClientMessage::Attach {
                target: AttachTarget::Existing {
                    conversation: direct_id.into(),
                    cursor: None,
                },
            })
            .await
            .unwrap();
        let ServerMessage::Attached {
            control, binding, ..
        } = shared_message(&mut viewer).await
        else {
            panic!()
        };
        assert!(control.controller);
        (viewer, control, binding)
    };
    let (viewer, ..) = open_target().await;
    let (ok, queued) = bot(
        110,
        json!({"operation":"follow_up","task_id":direct["task_id"],"prompt":"continue working"}),
    );
    assert!(ok && queued["task_id"] == direct["task_id"], "{queued}");
    live.push(dispatch(&mut client, &id, direct_id).await);
    let (ok, reason) = bot(111, json!({"operation":"stop","task_id":direct["task_id"]}));
    assert!(!ok && reason == "Assignment controller changed", "{reason}");
    drop(viewer);
    wait_for_detach(&endpoint, direct_id).await;
    fs::write(cwd.join("viewer-left"), []).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let target = catalog_target(&endpoint, direct_id).await;
            if target
                .stop
                .is_some_and(|s| s.dispatch == queued["dispatch_id"])
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("passive detach must preserve the queued follow-up");

    let (mut viewer, control, _) = open_target().await;
    let follow = json!({
        "operation":"follow_up", "task_id":direct["task_id"],
        "dispatch_id":queued["dispatch_id"], "prompt":"must not run after takeover"
    });
    let (ok, waiting) = bot(112, follow.clone());
    assert!(ok, "{waiting}");
    live.push(dispatch(&mut client, &id, direct_id).await);
    viewer
        .send(&ClientMessage::TakeControl {
            generation: control.generation,
            id: 1,
        })
        .await
        .unwrap();
    let mut took_control = false;
    let mut pending = false;
    let mut cleared = false;
    while !took_control || !cleared {
        match shared_message(&mut viewer).await {
            ServerMessage::Reply { id: 1, .. } => took_control = true,
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } => {
                pending |= entries.iter().any(|s| s.text == follow["prompt"]);
                cleared = pending && entries.is_empty();
            }
            _ => (),
        }
    }
    drop(viewer);
    wait_for_detach(&endpoint, direct_id).await;
    let (mut ordinary, control, binding) = open_target().await;
    let (ok, reason) = bot(113, follow);
    assert!(!ok && reason == "Assignment controller changed", "{reason}");
    let current = match binding {
        Some(b) => b,
        None => shared_routes::binding(&mut ordinary).await,
    };
    request(
        &mut ordinary,
        control,
        Some(current),
        1,
        Action::StopMain,
        None,
    )
    .await;
    fs::write(cwd.join("release-4"), []).unwrap();
    admitted(&mut client).await;
    // The same target now runs the user's work, with no stop authority from the old card.
    request(
        &mut ordinary,
        control,
        Some(current),
        2,
        Action::Submit {
            text: "manual work".into(),
            route: abandoned.route.clone(),
            delivery: PromptDelivery::AfterTurn,
        },
        None,
    )
    .await;
    wait_running(&bridge, 35, &direct).await;
    let user = catalog_target(&endpoint, direct_id).await;
    assert_eq!(user.activity, e_runtime::bot::Activity::Working);
    expect_activity(&endpoint, &id, direct_id, user.activity).await;
    assert!(user.stop.is_none());
    request(
        &mut ordinary,
        control,
        Some(current),
        3,
        stop_card(&direct),
        Some("Assignment changed"),
    )
    .await;
    request(
        &mut ordinary,
        control,
        Some(current),
        4,
        Action::StopMain,
        None,
    )
    .await;

    // The interrupt was accepted, but the peer actually completed first.
    manual["prompt"] = json!("finish during stop");
    let (ok, race) = bot(36, manual);
    assert!(ok, "{race}");
    let target = race["conversation"].as_str().unwrap();
    live.push(dispatch(&mut client, &id, target).await);
    wait_running(&bridge, 37, &race).await;
    let mut racing = endpoint.connect().await.unwrap();
    racing
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: target.into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control, binding, ..
    } = shared_message(&mut racing).await
    else {
        panic!()
    };
    let current = match binding {
        Some(b) => b,
        None => shared_routes::binding(&mut racing).await,
    };
    request(
        &mut racing,
        control,
        Some(current),
        1,
        stop_card(&race),
        None,
    )
    .await;
    fs::write(cwd.join("release-5"), []).unwrap();
    admitted(&mut client).await;
    let (ok, uncertain) = bot(
        60,
        json!({"operation":"launch","agent":"codex","provider":"test","model":"fixture-model","title":"Lost worker","prompt":"uncertain review"}),
    );
    assert!(ok, "{uncertain}");
    let lost = uncertain["conversation"].as_str().unwrap();
    live.push(dispatch(&mut client, &id, lost).await);
    let lost = ConversationId::parse(lost).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let task = store.bot_task_for(lost.clone()).await.unwrap().unwrap();
            if task.state != TaskState::Running {
                assert_eq!(task.state, TaskState::Uncertain);
                assert!(!task.delivered);
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        !bot(
            61,
            json!({"operation":"follow_up","task_id":uncertain["task_id"],"prompt":"illegal"})
        )
        .0
    );
    fs::write(cwd.join("release-6"), []).unwrap();
    settled(&mut client).await;
    tokio::time::timeout(Duration::from_secs(6), admitted(&mut client))
        .await
        .expect("missing uncertainty warning after child loss");
    let (ok, reason) = bot(
        62,
        json!({"operation":"recover", "conversation":uncertain["conversation"],"task_id":uncertain["task_id"],"user_confirmed":true}),
    );
    assert!(
        !ok && reason
            .as_str()
            .is_some_and(|s| s.contains("not a callback")),
        "{reason}"
    );
    fs::write(cwd.join("release-7"), []).unwrap();
    settled(&mut client).await;
    assert!(!memory(18, json!({"operation":"remember","text":"idle"})).0);
    let state = store
        .bot_request(Request::Get { id: id.clone() })
        .await
        .unwrap();
    assert!(state
        .profiles
        .iter()
        .any(|p| p.id == owner.as_str() && p.hidden));
    let facts = store
        .project_memory(MemoryRequest {
            target: MemoryTarget::Bot(id.clone()),
            operation: None,
        })
        .await
        .unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].text, "updated-note");
    assert_eq!(state.tasks.len(), 9);
    assert!(state.tasks.iter().all(|task| task.summary.is_empty()));
    for (assignment, outcome) in [
        (&task, TaskState::Completed),
        (&next, TaskState::Stopped),
        (&failed, TaskState::Failed),
        (&active, TaskState::Stopped),
        (&direct, TaskState::Stopped),
        (&race, TaskState::Completed),
        (&uncertain, TaskState::Uncertain),
    ] {
        let stored = state
            .tasks
            .iter()
            .find(|t| assignment["task_id"] == t.id)
            .unwrap();
        assert_eq!(stored.state, outcome);
        assert_eq!(
            stored.user_cancelled,
            assignment == &active || assignment == &direct
        );
        assert!(stored.delivered);
    }
    assert_eq!(state.tasks.iter().filter(|t| t.delivered).count(), 7);
    assert!(live.windows(2).all(|w| w[0] < w[1]));
    server.kill().await.unwrap();
    restored(&endpoint, &temp.path().join("restarted.log"), &id, &live).await;
    continuation::run(&endpoint, &store, &cwd, &id, &next).await;
    delivery::run(&endpoint, &store, &cwd, &id).await;
}
