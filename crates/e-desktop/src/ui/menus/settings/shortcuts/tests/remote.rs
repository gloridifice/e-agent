use super::*;
use e_client::{
    devices::{Devices, ProjectView, VisitorView},
    directory::WorkspaceKey,
};
use e_runtime::host_catalog::{Conversation, ConversationPage, Models, Workspace, WorkspaceId};

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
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
        let tool = e_native_ui::components::action::SIDEBAR_TOOL_SIZE;
        // Statistics, history and add-folder follow the globe on hover.
        gpui::point(
            list.right() - inset - tool * 3.5,
            list.top() - px(crate::ui::PROJECT_HEADER + 15.),
        )
    });
    window.simulate_mouse_move(point, None, Default::default());
    window.run_until_parked();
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

fn visitor_request(app: &OpenDesktop, id: u64, cx: &mut TestAppContext) {
    use e_runtime::remote::{Consent, Peer};
    let mut devices = Devices::default();
    devices.host.pending.push(Consent {
        request: id,
        peer: Peer {
            name: "Visitor".into(),
            fingerprint: "a".repeat(64),
        },
        remember: true,
    });
    app.tx.try_send(Event::Devices(Box::new(devices))).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn visitor_review_notifies_once_in_background_without_activating(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| {
        cx.set_app_identity("e-desktop", "e Desktop");
        app.view.update(cx, |s, _| s.demo = false);
    });
    visitor_request(&app, 1, cx);
    visitor_request(&app, 1, cx);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].actions.is_empty());
    assert!(
        !cx.update_window(app.handle, |_, w, _| w.is_window_active())
            .unwrap()
    );
    app.tx.try_send(Event::Devices(Box::default())).unwrap();
    cx.run_until_parked();
    assert!(cx.delivered_system_notifications().is_empty());
    cx.update_window(app.handle, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    visitor_request(&app, 2, cx);
    assert_eq!(cx.shown_system_notifications().len(), 1);
}

#[gpui::test]
fn visitor_review_does_not_accept_typing_or_reuse_a_stale_decision(cx: &mut TestAppContext) {
    use e_client::devices::DeviceCommand;
    use e_runtime::remote::HostCommand;

    let app = open_desktop(cx);
    let decision = || {
        std::iter::from_fn(|| app.rx.try_recv().ok()).find_map(|cmd| match cmd {
            Command::Device(DeviceCommand::Host(command)) => Some(command),
            _ => None,
        })
    };
    visitor_request(&app, 10, cx);
    press(app.handle, cx, "enter", true);
    press(app.handle, cx, "space", false);
    assert!(decision().is_none());
    press(app.handle, cx, "escape", true);
    visitor_request(&app, 10, cx);
    press(app.handle, cx, "escape", false);
    assert!(matches!(
        decision(),
        Some(HostCommand::Decide {
            request: 10,
            allow: false
        })
    ));
    assert!(decision().is_none());
    visitor_request(&app, 11, cx);
    press(app.handle, cx, "escape", false);
    assert!(matches!(
        decision(),
        Some(HostCommand::Decide {
            request: 11,
            allow: false
        })
    ));
}

