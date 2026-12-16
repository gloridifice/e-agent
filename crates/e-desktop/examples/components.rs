//! Run with `cargo run -p e-desktop --example components`.
use e_desktop::{
    DesktopAssets,
    components::{
        action::{Variant, button, button_with, disabled_button, ghost_button, sized_button, tool},
        column, copy,
        feedback::{self, Indicator},
        form, glyph, input, motion,
        navigation::navigation,
        popup, row, shortcut,
        surface::{ControlSize, Surface},
    },
    theme::{self, Preset},
    typography::{self, Typography, text},
};
use yummy_gpui::kit::{
    self,
    assets::IconName as Icon,
    component::{
        Disableable, Size as InputSize,
        input::{InputEvent, InputState, TextareaState},
        select::SearchableVec,
    },
    prelude::FluentBuilder,
    *,
};

fn main() {
    application().with_assets(DesktopAssets).run(|cx| {
        kit::init(cx);
        component::set_locale("zh-CN");
        typography::register_fonts(cx).expect("load desktop fonts");
        Typography::default().apply(cx);
        theme::install(Preset::Ferra, None, cx);
        #[cfg(target_os = "windows")]
        yummy_gpui::sync_system_preference(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("e Desktop · 组件库".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1060.), px(730.)),
                cx,
            ))),
            window_min_size: Some(size(px(560.), px(420.))),
            ..Default::default()
        };
        kit::open_window(options, cx, |w, cx| cx.new(|cx| Gallery::new(w, cx)))
            .expect("open component gallery");
        cx.activate(true);
    });
}

type Cx<'a> = Context<'a, Gallery>;
struct Gallery {
    page: usize,
    english: bool,
    enabled: bool,
    mode: usize,
    count: u16,
    focus: FocusHandle,
    query: Entity<InputState>,
    name: Entity<InputState>,
    picker: Entity<input::StringPicker>,
    notes: Entity<TextareaState>,
    menu: Option<(Point<Pixels>, std::time::Instant)>,
    dialog: bool,
    held: bool,
    last_action: Option<&'static str>,
}

fn click(
    cx: &Cx,
    run: impl Fn(&mut Gallery, &mut Window, &mut Cx) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |s, _, w, cx| {
        cx.stop_propagation();
        run(s, w, cx);
        cx.notify();
    })
}

impl Gallery {
    const MAX_COUNT: u16 = 6;

    fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let query = cx.new(|cx| InputState::new(w, cx));
        let name = cx.new(|cx| InputState::new(w, cx));
        let notes = cx.new(|cx| TextareaState::new(w, cx).rows(3));
        for field in [&query, &name] {
            cx.subscribe(field, |_, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify()
                }
            })
            .detach();
        }
        cx.subscribe(&notes, |_, _, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let picker = cx.new(|cx| {
            input::StringPicker::new(
                SearchableVec::new(vec![
                    "Inter".to_string(),
                    "JetBrains Mono".to_string(),
                    "Segoe UI".to_string(),
                ]),
                None,
                w,
                cx,
            )
            .searchable(true)
        });
        Self {
            page: 0,
            english: false,
            enabled: true,
            mode: 0,
            count: 3,
            focus,
            query,
            name,
            notes,
            picker,
            menu: None,
            dialog: false,
            held: false,
            last_action: None,
        }
    }

    fn label(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { zh }
    }

    fn toolbar(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut bar = row().flex_wrap().flex_none().gap(px(6.)).py(px(4.));
        for preset in Preset::ALL {
            bar = bar.child(
                ghost_button(w, cx, preset.label())
                    .when(theme::selected(cx) == preset, |b| {
                        b.bg(rgb(c.activity)).text_color(rgb(c.accent))
                    })
                    .child(preset.label())
                    .on_click(click(cx, move |_, _, cx| theme::apply(preset, cx))),
            );
        }
        let zoom = typography::current(cx).global;
        let scale = |step: i16| {
            click(cx, move |_, _, cx| {
                let mut ty = typography::current(cx).clone();
                ty.global = if step == 0 {
                    100
                } else {
                    ty.global.saturating_add_signed(step).clamp(75, 150)
                };
                ty.apply(cx);
            })
        };
        bar.child(div().flex_1())
            .child(
                tool(
                    w,
                    cx,
                    "smaller",
                    Icon::Minus,
                    self.label("缩小", "Zoom out"),
                )
                .on_click(scale(-5)),
            )
            .child(
                ghost_button(w, cx, "zoom")
                    .child(format!("{zoom}%"))
                    .on_click(scale(0)),
            )
            .child(
                tool(w, cx, "larger", Icon::Plus, self.label("放大", "Zoom in")).on_click(scale(5)),
            )
            .child(
                ghost_button(w, cx, "language")
                    .child(self.label("English", "简体中文"))
                    .on_click(click(cx, |s, _, _| s.english = !s.english)),
            )
    }

    fn controls(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let c = theme::colors(cx);
        let mut actions = row().flex_wrap().gap(px(12.));
        for (i, (label, kind)) in [
            (self.label("普通按钮", "Default"), Variant::Default),
            (self.label("主要操作", "Primary"), Variant::Primary),
            (self.label("危险操作", "Danger"), Variant::Danger),
            (
                self.label("确认删除", "Confirm delete"),
                Variant::DangerPrimary,
            ),
            (self.label("透明按钮", "Ghost"), Variant::Ghost),
        ]
        .into_iter()
        .enumerate()
        {
            actions = actions.child(
                button_with(w, cx, ("action", i), kind)
                    .child(label)
                    .on_click(click(cx, move |s, _, _| s.last_action = Some(label))),
            );
        }
        actions = actions.child(disabled_button(cx, self.label("不可用", "Disabled")));
        let mut sizes = row().flex_wrap().gap(px(12.));
        for (i, (label, size)) in [
            (self.label("紧凑", "Compact"), ControlSize::Compact),
            (self.label("标准", "Default"), ControlSize::Default),
            (self.label("大号", "Large"), ControlSize::Large),
        ]
        .into_iter()
        .enumerate()
        {
            sizes = sizes.child(
                sized_button(w, cx, ("size", i), Variant::Default, size)
                    .child(label)
                    .on_click(click(cx, move |s, _, _| s.last_action = Some(label))),
            );
        }
        let mut statuses = row().flex_wrap().gap(px(18.));
        for (kind, label) in [
            (Indicator::Idle, self.label("空闲", "Idle")),
            (Indicator::Working, self.label("运行中", "Running")),
            (Indicator::Background, self.label("后台任务", "Background")),
            (Indicator::Blocked, self.label("待处理", "Blocked")),
            (Indicator::Complete, self.label("已完成", "Complete")),
        ] {
            statuses = statuses.child(
                row()
                    .gap(px(6.))
                    .child(feedback::indicator(kind, cx))
                    .child(label),
            );
        }
        let search = self.label("搜索会话", "Search sessions");
        column()
            .gap(px(16.))
            .child(form::section(self.label("按钮", "Buttons"), cx))
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.))
                    .child(actions)
                    .child(
                        div().text_color(rgb(c.text_secondary)).child(
                            self.last_action
                                .unwrap_or(self.label("点击按钮查看反馈", "Click a button")),
                        ),
                    ),
            )
            .child(form::section(self.label("尺寸", "Sizes"), cx))
            .child(sizes)
            .child(form::section(self.label("工具栏", "Toolbar"), cx))
            .child(
                row()
                    .gap(px(10.))
                    .child(
                        tool(w, cx, "less", Icon::Minus, self.label("移除", "Remove"))
                            .disabled(self.count == 0)
                            .on_click(click(cx, |s, _, _| s.count = s.count.saturating_sub(1))),
                    )
                    .child(feedback::badge(format!("#{}", self.count), cx))
                    .child(
                        tool(w, cx, "more", Icon::Plus, self.label("添加", "Add"))
                            .disabled(self.count >= Self::MAX_COUNT)
                            .on_click(click(cx, |s, _, _| {
                                s.count = (s.count + 1).min(Self::MAX_COUNT)
                            })),
                    )
                    .child(
                        tool(w, cx, "reset", Icon::RotateCcw, self.label("重置", "Reset"))
                            .on_click(click(cx, |s, _, _| s.count = 3)),
                    )
                    .child(
                        tool(
                            w,
                            cx,
                            "disabled",
                            Icon::Trash,
                            self.label("不可用", "Disabled"),
                        )
                        .disabled(true),
                    )
                    .child(copy::copy(
                        || "Copy",
                        1,
                        0,
                        format!("#{}", self.count).into(),
                        w,
                        cx,
                    )),
            )
            .child(form::section(self.label("搜索", "Search"), cx))
            .child(
                input::search_field(&self.query, search, cx, |f| f)
                    .child(shortcut::menu_keys("Ctrl+K", w, cx).0),
            )
            .child(form::section(self.label("开关", "Switch"), cx))
            .child(
                form::Toggle::new(
                    "show-status",
                    self.label("显示状态指示器", "Show status indicators"),
                    self.enabled,
                )
                .on_toggle(w, cx, click(cx, |s, _, _| s.enabled = !s.enabled)),
            )
            .child(
                form::Toggle::new(
                    "disabled-switch",
                    self.label("不可用开关", "Disabled switch"),
                    false,
                )
                .disabled(true)
                .on_toggle(w, cx, click(cx, |s, _, _| s.enabled = !s.enabled)),
            )
            .when(self.enabled, |el| el.child(statuses))
    }

    fn fields(&self, w: &mut Window, cx: &Cx) -> Div {
        let group = form::Segments::new("mode", self.mode, w);
        let mut options = group.container(cx);
        let mut checks = form::choice_buttons();
        for (i, label) in [
            self.label("自动", "Auto"),
            self.label("本地", "Local"),
            self.label("云端", "Cloud"),
        ]
        .into_iter()
        .enumerate()
        {
            let select = move |s: &mut Gallery, _: &mut Window, _: &mut Cx| s.mode = i;
            options = options.child(
                group
                    .item(i, ("mode-tab", i), label, cx)
                    .on_click(click(cx, select)),
            );
            checks = checks.child(
                form::choice_button(("choice", i), label, self.mode == i, w, cx)
                    .on_click(click(cx, select)),
            );
        }
        let name = self.label("数量", "Count");
        let stepper = form::stepper(
            form::StepperIds {
                value: "count".into(),
                decrease: "decrease".into(),
                increase: "increase".into(),
            },
            name,
            form::StepValue {
                value: self.count,
                range: 0..=Self::MAX_COUNT,
                unit: "",
            },
            w,
            cx,
            |delta| {
                click(cx, move |s, _, _| {
                    s.count = s.count.saturating_add_signed(delta).min(Self::MAX_COUNT)
                })
            },
        );
        column()
            .gap(px(16.))
            .child(form::section(self.label("文字输入", "Text fields"), cx))
            .child(
                form::field(self.label("名称", "Name")).child(input::text_input(
                    &self.name,
                    self.label("输入名称", "Enter a name"),
                    InputSize::default(),
                    cx,
                    |f| f,
                )),
            )
            .child(
                form::field(self.label("备注", "Notes")).child(input::hinted_textarea(
                    div().raised(cx),
                    &self.notes,
                    self.label("输入多行文字…", "Write a few lines…"),
                    InputSize::default(),
                    cx,
                    |f| f,
                )),
            )
            .child(form::section(
                self.label("单选与分段选择", "Choices & segments"),
                cx,
            ))
            .child(options)
            .child(checks)
            .child(form::description(
                self.label("两组控件共享同一选项。", "Both controls share a selection."),
                cx,
            ))
            .child(form::setting_row(name).child(stepper.w(px(124.))))
            .child(
                form::field(self.label("可搜索下拉框", "Searchable select")).child(
                    input::searchable_select(
                        &self.picker,
                        self.label("字体", "Font"),
                        self.label("搜索字体", "Search fonts"),
                        w,
                        cx,
                    )
                    .placeholder(self.label("选择字体", "Choose a font"))
                    .cleanable(true),
                ),
            )
    }

    fn surfaces(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let handle = motion::Handle::new("grip", div().w_full().h(px(26.)), self.held, w, cx)
            .bar(false)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.held = true;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.held = false;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.held = false;
                    cx.notify();
                }),
            );
        let bubble = self.label("这是一条消息。", "This is a message.");
        let sample = column()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(theme::radius(cx).xl.into()))
            .bg(rgb(c.background))
            .child(
                column()
                    .dock(cx)
                    .p(px(14.))
                    .gap(px(12.))
                    .child(
                        row()
                            .justify_end()
                            .child(div().bubble(cx).px(px(18.)).py(px(13.)).child(bubble)),
                    )
                    .child(handle)
                    .child(
                        row()
                            .composer(cx)
                            .p(px(14.))
                            .gap(px(10.))
                            .child(glyph(Icon::Plus, 16.))
                            .child(form::secondary_label(self.label("输入区", "Composer"), cx)),
                    ),
            );
        column()
            .gap(px(16.))
            .child(form::section(
                self.label("工作区、面板与消息", "Workspace, dock & bubble"),
                cx,
            ))
            .child(sample)
            .child(form::description(
                self.label(
                    "按住分隔条查看手柄的按压反馈。",
                    "Hold the divider to preview its pressed state.",
                ),
                cx,
            ))
            .child(form::section(self.label("对话框", "Dialog"), cx))
            .child(
                button(w, cx, "show-dialog")
                    .self_start()
                    .child(self.label("打开对话框", "Open dialog"))
                    .on_click(click(cx, |s, _, _| s.dialog = true)),
            )
    }

    fn commands(&self) -> [(&'static str, &'static str, popup::MenuMark); 3] {
        [
            (
                self.label("新建会话", "New session"),
                "Ctrl+N",
                popup::MenuMark::Icon(Icon::Plus),
            ),
            (
                self.label("显示侧栏", "Show sidebar"),
                "Ctrl+B",
                popup::MenuMark::Checked,
            ),
            (
                self.label("删除会话", "Delete session"),
                "Shift+Delete",
                popup::MenuMark::Destructive,
            ),
        ]
    }

    fn menus(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut page = column()
            .gap(px(16.))
            .child(form::section(self.label("弹出菜单", "Popup menu"), cx))
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        button(w, cx, "open-menu")
                            .child(self.label("打开菜单", "Open menu"))
                            .child(glyph(Icon::ChevronDown, 14.))
                            .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                                s.menu = Some((e.position(), std::time::Instant::now()));
                                cx.notify();
                            })),
                    )
                    .child(
                        div().text_color(rgb(c.text_secondary)).child(
                            self.last_action
                                .unwrap_or(self.label("仅演示，不执行命令", "Preview only")),
                        ),
                    ),
            )
            .child(form::section(
                self.label("快捷键与菜单标签", "Keycaps & menu labels"),
                cx,
            ));
        for (i, (label, key, _)) in self.commands().into_iter().enumerate() {
            let (cap, over) = motion::interactive(("cap", i), w, cx);
            page = page.child(
                row()
                    .gap(px(24.))
                    .child(shortcut::menu_label(label, key, w, cx))
                    .child(
                        shortcut::keycap(cap, key, over, cx)
                            .on_click(click(cx, move |s, _, _| s.last_action = Some(label))),
                    ),
            );
        }
        let (local, global) = (self.label("选择", "Select"), self.label("搜索", "Search"));
        page.child(form::section(
            self.label("底部提示栏", "Shortcut hints"),
            cx,
        ))
        .child(div().bg(rgb(c.background)).child(shortcut::hint_strip(
            self.label("菜单", "Menu"),
            [("Enter".into(), local.into())],
            [("Ctrl+K".into(), global.into())],
            w.rem_size() * 1.5,
            w.viewport_size().width - w.rem_size() * 17.,
            w,
            cx,
        )))
    }

    fn overlays(&self, mut root: Stateful<Div>, w: &mut Window, cx: &Cx) -> Stateful<Div> {
        if let Some((anchor, opened)) = self.menu {
            let items = self
                .commands()
                .map(|(name, keys, mark)| popup::menu_option(name, Some(keys), mark, w, cx));
            let menu = popup::options_popup("gallery-menu", items.into(), opened, Some(0))
                .at(anchor)
                .on_select(cx.listener(|s, index: &usize, _, cx| {
                    s.last_action = Some(s.commands()[*index].0);
                    s.menu = None;
                    cx.notify();
                }))
                .on_dismiss(cx.listener(|s, _, _, cx| {
                    s.menu = None;
                    cx.notify();
                }));
            root = root.child(menu);
        }
        if let Some((_, t, active)) =
            motion::presence("dialog", self.dialog.then_some(()), 150., w, cx)
        {
            let panel = form::dialog(px(400.), px(176.), t, cx)
                .opacity(t)
                .child(
                    column()
                        .p(px(22.))
                        .size_full()
                        .gap(px(14.))
                        .child(
                            div()
                                .text_size(text(18.))
                                .child(self.label("对话框示例", "Sample dialog")),
                        )
                        .child(form::description(
                            self.label(
                                "这里只演示外观，不会写入设置。",
                                "This example does not save settings.",
                            ),
                            cx,
                        ))
                        .child(div().flex_1())
                        .when(active, |el| {
                            el.child(
                                button_with(w, cx, "close-dialog", Variant::Primary)
                                    .self_end()
                                    .child(self.label("关闭", "Close"))
                                    .on_click(click(cx, |s, _, _| s.dialog = false)),
                            )
                        }),
                )
                .child(form::dialog_stroke(cx));
            root = root.child(
                row()
                    .absolute()
                    .inset_0()
                    .justify_center()
                    .when(active, |el| el.occlude())
                    .child(form::dialog_backdrop(t))
                    .child(panel),
            );
        }
        root
    }

    fn palette(&self, cx: &App) -> Div {
        let c = theme::colors(cx);
        let mut swatches = row().flex_wrap().gap(px(8.));
        for (name, color) in [
            ("Workspace", c.background),
            ("Panel", c.panel),
            ("Raised", c.surface),
            ("Accent", c.accent),
            ("Text", c.text),
            ("Muted", c.text_secondary),
            ("Success", c.success),
            ("Warning", c.warning),
            ("Error", c.error),
        ] {
            swatches = swatches.child(
                column()
                    .gap(px(5.))
                    .w(px(112.))
                    .child(
                        div()
                            .h(px(48.))
                            .bg(rgb(color))
                            .rounded(px(theme::radius(cx).md.into()))
                            .inset_stroke(cx),
                    )
                    .child(name)
                    .child(
                        div()
                            .font(typography::mono_font(cx))
                            .text_size(typography::mono(cx, 12.))
                            .text_color(rgb(c.text_secondary))
                            .child(format!("#{color:06X}")),
                    ),
            );
        }
        column()
            .gap(px(16.))
            .child(form::section(self.label("语义色", "Colors"), cx))
            .child(swatches)
            .child(form::section(self.label("字体", "Typography"), cx))
            .child(
                div()
                    .text_size(text(21.))
                    .child("Aa  你好，世界。Hello, world!"),
            )
            .child(
                div()
                    .font(typography::mono_font(cx))
                    .text_size(typography::mono(cx, 14.))
                    .child("fn main() { println!(\"Hello, world!\"); }"),
            )
    }
}

