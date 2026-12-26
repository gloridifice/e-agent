//! Opt-in CPU-side interaction workload. See doco/guides/performance.md.
use crate::{
    desktop::{Desktop, Startup},
    port::{
        ActivityTiming, Command, Event, Item, Session, TranscriptOrigin, transcript::Publisher,
    },
    ui::Menu,
};
use e_runtime::{BackendId, shared_session::Route, transcript_key::Scope};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, InputEvent, ListOffset, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, ScrollDelta, ScrollEvent, ScrollSource,
    TestApp, TouchPhase, Window, WindowBounds, WindowOptions, point, px, size,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use yummy_gpui::kit;

fn at(x: f32, y: f32) -> Point<gpui::Pixels> {
    point(px(x), px(y))
}

fn window<R>(
    app: &mut TestApp,
    handle: AnyWindowHandle,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    app.update(|cx| cx.update_window(handle, |_, w, cx| f(w, cx)).unwrap())
}

fn frame(app: &mut TestApp, handle: AnyWindowHandle) {
    window(app, handle, |w, cx| w.draw(cx).clear(cx));
}

fn send(w: &mut Window, cx: &mut App, event: impl InputEvent) {
    w.dispatch_event(event.to_platform_input(), cx);
}

fn hover(w: &mut Window, cx: &mut App, position: Point<gpui::Pixels>) {
    send(
        w,
        cx,
        MouseMoveEvent {
            position,
            modifiers: Default::default(),
            pressed_button: None,
        },
    );
}

fn click(w: &mut Window, cx: &mut App, position: Point<gpui::Pixels>) {
    hover(w, cx, position);
    send(
        w,
        cx,
        MouseDownEvent {
            position,
            modifiers: Default::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        },
    );
    send(
        w,
        cx,
        MouseUpEvent {
            position,
            modifiers: Default::default(),
            button: MouseButton::Left,
            click_count: 1,
        },
    );
}

thread_local! { static RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

struct MeasuredDesktop(Entity<Desktop>);

impl gpui::Render for MeasuredDesktop {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        RENDERS.set(RENDERS.get() + 1);
        self.0.clone()
    }
}

#[derive(Clone, Copy)]
struct Sample {
    input: Duration,
    total: Duration,
    automatic: usize,
    forced: usize,
}

fn report(name: &str, samples: &[Sample]) {
    let count = samples.len();
    let times = |metric: fn(&Sample) -> Duration| {
        let mut values: Vec<_> = samples.iter().map(metric).collect();
        values.sort_unstable();
        let ms = |p: usize| values[(count * p).div_ceil(100) - 1].as_secs_f64() * 1000.;
        format!("p50={:.3}ms p95={:.3}ms", ms(50), ms(95))
    };
    let mut renders = std::collections::BTreeMap::new();
    for sample in samples {
        *renders
            .entry((sample.automatic, sample.forced))
            .or_insert(0usize) += 1;
    }
    println!(
        "{name}: n={count} {} input[{}] forced[{}] renders={renders:?}",
        times(|s| s.total),
        times(|s| s.input),
        times(|s| s.total - s.input)
    );
}

fn measure(
    app: &mut TestApp,
    handle: AnyWindowHandle,
    name: &str,
    warmup: usize,
    count: usize,
    mut action: impl FnMut(&mut TestApp, usize) -> Option<&'static str>,
    mut verify: impl FnMut(&TestApp, usize),
) {
    for i in 0..warmup {
        action(app, i);
        frame(app, handle);
        verify(app, i);
    }
    let mut samples = Vec::with_capacity(count);
    let mut pages = std::collections::BTreeMap::<_, Vec<_>>::new();
    for i in warmup..warmup + count {
        RENDERS.set(0);
        let start = Instant::now();
        let page = action(app, i);
        let input = start.elapsed();
        let automatic = RENDERS.replace(0);
        frame(app, handle);
        let total = start.elapsed();
        let forced = RENDERS.get();
        assert!(forced > 0, "missing forced render");
        let sample = Sample {
            input,
            total,
            automatic,
            forced,
        };
        samples.push(sample);
        if let Some(page) = page {
            pages.entry(page).or_default().push(sample);
        }
        verify(app, i);
    }
    report(name, &samples);
    for (page, samples) in pages {
        report(page, &samples);
    }
}

