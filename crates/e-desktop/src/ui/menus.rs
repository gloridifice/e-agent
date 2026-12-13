use super::*;
use e_runtime::{BackendId, shared_session::Route};
use std::{cell::Cell, rc::Rc};
use yummy_gpui::kit::base::ElementExt;

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Settings,
    File,
    Edit,
    View,
    Help,
    Dock(Id),
    Models(Key),
    Effort(Key),
    Rename(Key),
}
#[derive(Clone)]
enum Op {
    Add,
    New,
    Refresh,
    Rename(Key),
    Copy(Key),
    Close(Key),
    Search,
    Side,
    Preview(Key),
    Reset,
    Motion,
    Max(Id),
    Fold(Id),
    Split(Id, Zone),
    Model(Key, Route),
    Effort(Key, Option<String>),
    Apply,
}

impl Op {
    fn shortcut(&self) -> Option<&'static str> {
        match self {
            Self::New => Some("Ctrl+N"),
            Self::Close(_) => Some("Ctrl+W"),
            Self::Search => Some("Ctrl+K"),
            Self::Side => Some("Ctrl+B"),
            Self::Preview(_) => Some("Ctrl+."),
            _ => None,
        }
    }
}

fn menu_label(text: String, shortcut: Option<&'static str>) -> Div {
    row()
        .flex_1()
        .min_w_0()
        .gap(px(12.))
        .child(div().flex_1().min_w_0().truncate().child(text))
        .children(shortcut.map(|keys| div().flex_shrink_0().font_family(MONO).child(keys)))
}

const PICKER_HEIGHT: f32 = 28.;
const OPTION_HEIGHT: f32 = 32.;
const MENU_PADDING: f32 = 7.;

pub(super) fn picker_button(
    w: &mut Window,
    cx: &Cx,
    id: impl Into<ElementId>,
    menu: Menu,
) -> Stateful<Div> {
    let anchor = Rc::new(Cell::new(Point::default()));
    let measured = anchor.clone();
    let follow = cx.listener(move |s, origin: &Point<Pixels>, _, cx| {
        if let Some((active, point)) = &mut s.menu
            && *active == menu
            && *point != *origin
        {
            *point = *origin;
            cx.notify();
        }
    });
    button(w, cx, id)
        .h(px(PICKER_HEIGHT))
        .on_prepaint(move |bounds, w, cx| {
            measured.set(bounds.origin);
            follow(&bounds.origin, w, cx);
        })
        .on_click(click(cx, move |s, w, cx| {
            s.popup_at(menu, anchor.get(), w, cx);
        }))
}

