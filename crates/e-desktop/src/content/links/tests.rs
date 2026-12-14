use super::{Target, icons, markdown, overlay, resolve};
use gpui::{
    Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Render, TestAppContext, Window, div, point, px,
};
use std::path::Path;
use yummy_gpui::kit::base;

#[test]
fn local_links_stay_in_the_workspace_unless_absolute_and_recheck_before_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let outside = tmp.path().join("notes.md");
    std::fs::write(&outside, "").unwrap();
    std::fs::write(cwd.join("a b.md"), "").unwrap();
    std::fs::write(cwd.join("install.CmD"), "").unwrap();
    assert!(matches!(resolve(".", &cwd), Some(Target::Folder(_))));
    assert!(matches!(
        resolve("a%20b.md", &cwd),
        Some(Target::File(_, true))
    ));
    assert!(matches!(
        resolve(outside.to_str().unwrap(), &cwd),
        Some(Target::File(_, true))
    ));
    assert!(matches!(
        resolve("install.CmD", &cwd),
        Some(Target::File(_, false))
    ));
    std::fs::remove_file(cwd.join("a b.md")).unwrap();
    for input in [
        "a%20b.md",
        "../notes.md",
        "file://remote/share/file",
        "javascript:alert(1)",
        "https://",
        "https:///invalid",
        "data:text/html,test",
    ] {
        assert!(resolve(input, &cwd).is_none(), "{input}");
    }
}

struct Reply(&'static str);
impl Render for Reply {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cwd = Path::new(".");
        let body = icons::decorate(self.0.into(), cwd, false, "icons", w, cx);
        div()
            .child(base::TextSelectionLayer)
            .child(markdown(base::TextView::markdown("reply", body), cwd, cx))
            .child(overlay(w, cx))
    }
}

#[gpui::test]
fn output_links_distinguish_click_drag_and_open(cx: &mut TestAppContext) {
    cx.update(|cx| {
        yummy_gpui::kit::init(cx);
        crate::typography::Typography::default().install(&[], cx);
        crate::theme::install(Default::default(), None, cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| Reply("[example link](https://example.org/)\n\n[missing file](missing.md)\n\nhttps://example.net/path.\n\n`https://example.edu/`"));
    cx.run_until_parked();
    let position = point(px(40.), px(12.));
    let plain = Modifiers::default();
    cx.simulate_mouse_down(position, MouseButton::Left, plain);
    cx.simulate_mouse_move(point(px(78.), px(12.)), MouseButton::Left, plain);
    cx.simulate_mouse_up(point(px(78.), px(12.)), MouseButton::Left, plain);
    assert!(cx.read_from_clipboard().is_none());
    cx.simulate_click(position, plain);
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
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.org/"));
    cx.simulate_click(point(px(40.), px(48.)), plain);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("missing.md")
    );
    let ctrl = Modifiers {
        control: true,
        ..plain
    };
    cx.simulate_click(point(px(40.), px(84.)), ctrl);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.net/path"));
    cx.simulate_click(point(px(40.), px(120.)), ctrl);
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.net/path"));
}
