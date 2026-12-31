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

mod bot_receipts;
mod completion;
mod edit_overview;
mod images;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod lan_delivery;
mod remote;

fn press(handle: AnyWindowHandle, cx: &mut TestAppContext, key: &'static str, repeat: bool) {
    cx.update_window(handle, |_, w, cx| {
        let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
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
        crate::theme::install(Default::default(), Default::default(), cx);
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
        temporary: false,
        bot_created_ms: None,
        worktree_count: 0,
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
        Event::InputMode(k, e_runtime::composer::ComposerMode::FollowUp),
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
fn hiding_hints_reclaims_one_line_without_changing_docks(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let area = |cx: &mut TestAppContext| cx.update(|cx| app.view.read(cx).viewport);
    let initial = area(cx);
    let toggle = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                s.show_key_hints = !s.show_key_hints;
                cx.notify();
            })
        });
        cx.run_until_parked();
    };
    toggle(cx);
    let expanded = area(cx);
    assert_eq!(expanded.h - initial.h, 24.);
    assert_eq!(expanded.w, initial.w);
    toggle(cx);
    assert_eq!(area(cx), initial);
}

#[gpui::test]
fn sidebar_drop_changes_navigation_but_escape_and_cross_project_drops_do_not(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let first = cx.update(|cx| app.view.read(cx).chats[&app.k].session.info.clone());
    let rows = ["second", "third", "other"].map(|id| Session {
        id: id.into(),
        title: id.into(),
        cwd: if id == "other" {
            first.cwd.join(id)
        } else {
            first.cwd.clone()
        },
        ..first.clone()
    });
    app.tx.try_send(Event::Sessions(rows.into())).unwrap();
    cx.run_until_parked();
    let (origin, height) = cx
        .update_window(app.handle, |_, w, cx| {
            (
                app.view.read(cx).project_scroll.bounds().origin,
                crate::ui::effects::row_height(w),
            )
        })
        .unwrap();
    let row =
        |n: f32| origin + gpui::point(px(80.), px(12. + crate::ui::PROJECT_HEADER + height * n));
    let drag = |cx: &mut TestAppContext, to: f32, cancel: bool| {
        let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
        let left = gpui::MouseButton::Left;
        window.simulate_mouse_down(row(2.5), left, Default::default());
        window.simulate_mouse_move(row(to), left, Default::default());
        if cancel {
            window.simulate_keystrokes("escape");
        }
        window.simulate_mouse_up(row(to), left, Default::default());
        cx.run_until_parked();
    };
    drag(cx, 0.1, true);
    drag(cx, 4.9, false);
    drag(cx, 1.1, false);
    assert_eq!(cx.update(|cx| app.view.read(cx).current), app.k);
    assert!(app.rx.is_empty());
    press(app.handle, cx, "alt-j", false);
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(260));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.chats[&s.current].session.info.id, "third");
    });
}

#[gpui::test]
fn navigation_opens_only_the_settled_conversation(cx: &mut TestAppContext) {
    let advance = |cx: &mut TestAppContext, ms| {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    };
    let OpenDesktop {
        handle,
        view,
        tx,
        rx,
        k,
        _dir,
    } = open_desktop(cx);
    let first = cx.update(|cx| view.read(cx).chats[&k].session.info.clone());
    let rows = ["second", "collapsed", "last"].map(|id| Session {
        temporary: false,
        bot_created_ms: None,
        worktree_count: 0,
        id: id.into(),
        cwd: first.cwd.join(id),
        title: id.into(),
        route: first.route.clone(),
    });
    tx.try_send(Event::Sessions(rows.into())).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        view.update(cx, |s, _| {
            s.collapsed.insert(first.cwd.join("collapsed"));
            let side = s
                .layout
                .docks()
                .into_iter()
                .find(|d| d.active == 0)
                .unwrap()
                .id;
            s.layout.toggle_fold(side);
            assert!(s.layout.dock(side).unwrap().folded.is_some());
        })
    });
    press(handle, cx, "alt-j", false);
    cx.update(|cx| {
        assert!(
            view.read(cx)
                .layout
                .docks()
                .iter()
                .any(|d| d.active == 0 && d.folded.is_none())
        )
    });
    advance(cx, 200);
    press(handle, cx, "alt-j", false);
    advance(cx, 249);
    assert_eq!(cx.update(|cx| view.read(cx).current), k);
    assert!(rx.is_empty());
    advance(cx, 1);
    let last = cx.update(|cx| {
        let s = view.read(cx);
        assert_eq!(s.chats[&s.current].session.info.id, "last");
        s.current
    });
    assert!(matches!(rx.try_recv(), Ok(Command::Attach { key, .. }) if key == last));
    press(handle, cx, "alt-k", false);
    press(handle, cx, "escape", false);
    advance(cx, 300);
    assert_eq!(cx.update(|cx| view.read(cx).current), last);
    press(handle, cx, "alt-k", false);
    press(handle, cx, "alt-h", false);
    advance(cx, 250);
    assert_eq!(cx.update(|cx| view.read(cx).current), k);
    press(handle, cx, "alt-l", false);
    advance(cx, 250);
    assert_eq!(cx.update(|cx| view.read(cx).current), last);
    press(handle, cx, "alt-k", true);
    advance(cx, 250);
    assert_eq!(cx.update(|cx| view.read(cx).current), k);
    assert!(rx.is_empty());
}

#[gpui::test]
fn sidebar_reveals_an_offscreen_candidate_before_activation(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let (first, scroll) = cx.update(|cx| {
        cx.set_reduce_motion(true);
        let s = app.view.read(cx);
        (
            s.chats[&app.k].session.info.clone(),
            s.project_scroll.clone(),
        )
    });
    let rows = (1..80)
        .map(|i| Session {
            id: format!("session-{i}"),
            title: format!("Conversation {i}"),
            ..first.clone()
        })
        .collect();
    app.tx.try_send(Event::Sessions(rows)).unwrap();
    cx.run_until_parked();
    let baseline = scroll.max_offset().y;
    let child = |id: &str, command: bool| crate::port::ChildRow {
        waiting: false,
        task: e_runtime::shared_session::ChildTaskStatus {
            group: None,
            watch_target: None,
            task: id.into(),
            label: id.into(),
            backend: BackendId::Pi,
            model: None,
            command_log: command.then(|| "command.log".into()),
            worktree_branch: (!command).then(|| "feature/auth".into()),
            started_unix_ms: 1,
            retrying: false,
            command,
            finished_unix_ms: None,
        },
    };
    app.tx.try_send(Event::WorktreeCount(app.k, 2)).unwrap();
    app.tx
        .try_send(Event::Sessions(vec![
            Session {
                worktree_count: 5,
                id: "session-1".into(),
                ..first.clone()
            },
            first,
        ]))
        .unwrap();
    app.tx
        .try_send(Event::Children(
            app.k,
            vec![child("R", false), child("cmd", true)],
        ))
        .unwrap();
    cx.run_until_parked();
    assert!(scroll.max_offset().y > baseline);
    cx.update(|cx| {
        let chats = &app.view.read(cx).chats;
        assert_eq!(
            chats[&app.k].session.info.worktree_count, 2,
            "live counts win over inspection"
        );
        let closed = chats
            .values()
            .find(|chat| chat.session.info.id == "session-1")
            .unwrap();
        assert_eq!(closed.session.info.worktree_count, 5);
    });
    app.tx
        .try_send(Event::Children(app.k, vec![child("cmd", true)]))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        scroll.max_offset().y,
        baseline,
        "only live agents occupy sidebar rows"
    );
    scroll.set_offset(-scroll.max_offset());
    app.view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let viewport = scroll.bounds();
    assert!(-scroll.offset().y > viewport.size.height);
    press(app.handle, cx, "alt-j", false);
    assert!(-scroll.offset().y < viewport.size.height);
    assert!(app.rx.is_empty());
    // The candidate is now the top row. A pointer press cancels delayed activation.
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let point = viewport.origin + gpui::point(px(80.), px(10.));
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_click(point, Default::default());
    window.update(|_, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.chats[&s.current].session.info.id, "session-1");
    });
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
            s.voice.config.adapter = crate::voice::Adapter::Whisper;
            let editor = s.chats[&k].composer.editor.clone().unwrap();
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
                .composer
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
        assert!(matches!(rx.try_recv(), Ok(Command::ReadPermissions)));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::ProjectMemoryPreference(
                _,
                e_runtime::project_memory::Preference::Read
            ))
        ));
        assert!(rx.is_empty());
    });
}

#[gpui::test]
fn dictation_survives_edits_and_picker_escape_until_explicit_cancel(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let app = open_desktop(cx);
    press(app.handle, cx, "ctrl-shift-m", false);
    cx.simulate_input(app.handle, "draft");
    press(app.handle, cx, "left", false);
    press(app.handle, cx, "secondary-l", false);
    cx.update(|cx| assert!(matches!(app.view.read(cx).menu, Some((Menu::Models(_), _)))));
    press(app.handle, cx, "escape", false);
    cx.update(|cx| assert!(app.view.read(cx).menu.is_none()));
    press(app.handle, cx, "enter", false);
    assert!(app.rx.is_empty(), "Send must stay disabled while recording");
    press(app.handle, cx, "escape", false);
    press(app.handle, cx, "enter", false);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Send(k, text, ..)) if k == app.k && text == "draft")
    );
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
                    .composer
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
    let mut startup = route.clone();
    startup.model.as_mut().unwrap().provider = "other".into();
    let mut preferred = startup.clone();
    preferred.model.as_mut().unwrap().reasoning_effort = Some("high".into());
    tx.try_send(Event::Models(vec![preferred.clone(), route]))
        .unwrap();
    tx.try_send(Event::Preferences(Some(startup), vec![]))
        .unwrap();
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
    assert_eq!(selected, preferred);
    cx.update(|cx| {
        let s = view.read(cx);
        assert_eq!(s.current, fresh);
        assert_eq!(
            s.layout.dock(s.layout.focused()).unwrap().tabs,
            [fresh, other]
        );
        let old = s
            .chats
            .iter()
            .find(|(_, c)| c.session.info.id == "test")
            .unwrap()
            .0;
        assert!(!s.matches(*old, ""));
        assert!(s.matches(*old, "Example"));
    });
}

#[gpui::test]
fn context_menu_closes_the_background_tab_without_dismissing_its_session(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.tx.try_send(Event::State(app.k, Status::Idle)).unwrap();
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.chats[&app.k]
                .composer
                .editor
                .clone()
                .unwrap()
                .update(cx, |e, cx| e.set_value("keep me", w, cx));
            s.create(s.cwd(), None, w, cx);
            cx.notify();
        })
    })
    .unwrap();
    cx.run_until_parked();
    let Command::Attach { key: active, .. } = app.rx.try_recv().unwrap() else {
        panic!("expected a second conversation")
    };
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let point = window.update(|_, cx| {
        let s = app.view.read(cx);
        let dock = s.layout.dock(s.layout.focused()).unwrap();
        let index = dock.tabs.iter().position(|&k| k == app.k).unwrap();
        s.tab_scroll[&dock.id]
            .bounds_for_item(index)
            .unwrap()
            .center()
    });
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
    window.simulate_mouse_up(point, gpui::MouseButton::Right, Default::default());
    window.update(|_, cx| assert_eq!(app.view.read(cx).current, active));
    press(app.handle, &mut window, "enter", false);
    window.update(|_, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.current, active);
        assert!(!s.is_open_chat(app.k) && s.matches(app.k, ""));
        assert_eq!(
            s.chats[&app.k]
                .composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .as_str(),
            "keep me"
        );
    });
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn context_menu_cancel_preserves_the_other_docks_input_owner(cx: &mut TestAppContext) {
    use crate::layout::{DropTarget, Rect, Zone};
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (left, right, active) = cx
        .update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.create(s.cwd(), None, w, cx);
                let dock = s.layout.focused();
                s.layout.move_tabs(
                    dock,
                    Some(s.current),
                    DropTarget {
                        dock: Some(dock),
                        zone: Zone::Right,
                        hint: Rect::default(),
                    },
                );
                let left = s.chats[&app.k].composer.editor.clone().unwrap();
                let right = s.chats[&s.current].composer.editor.clone().unwrap();
                left.update(cx, |e, cx| e.set_value("left", w, cx));
                right.update(cx, |e, cx| e.focus(w, cx));
                cx.notify();
                (left, right, s.current)
            })
        })
        .unwrap();
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    window.run_until_parked();
    let point = window.update(|_, cx| left.read(cx).input_bounds().center());
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
    window.simulate_mouse_up(point, gpui::MouseButton::Right, Default::default());
    window.update(|_, cx| assert!(app.view.read(cx).active_menu() == Some(Menu::Context)));
    press(app.handle, &mut window, "escape", false);
    window.simulate_input("right");
    window.update(|_, cx| {
        assert_eq!(app.view.read(cx).current, active);
        assert_eq!(left.read(cx).value().as_str(), "left");
        assert_eq!(right.read(cx).value().as_str(), "right");
    });
}

