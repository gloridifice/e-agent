use super::*;
use crate::{
    desktop::{ChatClose, PanelPlace, PanelTab, RowAction},
    i18n::Language,
    port::{Event, Item, Key, Session, Status, TranscriptOrigin, transcript::Publisher},
    settings::Saved,
    shell::ShellKind,
    ui::Menu,
};
use e_runtime::{BackendId, shared_session::Route, transcript_key::Scope};
use gpui::{AnyWindowHandle, Bounds, Entity, VisualTestContext, WindowBounds, px, size};

struct Fixture {
    root: tempfile::TempDir,
    handle: AnyWindowHandle,
    view: Entity<Desktop>,
    events: async_channel::Sender<Event>,
    commands: async_channel::Receiver<Command>,
    first: Key,
    second: Key,
}

impl Fixture {
    fn open(cx: &mut TestAppContext, overrides: &str) -> Self {
        cx.background_executor.allow_parking();
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().to_owned();
        let second_cwd = cwd.join("temp-session");
        std::fs::create_dir(&second_cwd).unwrap();
        std::fs::write(cwd.join("desktop-demo-key_mapping.toml"), overrides).unwrap();
        let (send, commands) = async_channel::unbounded();
        let (events, rx) = async_channel::unbounded();
        let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/cmd.exe");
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
                |w, cx| {
                    cx.new(|cx| {
                        let mut s = Desktop::new(
                            Startup {
                                demo: true,
                                initial: None,
                                commands: send,
                                events: rx,
                                statuses: Default::default(),
                                cwd: cwd.clone(),
                                path: cwd.join("fixture-layout.json"),
                            },
                            vec![],
                            w,
                            cx,
                        );
                        s.shell.shell = ShellKind::Custom;
                        s.shell
                            .executable
                            .update(cx, |e, cx| e.set_value(cmd.display().to_string(), w, cx));
                        s.shell
                            .args
                            .update(cx, |e, cx| e.set_value("/d\n/q", w, cx));
                        s
                    })
                },
            )
            .unwrap()
        });
        let route = Route {
            backend: BackendId::Pi,
            model: None,
        };
        let sessions = [
            Session {
                temporary: false,
                bot_created_ms: None,
                worktree_count: 0,
                id: "first".into(),
                title: "First".into(),
                cwd,
                route: route.clone(),
            },
            Session {
                temporary: true,
                bot_created_ms: None,
                worktree_count: 0,
                id: "second".into(),
                title: "Second".into(),
                cwd: second_cwd,
                route,
            },
        ];
        events.try_send(Event::Sessions(sessions.to_vec())).unwrap();
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.run_until_parked();
        assert!(matches!(commands.try_recv(), Ok(Command::List)));
        let mut keys = Vec::new();
        for session in sessions {
            let Ok(Command::Attach { key, existing, .. }) = commands.try_recv() else {
                panic!("attach expected")
            };
            assert_eq!(existing.as_ref(), Some(&session.id));
            keys.push(key);
            events.try_send(Event::Attached(key, session)).unwrap();
            events.try_send(Event::Control(key, true)).unwrap();
        }
        cx.run_until_parked();
        Self {
            root,
            handle,
            view,
            events,
            commands,
            first: keys[0],
            second: keys[1],
        }
    }

    fn press(&self, cx: &mut TestAppContext, key: &'static str) {
        cx.update_window(self.handle, |_, w, cx| {
            let keystroke = Keystroke::parse(key).unwrap();
            w.dispatch_keystroke(keystroke.clone(), cx);
            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn command(&self, cx: &mut TestAppContext, text: &str) {
        cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into())));
        self.press(cx, "ctrl-v");
        self.press(cx, "enter");
    }

    fn screen(&self, key: Key, cx: &mut TestAppContext) -> Entity<Screen> {
        cx.update(|cx| {
            self.view.read(cx).panels[&key]
                .as_terminal()
                .unwrap()
                .view
                .clone()
        })
    }

    fn shell_key(&self, chat: Key, cx: &mut TestAppContext) -> Key {
        let PanelTab::Instance(key) = cx.update(|cx| self.view.read(cx).chats[&chat].panels.active)
        else {
            panic!("terminal must be selected")
        };
        key
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        run: impl FnOnce(&mut Desktop, &mut gpui::Window, &mut gpui::Context<Desktop>) -> R,
    ) -> R {
        let out = cx
            .update_window(self.handle, |_, w, cx| {
                self.view.update(cx, |s, cx| run(s, w, cx))
            })
            .unwrap();
        cx.run_until_parked();
        out
    }
}

