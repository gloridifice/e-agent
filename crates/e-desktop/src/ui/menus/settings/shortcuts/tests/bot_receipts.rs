use super::*;
use e_client::conversation::Transcript;
use e_runtime::{
    agent::{TimelineFact, TimelineRecord},
    bot::{Profile, Request, Snapshot},
    shared_session::{Submission, SubmissionDisplay, SubmissionPhase, SubmissionProgress},
};

fn record(fact: TimelineFact) -> TimelineRecord {
    TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    }
}

fn echo(text: &str) -> TimelineRecord {
    record(TimelineFact::UserMessage {
        text: text.into(),
        source_kind: Some("user".into()),
        content: vec![],
        source: Default::default(),
    })
}

fn reply(step: u64, text: &str) -> TimelineRecord {
    record(TimelineFact::AssistantChunk {
        text: text.into(),
        reasoning: String::new(),
        turn: Some(1),
        step: Some(step),
        usage: None,
    })
}

fn open_bot(cx: &mut TestAppContext) -> (OpenDesktop, Transcript) {
    let app = open_desktop(cx);
    app.tx
        .try_send(Event::Bots(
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
        ))
        .unwrap();
    let mut t = Transcript::new(
        "test",
        "actor",
        Some(e_runtime::Binding {
            instance: 1,
            epoch: 1,
        }),
    );
    t.enable_inline_steering();
    app.tx
        .try_send(Event::Transcript(app.k, t.publish(false)))
        .unwrap();
    cx.run_until_parked();
    (app, t)
}

#[gpui::test]
fn workspace_bot_keeps_dispatches_out_of_chat_even_with_status_closed(cx: &mut TestAppContext) {
    let (app, mut transcript) = open_bot(cx);
    let k = app.k;
    let link = cx.update(|cx| {
        let chat = &app.view.read(cx).chats[&k];
        assert_eq!(chat.panels.active, crate::desktop::PanelTab::Status);
        assert!(!chat.preview.prefs.hidden);
        let status = chat.panels.status.as_ref().unwrap();
        assert!(!status.attachments_open && !status.sessions_folded);
        e_runtime::bot::SessionLink {
            owner: "test".into(),
            target: "peer".into(),
            title: "Review".into(),
            cwd: app._dir.path().to_owned(),
            route: chat.session.info.route.clone(),
        }
    });
    for (sequence, hidden) in [(1, false), (2, true)] {
        cx.update(|cx| {
            app.view.update(cx, |s, _| {
                s.chats.get_mut(&k).unwrap().preview.prefs.hidden = hidden;
            })
        });
        transcript.bot_dispatch(sequence, link.clone());
        app.tx
            .try_send(Event::Transcript(k, transcript.publish(false)))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&k];
            assert_eq!(chat.preview.prefs.hidden, hidden);
            assert_eq!(
                chat.panels.status.as_ref().unwrap().dispatches.len(),
                sequence as usize
            );
            assert!(chat.transcript.rows.is_empty());
        });
    }
}

#[gpui::test]
fn workspace_bot_unread_clears_only_in_a_visible_active_transcript(cx: &mut TestAppContext) {
    let (app, _) = open_bot(cx);
    let k = app.k;
    let first = cx.update(|cx| app.view.read(cx).bot_profile(k).unwrap().clone());
    let other = Profile {
        id: "second-bot".into(),
        root: first.root.join("other-workspace"),
        name: "Scout".into(),
        ..first.clone()
    };
    app.tx
        .try_send(Event::Bots(
            Request::List,
            Ok(Snapshot {
                profiles: vec![first, other.clone()],
                ..Default::default()
            }),
        ))
        .unwrap();
    cx.run_until_parked();
    let second = cx.update(|cx| app.view.read(cx).local_session(&other.id).unwrap());
    let counts = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let s = app.view.read(cx);
            ["test", "second-bot"].map(|id| s.bot_unread.get(id).map_or(0, |view| view.count))
        })
    };
    assert!(
        !cx.update_window(app.handle, |_, w, _| w.is_window_active())
            .unwrap()
    );
    for event in [
        Event::BotReply(k, 10),
        Event::BotReply(k, 10),
        Event::BotReply(k, 11),
        Event::State(k, Status::Working),
        Event::BotReply(second, 20),
    ] {
        app.tx.try_send(event).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(counts(cx), [2, 1]);

    // Activating the window reads only the displayed Bot, independently of its activity.
    cx.update_window(app.handle, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(counts(cx), [0, 1]);
    let full = |cx: &mut TestAppContext, value| {
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                s.chats.get_mut(&k).unwrap().panels.full = value;
                cx.notify();
            })
        });
        cx.run_until_parked();
    };
    full(cx, true);
    app.tx.try_send(Event::BotReply(k, 11)).unwrap();
    app.tx.try_send(Event::BotReply(k, 12)).unwrap();
    cx.run_until_parked();
    assert_eq!(counts(cx), [1, 1], "full Preview conceals the transcript");
    full(cx, false);
    assert_eq!(counts(cx), [0, 1]);
    app.tx.try_send(Event::BotReply(k, 13)).unwrap();
    cx.run_until_parked();
    assert_eq!(counts(cx), [0, 1]);

    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.activate(second, None, w, cx);
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        counts(cx),
        [0, 1],
        "selecting a loading tab does not read it"
    );
    let mut history = Transcript::new(&other.id, "actor-two", None);
    history.append(reply(1, "Loaded transcript"));
    app.tx
        .try_send(Event::Transcript(second, history.publish(true)))
        .unwrap();
    app.tx.try_send(Event::BotReply(k, 14)).unwrap();
    cx.run_until_parked();
    assert_eq!(counts(cx), [1, 0]);
}