fn nav(i: usize) -> Point<gpui::Pixels> {
    at(205., 134. + 40. * i as f32)
}

fn settings(app: &mut TestApp, handle: AnyWindowHandle, view: &Entity<Desktop>) {
    // Open with a pointer event sent to the application's title bar, then let the entrance settle.
    window(app, handle, |w, cx| click(w, cx, at(20., 18.)));
    assert!(app.read_entity(view, |s, _| s.menu.is_some_and(|m| m.0 == Menu::Settings)));
    std::thread::sleep(Duration::from_millis(250));
    frame(app, handle);
    window(app, handle, |w, cx| click(w, cx, nav(1)));
    frame(app, handle);
    assert_eq!(app.read_entity(view, |s, _| s.menu_index), 1);

    // Untimed negative and positive hover signals, using the actual painted scene (no product seam).
    app.update(|cx| cx.set_reduce_motion(true));
    let hover_quads = |app: &mut TestApp, position| {
        window(app, handle, |w, cx| hover(w, cx, position));
        window(app, handle, |w, cx| {
            w.draw(cx).clear(cx);
            w.painted_quads().len()
        })
    };
    let blank = hover_quads(app, at(115., 320.));
    let over = hover_quads(app, nav(2));
    assert!(
        over > blank,
        "no Settings hover paint: blank={blank} over={over}"
    );
    assert_eq!(app.read_entity(view, |s, _| s.menu_index), 1);
    println!("CHECK hover quads blank={blank} over={over}");
    app.update(|cx| cx.set_reduce_motion(false));

    measure(
        app,
        handle,
        "settings_hover_appearance",
        20,
        120,
        |app, i| {
            window(app, handle, |w, cx| {
                hover(w, cx, nav([0, 2, 3, 4, 5, 6][i % 6]));
            });
            None
        },
        |_, _| {},
    );
    assert_eq!(app.read_entity(view, |s, _| s.menu_index), 1);

    const PAGES: [(usize, &str); 6] = [
        (0, "general"),
        (1, "appearance"),
        (3, "shortcuts"),
        (4, "voice"),
        (5, "terminal"),
        (2, "input"),
    ];
    measure(
        app,
        handle,
        "settings_switch",
        24,
        120,
        |app, i| {
            let (page, name) = PAGES[i % PAGES.len()];
            window(app, handle, |w, cx| click(w, cx, nav(page)));
            Some(name)
        },
        |app, i| {
            assert_eq!(
                app.read_entity(view, |s, _| s.menu_index),
                PAGES[i % PAGES.len()].0
            )
        },
    );
    window(app, handle, |w, cx| click(w, cx, at(115., 320.)));
    assert!(app.read_entity(view, |s, _| s.menu.is_none()));
    std::thread::sleep(Duration::from_millis(250));
    frame(app, handle);
}

fn history() -> Vec<Item> {
    let mut items = Vec::new();
    for turn in 0..125 {
        items.push(Item::User(format!(
            "Inspect the files from batch {turn} and summarize the changes."
        )));
        for call in 0..14 {
            let verb = if call % 2 == 0 { "read" } else { "edit" };
            let path = format!("src/components/{turn:03}-{call:02}-control_rendering.rs");
            items.push(Item::Tool {
                label: format!("{verb} {path}"),
                detail: path.into(),
                snapshot: None,
                timing: ActivityTiming::Unknown,
            });
        }
        items.push(Item::Answer(format!("**Batch {turn}** completed. The layout keeps its selection.\n\n- Validate the settings interactions.\n- Inspect `activity_row` and the retained viewport.\n\n```rust\nfn example() {{ let value = {turn}; }}\n```\n").into()));
    }
    items.iter_mut().for_each(Item::mark_restored);
    items
}

