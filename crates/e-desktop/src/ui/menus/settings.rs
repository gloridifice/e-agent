use super::*;
use crate::{i18n::Language, theme};
use e_native_ui::components::{
    action::{Variant, button_with},
    form::{
        Segments, Toggle, choice_button, choice_buttons, description, field, secondary_label,
        section,
    },
    input::{form_textarea, input, search_field},
    navigation::{NavigationLayout, NavigationRow, navigation_rows},
    settings::{self as surface, SettingsPage, branch, card, control, property},
};
use yummy_gpui::kit::component::input::{InputEvent, InputState};
mod appearance;
mod display;
mod general;
mod prompts;
mod search;
mod shortcuts;
mod updates;
mod voice;
pub(crate) use shortcuts::ShortcutMenu;

pub(super) const GENERAL: usize = 0;
pub(super) const APPEARANCE: usize = 1;
const ATTACHMENTS: usize = 2;
pub(super) const KEYS: usize = 3;
pub(super) const VOICE: usize = 4;
pub(super) const TERMINAL: usize = 5;
pub(super) const AGENTS: usize = 6;
pub(super) const PROMPTS: usize = 7;
pub(super) const UPDATES: usize = 8;

pub(super) fn pages() -> [(Glyph, &'static str); 9] {
    [
        (Glyph::Settings, tr("常规", "General")),
        (Glyph::Palette, tr("界面与布局", "Interface and layout")),
        (Glyph::Image, tr("附件", "Attachments")),
        (Glyph::Keyboard, tr("键盘快捷键", "Keyboard Shortcuts")),
        (Glyph::Mic, tr("语音输入", "Voice Input")),
        (Glyph::SquareTerminal, tr("终端", "Terminal")),
        (Glyph::PanelLeft, "Agents"),
        (Glyph::FileText, tr("提示词注入", "Prompt Injection")),
        (Glyph::RefreshCw, tr("更新", "Updates")),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Fonts,
    Activity,
    Prompts,
    Engine,
    Correction,
    Shell,
}

impl Group {
    fn heading(self) -> (Glyph, &'static str) {
        match self {
            Self::Fonts => (Glyph::Type, tr("字体与缩放", "Fonts and zoom")),
            Self::Activity => (Glyph::ListCollapse, tr("条目显示模式", "Activity display")),
            Self::Prompts => (
                Glyph::FileText,
                tr("启用提示词注入", "Enable prompt injection"),
            ),
            Self::Engine => (Glyph::AudioLines, tr("识别引擎", "Speech engine")),
            Self::Correction => (Glyph::Sparkles, tr("识别后校正", "Dictation correction")),
            Self::Shell => (Glyph::SquareTerminal, tr("默认 Shell", "Default shell")),
        }
    }
}

pub(crate) struct SettingsView {
    filter: Entity<InputState>,
    collapsed: std::collections::HashSet<Group>,
    pub(super) fold_appearance: bool,
    cursor: usize,
    results: ScrollHandle,
    samples: std::cell::OnceCell<Vec<crate::attachments::Card>>,
}

impl SettingsView {
    pub(crate) fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let filter = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe(&filter, |s, _, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                s.settings_view.cursor = 0;
                s.settings_view.results.scroll_to_item(0);
                cx.notify();
            }
        })
        .detach();
        Self {
            filter,
            collapsed: [Group::Fonts].into(),
            fold_appearance: false,
            cursor: 0,
            results: ScrollHandle::new(),
            samples: Default::default(),
        }
    }
    pub(super) fn clear_search(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.filter.read(cx).value().is_empty() {
            self.filter
                .update(cx, |field, cx| field.set_value("", w, cx));
        }
    }
    pub(super) fn reset(&mut self, w: &mut Window, cx: &mut Cx) {
        self.clear_search(w, cx);
        self.collapsed = [Group::Fonts].into();
        self.fold_appearance = false;
    }
    fn expanded(&self, group: Group) -> bool {
        !self.collapsed.contains(&group)
    }
    fn parent(
        &self,
        group: Group,
        help: Option<&'static str>,
        editor: impl IntoElement,
        stacked: bool,
        cx: &Cx,
    ) -> Stateful<Div> {
        let (icon, title) = group.heading();
        let open = self.expanded(group);
        let c = theme::colors(cx);
        let color = rgb(if open { c.accent } else { c.text_secondary });
        let copy = caption(
            glyph(icon, surface::ICON_SIZE).when(open, |g| g.text_color(color)),
            title,
            help,
            cx,
        );
        let editor = div()
            .id(("settings-parent-control", group as usize))
            .min_w_0()
            .max_w_full()
            .when(group != Group::Fonts, |el| {
                el.cursor_default()
                    .on_click(|_, _, cx| cx.stop_propagation())
            })
            .child(editor);
        card(cx)
            .id(("settings-group", group as usize))
            .aria_label(title)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(c.hover)))
            .child(
                row()
                    .gap(px(12.))
                    .child(surface::property_row(copy, editor, stacked).flex_1())
                    .child(
                        glyph(
                            if open {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            },
                            14.,
                        )
                        .text_color(color),
                    ),
            )
            .on_click(click(cx, move |s, w, cx| {
                w.focus(&s.focus, cx);
                if !s.settings_view.collapsed.remove(&group) {
                    s.settings_view.collapsed.insert(group);
                }
            }))
    }
}

