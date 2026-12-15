use super::{BackendId, Command, Desktop, Menu, Route, Status, typography};
use crate::{
    desktop::Startup,
    port::{Event, Item, Session, TranscriptOrigin},
};
use e_frontend::key_mapping::{Action as AppKey, Scope};
use e_runtime::{agent::ModelSelection, prompt_queue::PromptDelivery};
use gpui::{
    AnyWindowHandle, AppContext, Bounds, KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput,
    TestAppContext, WindowBounds, WindowOptions, px, size,
};
use yummy_gpui::kit;

fn press(handle: AnyWindowHandle, cx: &mut TestAppContext, key: &'static str, repeat: bool) {
    cx.update_window(handle, |_, w, cx| {
        let keystroke = Keystroke::parse(key).unwrap();
        w.dispatch_keystroke(keystroke.clone(), cx);
        if repeat {
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: true,
                    prefer_character_input: false,
                }),
                cx,
            );
        }
        w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

struct OpenDesktop {
    _dir: tempfile::TempDir,
    handle: AnyWindowHandle,
    view: gpui::Entity<Desktop>,
    tx: async_channel::Sender<Event>,
    rx: async_channel::Receiver<Command>,
    k: crate::port::Key,
}

fn open_desktop(cx: &mut TestAppContext) -> OpenDesktop {
    let dir = tempfile::tempdir().unwrap();
    let (commands, rx) = async_channel::unbounded();
    let (tx, events) = async_channel::unbounded();
    let cwd = dir.path().to_path_buf();
    let start = Startup {
        demo: true,
        initial: None,
        commands,
        events,
        statuses: Default::default(),
        path: cwd.join("layout.json"),
        cwd: cwd.clone(),
    };
    let (handle, view) = cx.update(|cx| {
        kit::init(cx);
        typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Some(&cwd), cx);
        kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(1200.), px(800.)),
                ))),
                ..Default::default()
            },
            cx,
            |w, cx| cx.new(|cx| Desktop::new(start, vec![], w, cx)),
        )
        .unwrap()
    });
    let route = Route {
        backend: BackendId::Pi,
        model: Some(ModelSelection {
            provider: "local".into(),
            model: "test".into(),
            reasoning_effort: None,
        }),
    };
    let session = Session {
        id: "test".into(),
        cwd,
        title: "Example".into(),
        route: route.clone(),
    };
    tx.try_send(Event::Sessions(vec![session.clone()])).unwrap();
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Command::List)));
    let Command::Attach { key: k, .. } = rx.try_recv().unwrap() else {
        panic!("expected attach")
    };
    for event in [
        Event::Attached(k, session),
        Event::Control(k, true),
        Event::Models(vec![route]),
        Event::State(k, Status::Working),
    ] {
        tx.try_send(event).unwrap();
    }
    cx.run_until_parked();
    OpenDesktop {
        _dir: dir,
        handle,
        view,
        tx,
        rx,
        k,
    }
}

#[gpui::test]
fn unconfigured_dictation_preserves_spaces_and_opens_voice_settings_without_sending(
    cx: &mut TestAppContext,
) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx: _tx,
        rx,
        k,
    } = open_desktop(cx);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.demo = false;
            let editor = s.chats[&k].editor.clone().unwrap();
            editor.update(cx, |e, cx| {
                e.set_value("ab", w, cx);
                e.set_selected_range(1..1, cx);
                e.focus(w, cx);
            });
        })
    })
    .unwrap();
    press(handle, cx, "space", false);
    press(handle, cx, "ctrl-shift-m", true);
    cx.update(|cx| {
        let s = view.read(cx);
        assert_eq!(
            s.chats[&k]
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .as_ref(),
            "a b"
        );
        assert!(matches!(s.menu, Some((Menu::Settings, _))));
        assert_eq!(s.menu_index, 4);
        assert!(rx.is_empty());
    });
}