#[test]
#[ignore = "manual Release benchmark with native text and bundled assets"]
fn desktop_interaction_v1() {
    let native = kit::platform::current_platform(false);
    let mut app = TestApp::with_text_system_and_assets(
        native.text_system(),
        Arc::new(e_native_ui::NativeAssets),
    );
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().to_owned();
    let (commands, rx) = async_channel::unbounded();
    let (events, receive) = async_channel::unbounded();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Point::default(),
            size(px(1200.), px(800.)),
        ))),
        ..Default::default()
    };
    let (handle, view) = app.update(|cx| {
        kit::init(cx);
        crate::typography::register_fonts(cx).unwrap();
        let mut fonts = cx.text_system().all_font_names();
        fonts.sort();
        fonts.dedup();
        crate::typography::Typography::default().install(&fonts, cx);
        crate::theme::install(Default::default(), Default::default(), cx);
        let (handle, measured) = kit::open_window(options, cx, |w, cx| {
            let desktop = cx.new(|cx| {
                Desktop::new(
                    Startup {
                        initial: None,
                        demo: true,
                        commands,
                        events: receive,
                        statuses: Default::default(),
                        path: cwd.join("layout.json"),
                        cwd: cwd.clone(),
                    },
                    fonts,
                    w,
                    cx,
                )
            });
            cx.new(|_| MeasuredDesktop(desktop))
        })
        .unwrap();
        (handle, measured.read(cx).0.clone())
    });
    let session = Session {
        id: "perf-long".into(),
        cwd,
        title: "Long conversation".into(),
        temporary: false,
        bot_created_ms: None,
        worktree_count: 0,
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
    };
    events
        .try_send(Event::Sessions(vec![session.clone()]))
        .unwrap();
    app.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Command::List)));
    let Command::Attach { key, .. } = rx.try_recv().unwrap() else {
        panic!("attach expected")
    };
    events.try_send(Event::Attached(key, session)).unwrap();
    events.try_send(Event::Control(key, true)).unwrap();
    let items = history();
    let scope = Scope::default();
    let keys: Vec<_> = (1..=items.len()).map(|i| scope.history(i as u64)).collect();
    let batch = Publisher::default().publish(
        scope.view(),
        keys.iter().zip(&items).map(|(key, item)| (key, 1, item)),
        TranscriptOrigin::History,
        false,
        Some(items.len() - 1),
        true,
    );
    events.try_send(Event::Transcript(key, batch)).unwrap();
    app.run_until_parked();
    window(&mut app, handle, |w, cx| {
        view.update(cx, |s, cx| s.activate(key, None, w, cx))
    });
    frame(&mut app, handle);
    let (list, group_row) = app.read_entity(&view, |s, _| {
        let chat = &s.chats[&key];
        assert_eq!(chat.transcript.items, items);
        let (row, group) = chat
            .transcript
            .rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.items.start >= 500 && row.items.len() == 14)
            .unwrap();
        assert!(
            group
                .items
                .clone()
                .all(|i| matches!(chat.transcript.items[i], Item::Tool { .. }))
        );
        println!(
            "CHECK transcript items={} rows={} wrapped_group_row={row} calls={}",
            items.len(),
            chat.transcript.rows.len(),
            group.items.len()
        );
        (
            chat.viewport.list.clone().expect("virtualized transcript"),
            row,
        )
    });
    settings(&mut app, handle, &view);

    let top = ListOffset {
        item_ix: group_row,
        offset_in_item: px(0.),
    };
    list.scroll_to(top);
    frame(&mut app, handle);
    let bounds = list.viewport_bounds();
    let position = bounds.center();
    let group = list
        .bounds_for_item(group_row)
        .expect("tool group is visible");
    assert!(
        group.size.height > px(40.),
        "no wrapped tool group: {group:?}"
    );
    println!("CHECK transcript viewport={bounds:?} wrapped_group={group:?}");
    let mut previous = list.logical_scroll_top();
    measure(
        &mut app,
        handle,
        "transcript_scroll",
        40,
        160,
        |app, i| {
            let dy = if i % 20 < 10 { -96. } else { 96. };
            window(app, handle, |w, cx| {
                send(
                    w,
                    cx,
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(at(0., dy)),
                        modifiers: Default::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    },
                );
            });
            None
        },
        |_, _| {
            let next = list.logical_scroll_top();
            assert_ne!(
                (previous.item_ix, previous.offset_in_item),
                (next.item_ix, next.offset_in_item)
            );
            previous = next;
        },
    );
}