#[gpui::test]
fn close_shortcut_keeps_work_running_but_hides_idle_conversations(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    press(handle, cx, "secondary-w", false);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert!(!s.is_open_chat(k) && s.matches(k, ""));
            assert!(rx.is_empty());
            s.activate(k, None, w, cx);
        });
    })
    .unwrap();
    tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    press(handle, cx, "secondary-w", false);
    assert!(matches!(rx.try_recv(), Ok(Command::Detach(key)) if key == k));
    cx.update(|cx| {
        let s = view.read(cx);
        assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&k)));
        let (&hidden, _) = s
            .chats
            .iter()
            .find(|(_, c)| c.session.info.id == "test")
            .unwrap();
        assert!(!s.matches(hidden, "") && s.matches(hidden, "Example"));
    });
}

#[gpui::test]
fn workspace_bot_creation_hides_only_the_new_row_before_any_bot_snapshot(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let existing = cx.update(|cx| app.view.read(cx).chats[&app.k].session.info.clone());
    let ordinary = Session {
        id: "ordinary".into(),
        ..existing.clone()
    };
    let target = Session {
        id: "target".into(),
        bot_created_ms: Some(123),
        ..existing.clone()
    };
    let refresh = || Event::Sessions(vec![ordinary.clone(), target.clone(), existing.clone()]);
    app.tx.try_send(refresh()).unwrap();
    cx.run_until_parked();
    assert!(app.rx.is_empty());
    let key = cx
        .update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert_eq!(s.current, app.k);
                assert!(
                    s.matches(app.k, "") && s.matches(s.local_session("ordinary").unwrap(), "")
                );
                let key = s.local_session("target").unwrap();
                assert!(!s.is_open_chat(key) && !s.matches(key, ""));
                assert!(s.in_project_history(key, &target.cwd) && s.matches(key, "Example"));
                s.open_sidebar_session(key, w, cx);
                key
            })
        })
        .unwrap();
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Attach { existing: Some(id), .. }) if id == target.id)
    );
    let mut attached = target.clone();
    attached.bot_created_ms = None;
    for event in [
        Event::Attached(key, attached),
        Event::State(key, Status::Blocked),
        refresh(),
    ] {
        app.tx.try_send(event).unwrap();
    }
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.is_open_chat(key) && s.matches(key, ""));
        assert!(!s.in_project_history(key, &target.cwd));
    });
}

#[gpui::test]
fn hidden_workspace_bot_keeps_its_subscription_and_draft_through_catalog_refresh(
    cx: &mut TestAppContext,
) {
    use e_runtime::bot::{Profile, Request, Snapshot};
    let app = open_desktop(cx);
    let root = app._dir.path().to_owned();
    let id = "b".repeat(32);
    let state = root.join("state");
    let drafts = crate::drafts::Drafts::start(Some(state.clone())).unwrap();
    cx.update(|cx| app.view.update(cx, |s, _| s.drafts = Some(drafts)));
    let catalog = |hidden| Snapshot {
        profiles: vec![Profile {
            id: id.clone(),
            root: root.clone(),
            name: "Nova".into(),
            hidden,
            shape: Default::default(),
            tone: Default::default(),
        }],
        selected: Some(id.clone()),
        ..Default::default()
    };
    app.tx
        .try_send(Event::Bots(Request::List, Ok(catalog(false))))
        .unwrap();
    cx.run_until_parked();
    assert!(app.rx.is_empty());
    let k = cx
        .update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let keys = &s.session_groups("")[&root];
                assert_eq!(keys.len(), 2);
                let k = keys[0];
                assert_eq!(s.title(k), "Nova");
                s.activate(k, None, w, cx);
                k
            })
        })
        .unwrap();
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Attach { existing: Some(actual), .. }) if actual == id)
    );
    let session = cx.update(|cx| app.view.read(cx).chats[&k].session.info.clone());
    app.tx
        .try_send(Event::Attached(k, session.clone()))
        .unwrap();
    app.tx.try_send(Event::Control(k, true)).unwrap();
    app.tx.try_send(Event::State(k, Status::Working)).unwrap();
    // GPUI can park while the draft worker is still reading the initial checkpoint.
    let loaded = cx.update(|cx| {
        app.view
            .read(cx)
            .drafts
            .as_ref()
            .unwrap()
            .flush(&id)
            .unwrap()
    });
    assert!(loaded.blocking_recv().unwrap());
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        let editor = app.view.read(cx).chats[&k].composer.editor.clone().unwrap();
        editor.update(cx, |e, cx| e.set_value("unsent", w, cx));
    })
    .unwrap();
    let visibility = |hidden| {
        Event::Bots(
            Request::Visibility {
                id: id.clone(),
                hidden,
            },
            Ok(catalog(hidden)),
        )
    };
    app.tx.try_send(visibility(true)).unwrap();
    app.tx.try_send(Event::State(k, Status::Unread)).unwrap();
    app.tx.try_send(Event::Sessions(vec![session])).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.session_groups("")[&root], [app.k]);
        assert!(!s.matches(k, "Nova") && !s.in_project_history(k, &root));
        assert!(!s.is_open_chat(k) && s.is_open_chat(app.k));
    });
    // Reopen before the desktop gets a chance to save on exit.
    let saved_text = |cx: &mut TestAppContext| {
        drop(cx.update(|cx| app.view.update(cx, |s, _| s.drafts.take())));
        let drafts = crate::drafts::Drafts::start(Some(state.clone())).unwrap();
        let saved = drafts
            .load(&id)
            .unwrap()
            .recv_blocking()
            .unwrap()
            .unwrap()
            .unwrap();
        cx.update(|cx| app.view.update(cx, |s, _| s.drafts = Some(drafts)));
        saved.content.text().to_string()
    };
    assert_eq!(saved_text(cx), "unsent");
    app.tx.try_send(visibility(false)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.session_groups("")[&root], [k, app.k]);
        let chat = &s.chats[&k];
        assert_eq!(chat.session.status, Status::Unread);
        assert!(chat.session.connected);
        assert_eq!(
            chat.composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .as_str(),
            "unsent"
        );
    });
    cx.update_window(app.handle, |_, w, cx| {
        w.activate_window();
        app.view.update(cx, |s, cx| {
            s.activate(k, None, w, cx);
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(app.view.read(cx).chats[&k].session.status, Status::Idle));
    app.tx.try_send(Event::State(k, Status::Working)).unwrap();
    app.tx.try_send(Event::State(k, Status::Unread)).unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.chats[&k].session.status, Status::Idle);
            let editor = s.chats[&k].composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| e.set_value("new draft", w, cx));
            s.request_close(k, w, cx);
            assert!(!s.is_open_chat(k));
        });
    })
    .unwrap();
    app.tx.try_send(visibility(true)).unwrap();
    cx.run_until_parked();
    assert_eq!(saved_text(cx), "new draft");
    while let Ok(command) = app.rx.try_recv() {
        assert!(matches!(command, Command::Bot(Request::List)));
    }
}

#[gpui::test]
fn session_recovery_keeps_draft_and_tab_exit_without_answering(cx: &mut TestAppContext) {
    use e_runtime::shared_session::RecoveryState;
    let app = open_desktop(cx);
    let k = app.k;
    app.tx
        .try_send(Event::Recovery(k, RecoveryState::CleanupUnconfirmed, None))
        .unwrap();
    app.tx.try_send(Event::State(k, Status::Failed)).unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.activate(k, None, w, cx);
            let editor = s.chats[&k].composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| e.set_value("new draft", w, cx));
            cx.focus_view(&editor, w);
        });
    })
    .unwrap();
    press(app.handle, cx, "secondary-l", false);
    cx.update(|cx| assert!(app.view.read(cx).active_menu() == Some(Menu::Models(k))));
    press(app.handle, cx, "escape", false);
    press(app.handle, cx, "enter", false);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Send(key, text, ..)) if key == k && text == "new draft")
    );
    cx.simulate_input(app.handle, "next draft");
    app.tx
        .try_send(Event::Decision(
            k,
            Some((91, crate::port::DecisionReview::Standard("Allow?".into()))),
        ))
        .unwrap();
    app.tx.try_send(Event::State(k, Status::Blocked)).unwrap();
    cx.run_until_parked();
    press(app.handle, cx, "secondary-w", false);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.is_open_chat(k) && s.matches(k, ""));
        assert_eq!(
            s.chats[&k]
                .composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value(),
            "next draft"
        );
        assert!(s.chats[&k].session.decision.is_some());
    });
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn session_recovery_force_end_confirms_explicitly_and_never_retargets(cx: &mut TestAppContext) {
    use crate::port::EndFence;
    use e_runtime::{Binding, shared_session::RecoveryState};
    let app = open_desktop(cx);
    let k = app.k;
    let old = EndFence {
        generation: 1,
        binding: Some(Binding {
            instance: 1,
            epoch: 1,
        }),
    };
    let new = EndFence {
        generation: 2,
        ..old
    };
    let update = |cx: &mut TestAppContext, fence| {
        app.tx
            .try_send(Event::Recovery(k, RecoveryState::NeedsEnd, Some(fence)))
            .unwrap();
        app.tx.try_send(Event::State(k, Status::Failed)).unwrap();
        cx.run_until_parked();
    };
    let confirm = |cx: &mut TestAppContext| {
        cx.update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| s.request_force_end(k, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
    };
    update(cx, old);
    confirm(cx);
    press(app.handle, cx, "enter", false); // Cancel is the default.
    assert!(app.rx.is_empty());
    confirm(cx);
    update(cx, new);
    press(app.handle, cx, "down", false);
    press(app.handle, cx, "enter", false);
    assert!(app.rx.is_empty());
    confirm(cx);
    press(app.handle, cx, "down", false);
    press(app.handle, cx, "enter", false);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::ForceEnd(key, fence)) if key == k && fence == new)
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn disconnected_tab_reopens_in_place_without_paging_or_replacing_its_draft(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let k = app.k;
    let items = (1..=50)
        .map(|n| Item::User(format!("message {n}")))
        .collect();
    app.tx
        .try_send(snapshot(k, items, true, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let editor = cx.update(|cx| app.view.read(cx).chats[&k].composer.editor.clone().unwrap());
    cx.update_window(app.handle, |_, w, cx| {
        editor.update(cx, |e, cx| e.set_value("保留草稿", w, cx));
    })
    .unwrap();
    app.tx
        .try_send(Event::Disconnected(k, "offline".into()))
        .unwrap();
    cx.run_until_parked();
    press(app.handle, cx, "secondary-home", false);
    assert!(app.rx.is_empty());
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_sidebar_session(k, w, cx);
            s.open_sidebar_session(k, w, cx);
            let chat = &s.chats[&k];
            assert_eq!(chat.transcript.items.len(), 50);
            assert_eq!(
                chat.viewport
                    .list
                    .as_ref()
                    .unwrap()
                    .logical_scroll_top()
                    .item_ix,
                0
            );
            assert_eq!(
                chat.composer.editor.as_ref().unwrap().read(cx).value(),
                "保留草稿"
            );
        })
    })
    .unwrap();
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Attach { key, existing: Some(id), restore: false, .. }) if key == k && id == "test")
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn new_chat_captures_each_send_before_attach_and_drains_in_order(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let (k, editor, mut info) = cx
        .update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.create(s.cwd(), None, w, cx);
                let c = &s.chats[&s.current];
                let editor = c.input_editor().unwrap().clone();
                cx.focus_view(&editor, w);
                (s.current, editor, c.session.info.clone())
            })
        })
        .unwrap();
    assert!(matches!(
        app.rx.try_recv(),
        Ok(Command::Attach { existing: None, .. })
    ));
    let type_text = |cx: &mut TestAppContext| {
        cx.update_window(app.handle, |_, w, cx| {
            editor.update(cx, |e, cx| e.set_value("same", w, cx))
        })
        .unwrap();
    };
    let visible_bubbles = |cx: &mut TestAppContext| {
        cx.update_window(app.handle, |_, w, cx| {
            w.draw(cx).clear(cx);
            let bounds = app.view.read(cx).chats[&k].viewport.scroll.bounds();
            let mut previous = false;
            let mut count = 0;
            for y in (0..f32::from(bounds.size.height) as usize).step_by(8) {
                let width = f32::from(bounds.size.width) as usize;
                let hit = (width / 2..width).step_by(22).any(|x| {
                    let p = bounds.origin + gpui::point(px(x as f32), px(y as f32));
                    w.simulate_mouse_move(p, cx);
                    kit::base::TextSelection::is_selectable_at(p, w, cx)
                });
                count += usize::from(hit && !previous);
                previous = hit;
            }
            count
        })
        .unwrap()
    };
    let first = info.route.clone();
    let second = Route {
        backend: BackendId::Codex,
        model: None,
    };
    for (route, key) in [(&first, "enter"), (&second, "secondary-enter")] {
        cx.update(|cx| {
            app.view.update(cx, |s, _| {
                s.chats.get_mut(&k).unwrap().composer.selection = Some(route.clone())
            })
        });
        type_text(cx);
        press(app.handle, cx, key, false);
        cx.update(|cx| {
            assert!(
                editor.read(cx).value().is_empty(),
                "send should free the composer before attachment"
            )
        });
        assert!(app.rx.is_empty());
    }
    assert_eq!(
        visible_bubbles(cx),
        1,
        "a bubble and a waiting row, before attachment"
    );
    info.id = "fresh".into();
    app.tx.try_send(Event::Attached(k, info)).unwrap();
    cx.run_until_parked();
    assert!(app.rx.is_empty());
    app.tx.try_send(Event::Control(k, true)).unwrap();
    cx.run_until_parked();
    type_text(cx);
    for (id, route, expected) in [
        (17, first, PromptDelivery::Asap),
        (19, second, PromptDelivery::Asap),
    ] {
        assert!(
            matches!(app.rx.try_recv(), Ok(Command::Send(key, text, target, delivery)) if key == k && text == "same" && target == route && delivery == expected)
        );
        assert!(app.rx.is_empty());
        app.tx.try_send(Event::Accepted(k, Some(id))).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                editor.read(cx).value(),
                "same",
                "a new identical draft is still a new draft"
            )
        });
    }
    assert!(app.rx.is_empty());
    assert_eq!(
        visible_bubbles(cx),
        1,
        "an acknowledgement is not a visible row"
    );
    let scope = e_runtime::transcript_key::Scope::default();
    let mut publisher = crate::port::transcript::Publisher::default();
    let keys = [23, 17, 19].map(|id| scope.submission(id));
    for (len, expected) in [(1, 2), (2, 2), (3, 3)] {
        let item = Item::User("same".into());
        let batch = publisher.publish(
            scope.view(),
            keys[..len].iter().map(|key| (key, 1, &item)),
            TranscriptOrigin::Live,
            false,
            None,
            false,
        );
        app.tx.try_send(Event::Transcript(k, batch)).unwrap();
        cx.run_until_parked();
        assert_eq!(
            visible_bubbles(cx),
            expected,
            "only the matching submission may replace its local preview"
        );
    }
}