#[gpui::test]
fn workspace_bot_steering_waits_for_its_own_echo(cx: &mut TestAppContext) {
    let (app, mut t) = open_bot(cx);
    let k = app.k;
    let render = |cx: &mut TestAppContext, t: &mut Transcript, ms| {
        app.tx
            .try_send(Event::Transcript(k, t.publish(false)))
            .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&k];
            let messages = chat
                .transcript
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    let Item::User(text) = item else { return None };
                    let token = chat.transcript.index.token(i);
                    Some((token, text.clone()))
                })
                .collect::<Vec<_>>();
            let read = chat
                .motion
                .read_time
                .as_ref()
                .and_then(|r| Some((r.token, r.label.clone()?)));
            (messages, read)
        })
    };
    let unread = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let transcript = &app.view.read(cx).chats[&k].transcript;
            (0..transcript.items.len())
                .filter_map(|i| transcript.steering(i))
                .collect::<Vec<_>>()
        })
    };
    let mut first = Submission {
        id: 7,
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery: PromptDelivery::Asap,
        text: "same".into(),
        record: None,
        phase: SubmissionPhase::Steering,
        agent_transition: false,
        display: None,
    };
    let mut next = Submission {
        id: 8,
        phase: SubmissionPhase::Queued,
        ..first.clone()
    };
    let later = Submission {
        id: 9,
        delivery: PromptDelivery::AfterTurn,
        ..next.clone()
    };
    t.submissions(vec![first.clone(), next.clone(), later.clone()]);
    let (sent, read) = render(cx, &mut t, 1500);
    assert_eq!(
        sent.len(),
        2,
        "only the two Steering messages belong in chat"
    );
    assert!(read.is_none());
    assert_eq!(unread(cx), [7, 8]);
    next.text = "edited".into();
    t.submissions(vec![first.clone(), next.clone(), later.clone()]);
    assert_eq!(render(cx, &mut t, 0).0[1], (sent[1].0, "edited".into()));
    next.text = "same".into();
    first.phase = SubmissionPhase::Dispatched;
    t.submissions(vec![first.clone(), next.clone(), later.clone()]);
    t.append(reply(1, "old"));
    assert_eq!(render(cx, &mut t, 700), (sent.clone(), None));
    assert_eq!(unread(cx), [7, 8]);
    first.display = Some(SubmissionDisplay {
        progress: SubmissionProgress::Sending,
        notice: None,
        failure: None,
    });
    t.submissions(vec![first.clone(), next.clone(), later.clone()]);
    t.echo(first.id, echo("same"));
    assert_eq!(render(cx, &mut t, 0), (sent.clone(), None));
    assert_eq!(unread(cx), [8]);
    next.phase = SubmissionPhase::Dispatched;
    next.display = first.display.clone();
    t.submissions(vec![next.clone(), later.clone()]);
    assert_eq!(render(cx, &mut t, 900), (sent.clone(), None));
    assert_eq!(unread(cx), [8]);
    t.append(reply(1, " text"));
    t.echo(next.id, echo("same"));
    t.submissions(vec![later]);
    let (confirmed, read) = render(cx, &mut t, 0);
    assert_eq!(confirmed, sent);
    assert!(unread(cx).is_empty());
    let (token, label) = read.unwrap();
    assert_eq!(token, sent[1].0);
    chrono::NaiveTime::parse_from_str(&label, "已读 %H:%M").unwrap();
    t.append(reply(1, " suffix"));
    t.append(reply(2, " "));
    assert!(render(cx, &mut t, 0).1.is_some());
    t.append(reply(2, "new"));
    assert!(render(cx, &mut t, 0).1.is_none());

    // The latest steer is withdrawn before its predecessor enters the turn.
    first.id = 10;
    next.id = 11;
    first.display = None;
    next.display = None;
    next.phase = SubmissionPhase::Queued;
    t.submissions(vec![first.clone(), next]);
    let (both, _) = render(cx, &mut t, 50);
    t.submissions(vec![first.clone()]);
    let (one, read) = render(cx, &mut t, 900);
    assert_eq!(one, both[..both.len() - 1]);
    assert!(read.is_none());
    assert_eq!(unread(cx), [10]);
    t.echo(first.id, echo("same"));
    t.submissions(vec![]);
    assert_eq!(render(cx, &mut t, 0).1.unwrap().0, one.last().unwrap().0);

    for (id, phase) in [
        (12, SubmissionPhase::Failed),
        (13, SubmissionPhase::Uncertain),
    ] {
        first.id = id;
        first.phase = SubmissionPhase::Steering;
        first.display = None;
        t.submissions(vec![first.clone()]);
        assert!(render(cx, &mut t, 50).1.is_none());
        first.phase = phase;
        first.display = Some(SubmissionDisplay {
            progress: SubmissionProgress::Sending,
            notice: None,
            failure: Some("not confirmed".into()),
        });
        t.submissions(vec![first.clone()]);
        assert!(render(cx, &mut t, 1200).1.is_none());
        assert!(unread(cx).is_empty());
    }

    first.id = 14;
    first.phase = SubmissionPhase::Steering;
    first.display = None;
    t.submissions(vec![first.clone()]);
    assert!(render(cx, &mut t, 800).1.is_none());
    t.echo(first.id, echo("same"));
    t.submissions(vec![]);
    t.append(reply(3, "instant"));
    assert!(render(cx, &mut t, 1200).1.is_none());
    t.replaying = true;
    t.echo(first.id, echo("same"));
    assert!(render(cx, &mut t, 1200).1.is_none());
}