#[gpui::test]
fn visitor_review_requires_separate_confirmation_to_block(cx: &mut TestAppContext) {
    use e_client::devices::DeviceCommand;
    use e_runtime::remote::{BlockTarget, HostCommand};

    let app = open_desktop(cx);
    visitor_request(&app, 20, cx);
    let start_block = |cx: &mut TestAppContext| {
        press(app.handle, cx, "tab", false);
        press(app.handle, cx, "tab", false);
        press(app.handle, cx, "enter", true);
    };
    start_block(cx);
    press(app.handle, cx, "enter", false);
    press(app.handle, cx, "escape", true);
    assert!(app.rx.is_empty());
    start_block(cx);
    visitor_request(&app, 21, cx);
    start_block(cx);
    assert!(app.rx.is_empty());
    for _ in 0..3 {
        press(app.handle, cx, "tab", false);
    }
    press(app.handle, cx, "enter", true);
    assert!(matches!(
        app.rx.try_recv(),
        Ok(Command::Device(DeviceCommand::Host(HostCommand::Block {
            target: BlockTarget::Request(21)
        })))
    ));
    assert!(app.rx.is_empty());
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
fn remote_workspace_markdown_and_table_links_are_copy_only_for_local_files(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let path = app._dir.path().join("viewer-only.html");
    std::fs::write(&path, "not a host resource").unwrap();
    let url = url::Url::from_file_path(path).unwrap();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        app.view.update(cx, |s, _| {
            s.chats.get_mut(&app.k).unwrap().remote = Some(WorkspaceKey {
                server: "1".repeat(64).parse().unwrap(),
                workspace: "project".into(),
            });
        });
    });
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    for (origin, answer) in [
        (
            TranscriptOrigin::Live,
            crate::port::Answer::streaming(format!("~~reply~~ [page]({url})")),
        ),
        (
            TranscriptOrigin::History,
            format!("~~history~~\n\n| title |\n| --- |\n| [page]({url}) |").into(),
        ),
    ] {
        app.tx
            .try_send(snapshot(app.k, vec![Item::Answer(answer)], false, origin))
            .unwrap();
        window.run_until_parked();
        let point = window.update(|w, _| {
            let marks = w.painted_underlines();
            assert!(marks.len() >= 2, "expected rendered strike and link");
            let link = marks.last().unwrap().bounds.center();
            gpui::point(
                px(link.x.0 / w.scale_factor()),
                px(link.y.0 / w.scale_factor() - 4.),
            )
        });
        window.simulate_mouse_move(point, None, Default::default());
        window.simulate_click(point, Default::default());
        window.run_until_parked();
        assert!(window.opened_url().is_none());
        window.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
        window.simulate_mouse_up(point, gpui::MouseButton::Right, Default::default());
        window.run_until_parked();
        assert_eq!(
            window
                .read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(url.as_str())
        );
    }
}

#[gpui::test]
fn remote_preview_refreshes_and_copies_only_the_current_projection(cx: &mut TestAppContext) {
    use crate::port::{Media, ResourceRequest, ToolDetail};
    use e_runtime::remote_resources::{Occurrence, ResourceKind};
    let app = open_desktop(cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        app.view.update(cx, |s, _| {
            s.chats.get_mut(&app.k).unwrap().remote = Some(WorkspaceKey {
                server: "1".repeat(64).parse().unwrap(),
                workspace: "project".into(),
            });
        });
    });
    let (tx, mut requests) = tokio::sync::mpsc::channel(4);
    app.tx
        .try_send(Event::RemoteMedia(app.k, Media(tx)))
        .unwrap();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let mut driver = Driver::default();
    let key = driver.scope.history(1);
    for revision in 1..=3 {
        let item = Item::Tool {
            label: "command".into(),
            detail: ToolDetail {
                raw: "not a copy source".into(),
                remote: Some(Occurrence::History(1)),
                succeeded: revision > 1,
                ..Default::default()
            },
            timing: Default::default(),
            snapshot: None,
        };
        let batch = driver.publisher.publish(
            driver.scope.view(),
            [(&key, revision, &item)].into_iter(),
            TranscriptOrigin::Live,
            false,
            None,
            false,
        );
        app.tx.try_send(Event::Transcript(app.k, batch)).unwrap();
        window.run_until_parked();
        let ResourceRequest::Read {
            kind: ResourceKind::Preview,
            occurrence: Occurrence::History(1),
            reply,
        } = requests.try_recv().expect("Preview refresh")
        else {
            panic!("not a Preview")
        };
        let inspection = match revision {
            1 => {
                serde_json::json!({"Available":{"sections":[["Command","echo hello"]],"truncated":false}})
            }
            2 => {
                serde_json::json!({"Available":{"sections":[["Command","echo hello"],["Terminal","hello"]],"truncated":false}})
            }
            _ => serde_json::json!("Protected"),
        };
        reply.send(serde_json::to_vec(&serde_json::json!({"name":"bash", "primary":{"Named":{"tool":"bash", "server":null}}, "secondary":null, "inspection":inspection})).unwrap()).unwrap();
        window.run_until_parked();
        let point = window.update(|_, cx| {
            app.view.read(cx).chats[&app.k]
                .preview
                .detail
                .bounds()
                .center()
        });
        window.write_to_clipboard(gpui::ClipboardItem::new_string("unchanged".into()));
        window.simulate_mouse_move(point, None, Default::default());
        window.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
        window.simulate_mouse_up(point, gpui::MouseButton::Right, Default::default());
        window.run_until_parked();
        if revision != 3 {
            window.simulate_keystrokes("enter");
        } else {
            assert!(window.update(|_, cx| app.view.read(cx).context_menu.is_none()));
        }
        let expected = match revision {
            1 => "echo hello",
            2 => "echo hello\nhello",
            _ => "unchanged",
        };
        assert_eq!(
            window
                .read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(expected)
        );
    }
}