#[gpui::test]
fn losing_a_reply_never_replays_buffered_sends_or_overwrites_a_newer_draft(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let k = app.k;
    let editor = cx.update(|cx| app.view.read(cx).chats[&k].input_editor().unwrap().clone());
    for text in ["unknown", "buffered", "new draft"] {
        cx.update_window(app.handle, |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.set_value(text, w, cx);
                e.focus(w, cx);
            })
        })
        .unwrap();
        if text != "new draft" {
            press(app.handle, cx, "enter", false);
        }
    }
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, body, ..)) if body == "unknown"));
    assert!(app.rx.is_empty());
    for event in [
        Event::DeliveryUnknown(k, "unknown".into(), "Check delivery".into()),
        Event::Control(k, false),
        Event::Control(k, true),
    ] {
        app.tx.try_send(event).unwrap();
    }
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(editor.read(cx).value(), "new draft");
        assert_eq!(
            app.view.read(cx).chats[&k]
                .composer
                .delivery_warning
                .as_deref(),
            Some("Check delivery")
        );
    });
    assert!(app.rx.is_empty());
    cx.update_window(app.handle, |_, w, cx| {
        editor.update(cx, |e, cx| e.focus(w, cx))
    })
    .unwrap();
    press(app.handle, cx, "enter", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, body, ..)) if body == "new draft"));
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn fresh_send_hold_does_not_promote_a_buffered_message(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let editor = cx.update(|cx| app.view.read(cx).chats[&k].input_editor().unwrap().clone());
    for text in ["pending", "buffered", "new draft"] {
        cx.update_window(app.handle, |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.set_value(text, w, cx);
                e.focus(w, cx);
            })
        })
        .unwrap();
        if text != "new draft" {
            press(app.handle, cx, "enter", false);
        }
    }
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, body, ..)) if body == "pending"));
    app.tx
        .try_send(Event::Recovery(
            k,
            e_runtime::shared_session::RecoveryState::FreshSend,
            None,
        ))
        .unwrap();
    app.tx.try_send(Event::Accepted(k, Some(7))).unwrap();
    cx.run_until_parked();
    assert!(
        app.rx.is_empty(),
        "a buffered send cannot resume failed work"
    );
    cx.update(|cx| assert_eq!(editor.read(cx).value(), "new draft"));
    press(app.handle, cx, "enter", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, body, ..)) if body == "new draft"));
    press(app.handle, cx, "up", false);
    press(app.handle, cx, "up", false);
    cx.update(|cx| assert_eq!(editor.read(cx).value(), "buffered"));
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn failed_open_can_be_hidden_and_reopened_with_its_unsent_draft(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.create(s.cwd(), None, w, cx);
            let editor = s.chats[&s.current].composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| e.set_value("unsent", w, cx));
        });
    })
    .unwrap();
    let Command::Attach {
        key,
        existing: None,
        ..
    } = app.rx.try_recv().unwrap()
    else {
        panic!("expected a new conversation")
    };
    app.tx
        .try_send(Event::Disconnected(key, "capacity reached".into()))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(matches!(
            app.view.read(cx).row_action(key),
            Some(crate::desktop::RowAction::Hide)
        ));
    });
    press(app.handle, cx, "secondary-w", false);
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(!s.is_open_chat(key) && !s.matches(key, ""));
            assert!(s.matches(key, &s.title(key)));
            s.open_sidebar_session(key, w, cx);
            assert_eq!(
                s.chats[&key].input_editor().unwrap().read(cx).value(),
                "unsent"
            );
        });
    })
    .unwrap();
    assert!(matches!(app.rx.try_recv(), Ok(Command::Detach(k)) if k == key));
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Attach { key: k, existing: None, .. }) if k == key)
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn slash_quit_aliases_are_local_and_obey_the_close_shortcut(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let submit = |cx: &mut TestAppContext, text: &'static str| {
        cx.update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.activate(k, None, w, cx);
                let editor = s.chats[&k].composer.editor.clone().unwrap();
                editor.update(cx, |e, cx| e.set_value(text, w, cx));
                s.send(k, PromptDelivery::AfterTurn, w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
    };
    let suggestions = cx.update(|cx| app.view.read(cx).suggestions(k));
    let quit = suggestions
        .iter()
        .filter(|row| matches!(row.value.as_str(), "/quit" | "/q" | "/exit"))
        .collect::<Vec<_>>();
    assert_eq!(quit.len(), 1);
    assert_eq!(quit[0].value, "/quit");
    assert_eq!(quit[0].aliases(), ["/q", "/exit"]);
    submit(cx, "/exit extra");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.is_open_chat(k) && s.chats[&k].composer.feedback.is_some());
    });
    app.tx.try_send(Event::State(k, Status::Blocked)).unwrap();
    cx.run_until_parked();
    submit(cx, "/quit");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.is_open_chat(k) && s.matches(k, ""));
    });
    assert!(app.rx.is_empty());
    app.tx.try_send(Event::State(k, Status::Working)).unwrap();
    cx.run_until_parked();
    submit(cx, "/q ");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.is_open_chat(k) && s.matches(k, ""));
        assert!(
            s.chats[&k]
                .composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
    });
    assert!(app.rx.is_empty());
    app.tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    submit(cx, "/exit");
    assert!(matches!(app.rx.try_recv(), Ok(Command::Detach(key)) if key == k));
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn slash_quit_deletes_an_idle_temporary_workspace_once(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.tx.try_send(Event::State(app.k, Status::Idle)).unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let chat = s.chats.get_mut(&app.k).unwrap();
            chat.session.info.temporary = true;
            let editor = chat.composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| {
                e.focus(w, cx);
                e.set_value("/qui", w, cx);
                e.set_selected_range(4..4, cx);
            });
            s.refresh_completion(app.k, &editor, w, cx);
        });
    })
    .unwrap();
    press(app.handle, cx, "tab", false);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.is_open_chat(app.k));
        let editor = s.chats[&app.k].composer.editor.as_ref().unwrap();
        assert_eq!(editor.read(cx).value().as_str(), "/quit ");
    });
    assert!(app.rx.is_empty());
    press(app.handle, cx, "enter", false);
    cx.update(|cx| assert!(!app.view.read(cx).is_open_chat(app.k)));
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::DeleteTemporary(k, id)) if k == app.k && id == "test")
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn close_during_temporary_dictation_only_closes_the_tab(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let app = open_desktop(cx);
    app.tx.try_send(Event::State(app.k, Status::Idle)).unwrap();
    cx.run_until_parked();
    app.view.update(cx, |s, _| {
        s.chats.get_mut(&app.k).unwrap().session.info.temporary = true;
    });
    press(app.handle, cx, "ctrl-shift-m", false);
    press(app.handle, cx, "secondary-w", false);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.is_open_chat(app.k));
        assert!(
            !s.toasts
                .visible()
                .any(|t| t.notice.level == crate::notifications::Level::Error)
        );
    });
    assert!(app.rx.is_empty(), "must not delete the recording workspace");
}

#[gpui::test]
fn temporary_new_preserves_source_and_idle_close_deletes_once(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    let mut info = cx.update(|cx| view.read(cx).chats[&k].session.info.clone());
    info.temporary = true;
    info.id = "temporary".into();
    info.cwd = info.cwd.join("isolated");
    tx.try_send(Event::TemporaryCreated(info.clone(), None))
        .unwrap();
    cx.run_until_parked();
    let Command::Attach { key, .. } = rx.try_recv().unwrap() else {
        panic!("missing attach")
    };
    tx.try_send(Event::Attached(key, info.clone())).unwrap();
    tx.try_send(Event::Control(key, true)).unwrap();
    tx.try_send(Event::State(key, Status::Idle)).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert!(!s.projects.contains(&info.cwd));
            s.chats[&key]
                .composer
                .editor
                .clone()
                .unwrap()
                .update(cx, |e, cx| e.set_value("/new", w, cx));
            s.send(key, PromptDelivery::Asap, w, cx);
            assert!(matches!(
                rx.try_recv(),
                Ok(Command::CreateTemporary(None, _, _))
            ));
            assert!(s.matches(key, ""));
            s.request_close(key, w, cx);
            assert!(rx.is_empty() && !s.is_open_chat(key) && s.matches(key, ""));
            s.activate(key, None, w, cx);
        })
    })
    .unwrap();
    press(handle, cx, "secondary-w", true);
    assert!(
        matches!(rx.try_recv(), Ok(Command::DeleteTemporary(k, id)) if k == key && id == info.id)
    );
    assert!(rx.is_empty());
    cx.update(|cx| {
        let s = view.read(cx);
        assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&key)));
        assert!(s.is_open_chat(k));
    });
    tx.try_send(Event::TemporaryDeleted(key, Err("file in use".into())))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(view.read(cx).matches(key, "")));
    assert!(matches!(rx.try_recv(),Ok(Command::Attach{key:k,..}) if k==key));
    tx.try_send(Event::Attached(key, info)).unwrap();
    tx.try_send(Event::Control(key, true)).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            use crate::desktop::RowAction;
            s.activate(key, None, w, cx);
            s.run_row_action(key, RowAction::Delete, w, cx);
            s.run_row_action(key, RowAction::Delete, w, cx);
            assert!(matches!(rx.try_recv(), Ok(Command::DeleteTemporary(k, _)) if k == key));
            assert!(rx.is_empty() && s.matches(key, ""));
        });
    })
    .unwrap();
    tx.try_send(Event::TemporaryDeleted(key, Ok(()))).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(!view.read(cx).chats.contains_key(&key)));
}