impl Desktop {
    pub(super) fn choose(&mut self, attachment: Option<Key>, w: &mut Window, cx: &mut Cx) {
        let files = attachment.is_some();
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: files,
            prompt: Some(
                if files {
                    "插入路径"
                } else {
                    "添加项目"
                }
                .into(),
            ),
        });
        cx.spawn_in(w, async move |view, cx| {
            let Ok(result) = pick.await else { return };
            let _ = view.update_in(cx, |s, w, cx| {
                match result {
                    Ok(Some(paths)) => {
                        if let Some(key) = attachment {
                            if let Some(editor) = s.chats.get(&key).and_then(|c| c.editor.as_ref())
                            {
                                editor.update(cx, |e, cx| {
                                    let mut draft = e.value().to_string();
                                    for p in paths {
                                        if !draft.is_empty() {
                                            draft.push(' ');
                                        }
                                        draft.push_str(&format!("\"{}\"", p.display()));
                                    }
                                    e.set_value(draft, w, cx);
                                    e.focus(w, cx);
                                });
                            }
                        } else if let Some(path) = paths.into_iter().next() {
                            s.create(path, None, w, cx);
                        }
                    }
                    Err(e) => s.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn popup(&mut self, m: Menu, w: &mut Window, cx: &mut Cx) {
        self.popup_at(m, w.mouse_position(), w, cx);
    }
    fn popup_at(&mut self, m: Menu, anchor: Point<Pixels>, w: &mut Window, cx: &mut Cx) {
        self.menu = Some((m, anchor));
        self.opened_menu = Instant::now();
        if let Menu::Rename(key) = m {
            let title = self.title(key);
            self.rename.update(cx, |e, cx| {
                e.set_value(title, w, cx);
                e.focus(w, cx);
            });
        } else {
            w.focus(&self.focus, cx);
        }
    }
    pub(crate) fn apply_name(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some((Menu::Rename(k), _)) = self.menu {
            let name = self.rename.read(cx).value().trim().to_owned();
            if !name.is_empty()
                && let Some(chat) = self.chats.get_mut(&k)
            {
                if chat.info.id.is_empty() {
                    chat.info.title = name;
                } else {
                    self.aliases.insert(chat.info.id.clone(), name);
                }
            }
            self.menu = None;
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }
    pub(super) fn sidebar(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(d) = self
            .layout
            .docks()
            .into_iter()
            .find(|d| d.tabs.contains(&0))
        else {
            return;
        };
        if d.active != 0
            || d.folded.is_some()
            || self.layout.maximized().is_some_and(|id| id != d.id)
        {
            self.activate(0, None, w, cx);
        } else if d.tabs.len() > 1 || self.viewport.w < 660. {
            if let Some(k) = d
                .tabs
                .iter()
                .copied()
                .find(|k| *k != 0)
                .or((self.current != 0).then_some(self.current))
            {
                self.activate(k, None, w, cx);
            }
        } else {
            let id = d.id;
            self.layout.toggle_fold(id);
            self.sync_current();
        }
    }
    fn execute(&mut self, op: Op, w: &mut Window, cx: &mut Cx) {
        if matches!(op, Op::Apply) {
            self.apply_name(w, cx);
            return;
        }
        self.menu = None;
        match op {
            Op::Add => self.choose(None, w, cx),
            Op::New => self.create(self.cwd(), None, w, cx),
            Op::Refresh => {
                self.dispatch(Command::List);
            }
            Op::Rename(k) => self.popup(Menu::Rename(k), w, cx),
            Op::Copy(k) => {
                let text = self.chats[&k]
                    .items
                    .iter()
                    .map(crate::content::text)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            Op::Search => {
                self.activate(0, None, w, cx);
                cx.focus_view(&self.search, w);
            }
            Op::Close(k) => self.close(k),
            Op::Side => self.sidebar(w, cx),
            Op::Preview(k) => {
                if let Some(c) = self.chats.get_mut(&k) {
                    c.toggle();
                }
            }
            Op::Reset => {
                let keys = self
                    .layout
                    .docks()
                    .iter()
                    .flat_map(|d| d.tabs.iter().copied())
                    .collect();
                self.layout = Layout::new(keys);
                if self.current != 0 {
                    self.layout.open(self.current, None);
                }
            }
            Op::Motion => {
                self.reduced = !self.reduced;
                cx.set_reduce_motion(self.system_reduced || self.reduced);
            }
            Op::Max(id) => self.layout.toggle_max(id),
            Op::Fold(id) => {
                self.layout.toggle_fold(id);
                self.sync_current();
            }
            Op::Split(id, zone) => {
                if let Some(d) = self.layout.dock(id) {
                    self.layout.move_tabs(
                        id,
                        Some(d.active),
                        DropTarget {
                            dock: Some(id),
                            zone,
                            hint: Rect::default(),
                        },
                    );
                    self.sync_current();
                }
            }
            Op::Model(k, r) => {
                if r.backend == BackendId::Dsh
                    || self.chats[&k].info.route.backend == BackendId::Dsh
                {
                    self.create_with_route(self.chats[&k].info.cwd.clone(), None, r, w, cx);
                } else {
                    self.chats.get_mut(&k).unwrap().selection = Some(r);
                }
            }
            Op::Effort(k, effort) => {
                let c = self.chats.get_mut(&k).unwrap();
                let mut route = c.route().clone();
                if let Some(m) = &mut route.model {
                    m.reasoning_effort = effort;
                    c.selection = Some(route);
                }
            }
            Op::Apply => unreachable!(),
        }
    }
    pub(super) fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            if self.drag.is_some() {
                self.cancel();
            } else if self.menu.take().is_some() {
                w.focus(&self.focus, cx);
            } else if self.search.read(cx).focus_handle(cx).is_focused(w) {
                self.search.update(cx, |e, cx| e.set_value("", w, cx));
                w.focus(&self.focus, cx);
            } else if let Some(c) = self.chats.get_mut(&self.current)
                && c.full
            {
                c.full = false;
            } else if let Some(id) = self.layout.maximized() {
                self.layout.toggle_max(id);
            } else {
                return;
            }
        } else if self.menu.is_some() || self.drag.is_some() {
            return;
        } else if m.control || m.platform {
            match key {
                "k" => self.execute(Op::Search, w, cx),
                "b" => self.sidebar(w, cx),
                "." => self.execute(Op::Preview(self.current), w, cx),
                "n" => self.execute(Op::New, w, cx),
                "w" => self.close(self.current),
                "," => self.popup(Menu::Settings, w, cx),
                _ => return,
            }
        } else if m.alt && matches!(key, "left" | "right") {
            let i = if key == "left" {
                self.position.saturating_sub(1)
            } else {
                self.position + 1
            };
            if let Some(&k) = self.history.get(i) {
                self.position = i;
                self.activate(k, None, w, cx);
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    fn options(&self, menu: Menu) -> Vec<(String, Op)> {
        let k = self.current;
        let mut rows = vec![];
        let mut add = |text: &str, op| rows.push((text.to_owned(), op));
        match menu {
            Menu::Settings => {
                add(
                    if self.system_reduced {
                        "✓ 减少动态效果（系统）"
                    } else if self.reduced {
                        "✓ 减少动态效果"
                    } else {
                        "减少动态效果"
                    },
                    Op::Motion,
                );
                add("恢复默认布局", Op::Reset);
            }
            Menu::File => {
                add("新建会话", Op::New);
                add("添加项目文件夹…", Op::Add);
                add("刷新最近会话", Op::Refresh);
                if k != 0 {
                    add("关闭标签页", Op::Close(k));
                }
            }
            Menu::Edit => {
                add("搜索会话", Op::Search);
                if k != 0 {
                    add("重命名会话…", Op::Rename(k));
                    add("复制会话内容", Op::Copy(k));
                }
            }
            Menu::View => {
                add("项目栏", Op::Side);
                if k != 0 {
                    add("切换预览", Op::Preview(k));
                }
                add("恢复默认布局", Op::Reset);
            }
            Menu::Help => {}
            Menu::Rename(_) => add("保存本地名称", Op::Apply),
            Menu::Dock(id) => {
                if let Some(d) = self.layout.dock(id) {
                    let k = d.active;
                    if k != 0 {
                        add("重命名会话…", Op::Rename(k));
                        add("复制会话内容", Op::Copy(k));
                        add("关闭标签页", Op::Close(k));
                    }
                    if d.tabs.len() > 1 {
                        add("向右拆分", Op::Split(id, Zone::Right));
                        add("向下拆分", Op::Split(id, Zone::Bottom));
                    }
                    let mut probe = self.layout.clone();
                    probe.toggle_fold(id);
                    if probe.dock(id).is_some_and(|d| d.folded.is_some()) {
                        add("折叠 Dock", Op::Fold(id));
                    }
                    add(
                        if self.layout.maximized().is_some() {
                            "还原 Dock"
                        } else {
                            "最大化 Dock"
                        },
                        Op::Max(id),
                    );
                    add("恢复默认布局", Op::Reset);
                }
            }
            Menu::Models(k) => {
                let current = self.chats[&k].route();
                for r in &self.models {
                    let mut label = format!(
                        "{} · {}",
                        r.backend.name(),
                        r.model.as_ref().map_or_else(
                            || "默认".into(),
                            |m| format!("{} / {}", m.provider, m.model)
                        )
                    );
                    if current == r {
                        label.insert_str(0, "✓ ");
                    } else if r.backend == BackendId::Dsh || current.backend == BackendId::Dsh {
                        label.push_str("（新会话）");
                    }
                    add(&label, Op::Model(k, r.clone()));
                }
            }
            Menu::Effort(k) => {
                add("模型默认", Op::Effort(k, None));
                let route = self.chats[&k].route();
                if let Some((_, options)) = self.efforts.iter().find(|(r, _)| {
                    r.backend == route.backend
                        && r.model
                            .as_ref()
                            .zip(route.model.as_ref())
                            .is_some_and(|(m, n)| m.provider == n.provider && m.model == n.model)
                }) {
                    for effort in options {
                        add(effort, Op::Effort(k, Some(effort.clone())));
                    }
                }
            }
        }
        rows
    }
    pub(super) fn overlay(
        &self,
        m: Menu,
        p: Point<Pixels>,
        w: &mut Window,
        cx: &Cx,
    ) -> impl IntoElement {
        let options = self.options(m);
        let width: f32 = if matches!(m, Menu::Help | Menu::Models(_)) {
            380.
        } else {
            238.
        };
        let rows_height = options.len() as f32 * OPTION_HEIGHT;
        let t = if cx.reduce_motion() {
            1.
        } else {
            (self.opened_menu.elapsed().as_secs_f32() / 0.13).min(1.)
        };
        if t < 1. {
            w.request_animation_frame();
        }
        let area = self.viewport;
        let y = f32::from(p.y);
        let (width, top, max_h) = if matches!(m, Menu::Models(_) | Menu::Effort(_)) {
            let gap = 6.;
            let above = (y - gap - area.y).max(0.);
            let below_top = y + PICKER_HEIGHT + gap;
            let below = (area.y + area.h - below_top).max(0.);
            let height = (rows_height + 2. * MENU_PADDING).min(430.);
            let width = width.min(area.w);
            if height <= above || above >= below {
                let height = height.min(above);
                (width, y - gap - height, height)
            } else {
                (width, below_top, height.min(below))
            }
        } else {
            let max_h = (area.h - 28.).clamp(120., 430.);
            let extra = match m {
                Menu::Help => 310.,
                Menu::Settings => 96.,
                Menu::Rename(_) => 65.,
                _ => 16.,
            };
            let h = (rows_height + extra).min(max_h);
            let top = (y + 8.).clamp(36., (area.h + 30. - h).max(36.)) - 4. * (1. - t);
            (width, top, max_h)
        };
        let mut list = column()
            .absolute()
            .left(px(
                f32::from(p.x).clamp(area.x, area.x + (area.w - width).max(0.))
            ))
            .top(px(top))
            .opacity(0.5 + 0.5 * t)
            .bg(rgb(RAISED))
            .shadow_lg()
            .w(px(width))
            .rounded(px(11.))
            .p(px(MENU_PADDING))
            .id("options")
            .max_h(px(max_h))
            .overflow_y_scroll()
            .occlude();
        if m == Menu::Help {
            let keys = [
                ("搜索会话", Op::Search.shortcut()),
                ("切换历史", Some("Alt+← / →")),
                ("项目栏", Op::Side.shortcut()),
                ("切换预览", Op::Preview(self.current).shortcut()),
                ("取消", Some("Esc")),
                ("发送", Some("Enter")),
                ("换行", Some("Shift+Enter")),
            ];
            list = list.child(column().p(px(10.)).line_height(px(25.)).child("e Desktop\n拖动标签以排序、合并或分屏。\n拖动面板右上角的圆弧移动整组，双击标签最大化。\n单击工具更新预览，双击展开。")
                .children(keys.into_iter().map(|(label, shortcut)|row().h(px(25.)).flex_shrink_0().child(menu_label(label.into(),shortcut)))));
        }
        if m == Menu::Settings {
            list = list.child(div().p(px(9.)).line_height(px(22.)).child(if self.demo {
                "Ferra  ·  模拟数据\n不连接 e-server"
            } else {
                "Ferra  ·  本地 e-server\n与终端共用模型配置"
            }));
        }
        if matches!(m, Menu::Rename(_)) {
            list = list.child(Input::new(&self.rename));
        }
        for (i, (text, op)) in options.into_iter().enumerate() {
            list = list.child(
                button(w, cx, ("option", i))
                    .w_full()
                    .h(px(OPTION_HEIGHT))
                    .child(menu_label(text, op.shortcut()))
                    .on_click(click(cx, move |s, w, cx| s.execute(op.clone(), w, cx))),
            );
        }
        div()
            .absolute()
            .inset_0()
            .id("overlay")
            .occlude()
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.menu = None;
                    w.focus(&s.focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            ))
            .child(list)
    }
}
