use super::*;
use e_client::{
    devices::{Devices, ProjectView, VisitorView},
    directory::WorkspaceKey,
};
use e_runtime::host_catalog::{Conversation, ConversationPage, Models, Workspace, WorkspaceId};

#[cfg(any(windows, target_os = "macos"))]
#[gpui::test]
fn live_projects_device_entry_starts_discovery_only_in_enabled_builds(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let app = open_desktop(cx);
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.demo = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let point = window.update(|_, cx| {
        let list = app.view.read(cx).project_scroll.bounds();
        let inset = crate::ui::action_inset(crate::theme::radius(cx));
        let tool = e_desktop::components::action::SIDEBAR_TOOL_SIZE;
        gpui::point(
            list.right() - inset - tool * 1.5,
            list.top() - px(crate::ui::PROJECT_HEADER + 15.),
        )
    });
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_click(point, Default::default());
    let enabled = cfg!(any(debug_assertions, feature = "device-entry"));
    assert_eq!(
        window.update(|_, cx| app.view.read(cx).devices.open()),
        enabled
    );
    assert_eq!(
        std::iter::from_fn(|| app.rx.try_recv().ok()).any(|command| matches!(
            command,
            Command::Device(e_client::devices::DeviceCommand::Discover)
        )),
        enabled
    );
}

#[gpui::test]
fn remote_workspace_pastes_do_not_create_scratch_files(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let text = "private remote clipboard".repeat(300);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(8, 8)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    for item in [
        gpui::ClipboardItem::new_string(text.clone()),
        gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png.into_inner(),
        )),
    ] {
        cx.update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let chat = s.chats.get_mut(&app.k).unwrap();
                chat.remote = Some(WorkspaceKey {
                    server: "1".repeat(64).parse().unwrap(),
                    workspace: "project".into(),
                });
                chat.composer
                    .editor
                    .as_ref()
                    .unwrap()
                    .update(cx, |e, cx| e.focus(w, cx));
                cx.write_to_clipboard(item);
                s.paste_attachment(app.k, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update(|cx| {
        let s = app.view.read(cx);
        let draft = &s.chats[&app.k].composer.attachments;
        assert_eq!(draft.files.len(), 2);
        let mut files = draft.files.values().map(|file| {
            let file = file.as_ref().unwrap();
            let e_runtime::remote_resources::UploadSource::Bytes(bytes) = file.upload_source()
            else {
                panic!("paste backed by scratch file: {:?}", file.path);
            };
            bytes
        });
        assert_eq!(&*files.next().unwrap(), text.as_bytes());
        assert!(image::load_from_memory(&files.next().unwrap()).is_ok());
        assert!(draft.message("").is_none());
    });
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn remote_workspace_thumbnail_reloads_on_subscription_replacement(cx: &mut TestAppContext) {
    use crate::port::{Media, ResourceRequest, ToolDetail};
    use e_runtime::remote_resources::{Occurrence, ResourceKind};
    let app = open_desktop(cx);
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            s.chats.get_mut(&app.k).unwrap().remote = Some(WorkspaceKey {
                server: "1".repeat(64).parse().unwrap(),
                workspace: "project".into(),
            });
        });
    });
    let item = Item::Tool {
        label: "Image".into(),
        detail: ToolDetail {
            remote: Some(Occurrence::History(1)),
            succeeded: true,
            ..Default::default()
        },
        timing: Default::default(),
        snapshot: None,
    };
    app.tx
        .try_send(snapshot(
            app.k,
            vec![item],
            false,
            TranscriptOrigin::History,
        ))
        .unwrap();
    let mut pending = Vec::new();
    for _ in 0..2 {
        let (tx, mut requests) = tokio::sync::mpsc::channel(4);
        app.tx
            .try_send(Event::RemoteMedia(app.k, Media(tx)))
            .unwrap();
        cx.run_until_parked();
        let ResourceRequest::Read {
            occurrence: Occurrence::History(1),
            kind: ResourceKind::ThumbnailPng,
            reply,
        } = requests.try_recv().expect("fresh thumbnail request")
        else {
            panic!("unexpected resource request")
        };
        pending.push((requests, reply));
    }
    assert!(pending[0].1.is_closed(), "old download still owns the tile");
    assert!(!pending[1].1.is_closed());
    #[cfg(debug_assertions)]
    {
        let png = |width, height| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(width, height)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            bytes.into_inner()
        };
        cx.update(|cx| cx.set_reduce_motion(true));
        let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
        let open =
            |window: &mut gpui::VisualTestContext,
             requests: &mut tokio::sync::mpsc::Receiver<ResourceRequest>| {
                window.run_until_parked();
                let tile = window
                    .debug_bounds("gallery-image")
                    .expect("missing remote image");
                window.simulate_mouse_move(tile.center(), None, Default::default());
                window.simulate_click(tile.center(), Default::default());
                window.run_until_parked();
                let ResourceRequest::Read {
                    occurrence: Occurrence::History(1),
                    kind: ResourceKind::ImagePng,
                    reply,
                } = requests.try_recv().expect("original image request")
                else {
                    panic!("unexpected resource request")
                };
                reply
            };
        let (mut old, tile) = pending.pop().unwrap();
        tile.send(png(80, 40)).unwrap();
        let late = open(&mut window, &mut old);
        let (tx, mut fresh) = tokio::sync::mpsc::channel(4);
        app.tx
            .try_send(Event::RemoteMedia(app.k, Media(tx)))
            .unwrap();
        window.run_until_parked();
        let _ = late.send(png(400, 200));
        window.run_until_parked();
        assert!(
            window.debug_bounds("viewer-image").is_none(),
            "retired image filled the viewer"
        );
        let ResourceRequest::Read {
            kind: ResourceKind::ThumbnailPng,
            reply,
            ..
        } = fresh.try_recv().unwrap()
        else {
            panic!("missing replacement thumbnail")
        };
        reply.send(png(40, 80)).unwrap();
        open(&mut window, &mut fresh).send(png(200, 400)).unwrap();
        window.run_until_parked();
        let displayed = window.debug_bounds("viewer-image").unwrap();
        assert!((displayed.size.height / displayed.size.width - 2.).abs() < 0.01);
        press(app.handle, &mut window, "escape", false);
        assert!(window.debug_bounds("viewer-image").is_none());
    }
}