#[gpui::test]
fn composer_activation_edges_follow_the_last_trigger(cx: &mut TestAppContext) {
    use crate::ui::composer::activity::ComposerActivationChanged;
    use std::time::Duration;

    let app = open_desktop(cx);
    let key = app.k;
    cx.update_window(app.handle, |_, w, cx| {
        let editor = app.view.read(cx).chats[&key]
            .composer
            .editor
            .clone()
            .unwrap();
        editor.update(cx, |field, cx| field.focus(w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let mut edges = cx.events::<ComposerActivationChanged, _>(&app.view);
    let active = |cx: &mut TestAppContext| {
        cx.update(|cx| app.view.read(cx).composer_activity.is_active(key))
    };
    let advance = |cx: &mut TestAppContext, ms| {
        cx.background_executor
            .advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    };
    assert!(!active(cx));
    cx.simulate_input(app.handle, "a");
    assert!(active(cx));
    assert_eq!(
        edges.try_recv().unwrap(),
        ComposerActivationChanged { key, active: true }
    );
    advance(cx, 1000);
    cx.simulate_input(app.handle, "b");
    advance(cx, 600);
    assert!(active(cx));
    press(app.handle, cx, "ctrl-l", false);
    advance(cx, 1000);
    assert!(active(cx));
    assert!(edges.try_recv().is_err());
    press(app.handle, cx, "escape", false);
    assert!(!active(cx));
    assert_eq!(
        edges.try_recv().unwrap(),
        ComposerActivationChanged { key, active: false }
    );
    assert!(edges.try_recv().is_err());
}

#[gpui::test]
fn workspace_bot_draft_tracks_the_local_controller_even_with_a_full_inbox(cx: &mut TestAppContext) {
    use e_runtime::bot::{Activity, Request, Snapshot, Target};

    let app = open_desktop(cx);
    let k = app.k;
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let (commands, _full) = async_channel::bounded(1);
    commands.try_send(Command::List).unwrap();
    let editor = window.update(|w, cx| {
        app.view.update(cx, |s, cx| {
            s.demo = false;
            s.commands = commands;
            let editor = s.chats[&k].composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| e.set_value("private input", w, cx));
            editor
        })
    });
    let mut snapshot = Snapshot::default();
    snapshot.live.insert(
        "test".into(),
        Target {
            activity: Activity::Idle,
            stop: None,
        },
    );
    let (signal, mut first) = tokio::sync::watch::channel(false);
    app.tx.try_send(Event::AssignmentInput(k, signal)).unwrap();
    window.run_until_parked();
    assert!(
        *first.borrow_and_update(),
        "protect input before the first assignment"
    );
    app.tx
        .try_send(Event::Bots(Request::List, Ok(snapshot)))
        .unwrap();

    let (signal, mut regained) = tokio::sync::watch::channel(false);
    for event in [
        Event::Control(k, false),
        Event::Control(k, true),
        Event::AssignmentInput(k, signal),
    ] {
        app.tx.try_send(event).unwrap();
    }
    window.run_until_parked();
    assert!(first.has_changed().is_err());
    assert!(*regained.borrow_and_update());
    // A title refresh is not a new subscription.
    let mut info = window.update(|_, cx| app.view.read(cx).chats[&k].session.info.clone());
    info.title = "New title".into();
    app.tx.try_send(Event::Attached(k, info)).unwrap();
    window.run_until_parked();
    window.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.set_selected_range(0..e.value().len(), cx);
            e.focus(w, cx);
        });
    });
    press(app.handle, &mut window, "backspace", false);
    assert!(!*regained.borrow_and_update());
    let (signal, empty) = tokio::sync::watch::channel(false);
    app.tx.try_send(Event::AssignmentInput(k, signal)).unwrap();
    window.run_until_parked();
    assert!(empty.has_changed().unwrap() && !*empty.borrow());
}

#[gpui::test]
fn workspace_bot_clear_releases_only_the_restored_checkpoint_before_idle(cx: &mut TestAppContext) {
    use crate::drafts::{Draft, Drafts};
    use e_runtime::bot::{Activity, Request, Snapshot, Target};
    use e_server::storage::{ConversationId, Store};
    use std::fs;
    use yummy_gpui::kit::component::input::InputContent;

    cx.background_executor.allow_parking();
    let app = open_desktop(cx);
    let root = app._dir.path().join("state");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(Store::open(Some(root.clone()))).unwrap();
    let id = ConversationId::random().unwrap();
    let lease = runtime
        .block_on(store.create(id.clone(), app._dir.path().into(), "Target".into()))
        .unwrap();
    let id = id.as_str();
    let drafts = Drafts::start(Some(root.clone())).unwrap();
    drafts.save(
        id,
        Draft::capture(InputContent::new("restored"), &Default::default()),
    );
    let folder = fs::read_dir(root.join("private-drafts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let path = folder.join(format!("{id}.json"));
    let bad = ConversationId::random().unwrap();
    let missing = ConversationId::random().unwrap();
    let file_only = ConversationId::random().unwrap();
    let changed = ConversationId::random().unwrap();
    let rapid = ConversationId::random().unwrap();
    let attachment = root.join("example.txt");
    for (key, file) in [
        (&file_only, attachment.clone()),
        (&missing, root.join("missing.txt")),
    ] {
        let mut files = crate::attachments::Draft::default();
        fs::write(&file, "file").unwrap();
        files.files.insert(
            1,
            Some(crate::attachments::File::inspect(file, None).unwrap()),
        );
        drafts.save(key.as_str(), Draft::capture(InputContent::new(""), &files));
    }
    for key in [&bad, &changed, &rapid] {
        drafts.save(
            key.as_str(),
            Draft::capture(InputContent::new("valid"), &Default::default()),
        );
    }
    drop(drafts);
    fs::remove_file(root.join("missing.txt")).unwrap();
    fs::write(folder.join(format!("{}.json", bad.as_str())), b"corrupt").unwrap();
    let mut snapshot = Snapshot::default();
    let targets: Vec<_> = [
        id,
        file_only.as_str(),
        missing.as_str(),
        bad.as_str(),
        changed.as_str(),
        rapid.as_str(),
    ]
    .into_iter()
    .map(|id| {
        snapshot.live.insert(
            id.into(),
            Target {
                activity: Activity::Idle,
                stop: None,
            },
        );
        let mut target = cx.update(|cx| app.view.read(cx).chats[&app.k].session.info.clone());
        target.id = id.into();
        target
    })
    .collect();
    // A user-created session must be able to release its draft hold before any assignment exists.
    snapshot.live.remove(id);
    app.tx.try_send(Event::Sessions(targets.clone())).unwrap();
    app.tx
        .try_send(Event::Bots(Request::List, Ok(snapshot)))
        .unwrap();
    cx.run_until_parked();
    let drafts = Drafts::start(Some(root.clone())).unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            s.demo = false;
            s.drafts = Some(drafts);
        })
    });
    let open = |cx: &mut TestAppContext, id: &str| {
        let target = targets.iter().find(|t| t.id == id).unwrap().clone();
        let (key, editor) = cx
            .update_window(app.handle, |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    let key = *s
                        .chats
                        .iter()
                        .find(|(_, c)| c.session.info.id == id)
                        .unwrap()
                        .0;
                    s.open_sidebar_session(key, w, cx);
                    (key, s.chats[&key].composer.editor.clone().unwrap())
                })
            })
            .unwrap();
        assert!(matches!(app.rx.try_recv(), Ok(Command::Attach { key: k, .. }) if k == key));
        let (signal, pending) = tokio::sync::watch::channel(false);
        for event in [
            Event::Attached(key, target),
            Event::Control(key, true),
            Event::AssignmentInput(key, signal),
        ] {
            app.tx.try_send(event).unwrap();
        }
        (key, editor, pending)
    };
    let drain = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let flush = cx.update(|cx| {
            app.view
                .read(cx)
                .drafts
                .as_ref()
                .unwrap()
                .flush(id)
                .unwrap()
        });
        assert!(flush.blocking_recv().unwrap());
        cx.run_until_parked();
    };
    let (key, editor, mut pending) = open(cx, id);
    drain(cx);
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(editor.read(cx).value(), "restored");
            s.request_close(key, w, cx);
            s.open_sidebar_session(key, w, cx);
            editor.update(cx, |field, cx| {
                field.set_selected_range(0..field.value().len(), cx);
                field.focus(w, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(*pending.borrow_and_update());
    assert!(runtime.block_on(lease.has_private_checkpoint()).unwrap());
    press(app.handle, cx, "backspace", false);
    if *pending.borrow() {
        drain(cx);
    }
    assert!(cx.update(|cx| editor.read(cx).value().is_empty()));
    assert!(!*pending.borrow_and_update());
    assert!(!path.exists(), "idle published with a stale checkpoint");
    assert!(!runtime.block_on(lease.has_private_checkpoint()).unwrap());
    cx.simulate_input(app.handle, "later edit");
    cx.run_until_parked();
    assert!(*pending.borrow_and_update());
    let other = root.join("private-drafts/client-other");
    fs::create_dir(&other).unwrap();
    let other = other.join(format!("{id}.json"));
    fs::write(&other, b"other client").unwrap();
    press(app.handle, cx, "ctrl-c", false);
    drain(cx);
    assert!(!*pending.borrow_and_update());
    assert_eq!(fs::read(&other).unwrap(), b"other client");
    assert!(runtime.block_on(lease.has_private_checkpoint()).unwrap());
    assert!(cx.update(|cx| app.view.read(cx).is_open_chat(key)));
    assert!(app.rx.is_empty(), "no submission or detach");

    let (file_key, editor, mut pending) = open(cx, file_only.as_str());
    drain(cx);
    assert!(*pending.borrow_and_update());
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(editor.read(cx).value().is_empty());
            assert_eq!(s.chats[&file_key].composer.attachments.files.len(), 1);
            editor.update(cx, |field, cx| field.focus(w, cx));
        });
    })
    .unwrap();
    press(app.handle, cx, "ctrl-c", false);
    drain(cx);
    assert!(cx.update(|cx| {
        app.view.read(cx).chats[&file_key]
            .composer
            .attachments
            .files
            .is_empty()
    }));
    assert!(!*pending.borrow_and_update());
    assert!(!folder.join(format!("{}.json", file_only.as_str())).exists());
    assert!(attachment.exists());

    let (key, editor, mut pending) = open(cx, rapid.as_str());
    drain(cx);
    assert!(*pending.borrow_and_update());
    // Make the next edit before GPUI can process the disk acknowledgement.
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.clear_composer(key, false, w, cx));
            s.sync_assignment_input(cx);
            assert!(*pending.borrow());
            editor.update(cx, |field, cx| field.set_value("newer", w, cx));
        });
    })
    .unwrap();
    drain(cx);
    assert!(!folder.join(format!("{}.json", rapid.as_str())).exists());
    assert!(!pending.has_changed().unwrap());
    assert_eq!(cx.update(|cx| editor.read(cx).value().to_string()), "newer");
    assert_eq!(fs::read(&other).unwrap(), b"other client");

    for key in [&missing, &bad, &changed] {
        let path = folder.join(format!("{}.json", key.as_str()));
        let (_, editor, pending) = open(cx, key.as_str());
        drain(cx);
        if key == &changed {
            assert_eq!(cx.update(|cx| editor.read(cx).value().to_string()), "valid");
            fs::write(&path, b"changed after restore").unwrap();
        }
        let bytes = fs::read(&path).unwrap();
        cx.update_window(app.handle, |_, w, cx| {
            editor.update(cx, |field, cx| field.focus(w, cx))
        })
        .unwrap();
        cx.simulate_input(app.handle, "edit");
        press(app.handle, cx, "ctrl-c", false);
        drain(cx);
        assert!(cx.update(|cx| editor.read(cx).value().is_empty()));
        assert!(*pending.borrow());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn observer_retries_takeover_without_editing_or_losing_the_draft(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let editor = window.update(|w, cx| {
        let editor = app.view.read(cx).chats[&k].composer.editor.clone().unwrap();
        editor.update(cx, |field, cx| {
            field.set_value("draft", w, cx);
            field.set_selected_range(1..4, cx);
            field.focus(w, cx);
        });
        editor
    });
    app.tx.try_send(Event::Control(k, false)).unwrap();
    window.run_until_parked();
    press(app.handle, &mut window, "backspace", false);
    press(app.handle, &mut window, "secondary-l", false);
    let point = window.update(|_, cx| {
        let s = app.view.read(cx);
        assert!(s.menu.is_none());
        assert_eq!(editor.read(cx).value(), "draft");
        let bounds = s.chats[&k].viewport.scroll.bounds();
        gpui::point(bounds.center().x, bounds.bottom() - px(46.))
    });
    window.simulate_mouse_move(point, None, Default::default());
    for failed in [true, false] {
        window.simulate_click(point, Default::default());
        window.simulate_click(point, Default::default());
        assert!(matches!(app.rx.try_recv(), Ok(Command::TakeControl(key)) if key == k));
        assert!(app.rx.is_empty());
        app.tx
            .try_send(if failed {
                Event::TakeoverFailed(k, "Session busy".into())
            } else {
                Event::Control(k, true)
            })
            .unwrap();
        window.run_until_parked();
    }
    press(app.handle, &mut window, "backspace", false);
    window.update(|_, cx| assert_eq!(editor.read(cx).value(), "dt"));
}

#[gpui::test]
fn picker_returns_focus_only_to_the_initiating_composer(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        k,
        ..
    } = open_desktop(cx);
    let (editor, route) = cx.update(|cx| {
        let chat = &view.read(cx).chats[&k];
        (chat.composer.editor.clone().unwrap(), chat.route().clone())
    });
    tx.try_send(Event::Efforts(vec![(route, vec!["high".into()])]))
        .unwrap();
    cx.run_until_parked();
    let focused = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, w, cx| {
            editor.read(cx).focus_handle(cx).is_focused(w)
        })
        .unwrap()
    };
    cx.update_window(handle, |_, w, cx| w.focus(&view.read(cx).focus.clone(), cx))
        .unwrap();
    press(handle, cx, "secondary-l", false);
    press(handle, cx, "escape", false);
    assert!(!focused(cx));
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.set_value("draft", w, cx);
            e.set_selected_range(1..4, cx);
            e.focus(w, cx);
        })
    })
    .unwrap();
    for (open, close) in [("secondary-l", "escape"), ("secondary-e", "enter")] {
        press(handle, cx, open, false);
        assert!(!focused(cx));
        press(handle, cx, close, false);
        assert!(focused(cx));
    }
    let mut window = gpui::VisualTestContext::from_window(handle, cx);
    for (button, expected) in [
        (Menu::Models(k), Some(Menu::Models(k))),
        (Menu::Effort(k), Some(Menu::Effort(k))),
        (Menu::Effort(k), None),
    ] {
        let p = window.update(|_, cx| {
            view.read(cx)
                .picker_buttons
                .iter()
                .find(|(m, _)| *m == button)
                .unwrap()
                .1
                .center()
        });
        window.simulate_mouse_move(p, None, Default::default());
        window.simulate_click(p, Default::default());
        window.update(|_, cx| assert!(view.read(cx).menu.map(|(m, _)| m) == expected));
        assert_eq!(focused(&mut window), expected.is_none());
    }
    press(handle, &mut window, "secondary-e", false);
    let outside = window.update(|_, cx| view.read(cx).chats[&k].viewport.scroll.bounds().center());
    window.simulate_mouse_move(outside, None, Default::default());
    window.simulate_click(outside, Default::default());
    assert!(focused(&mut window), "clicking transcript whitespace");
    press(handle, &mut window, "backspace", false);
    window.update(|_, cx| assert_eq!(editor.read(cx).value().as_str(), "dt"));
}