fn await_condition(
    cx: &mut TestAppContext,
    mut condition: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.background_executor
            .advance_clock(Duration::from_millis(12));
        cx.run_until_parked();
        if condition(cx) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "PTY condition not observed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn workspace_action_review_cannot_approve_a_replacement(cx: &mut TestAppContext) {
    let app = Fixture::open(cx, "");
    let chat = app.first;
    let root = app.root.path();
    let dir = root.join(".eagent");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("actions.toml");
    let config = |value: &str| {
        format!(
            r#"
        [[actions]]
        name = 'Outside'
        type = 'process'
        command = 'exit 1'
        cwd = '..'

        [[actions]]
        name = 'Build'
        type = 'command'
        command = 'Set-Content -Path result -Value $env:BUILD'
        env = {{ BUILD = '{value}' }}
    "#
        )
    };
    std::fs::write(&file, config("first")).unwrap();
    app.update(cx, |s, w, cx| s.activate(chat, None, w, cx));
    let buttons = |cx: &mut TestAppContext| cx.update(|cx| app.view.read(cx).actions.buttons(root));
    await_condition(cx, |cx| buttons(cx).len() == 1);
    let first = buttons(cx)[0].id;
    app.update(cx, |s, w, cx| {
        s.invoke_action(chat, first, false, w, cx);
        assert!(
            s.action_confirmation(chat, first)
                .unwrap()
                .contains("first")
        );
    });
    std::fs::write(&file, config("second")).unwrap();
    await_condition(cx, |cx| buttons(cx).first().is_some_and(|b| b.id != first));
    app.press(cx, "down");
    app.press(cx, "enter");
    let second = buttons(cx)[0].id;
    app.update(cx, |s, w, cx| {
        assert!(!s.actions.busy());
        s.invoke_action(chat, second, false, w, cx);
        assert!(matches!(s.menu, Some((Menu::ConfirmAction(_, id), _)) if id == second));
    });
    app.press(cx, "down");
    app.press(cx, "enter");
    await_condition(cx, |cx| !cx.update(|cx| app.view.read(cx).actions.busy()));
    assert_eq!(
        std::fs::read_to_string(root.join("result")).unwrap().trim(),
        "second"
    );
    std::fs::write(file, config("third")).unwrap();
    await_condition(cx, |cx| {
        buttons(cx)
            .first()
            .is_some_and(|b| b.action.env["BUILD"] == "third")
    });
    app.update(cx, |s, w, cx| {
        let id = s.actions.buttons(root)[0].id;
        s.invoke_action(chat, id, false, w, cx);
        assert!(matches!(s.menu, Some((Menu::ConfirmAction(..), _))));
    });
    assert!(app.commands.is_empty());
}

#[gpui::test]
fn removed_workspace_process_can_still_be_stopped_after_closing_its_panel(cx: &mut TestAppContext) {
    let app = Fixture::open(cx, "");
    let (chat, other) = (app.first, app.second);
    let root = app.root.path();
    let dir = root.join(".eagent");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("actions.toml");
    std::fs::write(
        &file,
        r#"
        [[actions]]
        name = 'Service'
        type = 'process'
        command = '$lock = [IO.File]::Create((Join-Path $PWD ready)); Start-Sleep -Seconds 30'
    "#,
    )
    .unwrap();
    app.update(cx, |s, w, cx| s.activate(chat, None, w, cx));
    let buttons = |cx: &mut TestAppContext| cx.update(|cx| app.view.read(cx).actions.buttons(root));
    await_condition(cx, |cx| !buttons(cx).is_empty());
    let start = buttons(cx)[0].id;
    app.update(cx, |s, w, cx| s.invoke_action(chat, start, false, w, cx));
    app.press(cx, "down");
    app.press(cx, "enter");
    let ready = root.join("ready");
    await_condition(cx, |cx| ready.exists() && buttons(cx)[0].can_stop());
    let running = buttons(cx)[0].clone();
    let panel = running.output.unwrap();
    app.update(cx, |s, w, cx| {
        s.show_action_output(chat, panel, w, cx);
        assert_eq!(s.panel_place(panel), Some(PanelPlace::Conversation(chat)));
        s.request_close(panel, w, cx);
        assert!(s.panel_place(panel).is_none());
        s.activate(other, None, w, cx);
        assert!(
            s.actions
                .buttons(&s.chats[&other].session.info.cwd)
                .is_empty()
        );
    });
    std::fs::remove_file(file).unwrap();
    app.update(cx, |s, w, cx| s.activate(chat, None, w, cx));
    cx.background_executor.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(buttons(cx)[0].can_stop());
    assert_eq!(
        std::fs::File::open(&ready).unwrap_err().raw_os_error(),
        Some(32)
    );
    app.update(cx, |s, w, cx| {
        s.invoke_action(chat, running.id, false, w, cx)
    });
    await_condition(cx, |cx| buttons(cx).is_empty());
    std::fs::File::open(&ready).unwrap();
}

