use super::*;
use crate::desktop::{Desktop, Startup};
use e_runtime::{agent::InteractionEvent, session_client::Advertisement};
use gpui::{AppContext, TestAppContext};
use yummy_gpui::kit;

async fn timeout_reply(owner: &mut session_client::SessionClient, action: Action) {
    timeout(Duration::from_secs(10), async {
        let key = owner.request(Intent::Act(action)).await.unwrap();
        loop {
            let delivery = owner.next().await.unwrap();
            owner.commit(delivery.token).unwrap();
            if delivery.request.as_ref() == Some(&key) {
                assert!(matches!(
                    delivery.message,
                    ServerMessage::Reply { error: None, .. }
                ));
                return;
            }
        }
    })
    .await
    .unwrap();
}

// No hosted inference, OS events or visible windows. Both views run the real live driver.
#[gpui::test]
#[ignore = "requires Python 3 on PATH and a disposable EAGENT_CONFIG_DIR with manual permissions"]
fn unopened_session_activity(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cwd = root.join("project");
    std::fs::create_dir(&cwd).unwrap();
    let exe = root.join("pi.cmd");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../e-client/tests/fixtures/pi.py"
        ),
        root.join("fixture.py"),
    )
    .unwrap();
    std::fs::write(&exe, "@python -I -u \"%~dp0fixture.py\" %*\r\n").unwrap();
    let host_root = root.join("host");
    let visitor_root = root.join("visitor");
    let (service, proxy, local, visitor, key) = rt.block_on(async {
        let service = visitor_service::start(&host_root).await.unwrap();
        let proxy = visitor_service::start(&visitor_root).await.unwrap();
        let local = Driver::start(host_root.clone());
        let guest = Driver::start(visitor_root.clone());
        local
            .send(Device::Host(Host::Register {
                paths: vec![cwd.clone()],
            }))
            .await
            .unwrap();
        local
            .devices(|d| !d.host.projects.is_empty())
            .await
            .unwrap();
        let devices = pair(&local, &guest).await.unwrap();
        let node = &devices.outgoing[0];
        let key = e_client::directory::WorkspaceKey {
            server: node.server.clone(),
            workspace: node.available[0].id.0.clone(),
        };
        (service, proxy, local, guest, key)
    });
    cx.update(|cx| {
        kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
    });
    let open = |cx: &mut TestAppContext, driver: &Driver, path: PathBuf| {
        cx.update(|cx| {
            kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| {
                    Desktop::new(
                        Startup {
                            initial: None,
                            demo: false,
                            commands: driver.tx.clone(),
                            events: driver.events.clone(),
                            statuses: Default::default(),
                            cwd: cwd.clone(),
                            path: path.join("layout.json"),
                        },
                        vec![],
                        w,
                        cx,
                    )
                })
            })
            .unwrap()
        })
    };
    let (window, a) = open(cx, &local, host_root.clone());
    let (remote_window, b) = open(cx, &visitor, visitor_root);
    cx.update(|cx| {
        for view in [&a, &b] {
            view.update(cx, |s, _| {
                s.alerts.configure(crate::desktop::alerts::Mode::Off)
            });
        }
    });
    let wait = |cx: &mut TestAppContext, label: &str, ready: &dyn Fn(&gpui::App) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(16);
        loop {
            cx.run_until_parked();
            if cx.update(|cx| ready(cx)) {
                break;
            }
            assert!(Instant::now() < deadline, "timed out: {label}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    rt.block_on(visitor.send(Device::Attach(key.clone())))
        .unwrap();
    wait(cx, "mount", &|cx| b.read(cx).remote_online(&key));
    cx.update_window(remote_window, |_, _, cx| {
        b.update(cx, |s, cx| s.open_remote_project(key.clone(), cx))
    })
    .unwrap();
    wait(cx, "initial catalog", &|cx| {
        b.read(cx)
            .remote
            .get(&key)
            .is_some_and(|p| p.models.is_some())
    });
    let (mut owner, id, approval) = rt.block_on(async {
        let endpoint = Endpoint::new(&host_root).unwrap();
        let model = ModelSelection {
            provider: "fixture".into(),
            model: "sample".into(),
            reasoning_effort: None,
        };
        let (mut owner, attachment) = session_client::attach(
            endpoint.connect().await.unwrap(),
            AttachTarget::NewPi {
                cwd: Some(cwd.clone()),
                executable: Some(exe),
                route: Some(model.clone()),
                project_approval: None,
            },
            Advertisement::Standard,
        )
        .await
        .unwrap();
        let route = Route {
            backend: BackendId::Pi,
            model: Some(model),
        };
        owner
            .request(Intent::Act(Action::Submit {
                text: "inspect once".into(),
                route,
                delivery: PromptDelivery::AfterTurn,
            }))
            .await
            .unwrap();
        let review = timeout(Duration::from_secs(15), async {
            loop {
                let next = owner.next().await.unwrap();
                owner.commit(next.token).unwrap();
                match next.message {
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                                review: Some(review),
                                ..
                            })),
                        ..
                    } => break review.key,
                    ServerMessage::Update {
                        update: Update::Failure(error),
                        ..
                    }
                    | ServerMessage::Reply {
                        error: Some(error), ..
                    } => panic!("fixture: {error}"),
                    _ => (),
                }
            }
        })
        .await
        .unwrap();
        (owner, attachment.conversation, review)
    });
    let row = |s: &Desktop| {
        s.chats
            .iter()
            .find(|(_, chat)| chat.session.info.id == id)
            .map(|(&k, _)| k)
    };
    wait(cx, "both unopened rows", &|cx| {
        [a.read(cx), b.read(cx)].iter().all(|s| {
            let Some(k) = row(s) else { return false };
            assert_ne!(s.row_status(&s.chats[&k]).0, Status::Idle);
            true
        })
    });
    let check = |s: &Desktop, status| {
        let k = row(s).unwrap();
        let chat = &s.chats[&k];
        assert_eq!(s.row_status(chat).0, status);
        assert!(
            !s.is_open_chat(k)
                && k != s.current
                && !chat.session.connected
                && !chat.session.controller
        );
        assert!(chat.transcript.items.is_empty() && chat.session.waiting.is_empty());
        assert!(s.row_action(k) != Some(crate::desktop::RowAction::Stop));
    };
    wait(cx, "pending approval", &|cx| {
        [a.read(cx), b.read(cx)]
            .iter()
            .all(|s| s.row_status(&s.chats[&row(s).unwrap()]).0 == Status::Blocked)
    });
    cx.update(|cx| {
        for s in [a.read(cx), b.read(cx)] {
            check(s, Status::Blocked);
            let reading = s
                .activity
                .get(s.remote_workspace(row(s).unwrap()), &id)
                .unwrap();
            assert!(reading.decision_pending());
        }
    });
    rt.block_on(timeout_reply(
        &mut owner,
        Action::DecideApproval {
            key: approval,
            decision: ApprovalDecision::Deny,
        },
    ));
    wait(cx, "both working clocks", &|cx| {
        [a.read(cx), b.read(cx)].iter().all(|s| {
            s.row_status(&s.chats[&row(s).unwrap()])
                .1
                .is_some_and(|n| n >= 1)
        })
    });
    cx.update(|cx| {
        for s in [a.read(cx), b.read(cx)] {
            check(s, Status::Working);
            assert!(
                !s.activity
                    .get(s.remote_workspace(row(s).unwrap()), &id)
                    .unwrap()
                    .decision_pending()
            );
        }
    });
    let k = cx.update(|cx| row(a.read(cx)).unwrap());
    cx.update_window(window, |_, w, cx| {
        a.update(cx, |s, cx| s.open_sidebar_session(k, w, cx))
    })
    .unwrap();
    wait(cx, "attached observer", &|cx| {
        a.read(cx).chats[&k].session.status == Status::Working
    });
    cx.update_window(window, |_, w, cx| {
        a.update(cx, |s, cx| {
            assert!(!s.chats[&k].session.controller);
            assert!(s.row_status(&s.chats[&k]).1.unwrap() >= 1);
            s.request_close(k, w, cx);
            assert!(!s.is_open_chat(k));
            assert_eq!(s.row_status(&s.chats[&k]).0, Status::Working);
        })
    })
    .unwrap();
    rt.block_on(visitor.send(Device::Remove(key.clone())))
        .unwrap();
    wait(cx, "unmounted", &|cx| {
        row(b.read(cx)).is_none() && b.read(cx).activity.get(Some(&key), &id).is_none()
    });
    rt.block_on(visitor.send(Device::Attach(key.clone())))
        .unwrap();
    wait(cx, "new mount", &|cx| b.read(cx).remote_online(&key));
    cx.update_window(remote_window, |_, _, cx| {
        b.update(cx, |s, cx| s.open_remote_project(key.clone(), cx))
    })
    .unwrap();
    wait(cx, "recovered row", &|cx| row(b.read(cx)).is_some());
    cx.update(|cx| {
        let s = b.read(cx);
        check(s, Status::Working);
        assert!(s.row_status(&s.chats[&row(s).unwrap()]).1.unwrap() >= 1);
    });
    rt.block_on(timeout_reply(&mut owner, Action::StopAll));
    wait(cx, "interrupted, not unread", &|cx| {
        [a.read(cx), b.read(cx)]
            .iter()
            .all(|s| s.row_status(&s.chats[&row(s).unwrap()]) == (Status::Idle, None))
    });
    drop(owner);
    local.tx.close();
    visitor.tx.close();
    rt.block_on(async {
        proxy.close().await;
        service.close().await;
    });
}