#[gpui::test]
fn picker_can_select_an_enabled_agent_while_its_directory_is_missing(cx: &mut TestAppContext) {
    use crate::port::Discovery;
    let app = open_desktop(cx);
    let pi = cx.update(|cx| app.view.read(cx).chats[&app.k].route().clone());
    let cursor = Route {
        backend: BackendId::Cursor,
        model: None,
    };
    app.tx
        .try_send(Event::Models(vec![pi, cursor.clone()]))
        .unwrap();
    app.tx
        .try_send(Event::Discovery(cursor.backend, Discovery::Checking))
        .unwrap();
    cx.run_until_parked();
    for key in ["secondary-l", "left", "down", "right"] {
        press(app.handle, cx, key, false);
    }
    app.tx
        .try_send(Event::Discovery(
            cursor.backend,
            Discovery::Failed(e_runtime::RuntimeErrorKind::Transport),
        ))
        .unwrap();
    cx.run_until_parked();
    for key in ["shift-d", "enter"] {
        press(app.handle, cx, key, false);
    }
    assert!(app.rx.is_empty());
    cx.update(|cx| assert_eq!(app.view.read(cx).chats[&app.k].route(), &cursor));
}

#[gpui::test]
fn picker_defaults_do_not_select_or_close(cx: &mut TestAppContext) {
    use crate::port::ModelPreference;
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    let mut route = cx.update(|cx| view.read(cx).chats[&k].route().clone());
    route.backend = BackendId::Codex;
    tx.try_send(Event::Route(k, route.clone())).unwrap();
    let mut other = route.clone();
    other.model.as_mut().unwrap().model = "another".into();
    tx.try_send(Event::Models(vec![route.clone(), other.clone()]))
        .unwrap();
    let hover = |cx: &mut TestAppContext, index| {
        let mut window = gpui::VisualTestContext::from_window(handle, cx);
        let initial = window.update(|_, cx| view.read(cx).picker.models_scroll.bounds());
        window.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, Default::default());
        window.update(|_, cx| assert_eq!(view.read(cx).picker.models_scroll.bounds(), initial));
        let point = window.update(|_, cx| {
            view.read(cx)
                .picker
                .models_scroll
                .bounds_for_item(index)
                .unwrap()
                .center()
        });
        window.simulate_mouse_move(point, None, Default::default());
    };
    tx.try_send(Event::Efforts(vec![(
        route.clone(),
        vec!["low".into(), "persistent".into()],
    )]))
    .unwrap();
    cx.run_until_parked();
    press(handle, cx, "secondary-l", false);
    press(handle, cx, "tab", false);
    assert!(rx.is_empty());
    press(handle, cx, "shift-d", false);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Preference(r, ModelPreference::Startup)) if r == route)
    );
    hover(cx, 0);
    press(handle, cx, "shift-d", false);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Preference(r, ModelPreference::Startup)) if r == other)
    );
    cx.update(|cx| assert!(matches!(view.read(cx).menu, Some((Menu::Models(_), _)))));
    press(handle, cx, "escape", true);
    press(handle, cx, "secondary-e", false);
    hover(cx, 1);
    press(handle, cx, "shift-d", false);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Preference(r, ModelPreference::Effort(e))) if r == route && e == "low")
    );
    press(handle, cx, "up", false);
    press(handle, cx, "shift-d", false);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Preference(r, ModelPreference::Effort(e))) if r == route && e == "persistent")
    );
    cx.update(|cx| {
        let s = view.read(cx);
        assert!(matches!(s.menu, Some((Menu::Effort(_), _))));
        assert_eq!(s.chats[&k].route(), &route);
    });
}

#[derive(Default)]
struct Driver {
    scope: e_runtime::transcript_key::Scope,
    publisher: crate::port::transcript::Publisher,
}

impl Driver {
    fn send(
        &mut self,
        k: u64,
        first: u64,
        items: &[Item],
        older: bool,
        origin: TranscriptOrigin,
    ) -> Event {
        let keys: Vec<_> = (first..)
            .take(items.len())
            .map(|i| self.scope.history(i))
            .collect();
        Event::Transcript(
            k,
            self.publisher.publish(
                self.scope.view(),
                keys.iter().zip(items).map(|(key, item)| (key, 1, item)),
                origin,
                older,
                None,
                false,
            ),
        )
    }
}

fn snapshot(k: u64, items: Vec<Item>, older: bool, origin: TranscriptOrigin) -> Event {
    Driver::default().send(k, 1, &items, older, origin)
}

fn bot_catalog(app: &OpenDesktop) -> Event {
    use e_runtime::bot::{Profile, Request, Snapshot};
    Event::Bots(
        Request::List,
        Ok(Snapshot {
            profiles: vec![Profile {
                id: "test".into(),
                root: app._dir.path().into(),
                name: "Nova".into(),
                hidden: false,
                shape: Default::default(),
                tone: Default::default(),
            }],
            ..Default::default()
        }),
    )
}

#[gpui::test]
fn scrollback_omits_hidden_bot_activity_even_when_the_catalog_arrives_late(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    let mut items = vec![Item::User("first".into())];
    items.extend((0..40).map(|i| Item::Thinking(format!("work {i}").into())));
    items.extend([Item::Progress("pending".into()), Item::CallbackSilent]);
    items.extend((0..40).map(|i| Item::User(format!("message {i}"))));
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let list = cx.update(|cx| {
        let chat = &app.view.read(cx).chats[&app.k];
        let list = chat.viewport.list.clone().unwrap();
        let index = chat
            .transcript
            .rows
            .iter()
            .position(|r| r.items.start == 44)
            .unwrap();
        list.scroll_to(gpui::ListOffset {
            item_ix: index,
            offset_in_item: px(11.),
        });
        list
    });
    app.tx.try_send(bot_catalog(&app)).unwrap();
    cx.run_until_parked();
    assert_eq!(
        list.item_count(),
        42,
        "41 visible bubbles plus the composer"
    );
    assert_eq!(list.logical_scroll_top().item_ix, 2);
    assert_eq!(list.logical_scroll_top().offset_in_item, px(11.));
}

#[gpui::test]
fn workspace_bot_read_time_follows_only_the_latest_unanswered_live_bubble(cx: &mut TestAppContext) {
    use TranscriptOrigin::{History, Live};
    let app = open_desktop(cx);
    let k = app.k;
    let mut driver = Driver::default();
    let mut items = vec![Item::User("history".into())];
    let send = |cx: &mut TestAppContext, event| {
        app.tx.try_send(event).unwrap();
        cx.run_until_parked();
    };
    let shown = |cx: &mut TestAppContext, ms| {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&k];
            let read = chat.motion.read_time.as_ref()?;
            Some((
                chat.transcript.index.resolve(read.token)?,
                read.label.clone()?,
            ))
        })
    };
    send(cx, bot_catalog(&app));
    send(cx, driver.send(k, 1, &items, false, History));
    assert_eq!(shown(cx, 600), None);
    items.push(Item::User("quick".into()));
    send(cx, driver.send(k, 1, &items, false, Live));
    items.push(Item::Answer(crate::port::Answer::streaming("ok".into())));
    send(cx, driver.send(k, 1, &items, false, Live));
    assert_eq!(shown(cx, 600), None);
    items.push(Item::User("retry".into()));
    send(cx, driver.send(k, 1, &items, false, Live));
    assert!(shown(cx, 500).is_some());
    send(cx, Event::State(k, Status::Failed));
    assert_eq!(shown(cx, 0), None);
    send(cx, Event::State(k, Status::Working));
    items.push(Item::User("repeat".into()));
    send(cx, driver.send(k, 1, &items, false, Live));
    assert_eq!(shown(cx, 400), None);
    items.push(Item::User("repeat".into()));
    send(cx, driver.send(k, 1, &items, false, Live));
    assert_eq!(shown(cx, 499), None);
    let read = shown(cx, 1).unwrap();
    assert_eq!(read.0, items.len() - 1);
    chrono::NaiveTime::parse_from_str(&read.1, "已读 %H:%M").unwrap();
    items.extend([
        read_image(&app),
        Item::Answer(crate::port::Answer::streaming(" ".into())),
    ]);
    send(cx, driver.send(k, 1, &items, false, Live));
    assert_eq!(shown(cx, 500), Some(read));
    let answer = driver.scope.history(items.len() as u64);
    let patch = driver
        .publisher
        .suffix(driver.scope.view(), &answer, 2, "好".into(), false)
        .unwrap();
    send(cx, Event::Transcript(k, patch));
    assert_eq!(shown(cx, 0), None);
    cx.update(|cx| {
        assert!(
            app.view.read(cx).chats[&k]
                .transcript
                .rows
                .iter()
                .any(|row| row.items.contains(&(items.len() - 1)))
        )
    });
}

fn read_image(app: &OpenDesktop) -> Item {
    use crate::port::{ReadImage, ToolDetail};
    let path = app._dir.path().join("shot.png");
    image::RgbImage::new(64, 64).save(&path).unwrap();
    Item::Tool {
        label: "Read shot.png".into(),
        detail: ToolDetail {
            images: [ReadImage {
                id: 1,
                path: "shot.png".into(),
            }]
            .into(),
            succeeded: true,
            ..Default::default()
        },
        timing: Default::default(),
        snapshot: None,
    }
}

#[gpui::test]
fn gallery_reflow_keeps_markdown_painted_on_the_first_frame(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    app.tx
        .try_send(snapshot(
            app.k,
            vec![
                read_image(&app),
                Item::Answer("**Check:** keep ~~this paragraph~~ visible.".into()),
            ],
            false,
            TranscriptOrigin::Live,
        ))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(app.handle, |_, w, cx| {
        // GPUI paints the paragraph's strikethrough as an underline primitive.
        assert_eq!(w.painted_underlines().len(), 1);
        app.view
            .update(cx, |s, _| s.chats.get_mut(&app.k).unwrap().toggle());
        w.draw(cx).clear(cx);
        assert_eq!(w.painted_underlines().len(), 1);
    })
    .unwrap();
}

#[gpui::test]
fn replacement_during_gallery_decode_cannot_reuse_a_retired_image(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let valid = read_image(&app);
    let mut missing = valid.clone();
    let Item::Tool { detail, .. } = &mut missing else {
        unreachable!()
    };
    detail.images = [crate::port::ReadImage {
        id: 1,
        path: "missing.png".into(),
    }]
    .into();
    for (old, new, ready) in [(&valid, &missing, false), (&missing, &valid, true)] {
        for item in [old, new] {
            app.tx
                .try_send(snapshot(
                    app.k,
                    vec![item.clone()],
                    false,
                    TranscriptOrigin::Live,
                ))
                .unwrap();
        }
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(app.view.read(cx).chats[&app.k].gallery.active(), ready));
    }
}