#[gpui::test]
fn shell_exit_closes_only_its_current_tab(cx: &mut TestAppContext) {
    let app = Fixture::open(cx, "");
    let chat = app.first;
    app.update(cx, |s, w, cx| s.activate(chat, None, w, cx));
    app.press(cx, "ctrl-t");
    let first = app.shell_key(chat, cx);
    app.press(cx, "ctrl-t");
    let second = app.shell_key(chat, cx);
    app.command(cx, "exit 7");
    await_condition(cx, |cx| {
        cx.update(|cx| !app.view.read(cx).panels.contains_key(&second))
    });
    app.update(cx, |s, w, cx| {
        assert_eq!(s.focused_terminal(w, cx), Some(first));
        s.move_panel(first, PanelPlace::Dock, w, cx);
    });
    app.press(cx, "ctrl-shift-t");
    let other = cx.update(|cx| app.view.read(cx).current);
    app.screen(first, cx)
        .update(cx, |s, _| s.write(b"exit\r".to_vec()));
    await_condition(cx, |cx| {
        cx.update(|cx| !app.view.read(cx).panels.contains_key(&first))
    });
    app.update(cx, |s, w, cx| {
        assert_eq!(s.focused_terminal(w, cx), Some(other));
        assert!(s.layout.docks().iter().all(|d| !d.tabs.contains(&first)));
    });
    app.command(cx, "exit");
    await_condition(cx, |cx| cx.update(|cx| app.view.read(cx).panels.is_empty()));
    app.update(cx, |s, _, _| {
        assert_eq!(s.current, chat);
        assert_eq!(s.chats[&chat].panels.active, PanelTab::Preview);
    });
}

#[gpui::test]
fn failed_shell_launch_keeps_the_error_tab(cx: &mut TestAppContext) {
    let app = Fixture::open(cx, "");
    app.update(cx, |s, w, cx| {
        s.activate(app.first, None, w, cx);
        let missing = app.root.path().join("missing-shell.exe");
        s.shell.executable.update(cx, |e, cx| {
            e.set_value(missing.display().to_string(), w, cx)
        });
    });
    app.press(cx, "ctrl-t");
    let key = app.shell_key(app.first, cx);
    let screen = app.screen(key, cx);
    await_condition(cx, |cx| cx.update(|cx| screen.read(cx).notice.is_some()));
    assert_eq!(app.shell_key(app.first, cx), key);
}

