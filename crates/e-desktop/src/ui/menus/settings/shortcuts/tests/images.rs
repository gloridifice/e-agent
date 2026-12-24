#[cfg(debug_assertions)]
use super::{Item, TranscriptOrigin, snapshot};
use super::{TestAppContext, open_desktop, press, px};
use gpui::{Pixels, Point, VisualTestContext, point};

fn click(window: &mut VisualTestContext, position: Point<Pixels>) {
    window.simulate_mouse_move(position, None, Default::default());
    window.simulate_click(position, Default::default());
    window.run_until_parked();
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn macos_composer_pastes_tiff_as_a_png_attachment(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    let mut window = VisualTestContext::from_window(app.handle, cx);
    let source = image::RgbImage::from_pixel(5, 3, image::Rgb([25, 56, 129]));
    let mut data = std::io::Cursor::new(Vec::new());
    source
        .write_to(&mut data, image::ImageFormat::Tiff)
        .unwrap();
    window.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
        gpui::ImageFormat::Tiff,
        data.into_inner(),
    )));
    let editor = window.update(|_, cx| {
        app.view.read(cx).chats[&app.k]
            .composer
            .editor
            .clone()
            .unwrap()
    });
    window.update(|w, cx| editor.update(cx, |field, cx| field.focus(w, cx)));
    press(app.handle, &mut window, "cmd-v", false);
    let path = window.update(|_, cx| {
        let chat = &app.view.read(cx).chats[&app.k];
        assert_eq!(editor.read(cx).value().as_str(), "[#1]");
        chat.composer.attachments.files[&1]
            .as_ref()
            .unwrap()
            .path
            .clone()
    });
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::Png
    );
    assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgb8(), source);
    assert!(app.rx.is_empty());
}

#[gpui::test]
fn image_viewer_only_dismisses_on_empty_space_or_escape(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let path = app._dir.path().join("tall.png");
    image::RgbImage::new(240, 1600).save(&path).unwrap();
    let mut window = VisualTestContext::from_window(app.handle, cx);
    let open = |window: &mut VisualTestContext| {
        window.update(|w, cx| {
            app.view
                .update(cx, |s, cx| s.open_image(path.clone(), w, cx));
        });
        window.run_until_parked();
    };
    let visible =
        |window: &mut VisualTestContext| window.update(|_, cx| app.view.read(cx).viewer.is_some());
    open(&mut window);
    let size = window.update(|w, _| w.viewport_size());
    window.update(|w, _| {
        assert!(w.painted_quads().iter().any(|quad| {
            quad.background
                .as_solid()
                .is_some_and(|bg| bg.l == 0. && (bg.a - 0.65).abs() < 0.001)
        }));
    });
    let center = point(size.width / 2., size.height / 2. + px(22.));
    click(&mut window, center);
    assert!(visible(&mut window));
    click(&mut window, point(px(20.), px(20.)));
    assert!(visible(&mut window));
    #[cfg(debug_assertions)]
    {
        let wheel = |window: &mut VisualTestContext, wheel_at, lines| {
            window.simulate_mouse_move(wheel_at, None, Default::default());
            window.simulate_event(gpui::ScrollEvent {
                position: wheel_at,
                delta: gpui::ScrollDelta::Lines(point(0., lines)),
                ..Default::default()
            });
            window.run_until_parked();
        };
        let fit = window.debug_bounds("viewer-image").unwrap();
        wheel(&mut window, point(px(20.), center.y), 3.);
        let enlarged = window.debug_bounds("viewer-image").unwrap();
        assert!(enlarged.size.height > fit.size.height, "wheel did not zoom");
        assert!((enlarged.center().y - center.y).abs() < px(1.));

        let end = point(px(20.), center.y - px(24.));
        window.simulate_mouse_move(center, None, Default::default());
        window.simulate_mouse_down(center, gpui::MouseButton::Left, Default::default());
        window.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Default::default());
        window.run_until_parked();
        window.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
        window.run_until_parked();
        assert!(
            visible(&mut window),
            "drag release on backdrop dismissed viewer"
        );
        let dragged = window.debug_bounds("viewer-image").unwrap();
        assert_eq!(dragged.center().x, enlarged.center().x);
        assert!((dragged.top() - enlarged.top() + px(24.)).abs() < px(1.));

        let off_center = point(center.x, center.y - px(100.));
        wheel(&mut window, off_center, 3.);
        let zoomed = window.debug_bounds("viewer-image").unwrap();
        assert!(zoomed.size.height > dragged.size.height);
        let viewed_row =
            |bounds: gpui::Bounds<Pixels>| (center.y - bounds.top()) / bounds.size.height;
        assert!((viewed_row(zoomed) - viewed_row(dragged)).abs() < 0.002);

        window.simulate_mouse_move(center, None, Default::default());
        window.simulate_event(gpui::ScrollEvent {
            position: center,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), -px(60.))),
            ..Default::default()
        });
        window.run_until_parked();
        let panned = window.debug_bounds("viewer-image").unwrap();
        assert_eq!(panned.size, zoomed.size);
        assert!(panned.top() < zoomed.top());

        wheel(&mut window, off_center, -6.);
        let zoomed_out = window.debug_bounds("viewer-image").unwrap();
        assert!((zoomed_out.size.height - fit.size.height).abs() < px(1.));
        assert!((zoomed_out.center().y - center.y).abs() < px(1.));
        assert!(visible(&mut window));
    }
    click(&mut window, point(px(20.), size.height / 2.));
    assert!(!visible(&mut window));
    open(&mut window);
    press(app.handle, &mut window, "escape", false);
    assert!(!visible(&mut window));
}

