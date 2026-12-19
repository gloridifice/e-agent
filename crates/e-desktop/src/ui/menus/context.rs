use super::*;
use yummy_gpui::kit::component::input::AnyInputState;

mod content;
mod workspace;

type Run = Rc<dyn Fn(&mut Desktop, &mut Window, &mut Cx)>;

pub(crate) struct Entry {
    label: &'static str,
    shortcut: Option<String>,
    mark: MenuMark,
    run: Option<Run>,
}

impl Entry {
    pub(crate) fn new(
        label: &'static str,
        run: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
    ) -> Self {
        Self {
            label,
            shortcut: None,
            mark: MenuMark::Plain,
            run: Some(Rc::new(run)),
        }
    }

    pub(in crate::ui) fn copy(label: &'static str, value: impl Into<SharedString>) -> Self {
        let value = value.into();
        Self::new(label, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()))
        })
    }

    pub(in crate::ui) fn icon(mut self, icon: Glyph) -> Self {
        self.mark = MenuMark::Icon(icon);
        self
    }

    pub(in crate::ui) fn keys(mut self, keys: &str) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    pub(in crate::ui) fn enabled(mut self, enabled: bool) -> Self {
        if !enabled {
            self.run = None;
        }
        self
    }

    pub(crate) fn danger(mut self) -> Self {
        self.mark = MenuMark::Destructive;
        self
    }
}

pub(crate) struct ContextMenu {
    rows: Vec<Entry>,
    position: Point<Pixels>,
    focus: Option<FocusHandle>,
    index: usize,
    opened: Instant,
    protected_preview: Option<(Key, crate::port::transcript::Source)>,
    editing: bool,
}

pub(in crate::ui) fn text_context<T: 'static>(
    cx: &Cx,
    field: Entity<T>,
) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + use<T>
where
    Entity<T>: Into<AnyInputState>,
{
    let desktop = cx.weak_entity();
    let field = field.downgrade();
    move |empty, w, cx| {
        if let Some(field) = field.upgrade() {
            let _ = desktop.update(cx, |s, cx| s.editor_menu(&field.into(), w, cx));
        }
        empty
    }
}

impl Desktop {
    pub(in crate::ui) fn remember_context_focus(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        // Native inputs focus on press, before they ask for a menu on release.
        self.context_origin = if e.button == MouseButton::Right {
            self.context_menu
                .as_ref()
                .and_then(|menu| menu.focus.clone())
                .or_else(|| w.focused(cx))
        } else {
            None
        };
    }

    fn focus_editor_target(&mut self, target: &FocusHandle, w: &mut Window, cx: &mut Cx) {
        let owner = self.layout.docks().into_iter().find_map(|dock| {
            let matches = if dock.active == 0 {
                self.search.read(cx).focus_handle(cx) == *target
            } else {
                let composer = &self.chats.get(&dock.active)?.composer;
                composer
                    .editor
                    .iter()
                    .chain(composer.queue_edit.iter().map(|q| &q.editor))
                    .any(|e| e.read(cx).focus_handle(cx) == *target)
            };
            matches.then_some(dock.id)
        });
        if let Some(dock) = owner {
            self.layout.focus(dock);
            self.sync_current();
            self.preview_focus = None;
        }
        w.focus(target, cx);
    }

    pub(in crate::ui) fn editor_menu(
        &mut self,
        field: &AnyInputState,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        use base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
        let (selected, editable, nonempty) = match field {
            AnyInputState::Input(e) => {
                let f = e.read(cx);
                (f.is_copyable(), f.is_editable(), f.text().len() != 0)
            }
            AnyInputState::Textarea(e) => {
                let f = e.read(cx);
                (f.is_copyable(), f.is_editable(), f.text().len() != 0)
            }
            _ => return,
        };
        let target = field.focus_handle(cx);
        let edit = |label, keys: &str, enabled, action: fn() -> Box<dyn Action>| {
            let target = target.clone();
            Entry::new(label, move |s, w, cx| {
                if target.is_rendered(w) {
                    s.focus_editor_target(&target, w, cx);
                    w.dispatch_action(action(), cx);
                }
            })
            .keys(keys)
            .enabled(enabled)
        };
        let redo = if cfg!(target_os = "macos") {
            "Shift+⌘Z"
        } else {
            "Ctrl+Y"
        };
        let rows = vec![
            edit(tr("撤销", "Undo"), primary_key!("Z"), editable, || {
                Box::new(Undo)
            })
            .icon(Glyph::Undo2),
            edit(tr("重做", "Redo"), redo, editable, || Box::new(Redo)).icon(Glyph::Redo2),
            edit(
                tr("剪切", "Cut"),
                primary_key!("X"),
                selected && editable,
                || Box::new(Cut),
            )
            .icon(Glyph::Scissors),
            edit(tr("复制", "Copy"), primary_key!("C"), selected, || {
                Box::new(Copy)
            })
            .icon(Glyph::Copy),
            edit(tr("粘贴", "Paste"), primary_key!("V"), editable, || {
                Box::new(Paste)
            })
            .icon(Glyph::ClipboardPaste),
            edit(
                tr("全选", "Select all"),
                primary_key!("A"),
                nonempty,
                || Box::new(SelectAll),
            ),
        ];
        self.open_context(rows, w, cx);
        if let Some(menu) = &mut self.context_menu {
            menu.editing = true;
        }
    }