fn caption(
    icon: impl IntoElement,
    title: &'static str,
    help: Option<impl Into<SharedString>>,
    cx: &App,
) -> Div {
    surface::leading(
        icon,
        column()
            .gap(px(2.5))
            .child(title)
            .when_some(help, |d, text| {
                d.min_h(px(47.)).justify_center().child(
                    description(text, cx)
                        .text_size(type_size(12.))
                        .line_height(relative(1.45)),
                )
            }),
    )
}

fn label(icon: Glyph, title: &'static str) -> Div {
    surface::leading(glyph(icon, surface::ICON_SIZE), title)
}

fn explained(icon: Glyph, title: &'static str, help: &'static str, cx: &App) -> Div {
    caption(glyph(icon, surface::ICON_SIZE), title, Some(help), cx)
}

fn state_label(checked: bool, cx: &App) -> Div {
    secondary_label(
        if checked {
            tr("开", "On")
        } else {
            tr("关", "Off")
        },
        cx,
    )
    .flex_none()
}

fn toggle(
    id: impl Into<ElementId>,
    icon: Glyph,
    title: &'static str,
    help: Option<&'static str>,
    checked: bool,
    cx: &App,
) -> Toggle {
    let copy = caption(glyph(icon, surface::ICON_SIZE), title, help, cx);
    switch_row(id, title, copy, checked, cx)
}

fn switch_row(
    id: impl Into<ElementId>,
    title: &'static str,
    copy: Div,
    checked: bool,
    cx: &App,
) -> Toggle {
    Toggle::new(id, title, checked).outlined().content(
        row()
            .min_w_0()
            .min_h(px(32.))
            .gap(px(12.))
            .child(copy.flex_1())
            .child(state_label(checked, cx)),
    )
}

impl Desktop {
    fn settings_nav(&self, layout: SettingsPage, w: &mut Window, cx: &Cx) -> Div {
        let appearance = tr("外观", "Appearance");
        let active = matches!(self.menu_index, APPEARANCE | ATTACHMENTS);
        let expanded = active && !self.settings_view.fold_appearance;
        let mut items = Vec::new();
        let mut destinations = Vec::new();
        let mut selected = 0;
        for (i, (icon, label)) in pages().into_iter().enumerate() {
            if !layout.compact && i == APPEARANCE {
                if active {
                    selected = items.len();
                }
                destinations.push(None);
                items.push(NavigationRow {
                    icon,
                    label: appearance,
                    nested: false,
                    expanded: Some(expanded),
                });
            }
            let nested = !layout.compact && matches!(i, APPEARANCE | ATTACHMENTS);
            if nested && !expanded {
                continue;
            }
            if self.menu_index == i {
                selected = items.len();
            }
            destinations.push(Some(i));
            items.push(NavigationRow {
                icon,
                label,
                nested,
                expanded: None,
            });
        }
        let list = navigation_rows(
            "settings-nav",
            items,
            selected,
            NavigationLayout::Tree {
                compact: layout.compact,
            },
            w,
            cx,
            cx.listener(move |s, i: &usize, w, cx| {
                cx.stop_propagation();
                w.focus(&s.focus, cx);
                s.shortcuts.capture = None;
                if destinations[*i].is_none()
                    && active
                    && s.settings_view.filter.read(cx).value().is_empty()
                {
                    s.settings_view.fold_appearance = !s.settings_view.fold_appearance;
                } else {
                    s.select_settings_page(destinations[*i].unwrap_or(APPEARANCE), w, cx);
                }
                cx.notify();
            }),
        );
        column()
            .flex_1()
            .min_h_0()
            .gap(px(14.))
            .when(!layout.compact, |nav| {
                nav.child(surface::title(tr("设置", "Settings")).pl(px(8.)))
                    .child(self.settings_search(cx))
            })
            .child(list.min_h_0())
    }