#[cfg(debug_assertions)]
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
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
    let resources = |requests: &mut tokio::sync::mpsc::Receiver<ResourceRequest>| {
        let mut tile = None;
        let mut preview = None;
        while let Ok(request) = requests.try_recv() {
            let ResourceRequest::Read {
                occurrence: Occurrence::History(1),
                kind,
                reply,
            } = request
            else {
                panic!("unexpected resource")
            };
            match kind {
                ResourceKind::ThumbnailPng => tile = Some(reply),
                ResourceKind::Preview => preview = Some(reply),
                _ => panic!("full image before click"),
            }
        }
        (
            tile.expect("thumbnail"),
            preview.expect("automatic Preview"),
        )
    };
    let mut pending = Vec::new();
    for _ in 0..2 {
        let (tx, mut requests) = tokio::sync::mpsc::channel(4);
        app.tx
            .try_send(Event::RemoteMedia(app.k, Media(tx)))
            .unwrap();
        cx.run_until_parked();
        let (tile, preview) = resources(&mut requests);
        pending.push((requests, tile, preview));
    }
    assert!(pending[0].1.is_closed(), "old download still owns the tile");
    assert!(!pending[1].1.is_closed());
    assert!(pending[0].2.is_closed(), "retired Preview still active");
    assert!(!pending[1].2.is_closed());
    #[cfg(debug_assertions)]
    {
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
        let (mut old, tile, _preview) = pending.pop().unwrap();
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
        let (reply, _fresh_preview) = resources(&mut fresh);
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
#[cfg(debug_assertions)]
fn remote_reply_images_use_only_the_matching_host_read(cx: &mut TestAppContext) {
    use crate::port::{Media, ResourceRequest, ToolDetail};
    use e_runtime::remote_resources::{Occurrence, ResourceKind};
    let app = open_desktop(cx);
    let ws = WorkspaceKey {
        server: "1".repeat(64).parse().unwrap(),
        workspace: "project".into(),
    };
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        app.view.update(cx, |s, _| {
            s.devices.data = mounted(&ws, "C:\\host".into());
            s.chats.get_mut(&app.k).unwrap().remote = Some(ws);
        });
    });
    let local = app._dir.path().join("different");
    std::fs::create_dir(&local).unwrap();
    std::fs::write(local.join("a b.png"), png(20, 100)).unwrap();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    for (origin, occurrence, body) in [
        (
            TranscriptOrigin::Live,
            Occurrence::Timeline {
                sequence: Some(7),
                activity: "read".into(),
            },
            "![demo](images/a%20b.png)",
        ),
        (
            TranscriptOrigin::History,
            Occurrence::History(8),
            "[label](<C:/host/images/a b.png>)",
        ),
        (
            TranscriptOrigin::History,
            Occurrence::History(9),
            "![other](different/a%20b.png)",
        ),
    ] {
        let tool = Item::Tool {
            label: "Image".into(),
            detail: ToolDetail {
                remote: Some(occurrence.clone()),
                succeeded: true,
                ..Default::default()
            },
            timing: Default::default(),
            snapshot: None,
        };
        let (tx, mut requests) = tokio::sync::mpsc::channel(8);
        app.tx
            .try_send(snapshot(
                app.k,
                vec![tool, Item::Answer(body.into())],
                false,
                origin,
            ))
            .unwrap();
        app.tx
            .try_send(Event::RemoteMedia(app.k, Media(tx)))
            .unwrap();
        window.run_until_parked();
        // Leave the activity tile unavailable so only the Markdown tile can receive clicks.
        while let Ok(ResourceRequest::Read {
            occurrence: id,
            kind,
            reply,
        }) = requests.try_recv()
        {
            assert_eq!(id, occurrence);
            if kind == ResourceKind::Preview {
                let path = r"C:\host\images\a b.png";
                let preview = serde_json::json!({
                    "name":"read", "primary":{"Location":{"path":path,"lines":null}},
                    "secondary":null,
                    "inspection":{"Available":{"sections":[["Path",path]],"truncated":false}}
                });
                let _ = reply.send(serde_json::to_vec(&preview).unwrap());
            } else {
                assert_eq!(kind, ResourceKind::ThumbnailPng);
            }
        }
        window.run_until_parked();
        if body.contains("different") {
            assert!(requests.is_empty());
            assert!(window.debug_bounds("gallery-image").is_none());
            continue;
        }
        let mut respond = |kind, bytes| {
            let ResourceRequest::Read {
                occurrence: id,
                kind: actual,
                reply,
            } = requests.try_recv().expect("reply image request")
            else {
                panic!()
            };
            assert_eq!((id, actual), (occurrence.clone(), kind));
            reply.send(bytes).unwrap();
        };
        respond(ResourceKind::ThumbnailPng, png(120, 40));
        window.run_until_parked();
        let tile = window.debug_bounds("gallery-image").unwrap();
        assert!((tile.size.width / tile.size.height - 3.).abs() < 0.01);
        window.update(|_, cx| {
            assert_eq!(
                crate::content::text(&app.view.read(cx).chats[&app.k].transcript.items[1]),
                body
            )
        });
        let copy = tile.top_right() + gpui::point(-px(17.), px(17.));
        window.simulate_mouse_move(copy, None, Default::default());
        window.run_until_parked();
        window.simulate_click(copy, Default::default());
        window.run_until_parked();
        respond(ResourceKind::ImagePng, png(600, 200));
        window.run_until_parked();
        let clipboard = window.read_from_clipboard().unwrap();
        let [gpui::ClipboardEntry::Image(image)] = clipboard.entries.as_slice() else {
            panic!("expected an image")
        };
        assert_eq!(image::load_from_memory(image.bytes()).unwrap().width(), 600);
        window.simulate_mouse_move(tile.center(), None, Default::default());
        window.simulate_click(tile.center(), Default::default());
        window.run_until_parked();
        respond(ResourceKind::ImagePng, png(600, 200));
        window.run_until_parked();
        assert!(window.debug_bounds("viewer-image").is_some());
        drop(requests);
        window.update(|_, cx| app.view.update(cx, |_, cx| cx.notify()));
        window.run_until_parked();
        assert!(window.debug_bounds("viewer-image").is_none());
    }
}