#[gpui::test]
fn slash_new_preserves_work_then_replaces_idle_tab_in_place(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    let run_new = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| {
                s.activate(k, None, w, cx);
                s.chats[&k]
                    .editor
                    .clone()
                    .unwrap()
                    .update(cx, |e, cx| e.set_value("/new", w, cx));
                s.send(k, PromptDelivery::Asap, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    };
    run_new(cx);
    let Command::Attach {
        key: other, route, ..
    } = rx.try_recv().unwrap()
    else {
        panic!("working tab detached")
    };
    tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    run_new(cx);
    assert!(matches!(rx.try_recv(), Ok(Command::Detach(old)) if old == k));
    let Command::Attach {
        key: fresh,
        route: selected,
        existing: None,
        ..
    } = rx.try_recv().unwrap()
    else {
        panic!("expected a fresh session")
    };
    assert_eq!(selected, route);
    cx.update(|cx| {
        let s = view.read(cx);
        assert_eq!(s.current, fresh);
        assert_eq!(
            s.layout.dock(s.layout.focused()).unwrap().tabs,
            [fresh, other]
        );
        let old = s.chats.iter().find(|(_, c)| c.info.id == "test").unwrap().0;
        assert!(!s.matches(*old, ""));
        assert!(s.matches(*old, "Example"));
    });
}

#[gpui::test]
fn desktop_keyboard_ownership_and_live_editing(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    let editor = cx.update(|cx| view.read(cx).chats[&k].editor.clone().unwrap());
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.set_value("draft", w, cx);
            e.focus(w, cx);
        })
    })
    .unwrap();
    press(handle, cx, "ctrl-shift-l", false);
    cx.update(|cx| assert!(view.read(cx).menu.is_none()));
    for (key, menu) in [
        ("ctrl-l", Menu::Models(k)),
        ("ctrl-e", Menu::Effort(k)),
        ("f1", Menu::Help),
    ] {
        press(handle, cx, key, false);
        cx.update(|cx| assert!(view.read(cx).menu.is_some_and(|(m, _)| m == menu), "{key}"));
        press(handle, cx, "escape", true);
        cx.update(|cx| assert!(view.read(cx).menu.is_none()));
        assert!(rx.is_empty());
    }
    press(handle, cx, "escape", true);
    assert!(matches!(rx.try_recv(),Ok(Command::Interrupt(key)) if key==k));
    assert!(rx.is_empty());
    cx.update_window(handle, |_, w, cx| editor.update(cx, |e, cx| e.focus(w, cx)))
        .unwrap();
    press(handle, cx, "ctrl-enter", true);
    assert!(
        matches!(rx.try_recv(),Ok(Command::Send(key,text,_,PromptDelivery::AfterTurn)) if key==k && text=="draft")
    );
    assert!(rx.is_empty());
    tx.try_send(Event::Accepted(k)).unwrap();
    tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    tx.try_send(Event::Decision(k, Some((7, "Confirm?".into()))))
        .unwrap();
    cx.run_until_parked();
    press(handle, cx, "escape", false);
    press(handle, cx, "enter", false);
    assert!(rx.is_empty());
    tx.try_send(Event::Decision(k, None)).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.focus(w, cx);
            e.set_value("a", w, cx);
            e.set_selected_range(1..1, cx);
        })
    })
    .unwrap();
    press(handle, cx, "shift-enter", false);
    press(handle, cx, "escape", false);
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "a\n"));
    assert!(rx.is_empty());
    press(handle, cx, "ctrl-enter", false);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Send(_, _, _, PromptDelivery::Asap))
    ));
    tx.try_send(Event::Accepted(k)).unwrap();
    cx.run_until_parked();
    press(handle, cx, "ctrl-,", false);
    press(handle, cx, "shift-tab", false);
    press(handle, cx, "shift-tab", false);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert!(s.menu.is_some_and(|(m, _)| m == Menu::Settings));
            assert_eq!(s.menu_index, 3);
            s.key_filter
                .update(cx, |e, cx| e.set_value("print_help", w, cx));
            s.record_key((Scope::Global, AppKey::PrintHelp), Some(0), w, cx);
        })
    })
    .unwrap();
    press(handle, cx, "ctrl-n", false);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert!(s.shortcuts.error.is_some() && !s.shortcuts.dirty());
            assert!(s.menu.is_some_and(|(m, _)| m == Menu::Settings));
            s.record_key((Scope::Global, AppKey::PrintHelp), Some(0), w, cx);
        })
    })
    .unwrap();
    press(handle, cx, "f2", false);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| s.save_shortcuts(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    press(handle, cx, "escape", false);
    press(handle, cx, "f1", false);
    cx.update(|cx| assert!(view.read(cx).menu.is_none()));
    press(handle, cx, "f2", false);
    cx.update(|cx| assert!(view.read(cx).menu.is_some_and(|(m, _)| m == Menu::Help)));
    press(handle, cx, "escape", false);
    for count in [24, 90] {
        let rows = (0..count)
            .map(|i| Item::User(format!("Row {i}\nwith some additional text")))
            .collect();
        tx.try_send(Event::Transcript(k, rows, false, TranscriptOrigin::History))
            .unwrap();
        cx.run_until_parked();
        press(handle, cx, "pageup", false);
        cx.update(|cx| {
            let chat = &view.read(cx).chats[&k];
            assert!(!chat.at_end(), "rows: {count}");
            if let Some(list) = &chat.list {
                assert_eq!(list.item_is_below_viewport(chat.rows.len()), Some(true));
                assert!(
                    list.logical_scroll_top().item_ix > 0,
                    "page up skipped unmeasured rows"
                );
                let distance = px(chat.bottom_gap());
                let height = list.viewport_bounds().size.height;
                assert!(
                    distance > height * 0.75 && distance < height,
                    "{distance:?} / {height:?}"
                );
            } else {
                let input = chat.editor.as_ref().unwrap().read(cx).input_bounds();
                assert!(
                    input.top() >= chat.scroll.bounds().bottom(),
                    "composer pinned after PageUp"
                );
            }
        });
        press(handle, cx, "ctrl-home", false);
        let offset = |cx: &mut gpui::App| {
            let c = &view.read(cx).chats[&k];
            c.list.as_ref().map_or_else(
                || c.scroll.offset().y,
                |list| list.scroll_px_offset_for_scrollbar().y,
            )
        };
        assert_eq!(cx.update(offset), px(0.));
        press(handle, cx, "pagedown", false);
        assert!(cx.update(offset) < px(0.), "rows: {count}");
        press(handle, cx, "ctrl-end", false);
        cx.update(|cx| {
            let chat = &view.read(cx).chats[&k];
            assert!(chat.at_end());
            let viewport = chat
                .list
                .as_ref()
                .map_or_else(|| chat.scroll.bounds(), |list| list.viewport_bounds());
            let input = chat.editor.as_ref().unwrap().read(cx).input_bounds();
            assert!(
                viewport.contains(&input.center()),
                "composer missing at end: {count}, {input:?} / {viewport:?}"
            );
        });
    }

    tx.try_send(Event::Transcript(
        k,
        vec![
            Item::Thinking("Preview heading\n\nOnly preview text. ".repeat(4)),
            Item::Answer("Transcript only.\n\n".repeat(12)),
        ],
        false,
        TranscriptOrigin::History,
    ))
    .unwrap();
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(handle, cx);
    let bounds = window.update(|_, cx| view.read(cx).chats[&k].detail.bounds());
    let start = bounds.origin + gpui::point(px(30.), px(30.));
    let blank = bounds.bottom_left() + gpui::point(px(30.), -px(20.));
    let left = window.update(|_, cx| view.read(cx).chats[&k].scroll.bounds());
    let reply = (50..340)
        .step_by(12)
        .find_map(|y| {
            let p = left.origin + gpui::point(px(75.), px(y as f32));
            window.simulate_mouse_move(p, None, Default::default());
            window
                .update(|w, cx| kit::base::TextSelection::is_selectable_at(p, w, cx))
                .then_some(p)
        })
        .expect("selectable answer");
    let mut copy_drag = |from, to| {
        window.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        window.simulate_mouse_move(from, None, Default::default());
        window.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_move(from, None, Default::default());
        window.simulate_keystrokes("ctrl-c");
        window
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    for end in [blank, reply + gpui::point(px(0.), px(150.))] {
        let copied = copy_drag(start, end);
        assert!(
            copied.contains("preview text") && !copied.contains("Transcript"),
            "{copied:?}"
        );
    }
    let copied = copy_drag(reply, blank);
    assert!(
        copied.contains("Transcript") && !copied.contains("preview text"),
        "{copied:?}, {left:?}"
    );
}
