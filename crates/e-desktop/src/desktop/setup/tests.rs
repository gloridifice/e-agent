use super::{BackendId, Command, Desktop, Event, Saved, Startup, theme};
use e_runtime::shared_session::Route;
use gpui::{AppContext, TestAppContext};
use yummy_gpui::kit;

#[gpui::test]
fn initial_setup_waits_for_confirmation_and_agent_save_before_creating_a_draft(
    cx: &mut TestAppContext,
) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("desktop-v1.json");
    let (commands, rx) = async_channel::unbounded();
    let (tx, events) = async_channel::unbounded();
    let (handle, view) = cx.update(|cx| {
        kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        theme::install(Default::default(), Default::default(), cx);
        kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| {
                let mut desktop = Desktop::new(
                    Startup {
                        initial: None,
                        demo: true,
                        commands,
                        events,
                        statuses: Default::default(),
                        cwd: tmp.path().to_owned(),
                        path: path.clone(),
                    },
                    vec![],
                    w,
                    cx,
                );
                desktop.open_setup(true, w, cx);
                desktop
            })
        })
        .unwrap()
    });
    assert!(matches!(rx.try_recv(), Ok(Command::List)));
    let Command::ScanAgents(token) = rx.try_recv().unwrap() else {
        panic!("missing scan")
    };
    let Command::ProjectMemoryPreference(memory_token, _) = rx.try_recv().unwrap() else {
        panic!("missing project memory preference read")
    };
    tx.try_send(Event::ProjectMemoryPreference(memory_token, Ok(true)))
        .unwrap();
    let route = |backend| Route {
        backend,
        model: None,
    };
    tx.try_send(Event::Models(vec![
        route(BackendId::Pi),
        route(BackendId::Codex),
    ]))
    .unwrap();
    tx.try_send(Event::Sessions(vec![])).unwrap();
    tx.try_send(Event::SetupScan(token, vec![BackendId::Codex], None))
        .unwrap();
    cx.run_until_parked();
    assert!(rx.is_empty());
    cx.update(|cx| view.update(cx, |s, _| s.scan_setup()));
    let Command::ScanAgents(retry) = rx.try_recv().unwrap() else {
        panic!("missing rescan")
    };
    tx.try_send(Event::SetupScan(retry, vec![BackendId::Pi], None))
        .unwrap();
    cx.run_until_parked();
    let next = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, w, cx| {
            view.update(cx, |s, cx| s.setup_next(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    };
    for _ in 0..3 {
        next(cx);
    }
    use crate::desktop::alerts::Mode;
    cx.update(|cx| {
        view.update(cx, |s, _| {
            let setup = s.setup.as_mut().unwrap();
            assert_eq!(setup.alert_mode, Mode::Off);
            setup.alert_mode = Mode::Sound;
            setup.memory = Some(false);
        })
    });
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| s.setup_escape(w, cx))
    })
    .unwrap();
    next(cx);
    assert!(rx.is_empty() && !path.exists());
    next(cx);
    next(cx);
    let Command::ApplySetup(changes, false) = rx.try_recv().unwrap() else {
        panic!("missing preferences")
    };
    assert!(changes.contains(&(BackendId::Pi, false)));
    assert!(!changes.iter().any(|(id, _)| *id == BackendId::Codex));
    tx.try_send(Event::SetupSaved(Err("locked".into())))
        .unwrap();
    cx.run_until_parked();
    assert!(!path.exists() && rx.is_empty());
    cx.update(|cx| assert_eq!(view.read(cx).alerts.preferences.mode, Mode::Off));
    next(cx);
    assert!(matches!(rx.try_recv(), Ok(Command::ApplySetup(retry, false)) if retry == changes));
    tx.try_send(Event::Models(vec![route(BackendId::Codex)]))
        .unwrap();
    tx.try_send(Event::SetupSaved(Ok(false))).unwrap();
    cx.run_until_parked();
    let saved = Saved::load(&path).unwrap();
    assert_eq!(saved.alerts.mode, Mode::Sound);
    cx.update(|cx| assert_eq!(view.read(cx).alerts.preferences.mode, Mode::Sound));
    assert!(!saved.compact_tool_calls);
    assert!(!saved.show_activity_icons);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Attach { route, .. }) if route.backend == BackendId::Codex)
    );
}
