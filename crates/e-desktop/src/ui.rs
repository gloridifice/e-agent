use crate::{
    content::MONO,
    desktop::Desktop,
    layout::{Dock, DropTarget, Edge, Id, Layout, Rect, Zone},
    motion::Transition,
    port::{Command, Key, Status},
};
use std::time::{Duration, Instant};
use yummy_gpui::{
    IconButton, chrome,
    kit::{
        assets::IconName as Glyph,
        component::{
            Icon, Sizable,
            button::{ButtonCustomVariant, ButtonVariants},
            input::{Input, Textarea},
        },
        prelude::FluentBuilder,
        *,
    },
};
mod branches;
mod files;
pub(crate) use files::sent_cards;
mod images;
mod imports;
pub(crate) use branches::Branches;
pub(crate) use images::Viewer;
mod completion;
pub(crate) use completion::Completion;
mod commands;
mod conversation;
mod effects;
use effects::{ROW_HEIGHT, hover, interactive, marker, mix, status};
mod gestures;
mod grab;
mod menus;
use crate::i18n::tr;
pub(crate) use effects::TabMotion;
pub use gestures::Drag;
pub use menus::Menu;
pub(crate) use menus::ModelPicker;

const BG: u32 = 0x1b1a1d;
const PANEL: u32 = 0x232225;
const DOCK_RADIUS: Pixels = px(16.);
const CHAT_MIN: f32 = 360.;
const PREVIEW_MIN: f32 = 160.;
const ACTION_INSET: Pixels = px(16.);
pub(crate) const UMBER: u32 = 0x4d424b;
const RAISED: u32 = 0x302e32;
const INK: u32 = 0xe8e5e9;
const DIM: u32 = 0xaba5af;
const FAINT: u32 = 0x827b86;
const PEACH: u32 = 0xffbc96;
const RED: u32 = 0xf28088;
const GOLD: u32 = 0xf5d76e;
type Cx<'a> = Context<'a, Desktop>;
fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn place(r: Rect) -> Div {
    div()
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
}
fn glyph(g: Glyph, s: f32) -> Icon {
    Icon::new(g).with_size(px(s))
}
fn tool(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: Glyph,
    name: &'static str,
) -> IconButton {
    let id = id.into();
    let (t, change) = hover(&id, w, cx);
    let bg = rgba(0xffffff10).opacity(t);
    let style = ButtonCustomVariant::new(cx)
        .color(rgb(0xffffff).opacity(t * 0.31).into())
        .hover(bg.into())
        .active(rgba(0xffffff19).into())
        .foreground(mix(DIM, INK, t).into());
    IconButton::new(id, g, name)
        .icon_only(true)
        .motion(yummy_gpui::IconMotion::None)
        .map_button(|b| {
            b.custom(style)
                .tooltip(name)
                .child(div().id("tool-hover").absolute().inset_0().on_hover(change))
        })
}
fn button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    let (button, t) = interactive(id, w, cx);
    button
        .cursor_pointer()
        .flex_shrink_0()
        .h(px(28.))
        .px(px(8.))
        .gap(px(6.))
        .text_size(px(13.))
        .rounded(px(7.))
        .text_color(mix(DIM, INK, t))
        .bg(rgba(0xffffff0e).opacity(t))
        .active(|s| s.bg(rgba(0xffffff19)))
}
fn click(
    cx: &Cx,
    f: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |s, _, w, cx| {
        cx.stop_propagation();
        f(s, w, cx);
        cx.notify();
    })
}
fn elapsed_label(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}
fn status_icon(state: Status) -> Div {
    row()
        .size(px(14.))
        .justify_center()
        .flex_shrink_0()
        .child(match state {
            Status::Idle => div()
                .size(px(4.))
                .rounded_full()
                .bg(rgb(0x5d585f))
                .into_any_element(),
            Status::Working => svg()
                .path(Glyph::LoaderCircle.path())
                .size(px(13.))
                .with_timed_transformation(
                    TimedTransformation::rotation(
                        Duration::from_millis(1257),
                        Transformation::default(),
                    )
                    .with_max_fps(60.),
                )
                .text_color(rgb(GOLD))
                .into_any_element(),
            Status::Blocked => glyph(Glyph::CircleAlert, 13.)
                .text_color(rgb(RED))
                .into_any_element(),
            Status::Unread => glyph(Glyph::CircleCheck, 13.)
                .text_color(rgb(0xb1cf99))
                .into_any_element(),
        })
}
impl Desktop {
    fn titlebar(&self, w: &mut Window, cx: &Cx) -> Div {
        let mut bar = row()
            .h(px(36.))
            .w_full()
            .pl(px(8.))
            .gap(px(4.))
            .text_color(rgb(DIM))
            .child(
                self.title_button(
                    Menu::Settings,
                    button(w, cx, "settings")
                        .w(px(24.))
                        .px_0()
                        .justify_center()
                        .aria_label(tr("设置", "Settings"))
                        .child(glyph(Glyph::Settings, 15.)),
                    cx,
                ),
            );
        for (i, (text, menu)) in [
            (tr("文件", "File"), Menu::File),
            (tr("编辑", "Edit"), Menu::Edit),
            (tr("视图", "View"), Menu::View),
            (tr("帮助", "Help"), Menu::Help),
        ]
        .into_iter()
        .enumerate()
        {
            bar =
                bar.child(self.title_button(menu, button(w, cx, ("main-menu", i)).child(text), cx));
        }
        if self.demo {
            bar = bar.child(
                div()
                    .ml(px(10.))
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child(tr("模拟数据", "Demo")),
            );
        }
        bar = bar.child(chrome::title_drag_space());
        #[cfg(target_os = "windows")]
        {
            bar = bar.child(chrome::window_controls(w, cx, |_, w, _| w.remove_window()));
        }
        bar
    }
    fn explorer(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        const PROJECT_INSET: Pixels = px(4.);
        const CHEVRON: f32 = 12.;
        let q = self.search.read(cx).value();
        let input = row()
            .mx(px(12.))
            .mt(px(4.))
            .mb(px(12.))
            .px(px(12.))
            .h(px(36.))
            .flex_shrink_0()
            .rounded(px(11.))
            .bg(rgb(RAISED))
            .gap(px(6.))
            .text_color(rgb(DIM))
            .child(glyph(Glyph::Search, 14.))
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&self.search)
                        .context_menu(menus::text_context(cx))
                        .appearance(false)
                        .small(),
                ),
            )
            .when(!q.is_empty(), |el| {
                el.child(
                    tool(
                        w,
                        cx,
                        "clear-search",
                        Glyph::Close,
                        tr("清空搜索", "Clear search"),
                    )
                    .on_click(click(cx, |s, w, cx| {
                        s.search.update(cx, |input, cx| {
                            input.set_value("", w, cx);
                            input.focus(w, cx);
                        });
                    })),
                )
            })
            .when(q.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(FAINT))
                        .font_family(MONO)
                        .child("Ctrl+K"),
                )
            });
        let head = row()
            .pl(px(20.))
            .pr(ACTION_INSET)
            .h(px(30.))
            .flex_shrink_0()
            .justify_between()
            .text_color(rgb(DIM))
            .text_size(px(12.))
            .child(tr("项目", "Projects"))
            .child(
                tool(
                    w,
                    cx,
                    "add-project",
                    Glyph::Folder,
                    tr("添加项目文件夹", "Add project folder"),
                )
                .on_click(click(cx, |s, w, cx| s.choose(None, w, cx))),
            );
        let mut list = column()
            .flex_1()
            .id("projects")
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll)
            .px(px(12.))
            .pb(px(16.));
        let mut grouped = std::collections::HashMap::<_, Vec<Key>>::new();
        for (&key, chat) in &self.chats {
            if self.matches(key, &q) {
                grouped.entry(&chat.info.cwd).or_default().push(key);
            }
        }
        let follow = w.with_global_id("active-session".into(), |id, w| {
            w.with_element_state(id, |previous: Option<Key>, _| {
                (previous != Some(self.current), self.current)
            })
        });
        let mut visible = Vec::new();
        for (i, path) in self.projects.iter().enumerate() {
            let keys = grouped.remove(path).unwrap_or_default();
            if (keys.is_empty() && !q.is_empty())
                || (q.trim().is_empty() && self.hidden_projects.contains(path))
            {
                continue;
            }
            visible.push(path);
            let expanded = !self.collapsed.contains(path) || !q.is_empty();
            let p = path.clone();
            let dir = path.clone();
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .to_string();
            let (header, over) = interactive(("project-row", i), w, cx);
            let header = header
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.popup(Menu::Project(i), w, cx);
                        cx.notify();
                    }),
                )
                .relative()
                .h(px(33.))
                .flex_shrink_0()
                .gap(px(4.))
                .px(PROJECT_INSET)
                .child(
                    row()
                        .id(("project", i))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .cursor_pointer()
                        .gap(px(8.))
                        .text_color(rgb(DIM))
                        .child(glyph(
                            if expanded {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            },
                            CHEVRON,
                        ))
                        .child(glyph(Glyph::Folder, 15.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(INK))
                                .child(name),
                        )
                        .child(self.branches.label(path, over))
                        .on_click(click(cx, move |s, _, _| {
                            if !s.collapsed.remove(&p) {
                                s.collapsed.insert(p.clone());
                            }
                        })),
                )
                .child(
                    row()
                        .absolute()
                        .right(PROJECT_INSET)
                        .h_full()
                        .justify_end()
                        .opacity(over)
                        .when(over > 0., |action| {
                            action.child(
                                tool(
                                    w,
                                    cx,
                                    ("new", i),
                                    Glyph::Plus,
                                    tr("新建会话", "New conversation"),
                                )
                                .on_click(click(cx, move |s, w, cx| {
                                    s.create(dir.clone(), None, w, cx)
                                })),
                            )
                        }),
                );
            let target = if expanded {
                keys.len() as f32 * ROW_HEIGHT
            } else {
                0.
            };
            let height = self
                .heights
                .entry(path.clone())
                .or_insert_with(|| Transition::new(target))
                .sample(target, 180., !cx.reduce_motion() && q.is_empty(), w);
            let mut rows = column().relative().flex_1().h_full();
            if height > 0. {
                let selected = keys.iter().position(|k| *k == self.current);
                for key in keys {
                    let c = &self.chats[&key];
                    let a = effects::fade(("selected-row", key), self.current == key, 160., w, cx);
                    let (session, over) = interactive(("session", key), w, cx);
                    let ink = if c.status == Status::Unread {
                        INK
                    } else {
                        0xc1bbc5
                    };
                    let bg =
                        mix(PANEL, 0x3a302f, a).blend(rgba(0xffffff0a).opacity(over * (1. - a)));
                    let elapsed = c.working_seconds();
                    let action_opacity = if c.settled.is_none() { over } else { 0. };
                    let mut action = row()
                        .relative()
                        .flex_shrink_0()
                        .justify_end()
                        .w(px(if elapsed.is_some() { 48. } else { 24. }))
                        .h_full();
                    if let Some(seconds) = elapsed {
                        action = action.child(
                            div()
                                .mr(px(5.))
                                .font_family(MONO)
                                .text_size(px(11.))
                                .text_color(rgb(FAINT))
                                .opacity(1. - action_opacity)
                                .child(elapsed_label(seconds)),
                        );
                    }
                    if action_opacity > 0. {
                        action = action.child(
                            row()
                                .absolute()
                                .right_0()
                                .h_full()
                                .opacity(action_opacity)
                                .child(
                                    tool(
                                        w,
                                        cx,
                                        ("settle", key),
                                        Glyph::Minus,
                                        tr(
                                            "收起会话，可通过搜索找回",
                                            "Hide conversation; find it again with search",
                                        ),
                                    )
                                    .on_click(click(cx, move |s, w, cx| s.settle(key, w, cx))),
                                ),
                        );
                    }
                    rows = rows.child(
                        session
                            .h(px(ROW_HEIGHT - 1.))
                            .mb(px(1.))
                            .pl(px(10.))
                            .pr(PROJECT_INSET)
                            .gap(px(9.))
                            .flex_shrink_0()
                            .rounded(px(9.))
                            .cursor_pointer()
                            .text_color(mix(ink, INK, a))
                            .bg(bg)
                            .when(follow && self.current == key, |row| {
                                let scroll = self.project_scroll.clone();
                                row.relative().child(
                                    canvas(
                                        move |bounds, w, _| {
                                            let viewport = scroll.bounds();
                                            let delta = (viewport.top() - bounds.top()).max(px(0.))
                                                + (viewport.bottom() - bounds.bottom()).min(px(0.));
                                            if delta != px(0.) && viewport.size.height > px(0.) {
                                                scroll.set_offset(
                                                    scroll.offset() + point(px(0.), delta),
                                                );
                                                w.request_animation_frame();
                                            }
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            })
                            .child(status(("tree-status", key), c.status, w, cx))
                            .child(div().flex_1().min_w_0().truncate().child(self.title(key)))
                            .child(action)
                            .on_click(click(cx, move |s, w, cx| s.activate(key, None, w, cx))),
                    );
                }
                rows = marker(rows, i, selected, w, cx);
            }
            let guide = row()
                .w(px(CHEVRON))
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .child(div().w(px(1.)).h_full().bg(rgb(0x343135)));
            let branch = row()
                .h(px(height))
                .overflow_hidden()
                .pl(PROJECT_INSET)
                .gap(px(6.))
                .child(guide)
                .child(rows);
            list = list.child(
                column()
                    .flex_shrink_0()
                    .mb(px(if expanded { 12. } else { 8. }))
                    .child(header)
                    .child(branch),
            );
        }
        self.branches.watch(&visible, w, cx);
        column()
            .flex_1()
            .child(input)
            .child(head)
            .child(list.when(visible.is_empty(), |l| {
                l.child(
                    div()
                        .p(px(12.))
                        .text_color(rgb(FAINT))
                        .child(tr("没有匹配的会话", "No matching conversations")),
                )
            }))
    }
    fn header(&mut self, d: &Dock, w: &mut Window, cx: &mut Cx) -> Div {
        let id = d.id;
        let key = d.active;
        let handle = self.tab_scroll.entry(id).or_default().clone();
        let mut list = row()
            .id(("tabs", id))
            .min_w_0()
            .gap(px(3.))
            .overflow_x_scroll()
            .track_scroll(&handle);
        for (index, &k) in d.tabs.iter().enumerate() {
            let opening = matches!(
                &self.drag,
                Some(Drag::Tabs {
                    target: Some(DropTarget { dock: Some(dest), zone: Zone::Insert(i), .. }),
                    ..
                }) if *dest == id && *i == index
            );
            let gap = self
                .spacing
                .entry(k)
                .or_insert_with(|| Transition::new(0.))
                .sample(if opening { 12. } else { 0. }, 130., !cx.reduce_motion(), w);
            let alpha = effects::fade(("selected-tab", k), k == key, 160., w, cx);
            let (tab, over) = interactive(("tab", k), w, cx);
            let fill = if k == 0 && d.tabs.len() == 1 {
                0.
            } else {
                alpha
            };
            let mut tab = tab
                .ml(px(gap))
                .cursor(CursorStyle::Arrow)
                .flex_shrink_0()
                .h(px(33.))
                .rounded(px(10.))
                .gap(px(7.))
                .pl(px(10.))
                .pr(px(6.))
                .bg(rgba(0xffffff12).opacity(fill + over * 0.42 * (1. - fill)))
                .text_color(mix(DIM, INK, alpha));
            if k == 0 {
                tab = tab.px(px(10.)).child(
                    div()
                        .text_color(rgb(PEACH))
                        .text_size(px(25.))
                        .font_family("Georgia")
                        .italic()
                        .child("e"),
                );
            } else {
                let (close, t) = interactive(("close-tab", k), w, cx);
                tab = tab
                    .child(status(("tab-status", k), self.chats[&k].status, w, cx))
                    .child(div().max_w(px(170.)).truncate().child(self.title(k)))
                    .child(
                        close
                            .size(px(19.))
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_color(mix(FAINT, INK, t))
                            .bg(rgba(0xffffff14).opacity(t))
                            .child(glyph(Glyph::Close, 12.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(click(cx, move |s, _, _| s.close(k))),
                    );
            }
            let tab = tab
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        s.begin_tabs(id, Some(k), e, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |s, _, _, cx| {
                        s.close(k);
                        cx.notify();
                    }),
                );
            if self.tab_motion.opening(k) && k == key {
                handle.scroll_to_item(index);
            }
            list = list.child(self.tab_motion.slot(d, index, tab));
        }
        let mut bar = row()
            .h(px(51.))
            .pl(px(12.))
            .pr(ACTION_INSET)
            .gap(px(5.))
            .flex_shrink_0()
            .child(list);
        if key != 0 {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("new-tab", id),
                    Glyph::Plus,
                    tr("新建会话", "New conversation"),
                )
                .on_click(click(cx, move |s, w, cx| {
                    s.create(s.chats[&key].info.cwd.clone(), Some(id), w, cx)
                })),
            );
        }
        bar = bar.child(div().flex_1());
        if self.layout.maximized() == Some(id) {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("restore", id),
                    Glyph::Minimize,
                    tr("还原 Dock", "Restore dock"),
                )
                .on_click(click(cx, move |s, _, _| s.layout.toggle_max(id))),
            );
        }
        if key == 0 {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("side", id),
                    Glyph::PanelLeft,
                    tr("切换项目栏", "Toggle projects"),
                )
                .on_click(click(cx, |s, w, cx| s.sidebar(w, cx))),
            );
        } else {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("preview", id),
                    Glyph::PanelRight,
                    tr("切换预览  Ctrl+.", "Toggle preview  Ctrl+."),
                )
                .on_click(click(cx, move |s, _, _| {
                    s.chats.get_mut(&key).unwrap().toggle()
                })),
            );
        }
        bar.child(
            tool(
                w,
                cx,
                ("more", id),
                Glyph::Ellipsis,
                tr("Dock 选项", "Dock options"),
            )
            .on_click(click(cx, move |s, w, cx| s.popup(Menu::Dock(id), w, cx))),
        )
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        zone!("Desktop.Render");
        let size = w.viewport_size();
        let area = Rect {
            x: 8.,
            y: 36.,
            w: (f32::from(size.width) - 16.).max(1.),
            h: (f32::from(size.height) - 44.).max(1.),
        };
        let animate = !cx.reduce_motion() && self.drag.is_none() && area == self.viewport;
        self.viewport = area;
        self.tab_motion
            .tick(self.drag.is_none() && !cx.reduce_motion(), w);
        let searching = !self.search.read(cx).value().trim().is_empty();
        let working = self
            .chats
            .values()
            .any(|c| c.status == Status::Working && (c.settled.is_none() || searching));
        if working && self.elapsed_tick.is_none() {
            self.elapsed_tick = Some(cx.spawn(async |view, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = view.update(cx, |s, cx| {
                    s.elapsed_tick = None;
                    cx.notify();
                });
            }));
        }
        let on_move = cx.listener(|s, e: &MouseMoveEvent, _, cx| s.drag_to(e.position, cx));
        let mut root = div()
            .id("desktop")
            .track_focus(&self.focus)
            .when(
                matches!(self.menu, Some((Menu::Models(_) | Menu::Settings, _))),
                |root| root.key_context("DesktopPicker"),
            )
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .text_size(px(13.))
            .child(self.titlebar(w, cx))
            .capture_key_down(cx.listener(|s, e, w, cx| {
                if !w.default_prevented() {
                    s.key_down(e, w, cx);
                }
            }))
            // An occluding Preview can hide the root hitbox mid-drag.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, w, _| {
                        #[cfg(feature = "tracy")]
                        crate::profile::switch::paint();
                        w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                            if phase == DispatchPhase::Capture {
                                on_move(e, w, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release));
        let geo = self.layout.geometry(area);
        for (&key, chat) in &mut self.chats {
            if (chat.width.is_some() || chat.flight.is_some())
                && !geo.docks.iter().any(|(id, _)| {
                    self.layout
                        .dock(*id)
                        .is_some_and(|dock| dock.active == key && dock.folded.is_none())
                })
            {
                chat.flight = None;
                chat.width = None;
            }
        }
        self.tab_scroll
            .retain(|id, _| self.layout.dock(*id).is_some());
        self.bounds
            .retain(|id, _| geo.docks.iter().any(|(i, _)| i == id));
        let mut corners = Vec::with_capacity(geo.docks.len());
        for (id, goal) in geo.docks {
            let d = self.layout.dock(id).unwrap().clone();
            let rect = self
                .bounds
                .entry(id)
                .or_insert_with(|| Transition::new(goal))
                .sample(goal, 210., animate, w);
            if let Some(edge) = d.folded {
                root = root.child(self.folded(id, edge, goal, w, cx));
                continue;
            }
            corners.push((id, rect));
            let key = d.active;
            let head = self.header(&d, w, cx);
            let body = if key == 0 {
                self.explorer(w, cx)
            } else {
                self.conversation(key, rect, w, cx)
            };
            root = root.child(
                place(rect)
                    .id(("dock", id))
                    .flex()
                    .flex_col()
                    .rounded(DOCK_RADIUS)
                    .bg(rgb(PANEL))
                    .overflow_hidden()
                    .child(head)
                    .child(body)
                    .capture_any_mouse_down(cx.listener(move |s, _, _, cx| {
                        if s.layout.focused() != id {
                            s.layout.focus(id);
                            s.sync_current();
                            cx.notify();
                        }
                    })),
            );
        }
        for grip in geo.grips {
            root = root.child(self.split_bar(grip, w, cx));
        }
        // The arc overlaps the splitter by a few pixels and owns that hit area.
        for (id, rect) in corners {
            root = root.child(self.corner_handle(id, rect, w, cx));
        }
        root = self.paint_drag(root, w, !cx.reduce_motion());
        if let Some(msg) = self.error.clone() {
            root = root.child(
                row()
                    .absolute()
                    .top(px(42.))
                    .left(px(28.))
                    .right(px(28.))
                    .p(px(12.))
                    .gap(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(0x493237))
                    .child(div().flex_1().child(msg))
                    .child(
                        button(w, cx, "dismiss")
                            .child(tr("关闭", "Close"))
                            .on_click(click(cx, |s, _, _| s.error = None)),
                    ),
            );
        }
        if let Some((menu, point)) = self.menu {
            root = root.child(self.overlay(menu, point, w, cx));
        } else if let Some(popup) = self.completion_overlay(w, cx) {
            root = root.child(popup);
        }
        if let Some((_, point)) = &self.text_menu {
            root = root.child(self.overlay(Menu::Text, *point, w, cx));
        }
        if self.viewer.is_some() {
            return root.child(self.image_overlay(w, cx));
        }
        root.child(crate::content::links::overlay(w, cx))
            .child(grab::cursor(
                matches!(
                    self.drag,
                    Some(Drag::Tabs { tab: None, .. } | Drag::Tabs { at: Some(_), .. })
                ),
                self.drag.is_none() && self.menu.is_none() && self.text_menu.is_none(),
            ))
    }
}