    fn settings_layout(&self, w: &Window) -> SettingsPage {
        let (width, height, rail, compact) = self.sidebar_dialog_size(w);
        SettingsPage::new(width, height, rail, compact)
    }

    fn settings_layer(&self, w: &Window) -> Div {
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
    }

    pub(in crate::ui) fn settings_exit(&self, page: usize, t: f32, w: &Window, cx: &App) -> Div {
        self.settings_layer(w)
            .child(dialog_backdrop(t, self.key_hint_height(w), w, cx))
            .child(
                self.settings_layout(w)
                    .surface(t, div(), surface::title(pages()[page].1), cx)
                    .opacity(t),
            )
    }

    pub(super) fn settings_modal(&self, progress: f32, w: &mut Window, cx: &mut Cx) -> Div {
        let page = self.menu_index;
        let layout = self.settings_layout(w);
        let narrow = layout.body_width < w.rem_size() * 38.;
        let query = self
            .settings_view
            .filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let searching = !query.is_empty();
        let title = if searching {
            tr("搜索结果", "Search results")
        } else {
            pages()[page].1
        };
        let nav = self.settings_nav(layout, w, cx);
        let close = tool(w, cx, "close-settings", Glyph::Close, tr("关闭", "Close"))
            .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx)));
        let parent = if !searching && matches!(page, APPEARANCE | ATTACHMENTS) {
            tr("外观", "Appearance")
        } else {
            tr("设置", "Settings")
        };
        let trail = row()
            .gap(px(5.))
            .text_color(rgb(theme::colors(cx).text_secondary))
            .text_size(type_size(14.))
            .child(parent)
            .child(glyph(Glyph::ChevronRight, 12.));
        let header = row()
            .flex_none()
            .gap(px(10.))
            .child(surface::title(title).flex_1().min_w_0())
            .when(!searching && page == GENERAL, |bar| {
                bar.child(
                    ghost_button(w, cx, "initial-setup")
                        .child(glyph(Glyph::Settings2, 16.))
                        .child(tr("初始设置", "Initial setup"))
                        .on_click(click(cx, |s, w, cx| {
                            if s.prompts.pending.is_some() || s.prompts.dirty(cx) {
                                s.dismiss_menu(w, cx);
                            } else {
                                s.open_setup(false, w, cx);
                            }
                        })),
                )
            });
        let header = if layout.compact {
            header.child(close)
        } else {
            column()
                .flex_none()
                .gap(px(5.))
                .child(row().justify_between().child(trail).child(close))
                .child(header)
        };
        let fade = effects::changed("settings-page-change", page, 150., w, cx);
        let mut body = column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap(px(12.))
            .text_size(type_size(15.))
            .child(header)
            .when(layout.compact, |body| body.child(self.settings_search(cx)));
        body = if searching {
            body.child(self.search_results(&query, cx))
        } else if page == KEYS {
            body.child(self.shortcut_editor(layout.body_width < w.rem_size() * 26., w, cx))
        } else {
            let contents = match page {
                GENERAL => self.general_settings(narrow, w, cx),
                APPEARANCE => self.appearance(narrow, w, cx),
                ATTACHMENTS => self.attachment_settings(layout.body_width, w, cx),
                VOICE => self.voice_settings(narrow, w, cx),
                TERMINAL => self.terminal_settings(narrow, w, cx),
                AGENTS => self.agent_settings(w, cx),
                PROMPTS => self.prompt_settings(narrow, w, cx),
                UPDATES => self.update_settings(w, cx),
                _ => unreachable!(),
            };
            body.child(
                column()
                    .id(("settings-content", page))
                    .row_gutter()
                    .flex_1()
                    .min_h_0()
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .opacity(0.65 + 0.35 * fade)
                    .child(contents),
            )
        };
        self.settings_layer(w)
            .child(
                dialog_backdrop(progress, self.key_hint_height(w), w, cx)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.dismiss_menu(w, cx);
                        }),
                    ),
            )
            .child(
                layout
                    .surface(progress, nav, body, cx)
                    .opacity(0.65 + 0.35 * progress)
                    .occlude(),
            )
            .when(!searching && page == KEYS, |root| {
                root.children(self.shortcut_popup(w, cx))
            })
    }
}