#[gpui::test]
fn session_panel_focus_selection_transfer_and_persistence(cx: &mut TestAppContext) {
    let app = Fixture::open(cx, "");
    let (a, b) = (app.first, app.second);
    app.update(cx, |s, w, cx| s.activate(a, None, w, cx));
    assert!(cx.update(|cx| app.view.read(cx).chats[&a].panels_collapsed()));
    app.press(cx, "ctrl-t");
    let x = app.shell_key(a, cx);
    app.press(cx, "ctrl-t");
    let y = app.shell_key(a, cx);
    assert_ne!(x, y);
    app.update(cx, |s, w, cx| {
        assert_eq!(s.focused_terminal(w, cx), Some(y));
        assert!(
            s.layout
                .docks()
                .iter()
                .all(|d| !d.tabs.contains(&x) && !d.tabs.contains(&y))
        );
        assert_eq!(s.current, a);
    });
    let mut publisher = Publisher::default();
    let scope = Scope::default();
    let stamp = scope.history(1);
    let text = Item::Thinking("Background tool Preview".into());
    app.events
        .try_send(Event::Transcript(
            a,
            publisher.publish(
                scope.view(),
                std::iter::once((&stamp, 1, &text)),
                TranscriptOrigin::Live,
                false,
                None,
                false,
            ),
        ))
        .unwrap();
    cx.run_until_parked();
    app.update(cx, |s, w, cx| {
        assert_eq!(s.chats[&a].selected_index(), Some(0));
        assert_eq!(
            s.focused_terminal(w, cx),
            Some(y),
            "live Preview must not take terminal focus"
        );
        s.toggle_panel_area(a, w, cx);
        assert_eq!(s.focused_terminal(w, cx), None);
        let token = s.chats[&a].transcript.index.token(0);
        s.select_tool(a, token, false, w, cx);
        assert!(
            s.chats[&a].panels_collapsed(),
            "single click respects collapse"
        );
        s.select_tool(a, token, true, w, cx);
        assert!(
            !s.chats[&a].panels_collapsed(),
            "double click reveals Preview"
        );
    });

    let tabs = cx.update(|cx| app.view.read(cx).chats[&a].panels.tabs.clone());
    let (second_tab, preview_bottom) = cx.update(|cx| {
        let s = app.view.read(cx);
        (
            tabs.bounds_for_item(2).unwrap().center(),
            s.chats[&a].preview.detail.bounds().bottom(),
        )
    });
    let mut visual = VisualTestContext::from_window(app.handle, cx);
    assert!(
        second_tab.y > preview_bottom,
        "tab strip is below the content"
    );
    visual.simulate_mouse_move(second_tab, None, Default::default());
    visual.simulate_click(second_tab, Default::default());
    assert_eq!(app.shell_key(a, &mut visual), y);
    app.update(&mut visual, |s, w, cx| {
        s.select_panel(a, PanelTab::Instance(x), w, cx);
        s.request_close(x, w, cx);
        assert_eq!(
            s.focused_terminal(w, cx),
            Some(y),
            "close falls back to MRU"
        );
        s.activate(b, None, w, cx);
    });
    app.press(&mut visual, "ctrl-t");
    let z = app.shell_key(b, &mut visual);
    assert_ne!(y, z);
    let screen = app.screen(y, &mut visual);
    await_condition(&mut visual, |cx| {
        cx.update(|cx| screen.read(cx).pty.is_some())
    });
    app.update(&mut visual, |s, w, cx| s.activate(a, None, w, cx));
    app.command(&mut visual, "set PANEL_RUNTIME_MARK=live-instance");
    assert!(
        app.commands.is_empty(),
        "terminal Enter must never send a prompt"
    );
    app.update(&mut visual, |s, w, cx| {
        s.move_panel(y, PanelPlace::Dock, w, cx)
    });
    assert_eq!(app.screen(y, &mut visual), screen);
    app.command(&mut visual, "echo [%PANEL_RUNTIME_MARK%]");
    await_condition(&mut visual, |cx| {
        cx.update(|cx| {
            screen
                .read(cx)
                .term
                .grid()
                .display_iter()
                .map(|cell| cell.c)
                .collect::<String>()
                .contains("[live-instance]")
        })
    });
    app.press(&mut visual, "ctrl-shift-t");
    let dock_shell = visual.update(|_, cx| app.view.read(cx).current);
    app.update(&mut visual, |s, w, cx| {
        assert_ne!(dock_shell, y);
        assert_eq!(s.panel_place(dock_shell), Some(PanelPlace::Dock));
        assert_eq!(s.panel_place(z), Some(PanelPlace::Conversation(b)));
        s.change_language(Language::English, w, cx);
        s.activate(y, None, w, cx);
        s.popup(Menu::ReturnPanel(y), w, cx);
    });
    let saved = Saved::load(&app.root.path().join("fixture-layout.json")).unwrap();
    assert_eq!(saved.tabs.len(), 2);
    assert!(
        saved
            .layout
            .docks()
            .iter()
            .all(|d| !d.tabs.iter().any(|k| [x, y, z, dock_shell].contains(k)))
    );
    app.press(&mut visual, "down");
    app.press(&mut visual, "enter");
    assert_eq!(app.screen(y, &mut visual), screen);
    app.update(&mut visual, |s, w, cx| {
        assert_eq!(s.current, b);
        assert_eq!(s.focused_terminal(w, cx), Some(y));
    });
    app.command(&mut visual, "echo {%PANEL_RUNTIME_MARK%}");
    await_condition(&mut visual, |cx| {
        cx.update(|cx| {
            screen
                .read(cx)
                .term
                .grid()
                .display_iter()
                .map(|cell| cell.c)
                .collect::<String>()
                .contains("{live-instance}")
        })
    });
    visual.simulate_resize(size(px(470.), px(700.)));
    visual.run_until_parked();
    app.update(&mut visual, |s, _, _| {
        assert!(s.chats[&b].panels_collapsed());
    });
    app.press(&mut visual, "ctrl-.");
    app.update(&mut visual, |s, w, cx| {
        assert!(s.chats[&b].panels_full());
        assert_eq!(s.focused_terminal(w, cx), Some(y));
    });
    app.commands.close();
    app.press(&mut visual, "ctrl-w");
    app.update(&mut visual, |s, _, _| {
        assert!(
            !s.is_open_chat(b),
            "tab closure does not require the driver"
        );
        assert!(s.matches(b, ""));
        assert!(s.chats[&b].panels.instances.is_empty());
        assert_eq!(s.panel_place(dock_shell), Some(PanelPlace::Dock));
    });
}