#[gpui::test]
fn gallery_releases_layout_from_the_tail_even_when_scrolled_up(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let mut items = vec![read_image(&app)];
    let mut driver = Driver::default();
    let mut publish = |cx: &mut TestAppContext, items: &[Item]| {
        app.tx
            .try_send(driver.send(k, 1, items, false, TranscriptOrigin::Live))
            .unwrap();
        cx.run_until_parked();
    };
    publish(cx, &items);
    let list = cx.update(|cx| app.view.read(cx).chats[&k].viewport.list.clone().unwrap());
    let top = || {
        list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        })
    };
    top();
    assert!(list.bounds_for_item(0).unwrap().size.height > px(150.));
    items.extend((0..100).map(|i| Item::User(format!("message {i}"))));
    publish(cx, &items);
    cx.update_window(app.handle, |_, w, cx| w.simulate_next_frame(cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(list.logical_scroll_top().item_ix, 0);
    assert!(list.bounds_for_item(0).unwrap().size.height < px(100.));
    list.scroll_to_end();
    publish(cx, &items);
    top();
    publish(cx, &items);
    assert!(list.bounds_for_item(0).unwrap().size.height < px(100.));
    assert_eq!(list.logical_scroll_top().item_ix, 0);
}

fn selectable_reply(
    window: &mut gpui::VisualTestContext,
    bounds: Bounds<gpui::Pixels>,
) -> gpui::Point<gpui::Pixels> {
    (50..340)
        .step_by(12)
        .find_map(|y| {
            let p = bounds.origin + gpui::point(px(75.), px(y as f32));
            window.simulate_mouse_move(p, None, Default::default());
            window
                .update(|w, cx| kit::base::TextSelection::is_selectable_at(p, w, cx))
                .then_some(p)
        })
        .expect("selectable answer")
}

#[gpui::test]
fn quote_selected_code_and_table_text_from_history(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    for (index, body) in [
        "```rust\nlet selected_value = selected_value;\n```",
        "| **selected_value** |\n| --- |\n| `selected_value` |",
    ]
    .into_iter()
    .enumerate()
    {
        app.tx
            .try_send(snapshot(
                app.k,
                vec![Item::Answer(body.into())],
                false,
                TranscriptOrigin::History,
            ))
            .unwrap();
        window.run_until_parked();
        let bounds =
            window.update(|_, cx| app.view.read(cx).chats[&app.k].viewport.scroll.bounds());
        let start = selectable_reply(&mut window, bounds);
        let end = start + gpui::point(px(45.), px(0.));
        let left = gpui::MouseButton::Left;
        window.simulate_mouse_down(start, left, Default::default());
        window.simulate_mouse_move(end, left, Default::default());
        window.simulate_mouse_up(end, left, Default::default());
        window.update(|w, cx| w.simulate_next_frame(cx));
        window.run_until_parked();
        let selected = window.update(|w, cx| kit::base::TextSelection::selected_text(w, cx));
        assert!(
            !selected.trim().is_empty() && body.contains(selected.trim()),
            "{selected:?} in {body}"
        );
        press(app.handle, &mut window, "tab", false);
        press(app.handle, &mut window, "enter", false);
        window.update(|_, cx| {
            let chat = &app.view.read(cx).chats[&app.k];
            let editor = chat.input_editor().unwrap().read(cx);
            let tokens = editor.tokens();
            assert_eq!(tokens.len(), index + 1, "{body}");
            let quote = crate::ui::citations::token_quote(tokens[index].token()).unwrap();
            assert_eq!(quote.selected, selected.trim_end_matches('\n'));
        });
    }
}

#[gpui::test]
fn virtual_tool_tail_keeps_preview_while_responding(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let mut items: Vec<_> = (0..60)
        .map(|i| Item::User(format!("message {i}")))
        .collect();
    let tool = items.len();
    items.push(Item::Tool {
        label: "Read result.txt".into(),
        detail: "done".to_owned().into(),
        snapshot: None,
        timing: crate::port::ActivityTiming::Finished(std::time::Duration::from_millis(50)),
    });
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::Live))
        .unwrap();
    app.tx.try_send(Event::Responding(app.k, true)).unwrap();
    cx.run_until_parked();
    for (key, following) in [("secondary-home", false), ("secondary-end", true)] {
        press(app.handle, cx, key, false);
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&app.k];
            let list = chat.viewport.list.as_ref().unwrap();
            assert_eq!(list.is_following_tail(), following);
            assert_eq!(chat.selected_index(), Some(tool));
        });
    }
}

#[gpui::test]
fn scrollback_crosses_long_replies_without_skipping_pixels(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let table = "| Step | Description |\n|---|---|\n".to_owned()
        + &"| Build | A long description that pushes the table past synchronous parsing. |\n"
            .repeat(70);
    let mut items = vec![Item::User("start".into()), Item::Answer(table.into())];
    items.extend((0..36).map(|i| Item::User(format!("message {i}"))));
    items.push(Item::Answer("Last reply.\n\n".repeat(34).into()));
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let k = app.k;
    let list = cx.update(|cx| app.view.read(cx).chats[&k].viewport.list.clone().unwrap());
    let mut expected = 0.;
    for ticks in [1, 1, 6, 1, 1, 6, 1, 1, 6] {
        cx.update_window(app.handle, |_, w, cx| {
            for _ in 0..ticks {
                wheel(w, cx, &list, 190.);
            }
        })
        .unwrap();
        cx.run_until_parked();
        let gap = cx.update(|cx| app.view.read(cx).chats[&k].viewport.bottom_gap());
        expected += 190. * ticks as f32;
        assert!(
            (gap - expected).abs() < 1.,
            "expected {expected}px, got {gap}px"
        );
    }
    assert_eq!(list.logical_scroll_top().item_ix, 1);
}

fn wheel(w: &mut gpui::Window, cx: &mut gpui::App, list: &gpui::ListState, dy: f32) {
    w.dispatch_event(
        PlatformInput::Scroll(gpui::ScrollEvent {
            position: list.viewport_bounds().center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
            ..Default::default()
        }),
        cx,
    );
}

#[gpui::test]
fn scrollback_reentry_keeps_the_next_message_on_every_frame(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let prose = format!(
        "## 方案\n\n{}\n\n---\n\n",
        "重复滚动时，下一条消息必须保持在视口里。".repeat(6)
    )
    .repeat(32);
    let table = "| Step | Description |\n|---|---|\n".to_owned()
        + &"| Build | This nested table needs a separate background parse. |\n".repeat(80);
    let mut items = vec![Item::User("start".into())];
    for body in [prose, table] {
        items.push(Item::Answer(format!("{body}\n\n~~end~~").into()));
        items.push(Item::Answer("~~next~~".into()));
    }
    items.extend((0..36).map(|i| Item::User(format!("message {i}"))));
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let list = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .viewport
            .list
            .clone()
            .unwrap()
    });
    for next in [4, 2] {
        let show_next = || {
            list.scroll_to(gpui::ListOffset {
                item_ix: next,
                offset_in_item: px(0.),
            })
        };
        show_next();
        cx.update_window(app.handle, |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(app.handle, |_, w, cx| {
            list.set_follow_mode(gpui::FollowMode::Tail);
            w.draw(cx).clear(cx);
            show_next();
            w.draw(cx).clear(cx);
            let range = list.max_offset_for_scrollbar().y;
            let mut offset = 0.;
            for dy in [150., 100., -100., -150., 150.] {
                wheel(w, cx, &list, dy);
                w.draw(cx).clear(cx);
                offset += dy;
                assert_eq!(
                    list.max_offset_for_scrollbar().y,
                    range,
                    "next {next}, dy {dy}"
                );
                assert_eq!(
                    list.bounds_for_item(next).unwrap().top(),
                    list.viewport_bounds().top() + px(offset)
                );
                assert!(w.painted_underlines().len() >= if offset > 0. { 2 } else { 1 });
            }
        })
        .unwrap();
        cx.run_until_parked();
    }
    let wide = list.bounds_for_item(1).unwrap().size.height;
    for width in [720., 1200.] {
        cx.simulate_window_resize(app.handle, size(px(width), px(800.)));
        cx.run_until_parked();
        let bounds = list.bounds_for_item(1).unwrap();
        assert_eq!(bounds.size.height > wide, width < 1200.);
        assert!(
            bounds.bottom() > list.viewport_bounds().top()
                && bounds.bottom() < list.viewport_bounds().bottom(),
            "lost the end of the reply after resizing to {width}px: {bounds:?}"
        );
    }
}

#[gpui::test]
fn scrollback_into_a_cold_table_keeps_wheel_input(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let table = "| Step | Description |\n|---|---|\n".to_owned()
        + &"| Build | This nested table needs a separate background parse. |\n".repeat(180);
    let mut items = vec![Item::User("start".into()), Item::Answer(table.into())];
    items.extend((0..36).map(|i| Item::User(format!("message {i}"))));
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let list = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .viewport
            .list
            .clone()
            .unwrap()
    });
    cx.update_window(app.handle, |_, w, cx| {
        list.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        w.draw(cx).clear(cx);
        // The cold overdraw must not delay input within the already measured messages.
        wheel(w, cx, &list, -150.);
        w.draw(cx).clear(cx);
        wheel(w, cx, &list, 150.);
        w.draw(cx).clear(cx);
        assert_eq!(
            list.bounds_for_item(2).unwrap().top(),
            list.viewport_bounds().top()
        );
        for dy in [150., 120., 120.] {
            wheel(w, cx, &list, dy);
            w.draw(cx).clear(cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        list.bounds_for_item(2).unwrap().top(),
        list.viewport_bounds().top() + px(390.)
    );
    // Hide the entire transcript for a frame. Only the list's measurements survive.
    cx.update_window(app.handle, |_, w, cx| {
        list.set_follow_mode(gpui::FollowMode::Tail);
        for full in [true, false] {
            app.view.update(cx, |s, cx| {
                s.chats.get_mut(&app.k).unwrap().panels.full = full;
                cx.notify();
            });
            w.draw(cx).clear(cx);
        }
        list.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        w.draw(cx).clear(cx);
        let range = list.max_offset_for_scrollbar().y;
        for _ in 0..3 {
            wheel(w, cx, &list, 130.);
            w.draw(cx).clear(cx);
            assert_eq!(list.max_offset_for_scrollbar().y, range);
            assert!(list.bounds_for_item(2).unwrap().top() >= list.viewport_bounds().top());
        }
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        list.bounds_for_item(2).unwrap().top(),
        list.viewport_bounds().top() + px(390.)
    );
}

#[gpui::test]
fn scrollback_requests_history_and_keeps_the_reading_position(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let mut driver = Driver::default();
    let mut history = |start, older| {
        app.tx
            .try_send(
                driver.send(
                    k,
                    start,
                    &(start..100)
                        .map(|i| Item::User(format!("message {i}")))
                        .collect::<Vec<_>>(),
                    older,
                    TranscriptOrigin::History,
                ),
            )
            .unwrap();
    };
    history(50, true);
    cx.run_until_parked();
    let list = cx.update(|cx| app.view.read(cx).chats[&k].viewport.list.clone().unwrap());
    assert!(app.rx.is_empty());
    press(app.handle, cx, "secondary-home", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Older(key)) if key == k));
    // Deliver two wheel events after the prepend but before the next paint.
    let position = list.viewport_bounds().center();
    let _wheel = cx
        .update_window(app.handle, |_, w, cx| {
            let mut sent = false;
            w.observe(&app.view, cx, move |_, w, cx| {
                if std::mem::replace(&mut sent, true) {
                    return;
                }
                for _ in 0..2 {
                    w.dispatch_event(
                        PlatformInput::Scroll(gpui::ScrollEvent {
                            position,
                            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(10.))),
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            })
        })
        .unwrap();
    history(0, false);
    cx.run_until_parked();
    assert_eq!(list.logical_scroll_top().item_ix, 49);
    assert_eq!(
        list.bounds_for_item(50).unwrap().top(),
        list.viewport_bounds().top() + px(20.)
    );
    press(app.handle, cx, "secondary-home", false);
    assert_eq!(list.logical_scroll_top().item_ix, 0);
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn scrollback_keeps_the_visible_tool_when_live_work_closes(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let mut driver = Driver::default();
    let tool = |i| Item::Tool {
        label: format!("Bash echo {i}"),
        detail: Default::default(),
        snapshot: None,
        timing: Default::default(),
    };
    let mut items = vec![Item::User("start".into()); 40];
    items.extend((0..80).map(tool));
    let mut publish = |items: &[Item], cx: &mut TestAppContext| {
        app.tx
            .try_send(driver.send(app.k, 1, items, false, TranscriptOrigin::Live))
            .unwrap();
        cx.run_until_parked();
    };
    app.tx
        .try_send(Event::State(app.k, Status::Working))
        .unwrap();
    publish(&items, cx);
    let list = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .viewport
            .list
            .clone()
            .unwrap()
    });
    cx.update_window(app.handle, |_, w, cx| {
        w.dispatch_event(
            PlatformInput::Scroll(gpui::ScrollEvent {
                position: list.viewport_bounds().center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(96.))),
                ..Default::default()
            }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    let reading = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let top = list.logical_scroll_top();
            let chat = &app.view.read(cx).chats[&app.k];
            (
                chat.transcript
                    .rows
                    .get(top.item_ix)
                    .map(|r| r.items.clone()),
                top.offset_in_item,
            )
        })
    };
    let before = reading(cx);
    assert!((43..117).contains(&before.0.as_ref().unwrap().start));
    for next in [tool(80), Item::Answer("Done".into())] {
        items.push(next);
        publish(&items, cx);
        assert_eq!(reading(cx), before, "after {} items", items.len());
    }
}

#[gpui::test]
fn compact_keeps_visible_progress_anchored_inside_a_fold(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let mut items = vec![Item::Thinking("first".into()); 4];
    items.push(Item::Progress("sending".into()));
    items.push(Item::Thinking("last".into()));
    items.extend((0..40).map(|i| Item::User(format!("later {i}"))));
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::Live))
        .unwrap();
    cx.run_until_parked();
    let list = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .viewport
            .list
            .clone()
            .unwrap()
    });
    list.scroll_to(gpui::ListOffset {
        item_ix: 4,
        offset_in_item: px(4.),
    });
    for (compact, expected) in [(true, 1), (false, 4)] {
        cx.update_window(app.handle, |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.set_compact_tool_calls(compact, w);
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(list.logical_scroll_top().item_ix, expected);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(4.));
    }
}