    pub(crate) fn open_context(&mut self, rows: Vec<Entry>, w: &mut Window, cx: &mut Cx) {
        if rows.is_empty() || self.drag.is_some() {
            return;
        }
        let focus = self
            .context_menu
            .take()
            .and_then(|m| m.focus)
            .or_else(|| self.context_origin.take())
            .or_else(|| w.focused(cx));
        let index = rows.iter().position(|r| r.run.is_some()).unwrap_or(0);
        self.context_menu = Some(ContextMenu {
            rows,
            position: w.mouse_position(),
            focus,
            index,
            opened: Instant::now(),
            protected_preview: None,
            editing: false,
        });
        w.focus(&self.focus, cx);
        cx.notify();
    }

    fn dismiss_context(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(menu) = self.context_menu.take() {
            if let Some(focus) = menu.focus.filter(|f| f.is_rendered(w)) {
                w.focus(&focus, cx);
            }
            cx.notify();
        }
    }

    fn choose_context(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(run) = self
            .context_menu
            .as_ref()
            .and_then(|m| m.rows.get(index))
            .and_then(|r| r.run.clone())
        else {
            return;
        };
        let protected = self.context_menu.as_ref().and_then(|m| m.protected_preview);
        self.dismiss_context(w, cx);
        if let Some((key, source)) = protected
            && self.mask_sensitive_previews
            && !self.chats.get(&key).is_some_and(|chat| {
                chat.preview.sensitive_revealed
                    && chat
                        .selected_index()
                        .is_some_and(|index| chat.transcript.index.current(source) == Some(index))
            })
        {
            return;
        }
        run(self, w, cx);
        cx.notify();
    }

    pub(super) fn context_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let Some(menu) = &mut self.context_menu else {
            return;
        };
        let index = menu.index;
        match e.keystroke.key.as_str() {
            "escape" if !e.is_held => self.dismiss_context(w, cx),
            "enter" if !e.is_held && !e.keystroke.modifiers.modified() => {
                self.choose_context(index, w, cx)
            }
            key @ ("up" | "down") => {
                let n = menu.rows.len();
                let step = if key == "up" { n - 1 } else { 1 };
                for _ in 0..n {
                    menu.index = (menu.index + step) % n;
                    if menu.rows[menu.index].run.is_some() {
                        break;
                    }
                }
                cx.notify();
            }
            _ => {}
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(in crate::ui) fn context_overlay(&self, w: &mut Window, cx: &Cx) -> Option<Div> {
        let menu = self.context_menu.as_ref()?;
        let opened = menu.opened;
        let select = cx.listener(move |s, index: &usize, w, cx| {
            if s.context_menu.as_ref().is_some_and(|m| m.opened == opened) {
                s.choose_context(*index, w, cx);
            }
        });
        let popup = if menu.editing || menu.rows.iter().any(|r| r.run.is_none()) {
            // OptionsPopup has no disabled row API. Use its custom content slot for edit commands.
            let highlights =
                crate::motion::SlidingHighlights::new("edit-menu-highlight", Some(menu.index), w);
            let height = px(32.).max(w.rem_size() * 1.6);
            let mut list = column().relative().child(highlights.paint(
                rgb(crate::theme::colors(cx).hover).opacity(0.6),
                rgb(crate::theme::colors(cx).active),
                px(7.),
                None,
                true,
            ));
            let select = Rc::new(select);
            let icons = menu.rows.iter().any(|r| !matches!(r.mark, MenuMark::Plain));
            let icon_width = if icons { px(25.) } else { px(0.) };
            for (index, entry) in menu.rows.iter().enumerate() {
                let mut item = row()
                    .id(("edit-command", index))
                    .h(height)
                    .px(px(10.))
                    .flex_shrink_0()
                    .aria_label(entry.label)
                    .when(icons, |item| {
                        item.child(
                            row()
                                .flex_none()
                                .w(icon_width)
                                .children(entry.mark.icon(cx)),
                        )
                    })
                    .when(matches!(entry.mark, MenuMark::Destructive), |item| {
                        item.text_color(rgb(crate::theme::colors(cx).error))
                    })
                    .child(menu_label(
                        entry.label,
                        entry.shortcut.as_deref().unwrap_or(""),
                        w,
                        cx,
                    ));
                if entry.run.is_some() {
                    let select = select.clone();
                    item =
                        highlights
                            .item(index, item)
                            .cursor_pointer()
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                select(&index, w, cx);
                            });
                } else {
                    item = item.opacity(0.4);
                }
                list = list.child(item);
            }
            options_popup("edit-options", vec![], opened, None).header(
                list,
                size(
                    w.rem_size() * 9. + icon_width,
                    height * menu.rows.len() as f32,
                ),
            )
        } else {
            let rows = menu
                .rows
                .iter()
                .map(|r| menu_option(r.label, r.shortcut.as_deref(), r.mark, w, cx))
                .collect();
            options_popup("context-options", rows, opened, Some(menu.index)).on_select(select)
        };
        let backdrop = div().absolute().inset_0().on_any_mouse_down(cx.listener(
            move |s, e: &MouseDownEvent, w, cx| {
                if s.context_menu.as_ref().is_some_and(|m| m.opened == opened) {
                    s.dismiss_context(w, cx);
                    if e.button != MouseButton::Right {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }
            },
        ));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(backdrop)
                .child(popup.at(menu.position)),
        )
    }
}
