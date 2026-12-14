use super::*;
use e_runtime::{BackendId, shared_session::Route};
use std::{cell::Cell, path::PathBuf, rc::Rc};
use yummy_gpui::{
    OptionsPopup, PopupOption,
    kit::{base::ElementExt, component::native_menu::NativeMenu},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Settings,
    File,
    Edit,
    Text,
    View,
    Help,
    Dock(Id),
    Project(usize),
    HiddenProjects,
    ConfirmDelete(usize),
    Models(Key),
    Effort(Key),
    Rename(Key),
}
impl Menu {
    fn title_bar(self) -> bool {
        matches!(
            self,
            Self::Settings | Self::File | Self::Edit | Self::View | Self::Help
        )
    }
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
    Text(&'static str, fn() -> Box<dyn Action>),
    Hide,
    HiddenProjects,
    Restore(PathBuf),
    ConfirmDelete,
    Delete,
    Cancel,
}

impl Op {
    fn checked(&self, s: &Desktop) -> bool {
        match self {
            Self::Motion => s.system_reduced || s.reduced,
            Self::Model(k, route) => same_model(s.chats[k].route(), route),
            Self::Effort(k, value) => {
                s.chats[k]
                    .route()
                    .model
                    .as_ref()
                    .and_then(|m| m.reasoning_effort.as_ref())
                    == value.as_ref()
            }
            _ => false,
        }
    }
    fn row(&self, label: String, s: &Desktop) -> PopupOption {
        let mut item = PopupOption::new(label);
        if let Some(keys) = self.shortcut() {
            item = item.shortcut(keys);
        }
        if self.checked(s) {
            return item.icon(glyph(Glyph::Check, 15.).text_color(rgb(PEACH)));
        }
        match self {
            Self::Add => item.icon(Icon::new(Glyph::Folder)),
            Self::New => item.icon(Icon::new(Glyph::Plus)),
            Self::Search => item.icon(Icon::new(Glyph::Search)),
            Self::Side => item.icon(Icon::new(Glyph::PanelLeft)),
            Self::Hide => item.icon(Icon::new(Glyph::EyeOff)),
            Self::ConfirmDelete | Self::Delete => {
                item.icon(Icon::new(Glyph::TriangleAlert)).danger()
            }
            _ => item,
        }
    }
    fn shortcut(&self) -> Option<&'static str> {
        match self {
            Self::Text(keys, _) => Some(keys),
            Self::New => Some("Ctrl+N"),
            Self::Close(_) => Some("Ctrl+W"),
            Self::Search => Some("Ctrl+K"),
            Self::Side => Some("Ctrl+B"),
            Self::Preview(_) => Some("Ctrl+."),
            _ => None,
        }
    }
}