fn mounted(ws: &WorkspaceKey, path: String) -> Devices {
    let mut devices = Devices::default();
    devices.projects.push(ProjectView {
        catalog_generation: 0,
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
    devices
}

#[gpui::test]
fn remote_workspace_sidebar_inherits_until_minus_or_search_restore(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let ws = WorkspaceKey {
        server: "1".repeat(64).parse().unwrap(),
        workspace: "opaque-workspace".into(),
    };
    let visitor = mounted(&ws, "/host/private-project".into());
    app.tx
        .try_send(Event::Devices(Box::new(visitor.clone())))
        .unwrap();
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let (list, h) = window.update(|w, cx| {
        (
            app.view.read(cx).project_scroll.bounds(),
            crate::ui::effects::row_height(w),
        )
    });
    let header =
        list.top() + px(2. * crate::ui::project_gap(1.) + crate::ui::PROJECT_HEADER * 1.5 + h);
    let session = header + px((crate::ui::PROJECT_HEADER + h) / 2.);
    let click = |window: &mut gpui::VisualTestContext, p| {
        window.simulate_mouse_move(p, None, Default::default());
        window.run_until_parked();
        window.simulate_click(p, Default::default());
        window.run_until_parked();
    };
    let folder = gpui::point(list.left() + px(70.), header);
    click(&mut window, folder);
    let route = Route {
        backend: BackendId::Codex,
        model: None,
    };
    let row = |id: &str, hidden| Conversation {
        id: id.repeat(32),
        title: format!("nebula-{id}"),
        activity_unix_ms: None,
        hidden,
    };
    let page = |window: &mut gpui::VisualTestContext, conversations, append: bool, more: bool| {
        let Command::RemoteList(workspace, cursor, request) =
            app.rx.try_recv().expect("catalog request")
        else {
            panic!("expected listing")
        };
        assert_eq!(workspace, ws);
        assert_eq!(cursor.is_some(), append);
        app.tx
            .try_send(Event::RemoteList {
                workspace,
                request,
                result: Ok((
                    ConversationPage {
                        conversations,
                        next: more.then(|| e_runtime::host_catalog::ConversationCursor {
                            activity_unix_ms: 1,
                            id: "f".repeat(32),
                        }),
                    },
                    Models {
                        startup: Some(route.clone()),
                        choices: vec![],
                    },
                )),
            })
            .unwrap();
        window.run_until_parked();
    };
    page(&mut window, vec![row("a", true)], false, true);
    page(&mut window, vec![row("b", false)], true, false);
    let keys = |window: &mut gpui::VisualTestContext, query: &str| {
        window.update(|_, cx| app.view.read(cx).remote_keys(&visitor.projects[0], query))
    };
    let visible = keys(&mut window, "");
    assert_eq!(visible, keys(&mut window, "nebula-b"));
    assert_eq!(visible.len(), 1);
    let settle = gpui::point(list.right() - px(28.), session);
    click(&mut window, settle);
    assert!(
        keys(&mut window, "").is_empty(),
        "hover minus did not hide idle row"
    );
    assert!(app.rx.is_empty(), "hiding unopened history must not attach");
    let search = |window: &mut gpui::VisualTestContext, value: &'static str| {
        window.update(|w, cx| {
            app.view.update(cx, |s, cx| {
                s.search.update(cx, |input, cx| {
                    input.set_value(value, w, cx);
                    input.focus(w, cx);
                })
            })
        });
        window.run_until_parked();
    };
    search(&mut window, "nebula-a");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let Command::RemoteAttach { key, existing, .. } = app.rx.try_recv().unwrap() else {
        panic!("search did not restore")
    };
    assert_eq!(existing, Some("a".repeat(32)));
    search(&mut window, "");
    assert_eq!(keys(&mut window, ""), [key]);
    let info = window.update(|_, cx| app.view.read(cx).chats[&key].session.info.clone());
    app.tx.try_send(Event::Attached(key, info)).unwrap();
    app.tx.try_send(Event::Control(key, false)).unwrap();
    app.tx.try_send(Event::State(key, Status::Working)).unwrap();
    window.run_until_parked();
    click(&mut window, settle);
    assert!(app.rx.is_empty(), "observer interrupted work");
    app.tx.try_send(Event::Control(key, true)).unwrap();
    window.run_until_parked();
    click(&mut window, settle);
    assert!(matches!(app.rx.try_recv(), Ok(Command::StopAll(k)) if k == key));
    click(&mut window, settle);
    assert!(app.rx.is_empty());
    app.tx.try_send(Event::State(key, Status::Idle)).unwrap();
    window.run_until_parked();
    window.update(|w, cx| app.view.update(cx, |s, cx| s.request_close(key, w, cx)));
    assert_eq!(keys(&mut window, ""), [key]);
    let mut changed = visitor.clone();
    changed.projects[0].catalog_generation += 1;
    app.tx
        .try_send(Event::Devices(Box::new(changed.clone())))
        .unwrap();
    window.run_until_parked();
    page(
        &mut window,
        vec![row("a", true), row("b", false), row("c", false)],
        false,
        false,
    );
    app.tx.try_send(Event::Devices(Box::new(changed))).unwrap();
    window.run_until_parked();
    assert!(
        app.rx.is_empty(),
        "a catalog update must not open or refetch a conversation"
    );
    assert_eq!(keys(&mut window, "").len(), 2);
    assert!(keys(&mut window, "").contains(&key));
    assert!(!keys(&mut window, "").contains(&visible[0]));
    click(&mut window, gpui::point(folder.x, session + px(h)));
    let Command::RemoteAttach {
        key: active,
        existing,
        ..
    } = app.rx.try_recv().unwrap()
    else {
        panic!("expected normal open")
    };
    assert_eq!(existing, Some("c".repeat(32)));
    let info = window.update(|_, cx| app.view.read(cx).chats[&active].session.info.clone());
    app.tx.try_send(Event::Attached(active, info)).unwrap();
    app.tx
        .try_send(Event::State(active, Status::Working))
        .unwrap();
    window.run_until_parked();
    click(&mut window, folder);
    click(&mut window, folder);
    page(
        &mut window,
        vec![row("a", true), row("b", false), row("c", true)],
        false,
        false,
    );
    assert_eq!(keys(&mut window, ""), [key]);
    assert!(window.update(|_, cx| app.view.read(cx).is_open_chat(active)));
    assert!(
        app.rx.is_empty(),
        "host hide must not stop or detach a live session"
    );
    click(&mut window, gpui::point(settle.x, header));
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::RemoteAttach { workspace, existing: None, route: selected, .. }) if workspace == ws && selected == route)
    );
    window.update(|_, cx| {
        app.view
            .update(cx, |s, cx| s.change_theme(crate::theme::Preset::Light, cx))
    });
    let path = app._dir.path().join("layout.json");
    let saved = crate::settings::Saved::load(&path).unwrap();
    let mut prefs = saved.remote_visibility;
    assert!(!prefs.hidden(&ws, &"a".repeat(32), true));
    assert!(prefs.hidden(&ws, &"b".repeat(32), false));
    assert!(prefs.hidden(&ws, &"c".repeat(32), true));
    assert!(!prefs.hidden(&ws, &"c".repeat(32), false));
    let other_ws = WorkspaceKey {
        workspace: "other".into(),
        ..ws.clone()
    };
    let other_host = WorkspaceKey {
        server: "2".repeat(64).parse().unwrap(),
        ..ws.clone()
    };
    for other in [&other_ws, &other_host] {
        assert!(prefs.hidden(other, &"a".repeat(32), true));
        assert!(!prefs.hidden(other, &"b".repeat(32), false));
    }
    prefs.set(&other_host, &"b".repeat(32), true);
    prefs.forget(&ws.server);
    assert!(prefs.hidden(&ws, &"a".repeat(32), true));
    assert!(!prefs.hidden(&ws, &"b".repeat(32), false));
    assert!(prefs.hidden(&other_host, &"b".repeat(32), false));
    assert!(saved.settled.is_empty() && saved.tabs.contains_key(&app.k));
    let json = std::fs::read_to_string(path).unwrap();
    for marker in [
        "opaque-workspace",
        "nebula-",
        "/host/private-project",
        &"a".repeat(32),
        &"b".repeat(32),
        &"c".repeat(32),
    ] {
        assert!(!json.contains(marker));
    }
}

