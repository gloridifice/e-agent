use super::*;
use yummy_gpui::kit::component::{Icon, IconName, Sizable};

pub(super) fn sync_background(w: &mut Window) {
    // X11 requires both a compositor and frame extents. Wayland can renegotiate
    // decoration ownership after creation. Follow the granted mode, not the request.
    let client = matches!(w.window_decorations(), Decorations::Client { .. });
    w.with_global_id("linux-frame-alpha".into(), |id, w| {
        w.with_element_state(id, |previous, w| {
            if previous != Some(client) {
                w.set_background_appearance(if client {
                    WindowBackgroundAppearance::Transparent
                } else {
                    WindowBackgroundAppearance::Opaque
                });
            }
            ((), client)
        });
    });
}

fn client_frame(w: &Window) -> bool {
    !w.is_fullscreen() && matches!(w.window_decorations(), Decorations::Client { .. })
}

pub(super) fn caption_dock(docks: &[(Id, Rect)], layout: &Layout, w: &Window) -> Option<Id> {
    if !client_frame(w) {
        return None;
    }
    docks
        .iter()
        .filter(|(id, _)| layout.dock(*id).is_some_and(|d| d.folded.is_none()))
        .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then_with(|| b.x.total_cmp(&a.x)))
        .map(|(id, _)| *id)
}

pub(super) fn drag_space(
    space: Div,
    id: impl Into<ElementId>,
    w: &mut Window,
    cx: &mut App,
) -> Div {
    if !client_frame(w) {
        return space;
    }
    let pending = w.use_keyed_state(id, cx, |_, _| None::<Point<Pixels>>);
    space
        .on_mouse_down(
            MouseButton::Left,
            w.listener_for(&pending, |pending, e: &MouseDownEvent, w, _| {
                *pending = (e.click_count == 1).then_some(e.position);
                if e.click_count == 2 && w.window_controls().maximize {
                    w.zoom_window();
                }
            }),
        )
        .on_mouse_down_out(w.listener_for(&pending, |pending, _, _, _| *pending = None))
        .on_mouse_up(
            MouseButton::Left,
            w.listener_for(&pending, |pending, _, _, _| *pending = None),
        )
        .on_mouse_move(
            w.listener_for(&pending, |pending, e: &MouseMoveEvent, w, _| {
                if e.pressed_button != Some(MouseButton::Left) {
                    *pending = None;
                } else if pending.is_some_and(|start| (e.position - start).magnitude() > 2.) {
                    *pending = None;
                    w.start_window_move();
                }
            }),
        )
}

pub(super) fn controls(w: &mut Window, cx: &App) -> (Div, f32) {
    const BUTTON_WIDTH: f32 = 28.;
    let supported = w.window_controls();
    let maximized = w.is_maximized();
    let mut button = |id: &'static str, label: &'static str, icon: IconName| {
        ghost_button(w, cx, id)
            .role(Role::Button)
            .aria_label(label)
            .tooltip(e_native_ui::components::tooltip(label))
            .w(px(BUTTON_WIDTH))
            .px_0()
            .justify_center()
            .child(Icon::new(icon).with_size(px(14.)))
    };
    let mut group = row().flex_shrink_0();
    if supported.minimize {
        group = group.child(
            button(
                "window-minimize",
                tr("最小化", "Minimize"),
                IconName::WindowMinimize,
            )
            .on_click(|_, w, _| w.minimize_window()),
        );
    }
    if supported.maximize {
        let (label, icon) = if maximized {
            (tr("还原", "Restore"), IconName::WindowRestore)
        } else {
            (tr("最大化", "Maximize"), IconName::WindowMaximize)
        };
        group =
            group.child(button("window-maximize", label, icon).on_click(|_, w, _| w.zoom_window()));
    }
    group = group.child(
        button("window-close", tr("关闭", "Close"), IconName::WindowClose)
            .on_click(|_, w, _| w.remove_window()),
    );
    let count = 1 + usize::from(supported.minimize) + usize::from(supported.maximize);
    (group, 5. + BUTTON_WIDTH * count as f32)
}
