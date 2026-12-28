use super::*;
use e_client::{devices::DeviceCommand as Device, directory::WorkspaceKey};
use e_runtime::{
    local_ipc::{Connection, Endpoint},
    remote::{HostCommand, HostEvent, HostStatus},
    session_client::{self, Advertisement, Attachment, SessionClient},
    shared_session::{AttachTarget, ClientMessage, ServerMessage, Submission, Update},
};
use gpui::Focusable;
use std::{
    env, fs,
    net::SocketAddrV4,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command as Process,
    time::{Duration, Instant},
};
use tokio::time::timeout;

mod reply_gate {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../e-agent/tests/support/reply_gate.rs"
    ));
}

mod service {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../e-agent/tests/support/visitor_service.rs"
    ));
}

const FIRST: &str = "Hold this first turn open";
const CONFIRMED: &str = "Queue this with an acknowledgement";
const QUEUED: &str = "Queue this only once";
fn warns(error: Option<&str>) -> bool {
    matches!(
        error,
        Some(
            "Disconnected. Delivery unknown. Check the session before resending."
                | "连接中断，送达情况未知；请先检查会话，勿重复发送"
        )
    )
}

const DEADLINE: Duration = Duration::from_secs(20);

async fn status(manager: &mut Connection, ready: impl Fn(&HostStatus) -> bool) -> HostStatus {
    loop {
        match manager.recv().await.unwrap().unwrap() {
            HostEvent::Status { state } if ready(&state) => return state,
            HostEvent::Status { .. } => (),
            _ => panic!("expected host status"),
        }
    }
}

async fn sharing(endpoint: &Endpoint, project: &Path) -> (Connection, SocketAddrV4, String) {
    let mut manager = endpoint.connect().await.unwrap();
    manager.send(&ClientMessage::ManageHost).await.unwrap();
    manager
        .send(&HostCommand::Register {
            paths: vec![project.to_owned()],
        })
        .await
        .unwrap();
    manager
        .send(&HostCommand::Start {
            name: "Loopback host".into(),
            address: "127.0.0.1:0".parse().unwrap(),
        })
        .await
        .unwrap();
    let address = status(&mut manager, |s| {
        s.listening.is_some() && !s.projects.is_empty()
    })
    .await
    .listening
    .unwrap();
    manager
        .send(&HostCommand::Issue {
            request: 1,
            password: None,
        })
        .await
        .unwrap();
    loop {
        match manager.recv().await.unwrap().unwrap() {
            HostEvent::Issued {
                code: Some(code), ..
            } => return (manager, address, code),
            HostEvent::Status { .. } => (),
            _ => panic!("expected host invitation"),
        }
    }
}

async fn observe(endpoint: &Endpoint, conversation: &str) -> (SessionClient, Attachment) {
    session_client::attach(
        endpoint.connect().await.unwrap(),
        AttachTarget::Existing {
            conversation: conversation.into(),
            cursor: None,
        },
        Advertisement::Standard,
    )
    .await
    .unwrap()
}

async fn pending(client: &mut SessionClient, mut rows: Vec<Submission>) -> Vec<Submission> {
    loop {
        if rows.iter().any(|row| row.text == QUEUED) {
            return rows.into_iter().filter(Submission::editable).collect();
        }
        let delivery = client.next().await.unwrap();
        client.commit(delivery.token).unwrap();
        if let ServerMessage::Update {
            update: Update::Submissions(next),
            ..
        } = delivery.message
        {
            rows = next;
        }
    }
}