#[gpui::test]
fn grouped_history_preserves_the_selected_member_fold_and_pixel_anchor(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    let mut driver = Driver::default();
    let read = || Item::Tool {
        label: "Read same.txt".into(),
        detail: "identical details".to_owned().into(),
        snapshot: None,
        timing: Default::default(),
    };
    let mut items = vec![read(), read()];
    items.extend((0..8).map(|i| Item::Thinking(format!("step {i}").into())));
    items.push(Item::Answer("closed".into()));
    items.extend((0..60).map(|i| Item::User(format!("message {i}"))));
    items.push(Item::Answer("stream".into()));
    app.view.update(cx, |s, _| {
        let c = s.chats.get_mut(&k).unwrap();
        c.preview.prefs.selected = Some(0);
        c.preview.prefs.selected_history = Some(51);
    });
    app.tx
        .try_send(driver.send(k, 50, &items, true, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    let (list, owner) = app.view.update(cx, |s, _| {
        let c = s.chats.get_mut(&k).unwrap();
        assert_eq!(c.selected_index(), Some(1));
        c.select(1, true);
        c.preview.manual_preview = true;
        let fold = c
            .transcript
            .rows
            .iter()
            .find(|r| r.fold.is_some())
            .unwrap()
            .items
            .start;
        c.toggle_fold(c.transcript.index.token(fold));
        (
            c.viewport.list.clone().unwrap(),
            c.transcript.index.source(1),
        )
    });
    press(app.handle, cx, "secondary-home", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Older(key)) if key == k));
    list.scroll_to(gpui::ListOffset {
        item_ix: 0,
        offset_in_item: px(4.),
    });
    for (first, page, top) in [
        (48, vec![Item::Thinking("earlier".into()), read()], 1),
        (
            46,
            vec![Item::User("older".into()), Item::Thinking("first".into())],
            3,
        ),
    ] {
        items.splice(0..0, page);
        app.tx
            .try_send(driver.send(k, first, &items, first > 46, TranscriptOrigin::History))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&k];
            assert_eq!(
                chat.transcript.index.current(owner),
                Some((51 - first) as usize)
            );
            assert_eq!(chat.selected_index(), chat.transcript.index.current(owner));
            assert!(
                chat.preview.manual_preview
                    && chat
                        .transcript
                        .rows
                        .iter()
                        .any(|r| r.fold.is_some() && r.items.is_empty())
            );
            assert!(!list.is_following_tail());
            assert_eq!(list.logical_scroll_top().item_ix, top);
            assert_eq!(list.logical_scroll_top().offset_in_item, px(4.));
        });
    }
    let answer = driver.scope.history(46 + items.len() as u64 - 1);
    for (revision, suffix) in [(2, " one"), (3, " two")] {
        let delta = driver
            .publisher
            .suffix(driver.scope.view(), &answer, revision, suffix.into(), false)
            .unwrap();
        app.tx.try_send(Event::Transcript(k, delta)).unwrap();
        cx.run_until_parked();
    }
    assert_eq!(list.logical_scroll_top().item_ix, 3);
    press(app.handle, cx, "secondary-end", false);
    assert!(list.is_following_tail());
    cx.update(|cx| {
        let chat = &app.view.read(cx).chats[&k];
        assert_eq!(chat.preview.prefs.selected_history, Some(51));
        assert!(chat.preview.manual_preview);
        assert!(matches!(chat.transcript.items.last(), Some(Item::Answer(a)) if a.text == "stream one two"));
        assert_eq!(chat.transcript.items.len(), items.len());
    });
    app.tx
        .try_send(Driver::default().send(
            k,
            500,
            &[read(), read()],
            false,
            TranscriptOrigin::History,
        ))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let chat = &app.view.read(cx).chats[&k];
        assert!(chat.transcript.index.current(owner).is_none());
        assert!(!chat.preview.manual_preview);
        assert_eq!(chat.preview.prefs.selected_history, Some(501));
    });
}

#[gpui::test]
fn background_snapshot_and_retirement_leave_the_active_picker_and_draft_local(
    cx: &mut TestAppContext,
) {
    use gpui::Focusable;
    let OpenDesktop {
        handle,
        view,
        tx,
        rx,
        k,
        _dir,
    } = open_desktop(cx);
    let mut driver = Driver::default();
    let mut items = vec![Item::Thinking("same".into()), Item::Thinking("same".into())];
    items.extend((0..60).map(|i| Item::User(format!("row {i}"))));
    tx.try_send(driver.send(k, 10, &items, true, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    press(handle, cx, "secondary-home", false);
    assert!(matches!(rx.try_recv(), Ok(Command::Older(key)) if key == k));
    let (other, editor, mut info, private) = cx
        .update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| {
                let chat = s.chats.get_mut(&k).unwrap();
                let info = chat.session.info.clone();
                let editor = chat.composer.editor.clone().unwrap();
                editor.update(cx, |e, cx| e.set_value("private draft", w, cx));
                let mut private = info.route.clone();
                private.model.as_mut().unwrap().model = "next-only".into();
                chat.composer.selection = Some(private.clone());
                chat.select(0, true);
                chat.preview.manual_preview = true;
                s.create(info.cwd.clone(), None, w, cx);
                (s.current, editor, info, private)
            })
        })
        .unwrap();
    assert_ne!(other, k);
    assert!(matches!(rx.try_recv(), Ok(Command::Attach { key, .. }) if key == other));
    info.id = "another".into();
    tx.try_send(Event::Attached(other, info)).unwrap();
    items.insert(0, Item::User("earlier".into()));
    tx.try_send(driver.send(k, 9, &items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| view.read(cx).current), other);
    for key in [k, other].into_iter().cycle().take(10) {
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| s.activate(key, None, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| view.read(cx).current), key);
        assert!(
            rx.try_recv().is_err(),
            "switching an open tab must not send a command"
        );
    }
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.activate(k, None, w, cx);
            editor.update(cx, |e, cx| e.focus(w, cx));
        })
    })
    .unwrap();
    tx.try_send(Event::State(k, Status::Working)).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            use crate::desktop::RowAction;
            let before = s.session_groups("");
            s.run_row_action(k, RowAction::Hide, w, cx);
            s.run_row_action(k, RowAction::Stop, w, cx);
            assert!(s.is_open_chat(k));
            s.request_close(k, w, cx);
            assert_eq!(s.session_groups(""), before);
            assert_eq!(s.chats[&k].session.status, Status::Working);
            s.run_row_action(k, RowAction::Stop, w, cx);
            assert!(matches!(rx.try_recv(), Ok(Command::StopAll(key)) if key == k));
            assert!(rx.is_empty());
        });
    })
    .unwrap();
    tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(view.read(cx).chats[&k].session.status, Status::Idle));
    tx.try_send(Event::State(k, Status::Unread)).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert_eq!(s.chats[&k].session.status, Status::Unread);
            s.activate(k, None, w, cx);
            assert!(rx.is_empty());
        });
    })
    .unwrap();
    press(handle, cx, "secondary-l", false);
    tx.try_send(snapshot(
        other,
        vec![Item::Thinking("background".into())],
        true,
        TranscriptOrigin::History,
    ))
    .unwrap();
    tx.try_send(Driver::default().send(k, 9, &items, false, TranscriptOrigin::History))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert_eq!(s.chats[&other].transcript.items.len(), 1);
            s.run_row_action(other, crate::desktop::RowAction::Hide, w, cx);
            assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&other)));
        });
    })
    .unwrap();
    tx.try_send(snapshot(
        other,
        vec![Item::Notice("late".into())],
        false,
        TranscriptOrigin::Live,
    ))
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = view.read(cx);
        assert_eq!(s.current, k);
        assert!(matches!(s.menu, Some((Menu::Models(key), _)) if key == k));
        assert!(!s.chats.contains_key(&other));
        let retired = s
            .chats
            .values()
            .find(|c| c.session.info.id == "another")
            .unwrap();
        assert!(retired.transcript.items.is_empty() && retired.composer.editor.is_none());
        let c = &s.chats[&k];
        assert_eq!(c.route(), &private);
        assert_eq!(c.selected_index(), Some(1));
        assert!(c.preview.manual_preview);
        assert_eq!(
            c.viewport
                .list
                .as_ref()
                .unwrap()
                .logical_scroll_top()
                .item_ix,
            1
        );
        assert_eq!(editor.read(cx).value().as_ref(), "private draft");
    });
    press(handle, cx, "escape", false);
    cx.update_window(handle, |_, w, cx| {
        assert!(editor.read(cx).focus_handle(cx).is_focused(w))
    })
    .unwrap();
}

#[gpui::test]
fn paging_follows_conversation_focus(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let k = app.k;
    app.tx
        .try_send(snapshot(
            k,
            vec![
                Item::Thinking("Preview text.\n\n".repeat(60).into()),
                Item::Answer("Selectable reply text.\n\n".repeat(60).into()),
            ],
            false,
            TranscriptOrigin::History,
        ))
        .unwrap();
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let (scroll, preview, editor) = cx.update(|cx| {
        let c = &app.view.read(cx).chats[&k];
        (
            c.viewport.scroll.clone(),
            c.preview.detail.clone(),
            c.composer.editor.clone().unwrap(),
        )
    });
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    for (draft, selected, pages) in [
        ("", false, true),
        ("single line", false, true),
        ("selected", true, false),
        ("two\nlines", false, false),
    ] {
        window.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.set_value(draft, w, cx);
                e.focus(w, cx);
                if selected {
                    e.set_selected_range(0..draft.len(), cx);
                }
            })
        });
        window.run_until_parked();
        let before = scroll.offset().y;
        press(app.handle, &mut window, "pageup", false);
        assert_eq!(scroll.offset().y > before, pages, "draft: {draft:?}");
        press(app.handle, &mut window, "secondary-end", false);
    }
    let click = |window: &mut gpui::VisualTestContext, p| {
        window.simulate_mouse_move(p, None, Default::default());
        window.simulate_click(p, Default::default());
    };
    let bounds = scroll.bounds();
    click(&mut window, bounds.origin + gpui::point(px(4.), px(40.)));
    press(app.handle, &mut window, "secondary-home", false);
    assert_eq!(scroll.offset().y, px(0.), "transcript whitespace");
    let reply = selectable_reply(&mut window, bounds);
    click(&mut window, reply);
    press(app.handle, &mut window, "pagedown", false);
    assert!(scroll.offset().y < px(0.), "reply text");
    let before = scroll.offset();
    click(&mut window, preview.bounds().center());
    press(app.handle, &mut window, "secondary-end", false);
    assert!(preview.offset().y < px(0.), "preview body");
    assert_eq!(scroll.offset(), before);
}

#[gpui::test]
fn paging_preview_and_projects(cx: &mut TestAppContext) {
    let OpenDesktop {
        handle,
        view,
        tx,
        k,
        _dir,
        rx: _rx,
    } = open_desktop(cx);
    tx.try_send(snapshot(
        k,
        vec![Item::Thinking("Preview text.\n\n".repeat(55).into())],
        false,
        TranscriptOrigin::History,
    ))
    .unwrap();
    cx.run_until_parked();
    view.update(cx, |s, cx| {
        let chat = s.chats.get_mut(&k).unwrap();
        chat.select(0, true);
        chat.panels.full = true;
        cx.notify();
    });
    cx.run_until_parked();
    for projects in [false, true] {
        if projects {
            view.update(cx, |s, cx| {
                s.current = 0;
                s.projects
                    .extend((0..50).map(|i| _dir.path().join(format!("project-{i}"))));
                cx.notify();
            });
            cx.run_until_parked();
        }
        let scroll = cx.update(|cx| {
            let s = view.read(cx);
            if projects {
                s.project_scroll.clone()
            } else {
                s.chats[&k].preview.detail.clone()
            }
        });
        press(handle, cx, "pagedown", false);
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(50));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let fraction = f32::from(-scroll.offset().y) / f32::from(scroll.bounds().size.height);
        assert!(
            (0.43..0.52).contains(&fraction),
            "projects={projects}: {fraction}"
        );
        cx.update_window(handle, |_, w, cx| {
            w.dispatch_event(
                PlatformInput::Scroll(gpui::ScrollEvent {
                    position: scroll.bounds().center(),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(24.))),
                    ..Default::default()
                }),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        let interrupted = scroll.offset().y;
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(700));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(scroll.offset().y, interrupted);
        cx.update(|cx| cx.set_reduce_motion(true));
        press(handle, cx, "pageup", false);
        assert_eq!(scroll.offset().y, px(0.));
        cx.update(|cx| cx.set_reduce_motion(false));
    }
}