#[gpui::test]
fn remote_workspace_hidden_history_can_open_without_model_routes(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let ws = WorkspaceKey {
        server: "7".repeat(64).parse().unwrap(),
        workspace: "history".into(),
    };
    let devices = mounted(&ws, "/host/history".into());
    app.tx
        .try_send(Event::Devices(Box::new(devices.clone())))
        .unwrap();
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    window.update(|w, cx| {
        app.view.update(cx, |s, cx| {
            s.search.update(cx, |search, cx| search.focus(w, cx))
        });
    });
    window.run_until_parked();
    window.simulate_input("archived answer");
    window.run_until_parked();
    let Command::RemoteList(workspace, None, request) = app.rx.try_recv().unwrap() else {
        panic!("expected online search")
    };
    let id = "e".repeat(32);
    app.tx
        .try_send(Event::RemoteList {
            workspace,
            request,
            result: Ok((
                ConversationPage {
                    conversations: vec![Conversation {
                        id: id.clone(),
                        title: "Archived answer".into(),
                        hidden: true,
                        activity_unix_ms: None,
                    }],
                    next: None,
                },
                Models {
                    startup: None,
                    choices: vec![],
                },
            )),
        })
        .unwrap();
    window.run_until_parked();
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let Command::RemoteAttach { key, existing, .. } =
        app.rx.try_recv().expect("observe hidden result")
    else {
        panic!("not an observation")
    };
    assert_eq!(existing, Some(id));
    window.update(|w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.remote_keys(&devices.projects[0], ""), [key]);
            assert!(!s.new_remote(&ws, None, w, cx));
        })
    });
    assert!(app.rx.is_empty());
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
    let mut devices = mounted(&ws, local.cwd.display().to_string());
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
                    hidden: false,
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
        .try_send(Event::Rejected(
            key,
            body,
            "Upload interrupted".into(),
            crate::notifications::Source::Local,
        ))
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
    let mut attached = false;
    let mut probed = false;
    while let Ok(command) = app.rx.try_recv() {
        match command {
            Command::RemoteBranch(workspace, _) if workspace == twin && !probed => probed = true,
            Command::RemoteAttach {
                workspace,
                existing: Some(chat),
                ..
            } if workspace == twin && chat == id && !attached => attached = true,
            _ => panic!("unexpected request after first host disconnected"),
        }
    }
    assert!(attached && probed);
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
                s.chats[&key].composer.delivery_warning.as_deref(),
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
    app.tx.try_send(Event::Accepted(key, None)).unwrap();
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