// Keep the native input's selection, clipboard and undo handling. Only replace
// its popup surface; a rename form can remain open underneath it.
pub(super) fn text_context(
    cx: &Cx,
) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + use<> {
    let desktop = cx.weak_entity();
    move |empty, w, cx| {
        if let Some(target) = w.focused(cx) {
            let _ = desktop.update(cx, |s, cx| {
                s.text_menu = Some((target, w.mouse_position()));
                s.menu_index = 0;
                s.opened_menu = Instant::now();
                w.focus(&s.focus, cx);
                cx.notify();
            });
        }
        empty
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

fn same_model(a: &Route, b: &Route) -> bool {
    a.backend == b.backend
        && match (&a.model, &b.model) {
            (None, None) => true,
            (Some(m), Some(n)) => m.provider == n.provider && m.model == n.model,
            _ => false,
        }
}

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
    pub(super) fn title_button(
        &self,
        menu: Menu,
        trigger: Stateful<Div>,
        cx: &Cx,
    ) -> Stateful<Div> {
        let active = self.active_menu().filter(|m| m.title_bar());
        let anchor = Rc::new(Cell::new(Point::default()));
        let measured = anchor.clone();
        let switch = cx.listener(move |s, point: &Point<Pixels>, _, cx| {
            if s.active_menu().is_some_and(|m| m.title_bar() && m != menu) {
                // Keep the original open time so switching doesn't restart the fade.
                s.menu = Some((menu, *point));
                s.menu_index = 0;
                cx.notify();
            }
        });
        trigger
            .when(active == Some(menu), |b| {
                b.bg(rgba(0xffffff19)).text_color(rgb(INK))
            })
            .on_click(click(cx, move |s, w, cx| {
                s.popup_at(menu, anchor.get(), w, cx)
            }))
            .child(
                canvas(
                    move |bounds, _, _| measured.set(bounds.bottom_left()),
                    move |bounds, _, w, _| {
                        if active.is_some() && active != Some(menu) {
                            // The open popup's dismissal layer occludes the title bar.
                            w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                                if phase == DispatchPhase::Capture && bounds.contains(&e.position) {
                                    switch(&bounds.bottom_left(), w, cx);
                                }
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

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
                            if s.hidden_projects.contains(&path)
                                && let Some(i) = s.projects.iter().position(|p| p == &path)
                            {
                                s.restore_project(i, w, cx);
                            } else {
                                s.create(path, None, w, cx);
                            }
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
    pub(crate) fn open_picker(&mut self, menu: Menu, w: &mut Window, cx: &mut Cx) {
        let area = self
            .layout
            .geometry(self.viewport)
            .docks
            .into_iter()
            .find(|(id, _)| *id == self.layout.focused())
            .map_or(self.viewport, |(_, area)| area);
        // The trigger's prepaint listener refines this fallback on the next frame.
        self.popup_at(
            menu,
            point(px(area.x + 24.), px(area.y + area.h - 56.)),
            w,
            cx,
        );
    }
    pub(crate) fn popup(&mut self, m: Menu, w: &mut Window, cx: &mut Cx) {
        self.popup_at(m, w.mouse_position(), w, cx);
    }
    pub(crate) fn popup_at(&mut self, m: Menu, anchor: Point<Pixels>, w: &mut Window, cx: &mut Cx) {
        self.menu_project = match m {
            Menu::Project(i) | Menu::ConfirmDelete(i) => self.projects.get(i).cloned(),
            _ => None,
        };
        self.menu_index = if matches!(m, Menu::Models(_) | Menu::Effort(_)) {
            self.options(m, cx)
                .iter()
                .position(|(_, op)| op.checked(self))
                .unwrap_or(0)
        } else {
            0
        };
        self.menu = Some((m, anchor));
        cx.notify();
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
    fn active_menu(&self) -> Option<Menu> {
        if self.text_menu.is_some() {
            Some(Menu::Text)
        } else {
            self.menu.map(|(menu, _)| menu)
        }
    }
    fn dismiss_menu(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some((target, _)) = self.text_menu.take() {
            self.menu_index = 0;
            w.focus(&target, cx);
        } else {
            self.menu = None;
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }
    fn execute(&mut self, op: Op, w: &mut Window, cx: &mut Cx) {
        if let Op::Text(_, action) = op {
            self.dismiss_menu(w, cx);
            w.dispatch_action(action(), cx);
            return;
        }
        if matches!(op, Op::Apply) {
            self.apply_name(w, cx);
            return;
        }
        let anchor = self
            .menu
            .take()
            .map_or_else(|| w.mouse_position(), |(_, p)| p);
        match op {
            Op::HiddenProjects => self.popup_at(Menu::HiddenProjects, anchor, w, cx),
            Op::Restore(path) => {
                if let Some(i) = self.projects.iter().position(|p| p == &path) {
                    self.restore_project(i, w, cx);
                }
            }
            Op::Hide | Op::ConfirmDelete | Op::Delete => {
                // The project index can be replaced while either surface is open.
                if let Some(path) = self.menu_project.take()
                    && let Some(i) = self.projects.iter().position(|p| p == &path)
                {
                    match op {
                        Op::Hide => self.hide_project(i, w, cx),
                        Op::ConfirmDelete => self.popup_at(Menu::ConfirmDelete(i), anchor, w, cx),
                        Op::Delete => self.delete_project(i, w, cx),
                        _ => unreachable!(),
                    }
                }
            }
            Op::Cancel => w.focus(&self.focus, cx),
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
            Op::Apply | Op::Text(..) => unreachable!(),
        }
    }
    pub(crate) fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            if self.drag.is_some() {
                self.cancel();
            } else if self.text_menu.is_some() || self.menu.is_some() {
                self.dismiss_menu(w, cx);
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
        } else if let Some(menu) = self.active_menu() {
            if matches!(menu, Menu::Rename(_)) {
                return;
            }
            let rows = self.options(menu, cx);
            let n = rows.len();
            if n == 0 {
                return;
            }
            self.menu_index = self.menu_index.min(n - 1);
            match key {
                "up" => self.menu_index = (self.menu_index + n - 1) % n,
                "down" => self.menu_index = (self.menu_index + 1) % n,
                "enter" if !e.is_held => self.execute(rows[self.menu_index].1.clone(), w, cx),
                _ => return,
            }
        } else if self.drag.is_some() {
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
    fn options(&self, menu: Menu, cx: &App) -> Vec<(String, Op)> {
        let k = self.current;
        let mut rows = vec![];
        let mut add = |text: &str, op| rows.push((text.to_owned(), op));
        match menu {
            Menu::Settings => {
                add(
                    if self.system_reduced {
                        "减少动态效果（系统）"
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
            Menu::Text => {
                use base::input::{Copy, Cut, Paste, SelectAll};
                let Some((target, _)) = &self.text_menu else {
                    return rows;
                };
                let selected = [&self.rename, &self.search].into_iter().any(|field| {
                    let field = field.read(cx);
                    field.focus_handle(cx) == *target && field.is_copyable()
                }) || self.chats.values().filter_map(|c| c.editor.as_ref()).any(
                    |field| {
                        let field = field.read(cx);
                        field.focus_handle(cx) == *target && field.is_copyable()
                    },
                );
                if selected {
                    add("剪切", Op::Text("Ctrl+X", || Box::new(Cut)));
                    add("复制", Op::Text("Ctrl+C", || Box::new(Copy)));
                }
                add("粘贴", Op::Text("Ctrl+V", || Box::new(Paste)));
                add("全选", Op::Text("Ctrl+A", || Box::new(SelectAll)));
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
            Menu::Project(_) => {
                add("隐藏该项目", Op::Hide);
                add("删除该项目…", Op::ConfirmDelete);
            }
            Menu::HiddenProjects => {
                for path in self
                    .projects
                    .iter()
                    .filter(|p| self.hidden_projects.contains(*p))
                {
                    add(
                        &format!("恢复 · {}", path.display()),
                        Op::Restore(path.clone()),
                    );
                }
            }
            Menu::ConfirmDelete(_) => {
                add("取消", Op::Cancel);
                add("永久删除历史", Op::Delete);
            }
            Menu::Rename(_) => add("保存本地名称", Op::Apply),
            Menu::Dock(id) => {
                if let Some(d) = self.layout.dock(id) {
                    let k = d.active;
                    if k != 0 {
                        add("重命名会话…", Op::Rename(k));
                        add("复制会话内容", Op::Copy(k));
                        add("关闭标签页", Op::Close(k));
                    }
                    if d.tabs.contains(&0) {
                        add("已隐藏项目…", Op::HiddenProjects);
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
                let Some(chat) = self.chats.get(&k) else {
                    return rows;
                };
                let current = chat.route();
                for r in &self.models {
                    let mut label = format!(
                        "{} · {}",
                        r.backend.name(),
                        r.model.as_ref().map_or_else(
                            || "默认".into(),
                            |m| format!("{} / {}", m.provider, m.model)
                        )
                    );
                    if !same_model(current, r)
                        && (r.backend == BackendId::Dsh || current.backend == BackendId::Dsh)
                    {
                        label.push_str("（新会话）");
                    }
                    add(&label, Op::Model(k, r.clone()));
                }
            }
            Menu::Effort(k) => {
                let Some(chat) = self.chats.get(&k) else {
                    return rows;
                };
                add("模型默认", Op::Effort(k, None));
                let route = chat.route();
                if let Some((_, options)) = self.efforts.iter().find(|(r, _)| same_model(r, route))
                {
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
        _: &mut Window,
        cx: &Cx,
    ) -> impl IntoElement {
        let (rows, actions): (Vec<_>, Vec<_>) = self
            .options(m, cx)
            .into_iter()
            .map(|(label, op)| (op.row(label, self), op))
            .unzip();
        let count = rows.len();
        let opened = self.opened_menu;
        let id = if m == Menu::Text {
            "text-options"
        } else {
            "options"
        };
        let mut list = OptionsPopup::new(id, rows)
            .opened_at(opened)
            .on_select(cx.listener(move |s, i: &usize, w, cx| {
                if s.opened_menu == opened && s.active_menu() == Some(m) {
                    s.execute(actions[*i].clone(), w, cx);
                    cx.notify();
                }
            }))
            .on_dismiss(cx.listener(move |s, _, w, cx| {
                if s.opened_menu == opened && s.active_menu() == Some(m) {
                    s.dismiss_menu(w, cx);
                }
            }));
        if count > 0 {
            list = list.highlighted(self.menu_index.min(count - 1));
        }
        list = match m {
            Menu::Models(_) | Menu::Effort(_) => list.above(p, px(PICKER_HEIGHT)),
            Menu::ConfirmDelete(_) => list,
            Menu::Project(_) => list.at(p),
            _ => list.at(point(p.x, p.y.max(px(self.viewport.y)))),
        };
        if m == Menu::Help {
            let keys = [
                ("搜索会话", Op::Search.shortcut()),
                ("切换历史", Some("Alt+← / →")),
                ("项目栏", Op::Side.shortcut()),
                ("切换预览", Op::Preview(self.current).shortcut()),
                ("取消", Some("Esc")),
                ("发送", Some("Enter")),
                ("换行", Some("Shift+Enter")),
                ("命令和技能", Some("/")),
                ("项目路径", Some("@")),
                ("接受补全", Some("Tab / Enter")),
            ];
            list = list.header(column().p(px(10.)).line_height(px(25.)).child("e Desktop\n拖动标签以排序、合并或分屏。\n拖动面板右上角的圆弧移动整组，双击标签最大化。\n单击工具更新预览，双击展开。")
                .children(keys.into_iter().map(|(label, shortcut)|row().h(px(25.)).flex_shrink_0().child(menu_label(label.into(),shortcut)))), size(px(370.), px(377.)));
        }
        if m == Menu::Settings {
            list = list.header(
                div().p(px(9.)).line_height(px(22.)).child(if self.demo {
                    "Ferra  ·  模拟数据\n不连接 e-server"
                } else {
                    "Ferra  ·  本地 e-server\n与终端共用模型配置"
                }),
                size(px(180.), px(64.)),
            );
        }
        if matches!(m, Menu::Rename(_)) {
            list = list.header(
                Input::new(&self.rename).context_menu(text_context(cx)),
                size(px(250.), px(40.)),
            );
        }
        if matches!(m, Menu::ConfirmDelete(_)) {
            let path = self
                .menu_project
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let warning = column()
                .p(px(10.))
                .gap(px(8.))
                .line_height(px(22.))
                .child(div().text_size(px(16.)).child("删除此项目的 e 历史？"))
                .child(
                    div()
                        .id("delete-path")
                        .max_h(px(66.))
                        .overflow_y_scroll()
                        .text_color(rgb(PEACH))
                        .child(path),
                )
                .child(
                    "将永久删除此项目的 e 会话历史、附件和快照。此操作不可撤销，不会删除项目文件。",
                );
            list = list.header(warning, size(px(400.), px(176.)));
        } else if count == 0 && m != Menu::Help {
            let message = if m == Menu::HiddenProjects {
                "暂无已隐藏项目"
            } else {
                "暂无可用选项"
            };
            list = list.header(
                div().p(px(10.)).text_color(rgb(DIM)).child(message),
                size(px(150.), px(40.)),
            );
        }
        list
    }
}