impl Render for Gallery {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let c = theme::colors(cx);
        let compact = w.viewport_size().width < w.rem_size() * 50.;
        let pages = [
            (Icon::Settings, self.label("常用控件", "Controls")),
            (
                Icon::TextCursor,
                self.label("输入与选择", "Fields & choices"),
            ),
            (Icon::Keyboard, self.label("菜单与快捷键", "Menus & keys")),
            (
                Icon::PanelLeft,
                self.label("表面与动效", "Surfaces & motion"),
            ),
            (Icon::Palette, self.label("颜色与字体", "Colors & type")),
        ];
        let nav = navigation(
            "gallery-nav",
            pages,
            self.page,
            compact,
            w,
            cx,
            cx.listener(|s, index: &usize, w, cx| {
                w.focus(&s.focus, cx);
                s.page = *index;
                s.last_action = None;
                cx.notify();
            }),
        );
        let sidebar = column()
            .flex_none()
            .h_full()
            .w(if compact {
                px(60.)
            } else {
                w.rem_size() * 12.5
            })
            .p(px(if compact { 8. } else { 12. }))
            .gap(px(20.))
            .child(
                row()
                    .gap(px(8.))
                    .px(px(9.))
                    .h(px(40.))
                    .child(
                        div()
                            .text_size(text(25.))
                            .text_color(rgb(c.accent))
                            .child("e"),
                    )
                    .when(!compact, |r| {
                        r.child(
                            div()
                                .text_size(text(16.))
                                .child(self.label("组件库", "Components")),
                        )
                    }),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                form::Toggle::new(
                    "motion",
                    self.label("减少动态效果", "Reduce motion"),
                    cx.reduce_motion(),
                )
                .content(div().when(!compact, |r| {
                    r.child(self.label("减少动态效果", "Reduce motion"))
                }))
                .on_toggle(
                    w,
                    cx,
                    click(cx, |_, _, cx| {
                        let reduced = !cx.reduce_motion();
                        cx.set_reduce_motion(reduced);
                    }),
                ),
            );
        let page = w.with_element_namespace(("gallery", self.page), |w| match self.page {
            0 => self.controls(w, cx),
            1 => self.fields(w, cx),
            2 => self.menus(w, cx),
            3 => self.surfaces(w, cx),
            _ => self.palette(cx),
        });
        let main = column()
            .flex_1()
            .h_full()
            .px(px(if compact { 16. } else { 28. }))
            .py(px(14.))
            .gap(px(18.))
            .dock(cx)
            .child(self.toolbar(w, cx))
            .child(div().text_size(text(22.)).child(pages[self.page].1))
            .child(
                column()
                    .id(("scroll", self.page))
                    .flex_1()
                    .overflow_y_scroll()
                    .child(page.flex_none().pb(px(18.))),
            );
        let root = row()
            .id("gallery-root")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && (s.menu.is_some() || s.dialog) {
                    s.menu = None;
                    s.dialog = false;
                } else if key.key == "k" && key.modifiers.control && s.page == 0 {
                    s.query.update(cx, |input, cx| input.focus(w, cx));
                } else {
                    return;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .p(px(8.))
            .gap(px(8.))
            .bg(rgb(c.background))
            .font(typography::regular_font(cx))
            .text_color(rgb(c.text))
            .text_size(text(14.))
            .child(sidebar)
            .child(main);
        self.overlays(root, w, cx)
    }
}
