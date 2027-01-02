use super::settings::alerts;
use super::*;
use crate::{desktop::Setup, i18n::Language, theme};
use e_native_ui::components::{
    action::{Variant, button_with, disabled_button},
    form::{Toggle, description, dialog, dialog_stroke, section},
};

const AGENTS: [(BackendId, &str, &str); 7] = [
    (BackendId::Omp, "OMP", "https://github.com/can1357/oh-my-pi"),
    (
        BackendId::Codex,
        "Codex",
        "https://developers.openai.com/codex/cli/",
    ),
    (
        BackendId::Claude,
        "Claude Code",
        "https://code.claude.com/docs/en/quickstart",
    ),
    (BackendId::Pi, "Pi", "https://pi.dev/"),
    (
        BackendId::Antigravity,
        "Antigravity",
        "https://antigravity.google/",
    ),
    (
        BackendId::Cursor,
        "Cursor",
        "https://cursor.com/docs/cli/installation",
    ),
    (
        BackendId::Dsh,
        "DSH",
        "https://github.com/deepseek-ai/deepseek-harness",
    ),
];

fn title(text: &'static str) -> Div {
    div()
        .text_size(type_size(24.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn choice(
    id: &'static str,
    label: &'static str,
    selected: bool,
    w: &mut Window,
    cx: &Cx,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    let t = w.with_element_namespace("setup-choice", |w| effects::fade(id, selected, 120., w, cx));
    let (base, hover) = interactive(id, w, cx);
    base.flex_1()
        .min_w_0()
        .flex_col()
        .cursor_pointer()
        .rounded(px(theme::radius(cx).lg.into()))
        .border_1()
        .border_color(mix(c.border, c.accent, t))
        .bg(mix(c.surface, c.hover, hover).blend(rgb(c.accent).opacity(0.08 * t)))
        .p(px(15.))
        .gap(px(10.))
        .child(
            row()
                .w_full()
                .justify_between()
                .text_color(mix(c.text, c.accent, t))
                .child(label)
                .child(
                    row()
                        .rounded_full()
                        .size(px(18.))
                        .justify_center()
                        .border_1()
                        .border_color(mix(c.text_muted, c.accent, t))
                        .bg(rgb(c.accent).opacity(t))
                        .text_color(rgb(c.panel))
                        .child(div().opacity(t).child(glyph(Glyph::Check, 13.))),
                ),
        )
}

impl Setup {
    fn steps(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut bar = row()
            .w_full()
            .gap(px(if narrow { 5. } else { 12. }))
            .text_size(type_size(13.));
        for (i, name) in [
            tr("语言", "Language"),
            "Agents",
            tr("外观", "Appearance"),
            tr("常规", "General"),
            tr("完成", "Finish"),
        ]
        .into_iter()
        .enumerate()
        {
            let current = self.step == i;
            let past = self.step > i;
            if i > 0 {
                bar = bar.child(div().flex_1().h(px(1.)).bg(if i <= self.step {
                    rgb(c.accent).opacity(0.45)
                } else {
                    rgb(c.border)
                }));
            }
            let dot = row()
                .flex_none()
                .size(px(23.))
                .rounded_full()
                .justify_center()
                .border_1()
                .border_color(rgb(if past || current { c.accent } else { c.border }))
                .bg(rgb(c.accent).opacity(if current {
                    1.
                } else if past {
                    0.12
                } else {
                    0.
                }))
                .text_color(rgb(if current {
                    c.panel
                } else if past {
                    c.accent
                } else {
                    c.text_muted
                }))
                .text_size(px(12.))
                .when(past, |d| d.child(glyph(Glyph::Check, 14.)))
                .when(!past, |d| d.child((i + 1).to_string()));
            let step = row()
                .gap(px(7.))
                .child(dot)
                .text_color(rgb(if current {
                    c.accent
                } else if past {
                    c.text_secondary
                } else {
                    c.text_muted
                }))
                .when(!narrow || current, |r| r.child(name));
            if past && !self.saving() {
                bar = bar.child(
                    ghost_button(w, cx, ("setup-step", i))
                        .px_0()
                        .child(step)
                        .on_click(click(cx, move |s, _, _| s.setup.as_mut().unwrap().step = i)),
                );
            } else {
                bar = bar.child(step);
            }
        }
        bar
    }

    fn agents_page(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let checking = self.scanning.is_some();
        let status = if checking {
            tr("正在查找本地 CLI…", "Looking for local CLIs…").into()
        } else if let Some(found) = &self.installed {
            if found.is_empty() {
                tr(
                    "未检测到本地 CLI。安装后请重新检测，也可以稍后设置。",
                    "No CLI found. Install one and scan again, or set up later.",
                )
                .into()
            } else {
                format!(
                    "{} {} {}",
                    tr("检测到", "Found"),
                    found.len(),
                    tr(
                        "个本地 CLI。启用状态与终端共用。",
                        "local CLIs. These choices also apply to the terminal."
                    )
                )
            }
        } else {
            tr(
                "检测失败，请重试或手动选择。",
                "Scan failed. Retry or select agents manually.",
            )
            .into()
        };
        let mut body = column()
            .gap(px(6.))
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .child(title(tr("选择 Agent", "Choose agents")))
                    .child(
                        ghost_button(w, cx, "scan-agents")
                            .child(glyph(Glyph::RefreshCw, 15.))
                            .text_size(type_size(13.))
                            .child(if checking {
                                tr("检测中…", "Scanning…")
                            } else {
                                tr("重新检测", "Scan again")
                            })
                            .on_click(click(cx, |s, _, _| s.scan_setup())),
                    ),
            )
            .child(description(status, cx).mb(px(6.)));
        for (id, name, url) in AGENTS {
            if !id.available_for_selection() {
                continue;
            }
            let enabled = self.ready() && self.agents.contains(id);
            let found = self.installed.as_ref().is_some_and(|ids| ids.contains(&id));
            let status = row()
                .gap(px(6.))
                .text_color(rgb(c.text_secondary))
                .text_size(type_size(13.))
                .when(checking || self.installed.is_none(), |r| r.child("…"))
                .when(!checking && self.installed.is_some(), |r| {
                    r.child(
                        div()
                            .text_color(rgb(if found { c.success } else { c.text_muted }))
                            .child(glyph(
                                if found {
                                    Glyph::CircleCheck
                                } else {
                                    Glyph::Minus
                                },
                                15.,
                            )),
                    )
                    .when(!narrow, |r| {
                        r.child(if found {
                            tr("已检测到", "Detected")
                        } else {
                            tr("未检测到", "Not found")
                        })
                    })
                });
            let label = row()
                .w_full()
                .gap(px(10.))
                .child(agent_mark(id).size(px(21.)).text_color(rgb(c.text)))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(!checking && !found && self.installed.is_some(), |r| {
                    r.child(
                        ghost_button(w, cx, ("install", id as usize))
                            .text_size(type_size(12.))
                            .child(if narrow {
                                "↗"
                            } else {
                                tr("安装指南 ↗", "Install guide ↗")
                            })
                            .on_click(click(cx, move |_, _, cx| cx.open_url(url))),
                    )
                })
                .child(status)
                .pr(px(10.));
            body = body.child(
                Toggle::new(id.name(), name, enabled)
                    .content(label)
                    .disabled(!self.ready())
                    .on_toggle(
                        w,
                        cx,
                        click(cx, move |s, _, _| {
                            s.setup.as_mut().unwrap().agents.set(id, !enabled)
                        }),
                    )
                    .min_h(px(40.)),
            );
        }
        body.when(self.ready() && self.agents.iter().next().is_none(), |b| {
            b.child(
                description(
                    tr(
                        "未启用 Agent，暂时无法新建会话。",
                        "Enable an agent to start a new conversation.",
                    ),
                    cx,
                )
                .text_color(rgb(c.warning)),
            )
        })
    }

    fn footer(&self, loaded: bool, w: &mut Window, cx: &Cx) -> Div {
        let finish = self.step == 4;
        let can_save = loaded && self.ready() && self.memory.is_some();
        let next = if self.retry_publish {
            tr("重试", "Retry")
        } else if self.saving() {
            tr("保存中…", "Saving…")
        } else if !finish {
            tr("下一步", "Next")
        } else if self.first {
            tr("开始使用", "Get started")
        } else {
            tr("保存设置", "Save changes")
        };
        let busy = self.saving()
            || (self.step == 1 && !self.ready())
            || (self.step == 3 && self.memory.is_none())
            || (finish && !can_save);
        row()
            .w_full()
            .gap(px(8.))
            .when(self.step > 0 && !self.saving(), |r| {
                r.child(
                    ghost_button(w, cx, "setup-prev")
                        .child("←")
                        .child(tr("上一步", "Back"))
                        .on_click(click(cx, |s, _, _| s.setup.as_mut().unwrap().step -= 1)),
                )
            })
            .when(
                !self.saving() && (!self.first || (!finish && can_save)),
                |r| {
                    r.child(
                        ghost_button(w, cx, "setup-cancel")
                            .text_size(type_size(13.))
                            .child(if self.first {
                                tr("跳过", "Skip")
                            } else {
                                tr("取消", "Cancel")
                            })
                            .on_click(click(cx, Desktop::leave_setup)),
                    )
                },
            )
            .child(div().flex_1())
            .when(busy && !self.retry_publish, |r| {
                r.child(disabled_button(cx, next))
            })
            .when(!busy || self.retry_publish, |r| {
                r.child(
                    button_with(w, cx, "setup-next", Variant::Primary)
                        .px(px(18.))
                        .min_h(px(40.))
                        .gap(px(10.))
                        .child(next)
                        .when(finish, |b| b.child(glyph(Glyph::Check, 16.)))
                        .when(!finish, |b| b.child("→"))
                        .on_click(click(cx, Desktop::setup_next)),
                )
            })
    }
}

impl Desktop {
    fn setup_language(&self, w: &mut Window, cx: &Cx) -> Div {
        let mut choices = row()
            .w_full()
            .max_w(px(476.))
            .flex_wrap()
            .justify_center()
            .mt(px(29.))
            .gap(px(14.))
            .text_size(type_size(16.));
        for lang in Language::ALL {
            let label = lang.name();
            choices = choices.child(
                choice(label, label, self.language == lang, w, cx)
                    .flex_none()
                    .min_w(px(136.))
                    .min_h(px(44.))
                    .justify_center()
                    .on_click(click(cx, move |s, w, cx| s.preview_language(lang, w, cx))),
            );
        }
        column()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .mb(px(14.))
                    .text_color(rgb(theme::colors(cx).accent))
                    .child(glyph(Glyph::Globe, 36.)),
            )
            .child(title(tr("选择语言", "Choose your language")))
            .child(choices)
    }

    fn setup_appearance(&self, setup: &Setup, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut modes = row()
            .items_stretch()
            .gap(px(12.))
            .when(narrow, |r| r.flex_col());
        for (compact, id) in [(false, "setup-standard"), (true, "setup-compact")] {
            let mut example = column()
                .gap(px(2.))
                .text_color(rgb(c.text_secondary))
                .font(mono_font(cx))
                .text_size(mono(cx, 12.));
            if compact {
                example = example.child(crate::content::compact_example(cx));
            } else {
                use crate::content::StepKind;
                for (kind, verb, path) in [
                    (StepKind::Thought, tr("思考", "Thinking"), ""),
                    (StepKind::Read, tr("读取", "Read"), "src/main.rs"),
                    (StepKind::Edit, tr("编辑", "Edit"), "src/main.rs"),
                    (StepKind::Command, "Bash", "cargo check"),
                ] {
                    example = example.child(
                        row()
                            .child(if self.show_activity_icons {
                                kind.standard_marker(None, cx)
                            } else {
                                crate::content::activity_icon(div().text_center().child("•"), cx)
                            })
                            .child(verb)
                            .child(div().ml(px(4.)).text_color(rgb(c.text_muted)).child(path)),
                    );
                }
            }
            modes = modes.child(
                choice(
                    id,
                    super::activity_mode_label(compact),
                    setup.compact == compact,
                    w,
                    cx,
                )
                .when(narrow, |d| d.flex_none())
                .child(example.w_full())
                .on_click(click(cx, move |s, _, _| {
                    s.setup.as_mut().unwrap().compact = compact
                })),
            );
        }
        column()
            .gap(px(13.))
            .child(title(tr("外观与显示", "Appearance")))
            .child(self.theme_picker(w, cx))
            .child(section(tr("工具与思考条目", "Tools and thinking"), cx))
            .child(modes)
    }

    fn setup_general(&self, setup: &Setup, w: &mut Window, cx: &Cx) -> Div {
        use crate::ui::project_memory::{explanation, label};
        let value = setup.memory;
        column()
            .gap(px(12.))
            .child(title(tr("通知", "Notifications")))
            .child(alerts::mode_selector(
                setup.alert_mode,
                |s, mode| {
                    if let Some(setup) = &mut s.setup
                        && !setup.saving()
                    {
                        setup.alert_mode = mode;
                    }
                },
                w,
                cx,
            ))
            .child(title(label()).mt(px(16.)))
            .child(description(explanation(), cx))
            .child(
                Toggle::new("setup-project-memory", label(), value.unwrap_or(false))
                    .disabled(value.is_none() || setup.saving())
                    .on_toggle(
                        w,
                        cx,
                        click(cx, move |s, _, _| {
                            if let Some(setup) = &mut s.setup {
                                setup.memory = value.map(|enabled| !enabled);
                            }
                        }),
                    ),
            )
            .when_some(self.project_memory.error.as_ref(), |d, error| {
                d.child(description(error.clone(), cx)).child(
                    ghost_button(w, cx, "setup-memory-retry")
                        .child(tr("重试", "Retry"))
                        .on_click(click(cx, |s, _, _| {
                            s.memory_preference(e_runtime::project_memory::Preference::Read)
                        })),
                )
            })
    }

    fn setup_summary(&self, setup: &Setup, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut rows = column().w_full().max_w(px(440.)).mt(px(18.));
        for (icon, key, value) in [
            (
                Glyph::Globe,
                tr("语言", "Language"),
                tr("简体中文", "English").into(),
            ),
            (
                Glyph::Terminal,
                tr("已启用的 Agent", "Enabled agents"),
                setup.agents.iter().count().to_string(),
            ),
            (
                Glyph::Palette,
                tr("主题颜色", "Color theme"),
                theme::selected(cx).label().into(),
            ),
            (
                Glyph::PanelLeft,
                tr("工具与思考条目", "Tools and thinking"),
                super::activity_mode_label(setup.compact).into(),
            ),
            (
                Glyph::Radar,
                tr("通知", "Notifications"),
                alerts::mode_label(setup.alert_mode).into(),
            ),
            (
                Glyph::BookOpen,
                crate::ui::project_memory::label(),
                if setup.memory == Some(true) {
                    tr("开启", "On")
                } else {
                    tr("关闭", "Off")
                }
                .into(),
            ),
        ] {
            rows = rows.child(
                row()
                    .gap(px(9.))
                    .min_h(px(43.))
                    .text_color(rgb(c.text_secondary))
                    .child(glyph(icon, 16.))
                    .child(div().flex_1().child(key))
                    .when(icon == Glyph::Terminal, |r| {
                        r.children(
                            setup
                                .agents
                                .iter()
                                .map(|id| agent_mark(id).size(px(17.)).text_color(rgb(c.text))),
                        )
                    })
                    .child(div().text_color(rgb(c.text)).child(value)),
            );
        }
        let ready = setup
            .installed
            .as_ref()
            .is_none_or(|ids| ids.iter().any(|&id| setup.agents.contains(id)));
        column()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_color(rgb(c.accent))
                    .mb(px(12.))
                    .child(glyph(Glyph::CircleCheck, 36.)),
            )
            .child(title(tr("一切就绪", "All set")))
            .child(
                description(
                    tr(
                        "以后可以在「设置 → 常规 → 初始设置」中重新调整。",
                        "You can revisit these choices in Settings → General → Initial setup.",
                    ),
                    cx,
                )
                .text_center(),
            )
            .child(rows)
            .when(!ready, |b| {
                b.child(
                    description(
                        tr(
                            "安装并启用 Agent 后即可开始会话。",
                            "Install and enable an agent to start chatting.",
                        ),
                        cx,
                    )
                    .text_color(rgb(c.warning)),
                )
            })
    }

    pub(super) fn setup_modal(&self, w: &mut Window, cx: &Cx) -> Div {
        let setup = self.setup.as_ref().unwrap();
        let c = theme::colors(cx);
        let size = crate::ui::client_bounds(w).size;
        let width = px(640.).min(size.width - px(24.));
        let height = px(560.).min(size.height - px(24.));
        let narrow = width < w.rem_size() * 34.;
        let inset = if width < px(610.) { px(22.) } else { px(40.) };
        let rail = if height < px(500.) { px(56.) } else { px(70.) };
        let page = match setup.step {
            0 => self.setup_language(w, cx),
            1 => setup.agents_page(narrow, w, cx),
            2 => self.setup_appearance(setup, narrow, w, cx),
            3 => self.setup_general(setup, w, cx),
            _ => self.setup_summary(setup, cx),
        };
        let t = effects::changed("setup-page", setup.step, 160., w, cx);
        let content = column()
            .min_h_full()
            .justify_center()
            .px(inset)
            .child(
                page.w_full()
                    .flex_none()
                    .relative()
                    .left(px((1. - t) * 10.))
                    .opacity(0.4 + 0.6 * t),
            )
            .when_some(setup.error.as_ref(), |b, e| {
                b.child(
                    description(e.clone(), cx)
                        .text_color(rgb(c.error))
                        .mt(px(6.)),
                )
            });
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(dialog_backdrop(1., px(0.), w, cx).occlude())
            .child(
                dialog(width, height, 1., cx)
                    .occlude()
                    .flex_col()
                    .items_stretch()
                    .bg(rgb(c.panel))
                    .text_size(type_size(14.))
                    .child(
                        row()
                            .flex_none()
                            .h(rail)
                            .px(inset)
                            .pt(px(10.))
                            .child(setup.steps(narrow, w, cx)),
                    )
                    .child(
                        column()
                            .id(("setup-scroll", setup.step))
                            .row_gutter()
                            .flex_1()
                            .overflow_y_scroll()
                            .child(content.flex_none()),
                    )
                    .when(setup.saving(), |d| {
                        d.child(div().absolute().inset_0().bottom(rail).occlude())
                    })
                    .child(
                        row()
                            .flex_none()
                            .h(rail)
                            .px(inset)
                            .pb(px(10.))
                            .child(setup.footer(self.loaded, w, cx)),
                    )
                    .child(dialog_stroke(cx)),
            )
    }
}