#[gpui::test]
fn composer_history_preserves_tokens_and_pending_imports(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        rx,
        k,
        ..
    } = open_desktop(cx);
    let editor = cx.update(|cx| view.read(cx).chats[&k].composer.editor.clone().unwrap());
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |field, cx| {
            field.focus(w, cx);
            field.set_value("draft", w, cx);
            field.set_selected_range(0..5, cx);
        })
    })
    .unwrap();
    press(handle, cx, "secondary-c", false);
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "draft"));
    let import = cx
        .update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| {
                editor.update(cx, |field, cx| field.set_selected_range(5..5, cx));
                s.reserve_attachment(k, w, cx).unwrap()
            })
        })
        .unwrap();
    press(handle, cx, "ctrl-c", true);
    cx.update(|cx| {
        assert!(editor.read(cx).value().is_empty());
        assert!(
            view.read(cx).chats[&k]
                .composer
                .attachments
                .files
                .is_empty()
        );
    });
    let path = _dir.path().join("note.txt");
    std::fs::write(&path, "note").unwrap();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.finish_attachment(
                k,
                import,
                crate::attachments::File::inspect(path.clone(), None),
                w,
                cx,
            );
        })
    })
    .unwrap();
    press(handle, cx, "ctrl-c", false);
    press(handle, cx, "up", false);
    cx.update(|cx| {
        assert_eq!(editor.read(cx).value().as_str(), "draft[#1]");
        assert_eq!(editor.read(cx).tokens().len(), 1);
        assert_eq!(
            view.read(cx).chats[&k].composer.attachments.files[&1]
                .as_ref()
                .unwrap()
                .path,
            path
        );
    });
    press(handle, cx, "down", false);
    cx.update(|cx| assert!(editor.read(cx).value().is_empty()));
    assert!(rx.is_empty());
}

#[gpui::test]
fn desktop_workspace_trust_defaults_to_cancel_and_retains_newer_edits(cx: &mut TestAppContext) {
    let OpenDesktop {
        _dir,
        handle,
        view,
        tx,
        rx,
        k,
    } = open_desktop(cx);
    let editor = cx.update(|cx| view.read(cx).chats[&k].composer.editor.clone().unwrap());
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |field, cx| {
            field.set_value("unsent question", w, cx);
            field.focus(w, cx);
        });
    })
    .unwrap();
    press(handle, cx, "enter", false);
    let Command::Send(_, submitted, ..) = rx.try_recv().unwrap() else {
        panic!("expected a send")
    };
    tx.try_send(Event::Accepted(k, None)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(editor.read(cx).value().is_empty()));
    let workspace = format!("C:\\庭園\\{}\\最后目录", "道路 with spaces\\".repeat(24));
    for (nonce, key) in [(7, "enter"), (8, "escape")] {
        tx.try_send(Event::Decision(
            k,
            Some((
                nonce,
                crate::port::DecisionReview::WorkspaceTrust {
                    workspace: workspace.clone(),
                },
            )),
        ))
        .unwrap();
        cx.run_until_parked();
        press(handle, cx, key, false);
        assert!(
            matches!(rx.try_recv(), Ok(Command::Decide(chat, request, false)) if chat == k && request == nonce)
        );
        assert!(rx.is_empty());
        if nonce == 7 {
            tx.try_send(Event::DecisionUnknown(k, "Delivery unknown".into()))
                .unwrap();
        }
        tx.try_send(Event::Decision(k, None)).unwrap();
        tx.try_send(Event::State(k, Status::Idle)).unwrap();
        tx.try_send(Event::TrustCanceled(k, submitted.clone()))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!view.read(cx).chats[&k].busy());
            assert!(rx.is_empty());
        });
        if nonce == 7 {
            cx.update(|cx| {
                assert_eq!(editor.read(cx).value().as_str(), submitted);
                assert!(view.read(cx).chats[&k].session.decision_warning.is_some());
            });
            press(handle, cx, "enter", false);
            assert!(matches!(rx.try_recv(), Ok(Command::Send(..))));
            tx.try_send(Event::Accepted(k, None)).unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert!(view.read(cx).chats[&k].session.decision_warning.is_none()));
            cx.update_window(handle, |_, w, cx| {
                editor.update(cx, |field, cx| field.set_value("newer", w, cx))
            })
            .unwrap();
        }
    }
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "newer"));
}

#[gpui::test]
fn working_indicator_alone_does_not_select_follow_up_keys(cx: &mut TestAppContext) {
    use e_runtime::composer::ComposerMode;
    let app = open_desktop(cx);
    let k = app.k;
    for (mode, key, expected) in [
        (
            ComposerMode::Ordinary,
            "secondary-enter",
            PromptDelivery::Asap,
        ),
        (ComposerMode::AfterTurn, "enter", PromptDelivery::AfterTurn),
    ] {
        app.tx.try_send(Event::InputMode(k, mode)).unwrap();
        cx.run_until_parked();
        cx.update_window(app.handle, |_, w, cx| {
            let editor = app.view.read(cx).chats[&k].input_editor().unwrap().clone();
            editor.update(cx, |e, cx| {
                e.set_value("next", w, cx);
                e.focus(w, cx);
            });
        })
        .unwrap();
        press(app.handle, cx, key, false);
        assert!(
            matches!(app.rx.try_recv(), Ok(Command::Send(id, text, _, delivery)) if id == k && text == "next" && delivery == expected)
        );
        assert!(app.rx.is_empty());
        app.tx.try_send(Event::Accepted(k, None)).unwrap();
        cx.run_until_parked();
    }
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
    let editor = cx.update(|cx| view.read(cx).chats[&k].composer.editor.clone().unwrap());
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.set_value("draft", w, cx);
            e.focus(w, cx);
        })
    })
    .unwrap();
    press(handle, cx, "secondary-shift-l", false);
    cx.update(|cx| assert!(view.read(cx).menu.is_none()));
    for (key, menu) in [
        ("secondary-l", Menu::Models(k)),
        ("secondary-e", Menu::Effort(k)),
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
    press(handle, cx, "secondary-enter", true);
    assert!(
        matches!(rx.try_recv(),Ok(Command::Send(key,text,_,PromptDelivery::AfterTurn)) if key==k && text=="draft")
    );
    assert!(rx.is_empty());
    cx.update_window(handle, |_, w, cx| {
        editor.update(cx, |field, cx| {
            field.set_value("a\nb\nc", w, cx);
            field.set_selected_range(5..5, cx);
        })
    })
    .unwrap();
    tx.try_send(Event::Accepted(k, None)).unwrap();
    tx.try_send(Event::InputMode(
        k,
        e_runtime::composer::ComposerMode::Ordinary,
    ))
    .unwrap();
    tx.try_send(Event::State(k, Status::Idle)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "a\nb\nc"));
    for position in [3, 1] {
        press(handle, cx, "up", false);
        cx.update(|cx| assert_eq!(editor.read(cx).cursor(), position));
    }
    press(handle, cx, "up", true);
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "a\nb\nc"));
    press(handle, cx, "up", false);
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "draft"));
    press(handle, cx, "down", false);
    cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), "a\nb\nc"));
    tx.try_send(Event::Decision(
        k,
        Some((7, crate::port::DecisionReview::Standard("Confirm?".into()))),
    ))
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
    press(handle, cx, "secondary-enter", false);
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Send(_, _, _, PromptDelivery::Asap))
    ));
    tx.try_send(Event::Accepted(k, None)).unwrap();
    cx.run_until_parked();
    press(handle, cx, "secondary-,", false);
    for _ in 3..crate::ui::menus::settings::pages().len() {
        press(handle, cx, "shift-tab", false);
    }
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
    press(handle, cx, "secondary-n", false);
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
    let frame = |cx: &mut TestAppContext, ms| {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(ms));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    };
    for count in [24, 90] {
        let rows = (0..count)
            .map(|i| Item::User(format!("Row {i}\nwith some additional text")))
            .collect();
        tx.try_send(snapshot(k, rows, false, TranscriptOrigin::History))
            .unwrap();
        cx.run_until_parked();
        press(handle, cx, "pageup", false);
        frame(cx, 50);
        let midway = cx.update(|cx| view.read(cx).chats[&k].viewport.bottom_gap());
        frame(cx, 150);
        let near = cx.update(|cx| view.read(cx).chats[&k].viewport.bottom_gap());
        frame(cx, 500);
        cx.update(|cx| {
            let chat = &view.read(cx).chats[&k];
            let distance = chat.viewport.bottom_gap();
            assert!(
                (0.48..0.58).contains(&(midway / distance)),
                "{midway}/{distance}"
            );
            assert!(
                (0.92..0.98).contains(&(near / distance)),
                "{near}/{distance}"
            );
            assert!(!chat.viewport.at_end(), "rows: {count}");
            if let Some(list) = &chat.viewport.list {
                assert_eq!(
                    list.item_is_below_viewport(chat.transcript.rows.len()),
                    Some(true)
                );
                assert!(
                    list.logical_scroll_top().item_ix > 0,
                    "page up skipped unmeasured rows"
                );
                let distance = px(chat.viewport.bottom_gap());
                let height = list.viewport_bounds().size.height;
                assert!(
                    distance > height * 0.75 && distance < height,
                    "{distance:?} / {height:?}"
                );
            } else {
                let input = chat
                    .composer
                    .editor
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .input_bounds();
                assert!(
                    input.top() >= chat.viewport.scroll.bounds().bottom(),
                    "composer pinned after PageUp"
                );
            }
        });
        press(handle, cx, "pagedown", false);
        frame(cx, 700);
        cx.update(|cx| assert!(view.read(cx).chats[&k].viewport.at_end(), "rows: {count}"));
        press(handle, cx, "secondary-home", false);
        let offset = |cx: &mut gpui::App| {
            let c = &view.read(cx).chats[&k];
            c.viewport.list.as_ref().map_or_else(
                || c.viewport.scroll.offset().y,
                |list| list.scroll_px_offset_for_scrollbar().y,
            )
        };
        assert_eq!(cx.update(offset), px(0.));
        press(handle, cx, "pagedown", false);
        frame(cx, 50);
        let first = cx.update(offset);
        assert!(first < px(0.), "rows: {count}");
        press(handle, cx, "pagedown", false);
        frame(cx, 50);
        let second = cx.update(offset);
        assert!(
            second < first * 2.,
            "repeat did not accumulate: {first:?}, {second:?}"
        );
        press(handle, cx, "pageup", false);
        frame(cx, 16);
        assert!(cx.update(offset) > second, "reverse from current position");
        press(handle, cx, "secondary-end", false);
        frame(cx, 700);
        cx.update(|cx| {
            let chat = &view.read(cx).chats[&k];
            assert!(chat.viewport.at_end());
            let viewport = chat.viewport.list.as_ref().map_or_else(
                || chat.viewport.scroll.bounds(),
                |list| list.viewport_bounds(),
            );
            let input = chat
                .composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .input_bounds();
            assert!(
                viewport.contains(&input.center()),
                "composer missing at end: {count}, {input:?} / {viewport:?}"
            );
        });
    }

    tx.try_send(snapshot(
        k,
        vec![
            Item::Thinking("Preview heading\n\nOnly preview text. ".repeat(4).into()),
            Item::Answer("Transcript only.\n\n".repeat(12).into()),
        ],
        false,
        TranscriptOrigin::History,
    ))
    .unwrap();
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(handle, cx);
    let bounds = window.update(|_, cx| view.read(cx).chats[&k].preview.detail.bounds());
    let start = bounds.origin + gpui::point(px(30.), px(30.));
    let blank = bounds.bottom_left() + gpui::point(px(30.), -px(20.));
    let left = window.update(|_, cx| view.read(cx).chats[&k].viewport.scroll.bounds());
    let reply = selectable_reply(&mut window, left);
    let mut copy_drag = |from, to| {
        window.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        window.simulate_mouse_move(from, None, Default::default());
        window.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_move(from, None, Default::default());
        press(handle, &mut window, "secondary-c", false);
        let keyboard = window.read_from_clipboard().and_then(|item| item.text());
        window.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        window.simulate_mouse_down(from, gpui::MouseButton::Right, Default::default());
        window.simulate_mouse_up(from, gpui::MouseButton::Right, Default::default());
        window.simulate_keystrokes("enter");
        let copied = window.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied, keyboard);
        copied.unwrap_or_default()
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
