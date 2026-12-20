use super::{MarkdownWorkspace, Target, icons, overlay, resolve};
use gpui::{
    Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Render, TestAppContext, Window, div, point, px,
};
use std::path::Path;
use yummy_gpui::kit::base;

#[test]
fn local_links_reveal_files_across_workspaces_and_recheck_before_reveal() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let outside = tmp.path().join("videos/review.html");
    std::fs::create_dir(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, "").unwrap();
    std::fs::write(cwd.join("a b.md"), "").unwrap();
    std::fs::write(cwd.join("install.CmD"), "").unwrap();
    assert!(matches!(resolve(".", Some(&cwd)), Some(Target::Folder(_))));
    for (input, expected) in [
        ("a%20b.md", cwd.join("a b.md")),
        ("../videos/review.html", outside.clone()),
        (outside.to_str().unwrap(), outside.clone()),
        ("install.CmD", cwd.join("install.CmD")),
    ] {
        assert!(resolve(input, None).is_none());
        assert!(
            matches!(resolve(input, Some(&cwd)), Some(Target::File(path))
            if path.canonicalize().unwrap() == expected.canonicalize().unwrap())
        );
    }
    std::fs::remove_file(cwd.join("a b.md")).unwrap();
    for input in [
        "a%20b.md",
        "file://remote/share/review.html",
        "javascript:alert(1)",
        "https://",
        "https:///invalid",
        "data:text/html,test",
    ] {
        assert!(resolve(input, Some(&cwd)).is_none(), "{input}");
    }
}

#[test]
fn only_file_urls_to_existing_html_pages_open_as_web_links() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    // The opener returns a canonical URL; macOS temporary roots can use /var aliases.
    #[cfg(unix)]
    let cwd = &cwd.canonicalize().unwrap();
    for name in ["review page.html", "index.HTM", "install.cmd"] {
        let path = cwd.join(name);
        let url = url::Url::from_file_path(&path).unwrap();
        assert!(resolve(url.as_str(), Some(cwd)).is_none());
        std::fs::write(&path, "").unwrap();
        assert!(resolve(url.as_str(), None).is_none());
        if name == "install.cmd" {
            assert!(matches!(
                resolve(url.as_str(), Some(cwd)),
                Some(Target::File(_))
            ));
        } else {
            assert!(
                matches!(resolve(url.as_str(), Some(cwd)), Some(Target::Web(page)) if page == url)
            );
        }
    }
}

struct Reply(&'static str);
impl Render for Reply {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cwd = Some(Path::new("."));
        let (body, icons) = icons::decorate(self.0.into(), cwd, false, "icons", w, cx);
        div()
            .child(base::TextSelectionLayer)
            .child(MarkdownWorkspace::new(cwd).view(
                base::TextView::markdown("reply", body),
                icons,
                None,
                cx,
            ))
            .child(overlay(w, cx))
    }
}

#[gpui::test]
fn hover_is_local_to_one_occurrence_of_a_url(cx: &mut TestAppContext) {
    cx.update(|cx| {
        yummy_gpui::kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
        cx.set_reduce_motion(true);
    });
    let (_, cx) = cx.add_window_view(|_, _| {
        Reply("[first](https://example.org/) and [second](https://example.org/)")
    });
    cx.run_until_parked();
    let cx: &mut gpui::VisualTestContext = cx;
    cx.simulate_mouse_move(point(px(30.), px(12.)), None, Modifiers::default());
    cx.run_until_parked();
    cx.update(|w, cx| {
        let colors = crate::theme::colors(cx);
        let lines = w.painted_underlines();
        for color in [colors.link_hover, colors.link] {
            let ink = gpui::Hsla::from(gpui::rgb(color));
            assert!(
                lines.iter().any(|line| (line.color.h - ink.h).abs() < 0.001
                    && (line.color.l - ink.l).abs() < 0.001),
                "{color:x} in {lines:?}"
            );
        }
    });
}

#[gpui::test]
fn output_links_distinguish_click_drag_and_open(cx: &mut TestAppContext) {
    cx.update(|cx| {
        yummy_gpui::kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), Default::default(), cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| Reply("[example link](https://example.org/)\n\n[missing file](missing.md)\n\nhttps://example.net/path.\n\n`https://example.edu/`"));
    cx.run_until_parked();
    let position = point(px(40.), px(12.));
    let plain = Modifiers::default();
    let click = |cx: &mut gpui::VisualTestContext, position, button| {
        cx.simulate_mouse_down(position, button, plain);
        cx.simulate_mouse_up(position, button, plain);
        cx.run_until_parked();
    };
    click(cx, position, MouseButton::Middle);
    assert!(cx.opened_url().is_none());
    assert!(cx.read_from_clipboard().is_none());
    click(cx, position, MouseButton::Right);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("https://example.org/")
    );
    assert!(cx.opened_url().is_none());
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers: plain,
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position,
        modifiers: plain,
        button: MouseButton::Left,
        click_count: 2,
    });
    cx.run_until_parked();
    assert!(cx.opened_url().is_none());
    cx.simulate_click(position, plain);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.org/"));
    let missing = point(px(40.), px(48.));
    cx.simulate_click(missing, plain);
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("https://example.org/")
    );
    click(cx, missing, MouseButton::Right);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("missing.md")
    );
    cx.simulate_click(point(px(40.), px(84.)), plain);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.net/path"));
    cx.simulate_mouse_down(position, MouseButton::Left, plain);
    cx.simulate_mouse_move(point(px(78.), px(12.)), MouseButton::Left, plain);
    cx.simulate_mouse_up(point(px(78.), px(12.)), MouseButton::Left, plain);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.net/path"));
    cx.simulate_click(point(px(40.), px(120.)), plain);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.net/path"));
}
