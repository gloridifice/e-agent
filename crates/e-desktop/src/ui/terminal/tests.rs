use super::{Desktop, Screen, TerminalTab, typography};
use crate::{
    desktop::{MovablePanel, Startup},
    port::Command,
};
use alacritty_terminal::{
    index::{Point, Side},
    selection::{Selection, SelectionType},
};
use gpui::{AppContext, KeyUpEvent, Keystroke, PlatformInput, TestAppContext, WindowOptions};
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
        crate::theme::install(Default::default(), Some(&cwd), cx);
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
    cx.update(|cx| {
        let screen = desktop.read(cx).panels[&2]
            .as_terminal()
            .unwrap()
            .view
            .clone();
        screen.update(cx, |s, cx| {
            s.receive("文本".as_bytes(), cx);
            s.term.selection = Some(Selection::new(
                SelectionType::Semantic,
                Point::default(),
                Side::Left,
            ));
        });
    });
    cx.simulate_keystrokes(handle, "ctrl-c");
    cx.simulate_keystrokes(handle, "alt-h ctrl-t ctrl-l ctrl-c up ctrl-v enter");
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
            tabs[&2]
                .as_terminal()
                .unwrap()
                .view
                .read(cx)
                .pending
                .as_ref()
                .unwrap(),
            "\x1bh\x14\x0c\x03\x1bOA\x1b[200~文本\x1b[201~\r".as_bytes()
        );
    });
    cx.simulate_keystrokes(handle, "ctrl-w");
    assert_eq!(cx.update(|cx| desktop.read(cx).current), 1);
    assert!(rx.is_empty());
}