#[gpui::test]
fn remote_workspace_keeps_colliding_local_session_and_never_expands_upload_paths(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let local = cx.update(|cx| app.view.read(cx).chats[&app.k].session.info.clone());
    let id = "a".repeat(32);
    let ws = WorkspaceKey {
        server: "1".repeat(64).parse().unwrap(),
        workspace: "project".into(),
    };
    let path = local.cwd.display().to_string();
    let mut devices = Devices::default();
    devices.projects.push(ProjectView {
        key: ws.clone(),
        host: "host".into(),
        label: "project".into(),
        path: Some(path.clone()),
        reconnecting: false,
    });
    devices.outgoing.push(VisitorView {
        server: ws.server.clone(),
        name: "host".into(),
        address: "127.0.0.1:1234".parse().unwrap(),
        connected: true,
        reconnecting: false,
        trusted: false,
        available: vec![Workspace {
            id: WorkspaceId(ws.workspace.clone()),
            name: "project".into(),
            path,
        }],
    });
    let twin = WorkspaceKey {
        server: "2".repeat(64).parse().unwrap(),
        workspace: ws.workspace.clone(),
    };
    devices.projects.push(ProjectView {
        key: twin.clone(),
        ..devices.projects[0].clone()
    });
    devices.outgoing.push(VisitorView {
        server: twin.server.clone(),
        address: "127.0.0.1:5678".parse().unwrap(),
        ..devices.outgoing[0].clone()
    });
    let route = Route {
        backend: BackendId::Codex,
        model: None,
    };
    let query = "quasar-724 title";
    let list = |workspace: &WorkspaceKey, request| Event::RemoteList {
        workspace: workspace.clone(),
        request,
        result: Ok((
            ConversationPage {
                conversations: vec![Conversation {
                    id: id.clone(),
                    title: query.into(),
                    activity_unix_ms: None,
                }],
                next: None,
            },
            Models {
                startup: Some(route.clone()),
                choices: vec![],
            },
        )),
    };
    app.tx
        .try_send(Event::Devices(Box::new(devices.clone())))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.search.update(cx, |search, cx| search.focus(w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.simulate_input(app.handle, query);
    cx.run_until_parked();
    let Command::RemoteList(first, None, old) = app.rx.try_recv().unwrap() else {
        panic!("search skipped first folded workspace")
    };
    let Command::RemoteList(second, None, other) = app.rx.try_recv().unwrap() else {
        panic!("search skipped second folded workspace")
    };
    assert_eq!((&first, &second), (&ws, &twin));
    let mut page = list(&twin, other);
    let Event::RemoteList {
        result: Ok((rows, _)),
        ..
    } = &mut page
    else {
        unreachable!()
    };
    rows.conversations[0].title = "unrelated".into();
    rows.conversations[0].id = "f".repeat(32);
    rows.next = Some(e_runtime::host_catalog::ConversationCursor {
        activity_unix_ms: 42,
        id: "f".repeat(32),
    });
    app.tx.try_send(page).unwrap();
    app.tx.try_send(list(&ws, old)).unwrap();
    cx.run_until_parked();
    let Command::RemoteList(more, Some(_), next) = app.rx.try_recv().unwrap() else {
        panic!("search stopped after first page")
    };
    assert_eq!(more, twin);
    app.tx.try_send(list(&twin, next)).unwrap();
    app.tx
        .try_send(Event::Sessions(vec![Session {
            id: id.clone(),
            title: "local title".into(),
            ..local.clone()
        }]))
        .unwrap();
    cx.run_until_parked();
    let key = cx
        .update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let [key] = s.remote_keys(&devices.projects[0], query)[..] else {
                    panic!("expected one matching session on the first host")
                };
                let [other] = s.remote_keys(&devices.projects[1], query)[..] else {
                    panic!("expected one matching session on the second host")
                };
                assert_ne!(key, other);
                assert!(s.chats.keys().any(|&k| s.title(k) == "local title"));
                s.activate(key, None, w, cx);
                key
            })
        })
        .unwrap();
    let Command::RemoteAttach {
        key: attached,
        workspace,
        route: selected,
        existing,
    } = app.rx.try_recv().unwrap()
    else {
        panic!("expected remote attachment")
    };
    assert_eq!(
        (attached, workspace, selected, existing),
        (key, ws.clone(), route.clone(), Some(id.clone()))
    );
    app.tx
        .try_send(Event::Attached(
            key,
            Session {
                id: id.clone(),
                cwd: Default::default(),
                title: query.into(),
                route: route.clone(),
                ..local
            },
        ))
        .unwrap();
    app.tx.try_send(Event::Control(key, true)).unwrap();
    cx.run_until_parked();
    let path = app._dir.path().join("private.txt");
    std::fs::write(&path, "test").unwrap();
    let file = crate::attachments::File::inspect(path, None).unwrap();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.request_close(key, w, cx);
            s.activate(key, None, w, cx);
            let composer = &mut s.chats.get_mut(&key).unwrap().composer;
            composer
                .editor
                .as_ref()
                .unwrap()
                .update(cx, |e, cx| e.set_value("read this", w, cx));
            composer.attachments.files.insert(1, Some(file.clone()));
            s.send(key, PromptDelivery::Asap, w, cx);
            s.change_theme(crate::theme::Preset::Light, cx);
        })
    })
    .unwrap();
    let Command::RemoteSend(sent, body, files, selected, _) = app.rx.try_recv().unwrap() else {
        panic!("expected upload, not a local attachment mapping")
    };
    assert_eq!(
        (sent, body.as_str(), selected),
        (key, "read this", route.clone())
    );
    assert_eq!(files.len(), 1);
    assert!(std::sync::Arc::ptr_eq(&files[0].1, &file));
    app.tx
        .try_send(Event::Rejected(key, body, "Upload interrupted".into()))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.send(key, PromptDelivery::Asap, w, cx));
    })
    .unwrap();
    let Command::RemoteSend(retry, body, files, _, _) = app.rx.try_recv().unwrap() else {
        panic!("failed upload did not retain its draft")
    };
    assert_eq!((retry, body.as_str(), files.len()), (key, "read this", 1));
    assert!(std::sync::Arc::ptr_eq(&files[0].1, &file));
    let saved = crate::settings::Saved::load(&app._dir.path().join("layout.json")).unwrap();
    assert!(saved.tabs.contains_key(&app.k) && !saved.tabs.contains_key(&key));
    assert!(saved.attachment_receipts.is_empty() && !saved.preview.contains_key(&id));
    app.tx
        .try_send(snapshot(
            key,
            vec![Item::User("old body".into())],
            false,
            TranscriptOrigin::History,
        ))
        .unwrap();
    cx.run_until_parked();
    let online = devices.clone();
    devices.projects[0].path = None;
    devices.projects[0].reconnecting = true;
    devices.outgoing[0].connected = false;
    devices.outgoing[0].reconnecting = true;
    app.tx
        .try_send(Event::Devices(Box::new(devices.clone())))
        .unwrap();
    app.tx.try_send(list(&ws, old)).unwrap();
    app.tx
        .try_send(Event::DeliveryUnknown(
            key,
            "Delivery unknown. Do not resend.".into(),
        ))
        .unwrap();
    app.tx
        .try_send(Event::Rejected(
            key,
            body,
            "Delivery unknown. Do not resend.".into(),
        ))
        .unwrap();
    app.tx
        .try_send(Event::Disconnected(key, "worker stopped".into()))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.chats.contains_key(&key) && !s.history.contains(&key));
        assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&key)));
        assert!(s.chats.keys().any(|&k| s.title(k) == "local title"));
    });
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.remote_keys(&devices.projects[0], query).is_empty());
            s.search
                .update(cx, |search, cx| search.set_value(query, w, cx));
        });
    })
    .unwrap();
    press(app.handle, cx, "alt-j", false);
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::RemoteAttach { workspace, existing: Some(chat), .. }) if workspace == twin && chat == id)
    );
    app.tx
        .try_send(Event::Devices(Box::new(online.clone())))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        let chat = &s.chats[&key];
        assert!(
            s.remote_keys(&online.projects[0], query).is_empty(),
            "old title searchable before fresh listing"
        );
        assert!(!chat.session.controller);
        assert!(
            chat.transcript.items.is_empty(),
            "old body restored before snapshot"
        );
        assert_eq!(
            chat.composer.editor.as_ref().unwrap().read(cx).value(),
            "read this"
        );
    });
    let Command::RemoteList(w, None, fresh) = app.rx.try_recv().unwrap() else {
        panic!("expected refresh after reconnect")
    };
    assert_eq!(w, ws);
    app.tx
        .try_send(Event::RemoteList {
            workspace: ws.clone(),
            request: old,
            result: Err("old mount".into()),
        })
        .unwrap();
    let mut refreshed = list(&ws, fresh);
    let Event::RemoteList {
        result: Ok((rows, _)),
        ..
    } = &mut refreshed
    else {
        unreachable!()
    };
    rows.conversations[0].title = "renamed by host".into();
    app.tx.try_send(refreshed).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let page = &app.view.read(cx).remote[&ws];
        assert!(page.error.is_none() && page.models.is_some());
        assert_eq!(app.view.read(cx).title(key), "renamed by host");
    });
    assert!(app.rx.is_empty());
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| s.activate(key, None, w, cx));
    })
    .unwrap();
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::RemoteAttach { workspace, existing: Some(chat), .. }) if workspace == ws && chat == id)
    );
    let info = cx.update(|cx| app.view.read(cx).chats[&key].session.info.clone());
    app.tx.try_send(Event::Attached(key, info)).unwrap();
    app.tx.try_send(Event::Control(key, true)).unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(
                s.chats[&key].session.error.as_deref(),
                Some("Delivery unknown. Do not resend.")
            );
            s.send(key, PromptDelivery::Asap, w, cx);
        });
    })
    .unwrap();
    assert!(matches!(app.rx.try_recv(), Ok(Command::RemoteSend(..))));
    app.tx
        .try_send(Event::Devices(Box::new(devices.clone())))
        .unwrap();
    app.tx.try_send(Event::Accepted(key)).unwrap();
    app.tx.try_send(Event::Devices(Box::new(online))).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let composer = &app.view.read(cx).chats[&key].composer;
        assert!(
            composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
        assert!(composer.attachments.files.is_empty());
    });
    app.tx.try_send(Event::Devices(Box::default())).unwrap();
    app.tx.try_send(list(&ws, fresh)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.chats.values().any(|c| c.remote.is_some()));
        assert!(s.chats.keys().any(|&k| s.title(k) == "local title"));
    });
}
