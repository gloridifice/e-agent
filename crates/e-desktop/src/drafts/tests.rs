use super::*;
use crate::{
    desktop::{Desktop, Startup},
    port::{Command, Event, Session},
    settings::Saved,
};
use e_runtime::{BackendId, prompt_queue::PromptDelivery, shared_session::Route};
use gpui::{AppContext, TestAppContext};
use yummy_gpui::kit;

const ID: &str = "00000000000000000000000000000001";

#[test]
fn private_drafts_scope_files_and_preserve_unreadable_data() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = e_server::storage::resolve_state_root(Some(tmp.path().join("state")))?;
    let drafts = Drafts::open(&root, "one")?;
    assert!(Drafts::open(&root, "one").is_err());
    let mut attachments = attachments::Draft::default();
    for (n, name, lines) in [
        (1, "clipboard.png", None),
        (2, "文档.csv", None),
        (3, "paste.txt", Some(10)),
    ] {
        let path = tmp.path().join(name);
        fs::write(&path, "never store file contents")?;
        attachments
            .files
            .insert(n, Some(attachments::File::inspect(path, lines).unwrap()));
    }
    let mut text = InputContent::new("[#1][#2][#3] @ledger.csv");
    for n in 1..=3 {
        text = text
            .with_token(
                (n - 1) * 4..n * 4,
                InlineToken::new(format!("attachment:{n}"), format!("[#{n}]")),
            )
            .unwrap();
    }
    text = text
        .with_token(13..24, InlineToken::new("file:ledger.csv", "@ledger.csv"))
        .unwrap();
    drafts.save(ID, Draft::capture(text, &attachments));
    drop(drafts);
    let path = root.join(format!("private-drafts/desktop-one/{ID}.json"));
    let raw = fs::read_to_string(&path)?;
    for secret in ["clipboard.png", "paste.txt", "never store file contents"] {
        assert!(!raw.contains(secret));
    }
    let other = Drafts::open(&root, "two")?;
    assert!(other.load(ID).unwrap().recv_blocking()??.is_none());
    let drafts = Drafts::open(&root, "one")?;
    assert!(
        drafts
            .load(&"2".repeat(32))
            .unwrap()
            .recv_blocking()??
            .is_none()
    );
    assert!(drafts.load("../../other").is_none());
    let restored = drafts.load(ID).unwrap().recv_blocking()??.unwrap();
    assert_eq!(restored.content.text().as_str(), "[#2] @ledger.csv");
    assert_eq!(restored.content.tokens().len(), 2);
    assert_eq!(restored.files[&2].path, tmp.path().join("文档.csv"));
    fs::remove_file(tmp.path().join("文档.csv"))?;
    let restored = drafts.load(ID).unwrap().recv_blocking()??.unwrap();
    assert!(restored.missing && restored.files.is_empty());
    assert_eq!(restored.content.text().as_str(), " @ledger.csv");
    fs::write(&path, "invalid")?;
    assert!(drafts.load(ID).unwrap().recv_blocking()?.is_err());
    drafts.save(ID, Draft::default());
    drop(drafts);
    assert_eq!(fs::read_to_string(path)?, "invalid");
    Ok(())
}

#[gpui::test]
fn desktop_release_reopens_an_unsent_draft_and_acceptance_removes_it(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let root = e_server::storage::resolve_state_root(Some(tmp.path().join("state"))).unwrap();
    let layout = root.join("desktop-v1.json");
    let checkpoint = root.join(format!("private-drafts/desktop-one/{ID}.json"));
    let session = Session {
        id: ID.into(),
        cwd: tmp.path().into(),
        title: "example".into(),
        temporary: false,
        bot_created_ms: None,
        worktree_count: 0,
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
    };
    cx.update(|cx| {
        kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
    });
    for restart in 0..3 {
        let (commands, rx) = bounded(8);
        let (tx, events) = bounded(8);
        let start = Startup {
            initial: Saved::load(&layout),
            demo: false,
            commands,
            events,
            statuses: Default::default(),
            cwd: session.cwd.clone(),
            path: layout.clone(),
        };
        let drafts = Drafts::open(&root, "one").unwrap();
        let (handle, view) = cx.update(|cx| {
            kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| {
                    let mut desktop = Desktop::new(start, vec![], w, cx);
                    desktop.drafts = Some(drafts);
                    desktop
                })
            })
            .unwrap()
        });
        assert!(matches!(rx.try_recv(), Ok(Command::List)));
        tx.try_send(Event::Models(vec![session.route.clone()]))
            .unwrap();
        tx.try_send(Event::Sessions(if restart == 0 {
            vec![]
        } else {
            vec![session.clone()]
        }))
        .unwrap();
        cx.run_until_parked();
        let Command::Attach { key, .. } = rx.try_recv().unwrap() else {
            panic!("expected attach")
        };
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Device(e_client::devices::DeviceCommand::Visibility(hidden))) if hidden.is_empty()
        ));
        tx.try_send(Event::Attached(key, session.clone())).unwrap();
        tx.try_send(Event::Control(key, true)).unwrap();
        cx.run_until_parked();
        let editor = cx.update(|cx| view.read(cx).chats[&key].composer.editor.clone().unwrap());
        if restart == 0 {
            cx.update_window(handle, |_, w, cx| {
                editor.update(cx, |field, cx| field.set_value("private draft", w, cx))
            })
            .unwrap();
        } else {
            for _ in 0..100 {
                cx.run_until_parked();
                if cx.update(|cx| !editor.read(cx).value().is_empty()) {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            let expected = if restart == 1 {
                "private draft"
            } else {
                "newer draft"
            };
            cx.update(|cx| assert_eq!(editor.read(cx).value().as_str(), expected));
            assert!(rx.is_empty());
            cx.update_window(handle, |_, w, cx| {
                view.update(cx, |s, cx| s.send(key, PromptDelivery::Asap, w, cx))
            })
            .unwrap();
            assert!(matches!(rx.try_recv(), Ok(Command::Send(_, text, ..)) if text == expected));
            if restart == 1 {
                cx.update_window(handle, |_, w, cx| {
                    editor.update(cx, |field, cx| field.set_value("newer draft", w, cx))
                })
                .unwrap();
            }
            tx.try_send(Event::Accepted(key, None)).unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert_eq!(editor.read(cx).value().is_empty(), restart == 2));
        }
        drop(view);
        cx.update_window(handle, |_, w, _| w.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(
            !fs::read_to_string(&layout)
                .unwrap()
                .contains("private draft")
        );
        assert_eq!(checkpoint.exists(), restart < 2);
    }
}
