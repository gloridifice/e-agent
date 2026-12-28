use super::{Command, Desktop, Device, Devices, Host, SocketAddrV4};
use crate::{desktop::Startup, layout::Layout, port::Event, settings::Saved};
use gpui::{AppContext, TestAppContext};
use yummy_gpui::kit;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn lan_sharing_survives_restart_and_stop_preserves_fields(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop-v1.json");
    let address: SocketAddrV4 = "192.168.33.17:18443".parse().unwrap();
    let mut state = serde_json::json!({
        "layout": Layout::new(vec![]), "tabs": {}, "preview": {}, "aliases": {},
        "projects": [dir.path()], "collapsed": [], "reduced": false,
        "lan_sharing": {"enabled": true, "address": address, "name": "Work PC"}
    });
    cx.update(|cx| {
        kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
    });
    let launch = |cx: &mut TestAppContext, demo| {
        let (commands, rx) = async_channel::unbounded();
        let (tx, events) = async_channel::unbounded();
        let startup = Startup {
            initial: Some(Saved::load(&path).unwrap()),
            // Keep voice downloads and key mapping I/O isolated from the GPUI scheduler.
            demo: true,
            commands,
            events,
            statuses: Default::default(),
            cwd: dir.path().to_owned(),
            path: path.clone(),
        };
        let (handle, view) = cx.update(|cx| {
            kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| {
                    let mut desktop = Desktop::new(startup, vec![], w, cx);
                    desktop.demo = demo;
                    desktop
                })
            })
            .unwrap()
        });
        for _ in 0..2 {
            tx.try_send(Event::Sessions(vec![])).unwrap();
            cx.run_until_parked();
        }
        (handle, view, tx, rx)
    };
    let starts = |rx: &async_channel::Receiver<Command>| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Command::Device(Device::Host(Host::Start { address, name })) => {
                    Some((address, name))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    state["lan_sharing"]["address"] = "0.0.0.0:18443".into();
    std::fs::write(&path, state.to_string()).unwrap();
    let (_, _, _, invalid) = launch(cx, false);
    assert!(starts(&invalid).is_empty());
    state["lan_sharing"]["address"] = address.to_string().into();
    std::fs::write(&path, state.to_string()).unwrap();
    let (_, _, _, demo) = launch(cx, true);
    assert!(starts(&demo).is_empty());
    let (handle, view, tx, rx) = launch(cx, false);
    if !cfg!(any(debug_assertions, feature = "device-entry")) {
        assert!(starts(&rx).is_empty());
        return;
    }
    assert_eq!(starts(&rx), [(address, "Work PC".into())]);
    let listening = || {
        let mut data = Devices::default();
        data.host.listening = Some(address);
        data.host.identity = Some(e_runtime::remote::Peer {
            name: "Work PC".into(),
            fingerprint: "a".repeat(64),
        });
        Event::Devices(Box::new(data))
    };
    tx.try_send(listening()).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.open_devices(w, cx);
            s.toggle_host(w, cx);
        })
    })
    .unwrap();
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|cmd| matches!(cmd, Command::Device(Device::Host(Host::Stop))))
    );
    let (handle, view, tx, rx) = launch(cx, false);
    assert!(starts(&rx).is_empty());
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.open_devices(w, cx);
            s.toggle_host(w, cx);
        })
    })
    .unwrap();
    assert_eq!(starts(&rx), [(address, "Work PC".into())]);
    let (_, _, _, pending) = launch(cx, false);
    assert!(starts(&pending).is_empty());
    tx.try_send(listening()).unwrap();
    cx.run_until_parked();
    let (_, _, _, rx) = launch(cx, false);
    assert_eq!(starts(&rx), [(address, "Work PC".into())]);
}
