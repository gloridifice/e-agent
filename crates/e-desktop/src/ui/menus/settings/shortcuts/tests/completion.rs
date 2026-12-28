use super::{
    Command, Event, Menu, OpenDesktop, PromptDelivery, TestAppContext, open_desktop, press,
};
use crate::port::Directory;
use e_runtime::agent::Skill;
use gpui::{AppContext as _, EntityInputHandler as _, Focusable as _, Keystroke};

impl OpenDesktop {
    fn draft(&self, cx: &mut TestAppContext, text: &str, cursor: usize) {
        cx.update_window(self.handle, |_, w, cx| {
            let editor = self.view.read(cx).chats[&self.k]
                .composer
                .editor
                .clone()
                .unwrap();
            editor.update(cx, |e, cx| {
                e.focus(w, cx);
                e.set_selected_range(0..e.value().len(), cx);
                e.replace(text.to_owned(), w, cx);
                e.set_selected_range(cursor..cursor, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| {
            self.view.read(cx).chats[&self.k]
                .composer
                .editor
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .to_string()
        })
    }

    fn candidates(&self, cx: &mut TestAppContext) -> Option<bool> {
        cx.update_window(self.handle, |_, w, cx| {
            self.view.update(cx, |s, cx| {
                s.completion_hint(w, cx).map(|(_, action)| action.is_some())
            })
        })
        .unwrap()
    }

    fn skills(&self, cx: &mut TestAppContext, names: &[&str]) {
        let directory = Directory {
            commands: vec![],
            skills: names
                .iter()
                .map(|&name| Skill {
                    name: name.into(),
                    description: "模拟技能".into(),
                })
                .collect(),
        };
        self.tx
            .try_send(Event::Directory(self.k, Some(directory.into())))
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn empty_or_failed_completion_never_sends_or_interrupts(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    for text in ["看看@unknown", "@missing/", "@../"] {
        app.draft(cx, text, text.len());
        assert_eq!(app.candidates(cx), Some(false));
        for key in ["enter", "tab", "down", "escape"] {
            press(app.handle, cx, key, true);
            assert_eq!(app.text(cx), text);
            assert!(app.rx.is_empty(), "dispatched from {text} on {key}");
        }
        assert_eq!(app.candidates(cx), None);
    }
    press(app.handle, cx, "escape", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Interrupt(key)) if key == app.k));
}

#[gpui::test]
fn unknown_command_requires_a_separate_confirmation(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let text = "/unknown-x";
    app.draft(cx, text, text.len());
    press(app.handle, cx, "enter", true);
    assert!(app.rx.is_empty());
    press(app.handle, cx, "escape", false);
    assert_eq!(app.text(cx), text);
    assert!(app.rx.is_empty());
    press(app.handle, cx, "enter", false);
    assert!(app.rx.is_empty());
    press(app.handle, cx, "enter", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, sent, _, _)) if sent == text));
}

#[gpui::test]
fn slash_path_sends_without_confirmation(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let text = "/usr/local/bin";
    app.draft(cx, text, text.len());
    press(app.handle, cx, "enter", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, sent, _, _)) if sent == text));
}

#[gpui::test]
fn pending_search_cannot_insert_old_rows_or_reopen_after_escape(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    std::fs::write(app._dir.path().join("file.md"), "").unwrap();
    app.draft(cx, "@fi", 3);
    assert_eq!(app.candidates(cx), Some(true));
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let editor = s.chats[&app.k].composer.editor.clone().unwrap();
            editor.update(cx, |e, cx| e.replace("zzz", w, cx));
            s.refresh_completion(app.k, &editor, w, cx);
            assert_eq!(
                s.completion_hint(w, cx).map(|(_, action)| action.is_some()),
                Some(false)
            );
        });
        for key in ["enter", "tab", "escape"] {
            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    assert!(app.rx.is_empty());
    assert_eq!(app.text(cx), "@fizzz");
    assert_eq!(app.candidates(cx), None);
}