fn ui_wait<T>(
    cx: &mut TestAppContext,
    mut read: impl FnMut(&mut TestAppContext) -> Option<T>,
) -> Option<T> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        cx.run_until_parked();
        if let Some(value) = read(cx) {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ui_until<T>(
    cx: &mut TestAppContext,
    stage: &str,
    read: impl FnMut(&mut TestAppContext) -> Option<T>,
) -> T {
    ui_wait(cx, read).unwrap_or_else(|| panic!("Desktop did not reach {stage}"))
}

#[gpui::test]
#[ignore = "requires cargo test -p e-desktop --features e-server/lan; uses a loopback fault"]
fn live_proxy_unknown_delivery_recovers_without_resending(cx: &mut TestAppContext) {
    let root = if let Some(root) = env::var_os("E_DESKTOP_LAN_TEST_ROOT") {
        let root = PathBuf::from(root);
        assert_eq!(
            env::var_os("EAGENT_PI_EXECUTABLE"),
            Some(root.join("pi").into())
        );
        assert_eq!(env::var_os("EAGENT_CONFIG_DIR"), Some(root.clone().into()));
        root
    } else {
        let tmp =
            tempfile::tempdir_in(e_runtime::platform::paths::storage_path("/tmp".into())).unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let peer = root.join("pi");
        fs::write(
            &peer,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../e-client/tests/fixtures/pi.py"
            )),
        )
        .unwrap();
        fs::set_permissions(&peer, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            root.join("config.toml"),
            "startup_model = {agent = 'pi', provider = 'fixture', model = 'sample'}\n[permissions]\nlevel = 'manual'\n",
        )
        .unwrap();
        let thread = std::thread::current();
        let status = Process::new(env::current_exe().unwrap())
            .args([
                "--exact",
                thread.name().unwrap(),
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", &root)
            .env("TMPDIR", &root)
            .env("PATH", "/usr/bin:/bin")
            .env("EAGENT_CONFIG_DIR", &root)
            .env("EAGENT_PI_EXECUTABLE", peer)
            .env("E_DESKTOP_LAN_TEST_ROOT", &root)
            .current_dir(&root)
            .status()
            .unwrap();
        let wire = fs::read_to_string(root.join("wire")).unwrap();
        assert_eq!(
            wire,
            format!("fixture/sample: {FIRST}\nread-once False\nabort\n")
        );
        assert!(status.success());
        return;
    };
    cx.background_executor.allow_parking();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let endpoint = Endpoint::new(root.join("host")).unwrap();
    let visitor = root.join("visitor");
    let (host, visiting, mut manager, gate, invitation) = rt.block_on(async {
        timeout(DEADLINE, async {
            let store = e_server::storage::Store::open(Some(endpoint.state_dir().into()))
                .await
                .unwrap();
            let providers = serde_json::from_str::<Vec<_>>(
                r#"[{"id":"fixture","name":"Fixture","models":[{"id":"sample","name":"Sample"}]}]"#,
            )
            .unwrap();
            store
                .save_detached_model_catalog(BackendId::Pi, &providers)
                .await
                .unwrap();
            let host = service::start(endpoint.state_dir()).await.unwrap();
            let visiting = service::start(&visitor).await.unwrap();
            let (manager, address, invitation) = sharing(&endpoint, &project).await;
            let gate = reply_gate::ReplyGate::open(address).await.unwrap();
            (host, visiting, manager, gate, invitation)
        })
        .await
        .unwrap()
    });
    let (commands, source) = crate::live::start(Some(visitor), false);
    let (forward, events) = async_channel::bounded(16);
    let (warning, seen_warning) = async_channel::bounded(1);
    rt.spawn(async move {
        while let Ok(event) = source.recv().await {
            match &event {
                Event::DeliveryUnknown(key, text, reason) => {
                    assert_eq!(text, QUEUED);
                    let _ = warning.try_send((*key, reason.clone()));
                }
                Event::Rejected(_, text, reason, _) => {
                    eprintln!("Desktop rejected {text:?}: {reason}")
                }
                _ => (),
            }
            if forward.send(event).await.is_err() {
                break;
            }
        }
    });
    let send_device = |command| commands.send_blocking(Command::Device(command)).unwrap();
    let (handle, view) = cx.update(|cx| {
        kit::init(cx);
        typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
        kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| {
                Desktop::new(
                    Startup {
                        initial: None,
                        demo: false,
                        commands: commands.clone(),
                        events,
                        statuses: Default::default(),
                        cwd: project,
                        path: root.join("layout.json"),
                    },
                    vec![],
                    w,
                    cx,
                )
            })
        })
        .unwrap()
    });
    send_device(Device::Pair {
        request: 1,
        address: gate.address,
        secret: invitation,
        remember: false,
    });
    rt.block_on(async {
        let pending = timeout(DEADLINE, status(&mut manager, |s| !s.pending.is_empty()))
            .await
            .unwrap();
        manager
            .send(&HostCommand::Decide {
                request: pending.pending[0].request,
                allow: true,
            })
            .await
            .unwrap();
    });
    let key = ui_until(cx, "admission", |cx| {
        cx.update(|cx| {
            let device = view
                .read(cx)
                .devices
                .data
                .outgoing
                .iter()
                .find(|d| d.connected)?;
            Some(WorkspaceKey {
                server: device.server.clone(),
                workspace: device.available.first()?.id.0.clone(),
            })
        })
    });
    send_device(Device::Attach(key.clone()));
    ui_until(cx, "mounted workspace", |cx| {
        cx.update(|cx| view.read(cx).remote_online(&key).then_some(()))
    });
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| s.start_remote_project(&key, w, cx))
    })
    .unwrap();
    let (chat, id) = ui_until(cx, "new remote controller", |cx| {
        cx.update(|cx| {
            view.read(cx)
                .chats
                .iter()
                .find(|(_, c)| {
                    c.remote.as_ref() == Some(&key) && c.session.connected && c.session.controller
                })
                .map(|(&k, c)| (k, c.session.info.id.clone()))
        })
    });
    cx.update(|cx| {
        let route = view.read(cx).chats[&chat].route();
        assert_eq!(route.backend, BackendId::Pi);
        let model = route.model.as_ref().expect("fixture route");
        assert_eq!(
            (model.provider.as_str(), model.model.as_str()),
            ("fixture", "sample")
        );
    });
    let type_prompt = |cx: &mut TestAppContext, text| {
        cx.update_window(handle, |_, w, cx| {
            let editor = view.read(cx).chats[&chat]
                .composer
                .editor
                .as_ref()
                .unwrap()
                .clone();
            w.focus(&editor.read(cx).focus_handle(cx), cx);
        })
        .unwrap();
        cx.simulate_input(handle, text);
    };
    let (host_commands, host_events) = crate::live::start(Some(endpoint.state_dir().into()), false);
    host_commands.send_blocking(Command::List).unwrap();
    let host_catalog = |saved: bool| {
        rt.block_on(async {
            timeout(DEADLINE, async {
                while let Ok(event) = host_events.recv().await {
                    if let Event::Sessions(rows) = event {
                        let count = rows.iter().filter(|row| row.id == id).count();
                        if !saved || count > 0 {
                            assert_eq!(count, usize::from(saved));
                            return;
                        }
                    }
                }
                panic!("host desktop stopped");
            })
            .await
            .expect("host desktop did not discover the visitor's conversation");
        });
    };
    host_catalog(false);
    type_prompt(cx, FIRST);
    press(handle, cx, "enter", false);
    let first_write = format!("fixture/sample: {FIRST}");
    ui_until(cx, "first turn in progress at the Pi peer", |cx| {
        if !fs::read_to_string(root.join("wire"))
            .is_ok_and(|wire| wire.lines().any(|line| line == first_write))
        {
            return None;
        }
        cx.update(|cx| {
            let c = &view.read(cx).chats[&chat];
            (c.composer.editor.as_ref()?.read(cx).value().is_empty()
                && c.transcript
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::User(text) if text == FIRST)))
            .then_some(())
        })
    });
    host_catalog(true);
    drop(host_commands);
    drop(host_events);
    ui_until(cx, "mounted catalog change", |cx| {
        cx.update(|cx| {
            let desktop = view.read(cx);
            let project = desktop
                .devices
                .data
                .projects
                .iter()
                .find(|p| p.key == key)?;
            if project.catalog_generation == 0 || desktop.remote[&key].loading.is_some() {
                return None;
            }
            assert_eq!(desktop.remote[&key].keys, [chat]);
            assert_eq!(desktop.current, chat);
            Some(())
        })
    });
    let decision = ui_until(cx, "fixture file review", |cx| {
        cx.update(|cx| {
            view.read(cx).chats[&chat]
                .session
                .decision
                .as_ref()
                .map(|(id, _)| *id)
        })
    });
    commands
        .send_blocking(Command::Decide(chat, decision, false))
        .unwrap();
    ui_until(cx, "running turn without a pending review", |cx| {
        cx.update(|cx| {
            let c = &view.read(cx).chats[&chat];
            (c.session.decision.is_none() && c.session.status == Status::Working).then_some(())
        })
    });
    let (mut observer, original) = rt
        .block_on(async { timeout(DEADLINE, observe(&endpoint, &id)).await })
        .unwrap();
    assert!(!original.control.controller);

    // Choose the host-advertised Model default, not Pi's live "off" effort.
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.execute(crate::ui::menus::Op::Effort(chat, None), w, cx)
        })
    })
    .unwrap();
    let after_turn = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| s.send(chat, PromptDelivery::AfterTurn, w, cx))
        })
        .unwrap();
    };
    type_prompt(cx, CONFIRMED);
    after_turn(cx);
    let confirmed_id = ui_until(cx, "acknowledged queue entry on a healthy link", |cx| {
        cx.update(|cx| {
            let c = &view.read(cx).chats[&chat];
            if c.composer.pending.is_some()
                || !c.composer.editor.as_ref()?.read(cx).value().is_empty()
            {
                return None;
            }
            c.session
                .waiting
                .iter()
                .find(|row| row.entry.text == CONFIRMED)
                .map(|row| row.entry.id)
        })
    });
    type_prompt(cx, QUEUED);
    gate.block(true);
    after_turn(cx);
    cx.update(|cx| {
        let c = &view.read(cx).chats[&chat];
        assert_eq!(
            c.composer.pending.as_deref(),
            Some(QUEUED),
            "Desktop declined the queue action: {:?}",
            c.composer.delivery_warning
        );
    });
    let accepted = rt
        .block_on(async { timeout(DEADLINE, pending(&mut observer, vec![])).await })
        .expect("host never queued the ambiguous send");
    let [confirmed, entry] = accepted.as_slice() else {
        panic!("expected two pending host messages: {accepted:?}")
    };
    assert_eq!(
        (confirmed.id, confirmed.text.as_str()),
        (confirmed_id, CONFIRMED)
    );
    assert_eq!(entry.text, QUEUED);
    assert_eq!(entry.delivery, PromptDelivery::AfterTurn);
    let queued_id = entry.id;
    let (warned_chat, reason) = rt
        .block_on(async { timeout(DEADLINE, seen_warning.recv()).await })
        .expect("live driver did not warn about the lost reply")
        .unwrap();
    assert_eq!(warned_chat, chat);
    assert!(warns(Some(&reason)));
    ui_until(cx, "offline mount before restoring traffic", |cx| {
        cx.update(|cx| (!view.read(cx).remote_online(&key)).then_some(()))
    });
    gate.block(false);
    ui_until(cx, "recovered mount", |cx| {
        cx.update(|cx| view.read(cx).remote_online(&key).then_some(()))
    });
    rt.block_on(async {
        timeout(DEADLINE, async {
            let (mut host_reader, recovered) = observe(&endpoint, &id).await;
            assert!(!recovered.control.controller);
            let entries = pending(&mut host_reader, recovered.submissions).await;
            assert_eq!(
                entries
                    .iter()
                    .map(|s| (s.id, s.text.as_str()))
                    .collect::<Vec<_>>(),
                [(confirmed_id, CONFIRMED), (queued_id, QUEUED)]
            );
        })
        .await
        .expect("host did not retain its accepted queue")
    });
    // Recovery refreshes the project listing, but does not reopen its closed tab.
    ui_until(cx, "refreshed sidebar row", |cx| {
        cx.update(|cx| {
            let s = view.read(cx);
            let c = s.chats.get(&chat)?;
            (s.remote.get(&key)?.models.is_some() && !c.session.info.title.is_empty()).then_some(())
        })
    });
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| s.open_sidebar_session(chat, w, cx))
    })
    .unwrap();
    ui_until(cx, "recovered conversation control", |cx| {
        cx.update(|cx| {
            let c = view.read(cx).chats.get(&chat)?;
            (c.session.connected && c.session.controller).then_some(())
        })
    });
    cx.update(|cx| {
        let c = &view.read(cx).chats[&chat];
        assert!(
            warns(c.composer.delivery_warning.as_deref()),
            "warning after re-open: {:?}",
            c.composer.delivery_warning
        );
        assert_eq!(
            c.composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .as_ref(),
            QUEUED
        );
    });
    ui_until(cx, "recovered transcript", |cx| {
        cx.update(|cx| {
            let chat = view.read(cx).chats.get(&chat)?;
            chat.transcript
                .items
                .iter()
                .any(|item| matches!(item, Item::User(text) if text == FIRST))
                .then_some(())
        })
    });
    let queue_projected = ui_wait(cx, |cx| {
        cx.update(|cx| {
            let chat = view.read(cx).chats.get(&chat)?;
            matches!(chat.session.waiting.as_slice(), [first, row] if first.entry.id == confirmed_id && row.entry.id == queued_id && row.entry.text == QUEUED).then_some(())
        })
    }).is_some();
    // Exercise recovered control even if the queue row was missing, without resending.
    cx.update(|cx| {
        assert!(view.read(cx).row_action(chat) == Some(crate::desktop::RowAction::Stop))
    });
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.run_row_action(chat, crate::desktop::RowAction::Stop, w, cx)
        })
    })
    .unwrap();
    ui_until(cx, "stop settlement", |cx| {
        cx.update(|cx| {
            let c = &view.read(cx).chats[&chat];
            (!c.session.stopping
                && c.session.waiting.is_empty()
                && c.session.status != Status::Working)
                .then_some(())
        })
    });
    commands.close();
    drop(manager);
    rt.block_on(async {
        timeout(DEADLINE, async {
            visiting.close().await;
            host.close().await;
            use e_server::storage::{ConversationId, RecordContent, Watermark};
            let disk = e_agent_store::offline::Inspection::new(Some(endpoint.state_dir().into()))
                .history(ConversationId::parse(&id).unwrap())
                .await
                .unwrap()
                .page(Watermark::default())
                .await
                .unwrap();
            assert_eq!(
                disk.records
                    .iter()
                    .filter_map(|(_, record)| match &record.content {
                        RecordContent::User { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                [FIRST]
            );
        })
        .await
    })
    .unwrap();
    assert!(
        queue_projected,
        "Desktop did not display the recovered host queue entry"
    );
}