#[gpui::test]
#[cfg(debug_assertions)]
fn reply_images_wait_for_completion_and_reopen_from_history(cx: &mut TestAppContext) {
    use crate::port::Answer;
    use gpui::ClipboardEntry;
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let file = app._dir.path().join("output.png");
    image::RgbImage::new(1024, 320).save(&file).unwrap();
    let mut window = VisualTestContext::from_window(app.handle, cx);
    let show = |window: &mut VisualTestContext, item, origin| {
        app.tx
            .try_send(snapshot(app.k, vec![item], false, origin))
            .unwrap();
        window.run_until_parked();
        window.debug_bounds("gallery-image")
    };
    let source = "Before\n\n![demo](output.png)\n\nAfter";
    assert!(
        show(
            &mut window,
            Item::Answer(Answer::streaming(source.into())),
            TranscriptOrigin::Live
        )
        .is_none()
    );
    let tile = show(
        &mut window,
        Item::Answer(source.into()),
        TranscriptOrigin::Live,
    )
    .unwrap();
    assert!((tile.size.height / tile.size.width - 320. / 1024.).abs() < 0.01);
    assert!(tile.size.width <= px(480.));
    click(&mut window, tile.top_right() + point(-px(17.), px(17.)));
    let clipboard = window.read_from_clipboard().unwrap();
    let [ClipboardEntry::Image(image)] = clipboard.entries.as_slice() else {
        panic!("expected an image")
    };
    let original = image::load_from_memory(image.bytes()).unwrap();
    assert_eq!((original.width(), original.height()), (1024, 320));
    window.update(|_, cx| assert!(app.view.read(cx).viewer.is_none()));
    click(&mut window, tile.center());
    window.update(|_, cx| assert!(app.view.read(cx).viewer.is_some()));
    press(app.handle, &mut window, "escape", false);
    let history = TranscriptOrigin::History;
    assert!(show(&mut window, Item::User(source.into()), history).is_none());
    let link = "[output.png](output.png)";
    let tile = show(&mut window, Item::Answer(link.into()), history).unwrap();
    window.update(|w, cx| {
        assert!(!w.painted_underlines().is_empty());
        let chat = &app.view.read(cx).chats[&app.k];
        assert_eq!(crate::content::text(&chat.transcript.items[0]), link);
    });
    click(&mut window, tile.center());
    window.update(|_, cx| assert!(app.view.read(cx).viewer.is_some()));
    press(app.handle, &mut window, "escape", false);
    let table = "| File | Preview |\n|---|---|\n| out | ![demo](output.png) |";
    let cell = show(&mut window, Item::Answer(table.into()), history).unwrap();
    assert!(cell.size.width < tile.size.width);
    click(&mut window, cell.center());
    window.update(|_, cx| assert!(app.view.read(cx).viewer.is_some()));
    press(app.handle, &mut window, "escape", false);
    assert!(show(&mut window, Item::Answer("No file".into()), history).is_none());
    std::fs::remove_file(file).unwrap();
    assert!(show(&mut window, Item::Answer(source.into()), history).is_none());
    window.update(|w, _| assert!(!w.painted_underlines().is_empty()));
}

#[gpui::test]
#[cfg(debug_assertions)]
fn reply_images_read_the_current_file_when_history_scrolls_into_view(cx: &mut TestAppContext) {
    let app = open_desktop(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut items = vec![Item::Answer("![result](result.png)".into())];
    items.extend((0..100).map(|i| Item::User(format!("message {i}"))));
    let mut window = VisualTestContext::from_window(app.handle, cx);
    app.tx
        .try_send(snapshot(app.k, items, false, TranscriptOrigin::History))
        .unwrap();
    window.run_until_parked();
    let list = window.update(|_, cx| {
        app.view.read(cx).chats[&app.k]
            .viewport
            .list
            .clone()
            .unwrap()
    });
    assert!(list.logical_scroll_top().item_ix > 0);
    let top = |window: &mut VisualTestContext| {
        list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        window.update(|w, _| w.refresh());
        window.run_until_parked();
        window.debug_bounds("gallery-image")
    };
    let file = app._dir.path().join("result.png");
    image::RgbImage::new(120, 60).save(&file).unwrap();
    let tile = top(&mut window).unwrap();
    assert!((tile.size.height / tile.size.width - 0.5).abs() < 0.01);
    list.scroll_to_end();
    window.update(|w, _| w.refresh());
    window.run_until_parked();
    assert!(list.logical_scroll_top().item_ix > 0);
    std::fs::remove_file(file).unwrap();
    assert!(top(&mut window).is_none());
    window.update(|w, _| assert!(!w.painted_underlines().is_empty()));
}
