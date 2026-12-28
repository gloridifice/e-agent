use super::Desktop;
use crate::{desktop::Startup, typography::Typography};
use gpui::{AppContext, TestAppContext};
use yummy_gpui::kit;

fn open(
    cx: &mut TestAppContext,
    dir: &tempfile::TempDir,
) -> (gpui::AnyWindowHandle, gpui::Entity<Desktop>) {
    let (commands, _rx) = async_channel::unbounded();
    let (_tx, events) = async_channel::unbounded();
    let start = Startup {
        demo: true,
        initial: None,
        commands,
        events,
        statuses: Default::default(),
        path: dir.path().join("layout.json"),
        cwd: dir.path().to_owned(),
    };
    cx.update(|cx| {
        kit::init(cx);
        Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
        kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| Desktop::new(start, vec![], w, cx))
        })
        .unwrap()
    })
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn late_image_conflict_leaves_the_ready_menu_open_and_blocks_restart(cx: &mut TestAppContext) {
    use super::{Menu, RestartMode, ServiceCheck, State, UpdateUi};
    use crate::update::{
        linux::Installation,
        worker::tests::{prepared, private_root},
    };

    let dir = private_root();
    let (plan, ready, pending) = prepared(dir.path(), b"candidate").unwrap();
    let Installation::Image { path, .. } = &plan.installation else {
        unreachable!()
    };
    let peer = std::fs::File::open(path).unwrap();
    let (handle, view) = open(cx, &dir);
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            s.loaded = true;
            s.update = UpdateUi::new(plan, None);
            s.update.state = State::Ready(ready);
            s.update.service = ServiceCheck::Clear;
            s.popup(Menu::DesktopUpdate, w, cx);
            assert!(s.can_restart_for_update(RestartMode::Update, cx));
            peer.try_lock_shared().unwrap();
            s.start_update_restart(RestartMode::Update, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, _, cx| {
        let s = view.read(cx);
        assert!(matches!(s.menu, Some((Menu::DesktopUpdate, _))));
        let blocked = s.update_confirmation(cx).unwrap();
        assert!(blocked.choices.is_empty());
        assert!(blocked.notice.is_some_and(|text| text.contains("AppImage")));
        assert!(pending.try_recv().is_err());
        assert!(!dir.path().join("state").exists());
        peer.unlock().unwrap();
        assert!(peer.try_lock().is_err());
    })
    .unwrap();
}

#[gpui::test]
fn saved_package_path_survives_dismissal_without_a_file_manager(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, view) = open(cx, &dir);
    let saved =
        "/home/test/下载 目录/e-desktop-update-h3a9Y6/e-desktop-preview-20260201.2-linux-x64.deb";
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            let reveal = s.finish_package_save(Ok(("preview-20260201.2".into(), saved.into())));
            assert_eq!(reveal, Some(std::path::Path::new(saved)));
            s.click_update(w, cx);
        });
    })
    .unwrap();
    cx.simulate_keystrokes(handle, "escape");
    cx.update_window(handle, |_, w, cx| {
        view.update(cx, |s, cx| {
            assert!(s.menu.is_none());
            s.click_update(w, cx);
            assert_eq!(s.update_confirmation(cx).unwrap().saved_path, Some(saved));
        });
    })
    .unwrap();
    cx.simulate_keystrokes(handle, "enter");
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(saved)
        );
        assert_eq!(
            view.read(cx).update_confirmation(cx).unwrap().saved_path,
            Some(saved)
        );
    });
}
