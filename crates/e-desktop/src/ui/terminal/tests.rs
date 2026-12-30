use super::{Desktop, Screen, TerminalTab, typography};
use crate::{
    desktop::{MovablePanel, Startup},
    port::Command,
};
use alacritty_terminal::{
    index::{Point, Side},
    selection::{Selection, SelectionType},
};
use gpui::{
    AppContext, EntityInputHandler, KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput,
    TestAppContext, WindowOptions,
};
use std::time::Duration;
use yummy_gpui::kit;

#[cfg(windows)]
mod session_panels;

#[gpui::test]
fn terminal_only_receives_keys_not_owned_by_the_desktop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_owned();
    std::fs::write(
        cwd.join("desktop-demo-key_mapping.toml"),
        "[desktop.global]\nnew_terminal='nop'\nprevious_tab='alt-u'\n",
    )
    .unwrap();
    let (commands, rx) = async_channel::unbounded();
    let (_events, events) = async_channel::unbounded();
    let (handle, desktop) = cx.update(|cx| {
        kit::init(cx);
        typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
        kit::open_window(WindowOptions::default(), cx, |w, cx| {
            cx.new(|cx| {
                let mut desktop = Desktop::new(
                    Startup {
                        demo: true,
                        initial: None,
                        commands,
                        events,
                        statuses: Default::default(),
                        path: cwd.join("layout.json"),
                        cwd: cwd.clone(),
                    },
                    vec![],
                    w,
                    cx,
                );
                // Use the pre-launch input buffer, without starting the user's real login shell.
                for key in [1, 2] {
                    let view = cx.new(|cx| {
                        let mut screen = Screen::new(w, cx);
                        screen.receive(b"\x1b[?1h\x1b[?2004h", cx);
                        screen
                    });
                    desktop.panels.insert(
                        key,
                        MovablePanel::Terminal(TerminalTab {
                            managed: false,
                            view,
                            title: key.to_string(),
                            cwd: cwd.clone(),
                        }),
                    );
                    desktop.layout.open(key, None);
                }
                desktop.activate(2, None, w, cx);
                desktop
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Command::List)));
    cx.simulate_keystrokes(handle, "alt-u");
    cx.background_executor
        .advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| desktop.read(cx).current), 1);
    cx.simulate_keystrokes(handle, "alt-l");
    cx.update_window(handle, |_, w, cx| {
        w.dispatch_event(
            PlatformInput::KeyUp(KeyUpEvent {
                keystroke: Keystroke::parse("alt-l").unwrap(),
            }),
            cx,
        );
    })
    .unwrap();
    cx.background_executor
        .advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| desktop.read(cx).current), 2);
    let screen = cx.update(|cx| {
        desktop.read(cx).panels[&2]
            .as_terminal()
            .unwrap()
            .view
            .clone()
    });
    let selection = || {
        Some(Selection::new(
            SelectionType::Semantic,
            Point::default(),
            Side::Left,
        ))
    };
    screen.update(cx, |s, cx| {
        s.receive("文本".as_bytes(), cx);
        s.term.selection = selection();
    });
    if cfg!(target_os = "macos") {
        cx.simulate_keystrokes(handle, "cmd-c cmd-c alt-h ctrl-t ctrl-l");
        screen.update(cx, |s, _| s.term.selection = selection());
        cx.simulate_keystrokes(handle, "ctrl-c up cmd-v enter");
    } else {
        cx.simulate_keystrokes(handle, "ctrl-c alt-h ctrl-t ctrl-l ctrl-c up ctrl-v enter");
    }
    cx.update_window(handle, |_, w, cx| {
        screen.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "中文🌎", Some(1..1), w, cx);
            assert_eq!(s.marked_text_range(w, cx), Some(0..4));
            assert_eq!(s.selected_text_range(false, w, cx).unwrap().range, 1..1);
            assert_eq!(
                s.text_for_range(2..4, &mut None, w, cx).as_deref(),
                Some("🌎")
            );
        });
    })
    .unwrap();
    cx.update_window(handle, |_, w, cx| {
        // Simulated keystrokes also insert a newline; the IME owns the commit here.
        for key in ["up", "enter"] {
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
        }
        screen.update(cx, |s, cx| {
            s.replace_text_in_range(None, "中文🌎", w, cx);
            assert!(s.marked_text_range(w, cx).is_none());
        });
    })
    .unwrap();
    cx.update(|cx| {
        let tabs = &desktop.read(cx).panels;
        assert!(
            tabs[&1]
                .as_terminal()
                .unwrap()
                .view
                .read(cx)
                .pending
                .as_ref()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            screen.read(cx).pending.as_ref().unwrap(),
            "\x1bh\x14\x0c\x03\x1bOA\x1b[200~文本\x1b[201~\r中文🌎".as_bytes()
        );
    });
    cx.simulate_keystrokes(
        handle,
        if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        },
    );
    assert_eq!(cx.update(|cx| desktop.read(cx).current), 1);
    assert!(rx.is_empty());
}