#[gpui::test]
fn session_panels_cancel_busy_close_and_protect_temporary_workspaces(cx: &mut TestAppContext) {
    let app = Fixture::open(
        cx,
        "[desktop.global]\nnew_terminal='ctrl-shift-u'\nnew_dock_terminal='nop'\n",
    );
    let (a, b) = (app.first, app.second);
    app.update(cx, |s, w, cx| s.activate(b, None, w, cx));
    app.press(cx, "ctrl-t");
    app.press(cx, "ctrl-shift-t");
    assert!(cx.update(|cx| app.view.read(cx).panels.is_empty()));
    app.press(cx, "ctrl-shift-u");
    let key = app.shell_key(b, cx);
    app.command(
        cx,
        r#""%SystemRoot%\System32\ping.exe" -n 40 127.0.0.1 >nul"#,
    );
    let screen = app.screen(key, cx);
    await_condition(cx, |cx| {
        cx.update(|cx| {
            screen
                .read(cx)
                .pty
                .as_ref()
                .is_some_and(crate::pty::Pty::busy)
        })
    });
    let weak = screen.downgrade();
    drop(screen);
    app.press(cx, "ctrl-w");
    assert!(cx.update(|cx| matches!(app.view.read(cx).menu, Some((Menu::ConfirmChatPanels(k, ChatClose::Dismiss), _)) if k == b)));
    app.press(cx, "enter"); // Cancel is the default.
    app.update(cx, |s, w, cx| {
        assert_eq!(s.focused_terminal(w, cx), Some(key));
        assert!(s.is_open_chat(b));
        s.move_panel(key, PanelPlace::Dock, w, cx);
        s.run_row_action(b, RowAction::Delete, w, cx);
        assert!(s.panel_place(key) == Some(PanelPlace::Dock));
        assert!(!s.is_open_chat(b));
    });
    assert!(
        app.commands.is_empty(),
        "a dock terminal blocks temporary deletion"
    );
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(
            app.view
                .read(cx)
                .toasts
                .visible()
                .any(|t| t.notice.level == crate::notifications::Level::Error)
        );
    });
    app.update(cx, |s, w, cx| {
        s.move_panel(key, PanelPlace::Conversation(b), w, cx);
        assert_eq!(
            s.panel_place(key),
            Some(PanelPlace::Dock),
            "stale destination cannot detach the shell"
        );
        s.move_panel(key, PanelPlace::Conversation(a), w, cx);
    });
    app.events
        .try_send(Event::State(a, Status::Working))
        .unwrap();
    cx.run_until_parked();
    app.update(cx, |s, w, cx| s.activate(a, None, w, cx));
    app.press(cx, "ctrl-w");
    assert!(cx.update(|cx| matches!(app.view.read(cx).menu, Some((Menu::ConfirmChatPanels(k, ChatClose::Close), _)) if k == a)));
    app.press(cx, "down");
    app.press(cx, "enter");
    app.update(cx, |s, _, _| {
        assert!(s.panels.is_empty());
        assert!(!s.is_open_chat(a));
        assert!(s.matches(a, ""));
        assert_eq!(s.chats[&a].session.status, Status::Working);
        assert!(s.chats[&a].panels.instances.is_empty());
    });
    assert!(
        weak.upgrade().is_none(),
        "closing releases the owning screen and PTY"
    );
    assert!(
        app.commands.is_empty(),
        "a watching agent remains attached after its shell closes"
    );
    app.press(cx, "ctrl-shift-u");
    assert!(
        cx.update(|cx| app.view.read(cx).panels.is_empty()),
        "no open chat must not create a dock terminal"
    );
}
