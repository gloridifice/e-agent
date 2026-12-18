use super::*;
use e_client::{
    devices::{Devices, ProjectView, VisitorView},
    directory::WorkspaceKey,
};
use e_runtime::host_catalog::{Conversation, ConversationPage, Models, Workspace, WorkspaceId};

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
    let route = Route {
        backend: BackendId::Codex,
        model: None,
    };
    let list = || Event::RemoteList {
        workspace: ws.clone(),
        append: false,
        result: Ok((
            ConversationPage {
                conversations: vec![Conversation {
                    id: id.clone(),
                    title: "remote title".into(),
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
    cx.update(|cx| {
        app.view
            .update(cx, |s, cx| s.open_remote_project(ws.clone(), cx))
    });
    assert!(matches!(app.rx.try_recv(), Ok(Command::RemoteList(w, None)) if w == ws));
    app.tx.try_send(list()).unwrap();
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
                let key = s
                    .chats
                    .keys()
                    .copied()
                    .find(|&k| s.title(k) == "remote title")
                    .unwrap();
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
                title: "remote title".into(),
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
    let saved = crate::settings::Saved::load(&app._dir.path().join("layout.json")).unwrap();
    assert!(saved.tabs.contains_key(&app.k) && !saved.tabs.contains_key(&key));
    assert!(saved.attachment_receipts.is_empty() && !saved.preview.contains_key(&id));
    let online = devices.clone();
    devices.projects[0].path = None;
    devices.projects[0].reconnecting = true;
    app.tx.try_send(Event::Devices(Box::new(devices))).unwrap();
    app.tx.try_send(list()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.chats.contains_key(&key) && !s.history.contains(&key));
        assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&key)));
        assert!(s.chats.keys().any(|&k| s.title(k) == "local title"));
    });
    app.tx.try_send(Event::Devices(Box::new(online))).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        let chat = &s.chats[&key];
        assert!(!chat.session.controller);
        assert_eq!(
            chat.composer.editor.as_ref().unwrap().read(cx).value(),
            "read this"
        );
    });
    assert!(matches!(app.rx.try_recv(), Ok(Command::RemoteList(w, None)) if w == ws));
    assert!(app.rx.is_empty());
    app.tx.try_send(Event::Devices(Box::default())).unwrap();
    app.tx.try_send(list()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.chats.values().any(|c| c.remote.is_some()));
        assert!(s.chats.keys().any(|&k| s.title(k) == "local title"));
    });
}