#[gpui::test]
fn workspace_bot_attachment_waits_through_ordinary_fallback(cx: &mut TestAppContext) {
    let (app, mut t) = open_bot(cx);
    let k = app.k;
    let path = app._dir.path().join("notes.txt");
    std::fs::write(&path, "test").unwrap();
    let file = crate::attachments::File::inspect(path.clone(), None).unwrap();
    cx.update_window(app.handle, |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.chats
                .get_mut(&k)
                .unwrap()
                .composer
                .attachments
                .files
                .insert(1, Some(file));
            s.send(k, PromptDelivery::Asap, w, cx);
        });
    })
    .unwrap();
    let Command::Send(_, text, route, delivery) = app.rx.try_recv().unwrap() else {
        panic!("missing send")
    };
    app.tx.try_send(Event::Accepted(k, Some(1))).unwrap();
    let mut message = Submission {
        id: 1,
        route,
        delivery,
        text: text.clone(),
        record: None,
        phase: SubmissionPhase::Queued,
        agent_transition: false,
        display: None,
    };
    let check = |cx: &mut TestAppContext, t: &mut Transcript, confirmed: bool| {
        app.tx
            .try_send(Event::Transcript(k, t.publish(false)))
            .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(900));
        cx.run_until_parked();
        cx.update(|cx| {
            let chat = &app.view.read(cx).chats[&k];
            let [Item::User(body)] = chat.transcript.items.as_slice() else {
                panic!("expected one attachment bubble")
            };
            assert!(chat.composer.outbox.entries.is_empty());
            let (body, mapping) = crate::attachments::split(body).unwrap();
            assert!(body.is_empty());
            assert_eq!(chat.transcript.sent_files[mapping][0].path, path);
            assert_eq!(chat.transcript.steering(0), (!confirmed).then_some(1));
            assert_eq!(
                chat.motion
                    .read_time
                    .as_ref()
                    .is_some_and(|r| r.label.is_some()),
                confirmed
            );
            chat.transcript.index.token(0)
        })
    };
    t.running();
    t.submissions(vec![message.clone()]);
    let token = check(cx, &mut t, false);
    message.phase = SubmissionPhase::Waiting;
    t.submissions(vec![message.clone()]);
    t.idle();
    message.phase = SubmissionPhase::Dispatched;
    message.display = Some(SubmissionDisplay {
        progress: SubmissionProgress::Sending,
        notice: None,
        failure: None,
    });
    t.submissions(vec![message]);
    t.submissions(vec![]);
    assert_eq!(check(cx, &mut t, false), token);
    t.echo(1, echo(&text));
    assert_eq!(check(cx, &mut t, true), token);
}
