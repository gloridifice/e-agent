use super::*;
use crate::desktop::{MovablePanel, PanelPlace, PanelTab};
use std::collections::BTreeMap;

pub(super) fn strip(
    chat: Key,
    c: &Chat,
    panels: &BTreeMap<Key, MovablePanel>,
    width: f32,
    full: bool,
    w: &mut Window,
    cx: &Cx,
) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let area = &c.panels;
    let compact = width < 220.;
    let mut bar = row()
        .h(px(36.))
        .flex_shrink_0()
        .gap(px(2.))
        .px(px(6.))
        .text_size(type_size(12.));
    let active = area.active;
    bar = bar.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |s, _, w, cx| {
            cx.stop_propagation();
            s.panel_context(chat, active, w, cx);
        }),
    );
    if area.instances.is_empty() && area.status.is_none() {
        bar = bar.child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(4.))
                .truncate()
                .text_color(rgb(colors.text_secondary))
                .child(preview_title()),
        );
    } else if compact {
        let label = match area.active {
            PanelTab::Preview => preview_title(),
            PanelTab::Status => status_title(),
            PanelTab::Instance(key) => panels[&key].title(),
        };
        bar = bar.child(
            row()
                .id(("compact-panel-list", chat))
                .flex_1()
                .min_w_0()
                .h(px(26.))
                .gap(px(4.))
                .px(px(6.))
                .rounded(px(radius.sm.into()))
                .bg(rgb(colors.active))
                .text_color(rgb(colors.accent))
                .cursor_pointer()
                .aria_label(format!(
                    "{} · {label}",
                    tr("会话面板列表", "Conversation panels")
                ))
                .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
                .child(glyph(Glyph::Ellipsis, 13.).flex_shrink_0())
                .on_click(click(cx, move |s, w, cx| {
                    s.popup(Menu::SessionPanels(chat), w, cx)
                })),
        );
    } else {
        let highlights = crate::motion::SlidingHighlights::new(
            ("panel-tab-highlights", chat),
            Some(area.active),
            w,
        );
        bar = bar.relative().child(highlights.paint(
            rgb(colors.hover).opacity(NAV_HOVER),
            rgb(colors.active),
            px(radius.sm.into()),
            Some(area.tabs.clone()),
            true,
        ));
        let scroll = area.tabs.clone();
        let mut tabs = row()
            .id(("session-panel-tabs", chat))
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .overflow_x_scroll()
            .track_scroll(&area.tabs)
            .on_scroll(cx.listener(move |_, e: &ScrollEvent, _, cx| {
                let delta = e.delta.pixel_delta(px(28.));
                // The normal horizontal scroll path handles native trackpad gestures.
                if !e.modifiers.secondary(cx) && delta.x == px(0.) && delta.y != px(0.) {
                    let mut offset = scroll.offset();
                    offset.x = (offset.x + delta.y).clamp(-scroll.max_offset().x, px(0.));
                    scroll.set_offset(offset);
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for (tab, id, label) in
            std::iter::once((PanelTab::Preview, ("panel-preview", chat), preview_title()))
                .chain(
                    area.status
                        .as_ref()
                        .map(|_| (PanelTab::Status, ("panel-status", chat), status_title())),
                )
                .chain(area.instances.iter().map(|key| {
                    (
                        PanelTab::Instance(*key),
                        ("panel-terminal", *key),
                        panels[key].title(),
                    )
                }))
        {
            let selected = area.active == tab;
            tabs = tabs.child(
                highlights
                    .item(tab, row().id(id))
                    .flex_shrink_0()
                    .max_w(px(140.))
                    .h(px(25.))
                    .px(px(8.))
                    .rounded(px(radius.sm.into()))
                    .cursor_pointer()
                    .aria_label(label.to_owned())
                    .text_color(rgb(if selected {
                        colors.accent
                    } else {
                        colors.text_secondary
                    }))
                    .child(div().min_w_0().truncate().child(label.to_owned()))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            s.panel_context(chat, tab, w, cx);
                        }),
                    )
                    .on_click(click(cx, move |s, w, cx| s.select_panel(chat, tab, w, cx))),
            );
        }
        bar = bar.child(tabs).child(
            tool(
                w,
                cx,
                ("all-panels", chat),
                Glyph::Ellipsis,
                tr("会话面板列表", "Conversation panels"),
            )
            .on_click(click(cx, move |s, w, cx| {
                s.popup(Menu::SessionPanels(chat), w, cx)
            })),
        );
    }
    if area.active == PanelTab::Status {
        bar = bar
            .children((!compact).then(|| size_control(chat, full, w, cx)))
            .child(
                tool(
                    w,
                    cx,
                    ("collapse-status", chat),
                    Glyph::PanelRight,
                    tr("收起会话面板", "Collapse conversation panels"),
                )
                .on_click(click(cx, move |s, w, cx| s.toggle_panel_area(chat, w, cx))),
            );
    }
    if let PanelTab::Instance(key) = area.active {
        bar = bar
            .children((!compact).then(|| size_control(chat, full, w, cx)))
            .child(
                tool(
                    w,
                    cx,
                    ("pin-panel", key),
                    Glyph::PanelRight,
                    tr("移至工作区 Dock", "Move terminal to dock"),
                )
                .on_click(click(cx, move |s, w, cx| {
                    if s.panel_place(key) == Some(PanelPlace::Conversation(chat)) {
                        s.move_panel(key, PanelPlace::Dock, w, cx);
                    }
                })),
            )
            .child(
                tool(
                    w,
                    cx,
                    ("close-panel", key),
                    Glyph::Close,
                    tr("关闭终端", "Close terminal"),
                )
                .on_click(click(cx, move |s, w, cx| s.request_close(key, w, cx))),
            );
    }
    if c.remote.is_some() {
        return bar;
    }
    bar.child(
        tool(
            w,
            cx,
            ("add-panel", chat),
            Glyph::Plus,
            tr("新建会话终端", "New conversation terminal"),
        )
        .on_click(click(cx, move |s, w, cx| {
            s.new_terminal(PanelPlace::Conversation(chat), w, cx)
        })),
    )
}

pub(super) fn size_control(chat: Key, full: bool, w: &mut Window, cx: &Cx) -> IconButton {
    tool(
        w,
        cx,
        ("max-panel", chat),
        if full {
            Glyph::Minimize
        } else {
            Glyph::Maximize
        },
        tr(
            "最大化或还原会话面板",
            "Maximize or restore conversation panels",
        ),
    )
    .on_click(click(cx, move |s, w, cx| {
        s.toggle_panel_size(chat, full, w, cx)
    }))
}

impl Desktop {
    pub(crate) fn toggle_panel_size(&mut self, chat: Key, full: bool, w: &mut Window, cx: &mut Cx) {
        if let Some(c) = self.chats.get_mut(&chat) {
            c.panels.full = !full;
            if full && c.panels.last_width < CHAT_MIN + PREVIEW_MIN {
                c.preview.prefs.hidden = true;
            }
        }
        self.repair_terminal_focus(w, cx);
    }
}