#[gpui::test]
fn switching_workspaces_restarts_the_open_file_query(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let other = tempfile::tempdir().unwrap();
    std::fs::write(app._dir.path().join("main-old.rs"), "").unwrap();
    std::fs::write(other.path().join("main-new.rs"), "").unwrap();
    app.draft(cx, "@main", 5);
    assert_eq!(app.candidates(cx), Some(true));
    let mut info = cx.update(|cx| app.view.read(cx).chats[&app.k].session.info.clone());
    info.cwd = other.path().to_owned();
    app.tx.try_send(Event::Attached(app.k, info)).unwrap();
    cx.run_until_parked();
    assert_eq!(app.candidates(cx), Some(true));
    press(app.handle, cx, "enter", false);
    assert_eq!(app.text(cx), "@main-new.rs ");
    assert!(app.rx.is_empty());
}

#[cfg(windows)]
#[test]
fn directwrite_shapes_scrolled_token_composition() {
    use gpui::{Platform, TestDispatcher};
    use yummy_gpui::kit::component::input::{InlineToken, InputContent};

    let windows = gpui_windows::WindowsPlatform::new(false).unwrap();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, windows.text_system());
    let app = open_desktop(&mut cx);
    let editor = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .clone()
            .unwrap()
    });
    let prefix = format!("@abc\n{}🙂", "ab\n".repeat(20));
    let tail = "模型".repeat(32);
    let content = InputContent::new(format!("{prefix}{tail}"))
        .with_token(0..4, InlineToken::new("file:abc", "@abc"))
        .unwrap();
    cx.update_window(app.handle, |_, w, cx| {
        editor.update(cx, |field, cx| {
            field.focus(w, cx);
            field.set_value(content, w, cx);
            field.set_selected_range(prefix.len()..prefix.len(), cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    for text in ["mo", "模型"] {
        cx.update_window(app.handle, |_, w, cx| {
            editor.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, text, Some(2..2), w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let field = editor.read(cx);
            assert!(field.visible_row_range().unwrap().start > 0);
            assert_eq!(field.tokens().len(), 1);
            assert_eq!(field.value().as_str(), format!("{prefix}{text}{tail}"));
        });
    }
}

#[gpui::test]
fn ime_preedit_hides_matches_even_if_the_caret_does_not_move(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    std::fs::write(app._dir.path().join("file.md"), "").unwrap();
    app.draft(cx, "@", 1);
    assert_eq!(app.candidates(cx), Some(true));
    for (text, expected) in [("中", None), ("", Some(true))] {
        cx.update_window(app.handle, |_, w, cx| {
            let editor = app.view.read(cx).chats[&app.k]
                .composer
                .editor
                .clone()
                .unwrap();
            editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, text, Some(0..0), w, cx);
                assert_eq!(e.selected_range(), 1..1);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.candidates(cx), expected);
    }
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn completing_an_extension_before_a_newline_keeps_the_body_dispatchable(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let directory = Directory {
        commands: vec![e_runtime::agent::CommandDescriptor {
            name: "organize".into(),
            description: "Organize files".into(),
            input_hint: None,
        }],
        skills: vec![],
    };
    app.tx
        .try_send(Event::Directory(app.k, Some(directory.into())))
        .unwrap();
    cx.run_until_parked();
    app.draft(cx, "/org\n正文", 4);
    press(app.handle, cx, "enter", false);
    assert!(app.rx.is_empty());
    assert_eq!(app.text(cx), "/organize \n正文");
    press(app.handle, cx, "enter", false);
    let Ok(Command::Native(_, text, directory, delivery)) = app.rx.try_recv() else {
        panic!("expected an extension command");
    };
    assert_eq!(text, "/organize \n正文");
    assert!(
        directory
            .action(e_runtime::BackendId::Pi, &text, delivery)
            .is_ok()
    );
}

#[gpui::test]
fn shortcuts_and_composition_retain_ownership(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.draft(cx, "/mo", 3);
    assert_eq!(app.candidates(cx), Some(true));
    press(app.handle, cx, "secondary-l", false);
    cx.update(|cx| assert!(matches!(app.view.read(cx).menu, Some((Menu::Models(_), _)))));
    press(app.handle, cx, "escape", false);
    app.draft(cx, "/se", 3);
    press(app.handle, cx, "shift-enter", false);
    assert_eq!(app.text(cx), "/se\n");
    let editor = cx.update(|cx| {
        app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .clone()
            .unwrap()
    });
    app.draft(cx, "@", 1);
    cx.update_window(app.handle, |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "中", Some(1..1), w, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.candidates(cx), None);
    cx.update_window(app.handle, |_, w, cx| {
        editor.update(cx, |e, cx| e.unmark_text(w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.candidates(cx), Some(false));
    assert!(app.rx.is_empty());
    std::fs::write(app._dir.path().join("file.md"), "").unwrap();
    app.draft(cx, "@file", 5);
    assert_eq!(app.candidates(cx), Some(true));
    press(app.handle, cx, "secondary-enter", true);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Send(k, text, _, PromptDelivery::AfterTurn)) if k == app.k && text == "@file")
    );
    assert!(app.rx.is_empty());
    assert_eq!(app.candidates(cx), None);
}

#[gpui::test]
fn remapped_actions_only_dismiss_or_dispatch_once(cx: &mut TestAppContext) {
    use e_frontend::key_mapping::{KeyMapping, Platform, Profile};
    let app = open_desktop(cx);
    let bindings = KeyMapping::load(
        Profile::Desktop,
        "[desktop.message]\ncancel_or_interrupt = 'f8'\nnew_line = 'f7'\n[desktop.message.idle]\nsend = 'f9'\n",
        Platform::current(),
    ).unwrap();
    cx.update(|cx| app.view.update(cx, |s, _| s.shortcuts.active = bindings));
    app.draft(cx, "/mo", 3);
    press(app.handle, cx, "f8", true);
    assert_eq!(app.candidates(cx), None);
    assert_eq!(app.text(cx), "/mo");
    assert!(app.rx.is_empty());
    press(app.handle, cx, "f8", true);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Interrupt(k)) if k == app.k));
    app.tx
        .try_send(Event::State(app.k, super::Status::Idle))
        .unwrap();
    cx.run_until_parked();
    app.draft(cx, "@none", 5);
    press(app.handle, cx, "f7", false);
    assert_eq!(app.text(cx), "@none\n");
    assert_eq!(app.candidates(cx), None);
    app.draft(cx, "@none", 5);
    press(app.handle, cx, "enter", false);
    assert!(app.rx.is_empty());
    press(app.handle, cx, "f9", true);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Send(_, text, _, PromptDelivery::Asap)) if text == "@none")
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn selection_survives_refinement_and_directory_refresh(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.skills(cx, &["alpha", "alpine", "delta"]);
    app.draft(cx, "/sk", 3);
    press(app.handle, cx, "enter", false);
    assert_eq!(app.text(cx), "/skill:");
    cx.simulate_input(app.handle, "a");
    press(app.handle, cx, "down", false);
    cx.simulate_input(app.handle, "l");
    app.skills(cx, &["always", "alpha", "alpine"]);
    press(app.handle, cx, "enter", true);
    assert_eq!(app.text(cx), "/skill:alpine ");
    assert!(app.rx.is_empty());
    assert_eq!(app.candidates(cx), None);
}

#[gpui::test]
fn enter_runs_only_complete_commands(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.skills(cx, &["alpha"]);
    app.draft(cx, "/compact se", 11);
    press(app.handle, cx, "enter", false);
    assert_eq!(app.text(cx), "/compact set-model ");
    assert!(app.rx.is_empty());
    press(app.handle, cx, "enter", true);
    assert!(
        matches!(app.rx.try_recv(), Ok(Command::Native(_, text, _, PromptDelivery::Asap)) if text == "/compact set-model local/test")
    );
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn tab_fills_but_enter_opens_the_selected_local_command(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.draft(cx, "/mo", 3);
    press(app.handle, cx, "tab", false);
    assert_eq!(app.text(cx), "/model ");
    cx.update(|cx| assert!(app.view.read(cx).menu.is_none()));
    #[cfg(debug_assertions)]
    {
        app.draft(cx, "/mo", 3);
        let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
        let point = window.debug_bounds("completion-selected").unwrap().center();
        window.simulate_click(point, Default::default());
        window.run_until_parked();
        assert_eq!(app.text(&mut window), "/model ");
        window.update(|_, cx| assert!(app.view.read(cx).menu.is_none()));
    }
    app.draft(cx, "/mo", 3);
    press(app.handle, cx, "enter", false);
    cx.update(|cx| assert!(matches!(app.view.read(cx).menu, Some((Menu::Models(_), _)))));
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn history_completion_reads_only_the_current_conversation_while_working(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    app.draft(cx, "/his", 4);
    press(app.handle, cx, "enter", false);
    assert!(matches!(
        app.rx.try_recv(),
        Ok(Command::UsageStatistics(e_runtime::usage_stats::Scope::Conversation(id), _))
            if id == "test"
    ));
    assert!(app.rx.is_empty());
    assert!(app.text(cx).is_empty());
}

#[gpui::test]
fn folder_then_file_keeps_the_suffix_and_submits_the_full_quoted_path(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let dir = app._dir.path().join("中文 @目录");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("main.rs"), "").unwrap();
    app.draft(cx, "看看@ 后文", "看看@".len());
    press(app.handle, cx, "tab", false);
    assert_eq!(app.text(cx), "看看@\"中文 @目录/\" 后文");
    press(app.handle, cx, "enter", true);
    let text = "看看@\"中文 @目录/main.rs\" 后文";
    assert_eq!(app.text(cx), text);
    assert_eq!(app.candidates(cx), None);
    assert!(app.rx.is_empty());
    cx.update_window(app.handle, |_, w, cx| {
        let editor = app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .as_ref()
            .unwrap()
            .read(cx);
        assert!(editor.focus_handle(cx).is_focused(w));
        assert_eq!(&text[editor.cursor()..], "后文");
        assert_eq!(editor.tokens()[0].token().label().as_str(), "@main.rs");
    })
    .unwrap();
    press(app.handle, cx, "enter", false);
    assert!(matches!(app.rx.try_recv(), Ok(Command::Send(_, value, _, _)) if value == text));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn a_catalog_refresh_between_mouse_down_and_up_cannot_pick_a_different_skill(
    cx: &mut TestAppContext,
) {
    let app = open_desktop(cx);
    app.skills(cx, &["first"]);
    app.draft(cx, "/skill:", 7);
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let point = window.debug_bounds("completion-selected").unwrap().center();
    window.simulate_mouse_move(point, None, Default::default());
    window.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    app.skills(&mut window, &["second"]);
    window.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    window.run_until_parked();
    assert_eq!(app.text(&mut window), "/skill:");
    window.simulate_click(point, Default::default());
    window.run_until_parked();
    assert_eq!(app.text(&mut window), "/skill:second ");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn outside_click_moves_the_caret_and_a_scrolled_row_accepts_on_one_click(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let names: Vec<_> = (0..50).map(|i| format!("skill-{i:02}")).collect();
    app.skills(cx, &names.iter().map(String::as_str).collect::<Vec<_>>());
    app.draft(cx, "正文\n/ 模拟 @md", "正文\n/ 模拟 @md".len());
    let mut window = gpui::VisualTestContext::from_window(app.handle, cx);
    let popup = window.debug_bounds("composer-completion").unwrap();
    let cursor = window.update(|_, cx| {
        let editor = app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .as_ref()
            .unwrap()
            .read(cx);
        let pos = editor.cursor();
        let caret = editor.range_to_bounds(&(pos..pos)).unwrap();
        assert!(popup.bottom() <= caret.top() || popup.top() >= caret.bottom());
        let area = editor.input_bounds();
        assert!(popup.bottom() <= area.top() || popup.top() >= area.bottom());
        editor
            .range_to_bounds(&("正文\n".len().."正文\n".len()))
            .unwrap()
            .center()
    });
    window.simulate_mouse_move(cursor, None, Default::default());
    window.simulate_click(cursor, Default::default());
    window.run_until_parked();
    window.update(|_, cx| {
        let editor = app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .as_ref()
            .unwrap()
            .read(cx);
        assert_eq!(editor.cursor(), "正文\n".len());
    });
    app.draft(&mut window, "/skill:", 7);
    assert_eq!(app.candidates(&mut window), Some(true));
    press(app.handle, &mut window, "up", false);
    window.simulate_resize(gpui::size(gpui::px(710.), gpui::px(410.)));
    window.run_until_parked();
    let bounds = window.debug_bounds("composer-completion").unwrap();
    let row = window.debug_bounds("completion-selected").unwrap();
    assert!(row.size.width > bounds.size.width * 0.9);
    assert!(row.top() >= bounds.top() && row.bottom() <= bounds.bottom());
    let selected = gpui::point(row.right() - gpui::px(12.), row.center().y);
    assert!(bounds.contains(&selected));
    window.simulate_mouse_move(selected, None, Default::default());
    window.simulate_click(selected, Default::default());
    window.run_until_parked();
    assert_eq!(app.text(&mut window), "/skill:skill-49 ");
    assert!(app.rx.is_empty());
}
