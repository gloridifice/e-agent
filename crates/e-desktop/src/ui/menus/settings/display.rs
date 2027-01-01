use super::*;

impl Desktop {
    pub(super) fn agent_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let agents = BackendId::ALL.into_iter().filter(|id| id.available_for_selection()).map(|id| {
            let enabled = self.models.iter().any(|route| route.backend == id);
            let name = match id {
                BackendId::Pi => "Pi",
                BackendId::Dsh => "DSH",
                BackendId::Omp => "OMP",
                BackendId::Codex => "Codex",
                BackendId::Antigravity => "Antigravity",
                _ => id.display_name(),
            };
            let help = tr("与终端共用。停用后不再自动检查模型，不影响已有会话。",
                "Shared with the terminal. Disabled agents skip model discovery. Existing chats stay available.");
            let mark = agent_mark(id)
                .size(px(surface::ICON_SIZE))
                .text_color(rgb(theme::colors(cx).text));
            let copy = surface::leading(mark, name);
            let switch = switch_row(id.name(), name, copy, enabled).on_toggle(
                w,
                cx,
                click(cx, move |s, _, _| {
                    s.dispatch(Command::SetAgent(id, !enabled));
                }),
            );
            self.settings_view.help.row(switch, help, w, cx)
        });
        grouped(agents, cx)
    }

    fn activity_preview(&self, w: &Window, cx: &App) -> Div {
        let c = theme::colors(cx);
        let mut log = column()
            .flex_none()
            .gap(px(2.))
            .rounded(px(theme::radius(cx).sm.into()))
            .bg(rgb(c.panel))
            .px(px(12.))
            .py(px(8.))
            .child(
                row()
                    .gap(px(6.))
                    .text_size(type_size(11.))
                    .text_color(rgb(c.text_secondary))
                    .mb(px(3.))
                    .child(glyph(Glyph::ListTree, 12.))
                    .child(tr("操作记录", "Activity")),
            );
        if self.compact_tool_calls {
            return log.child(crate::content::compact_settings_preview(w.rem_size(), cx));
        }
        for (icon, title, path, time) in [
            (Glyph::BookOpen, tr("读取", "Read"), "src/main.rs", "0.2s"),
            (Glyph::BookOpen, tr("读取", "Read"), "src/theme.rs", "0.1s"),
            (
                Glyph::FilePenLine,
                tr("编辑", "Edit"),
                "src/theme.rs",
                "0.4s",
            ),
            (Glyph::Terminal, tr("运行", "Run"), "cargo check", "1.2s"),
        ] {
            log = log.child(
                row()
                    .gap(px(7.))
                    .min_h(px(18.))
                    .font(mono_font(cx))
                    .text_size(mono(cx, 12.))
                    .text_color(rgb(c.text_secondary))
                    .child(row().size(px(14.)).flex_none().justify_center().child(
                        if self.show_activity_icons {
                            glyph(icon, 13.).into_any_element()
                        } else {
                            div()
                                .size(px(3.))
                                .rounded_full()
                                .bg(rgb(c.text_secondary))
                                .into_any_element()
                        },
                    ))
                    .child(title)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(c.text_secondary))
                            .child(path),
                    )
                    .child(time),
            );
        }
        log
    }

    fn activity_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let choices = Segments::settings("tool-call-mode", usize::from(self.compact_tool_calls), w);
        let wide_labels = matches!(
            self.language,
            Language::English | Language::French | Language::German | Language::Spanish
        );
        let mut modes = choices
            .container(cx)
            .w(rems(if wide_labels { 17.5 } else { 16. }))
            .max_w_full();
        for (i, compact) in [false, true].into_iter().enumerate() {
            modes = modes.child(
                choices
                    .item(
                        i,
                        ("tool-call-option", i),
                        super::super::activity_mode_label(compact),
                        cx,
                    )
                    .when(wide_labels && compact, |item| item.min_w(type_size(172.)))
                    .on_click(click(cx, move |s, w, _| {
                        s.set_compact_tool_calls(compact, w)
                    })),
            );
        }
        surface::list()
            .child(
                self.settings_view
                    .parent(Group::Activity, None, modes, narrow, cx),
            )
            .when(self.settings_view.expanded(Group::Activity), |group| {
                let child = card(cx).child(self.activity_preview(w, cx)).when(
                    !self.compact_tool_calls,
                    |child| {
                        let title = tr("显示操作图标", "Show activity icons");
                        child
                            .child(
                                switch_row(
                                    "settings-activity-icons",
                                    title,
                                    div().child(title),
                                    self.show_activity_icons,
                                )
                                .on_toggle(
                                    w,
                                    cx,
                                    click(cx, |s, _, _| {
                                        s.show_activity_icons = !s.show_activity_icons
                                    }),
                                ),
                            )
                            .child(surface::divider(cx))
                    },
                );
                let title = tr(
                    "显示本轮文件变更（仅 Edit 类工具）",
                    "Show file changes per turn (Edit tools only)",
                );
                let overview = switch_row(
                    "settings-edit-overview",
                    title,
                    div().child(title),
                    self.edit_overview,
                )
                .on_toggle(
                    w,
                    cx,
                    click(cx, |s, _, _| {
                        s.edit_overview = !s.edit_overview;
                        crate::live::set_edit_overview(s.edit_overview);
                        if !s.edit_overview {
                            for chat in s.chats.values_mut() {
                                chat.clear_edit_overviews();
                            }
                        }
                    }),
                );
                group.child(branch(child.child(overview), cx))
            })
    }

    pub(super) fn appearance(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let fonts = typography::current(cx);
        let fonts = row().gap(px(11.)).when(!narrow, |r| {
            let family = |name: &str, size| {
                description(format!("{name} · {size} px"), cx)
                    .max_w(rems(10.))
                    .truncate()
            };
            r.child(family(&fonts.regular, fonts.regular_px))
                .child(div().h(px(13.)).w(px(1.)).bg(rgb(theme::colors(cx).border)))
                .child(family(&fonts.mono, fonts.mono_px))
        });
        let hints = toggle(
            "settings-key-hints",
            Glyph::Keyboard,
            tr("显示快捷键提示栏", "Show keyboard shortcut hints"),
            None,
            self.show_key_hints,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| s.show_key_hints = !s.show_key_hints),
        );
        let motion = toggle(
            "settings-motion",
            Glyph::Gauge,
            tr("减少动态效果", "Reduce motion"),
            self.system_reduced.then(|| tr("跟随系统", "System")),
            self.system_reduced || self.reduced,
            cx,
        )
        .disabled(self.system_reduced)
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, cx| {
                s.reduced = !s.reduced;
                cx.set_reduce_motion(s.reduced);
            }),
        );
        let align = toggle(
            "settings-align-chat",
            Glyph::TextAlignStart,
            tr(
                "侧边栏展开时左对齐会话",
                "Left-align conversations when the sidebar is expanded",
            ),
            None,
            self.align_chat_with_sidebar,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.align_chat_with_sidebar = !s.align_chat_with_sidebar
            }),
        );
        let reset = button(w, cx, "settings-reset")
            .child(glyph(Glyph::RotateCcw, 14.))
            .child(tr("恢复默认布局", "Reset layout"))
            .on_click(click(cx, |s, w, cx| s.execute(Op::Reset, w, cx)));
        surface::list()
            .child(self.theme_picker(w, cx).mb(px(6.)))
            .child(
                self.settings_view
                    .parent(Group::Fonts, None, fonts, false, cx),
            )
            .when(self.settings_view.expanded(Group::Fonts), |body| {
                body.child(branch(
                    card(cx).child(self.font_settings(narrow, w, cx)),
                    cx,
                ))
            })
            .child(self.activity_settings(narrow, w, cx))
            .child(grouped(
                [
                    hints.into_any_element(),
                    motion.into_any_element(),
                    align.into_any_element(),
                    property_row(
                        label(Glyph::PanelLeft, tr("工作区布局", "Workspace layout")),
                        reset,
                        narrow,
                    )
                    .into_any_element(),
                ],
                cx,
            ))
    }

    pub(super) fn attachment_settings(&self, width: Pixels, w: &mut Window, cx: &mut Cx) -> Div {
        let style = self.attachment_style;
        let rotate = toggle(
            "settings-rotate-attachments",
            Glyph::RotateCw,
            tr("旋转附件卡片", "Rotate attachment cards"),
            None,
            style.rotate_attachments,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.attachment_style.rotate_attachments = !s.attachment_style.rotate_attachments
            }),
        );
        let align = toggle(
            "settings-align-badges",
            Glyph::Paperclip,
            tr("水平对齐附件编号", "Align attachment badges"),
            None,
            style.align_attachment_badges,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.attachment_style.align_attachment_badges =
                    !s.attachment_style.align_attachment_badges
            }),
        );
        let thumbnails = toggle(
            "settings-thumbnails",
            Glyph::Image,
            tr("显示图片缩略图", "Image thumbnails"),
            None,
            style.thumbnails,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.attachment_style.thumbnails = !s.attachment_style.thumbnails
            }),
        );
        surface::list()
            .child(grouped([rotate, align, thumbnails], cx))
            .child(self.attachment_preview(width, w, cx))
    }

    fn attachment_preview(&self, width: Pixels, w: &mut Window, cx: &mut Cx) -> Div {
        let samples = self.settings_view.samples.get_or_init(sample_cards);
        let deck = Deck {
            bot: None,
            width: width.into(),
            style: self.attachment_style,
            images: self.card_images.clone(),
        };
        let sent = w.with_element_namespace("settings-sent", |w| {
            deck.card_strip(&samples[..3], false, w, cx)
        });
        let draft = w.with_element_namespace("settings-draft", |w| {
            deck.card_strip(&samples[3..], false, w, cx)
        });
        let c = theme::colors(cx);
        let composer = column()
            .composer(cx)
            .px(px(14.))
            .py(px(10.))
            .gap(px(12.))
            .child(tr(
                "请按 #2 的行程排列插画，再从 #5 里挑一张地图。",
                "Order the illustrations by the itinerary in #2 and pick a map from #5.",
            ))
            .child(
                row()
                    .gap(px(10.))
                    .text_size(type_size(12.))
                    .text_color(rgb(c.text_secondary))
                    .child(glyph(Glyph::Paperclip, 15.))
                    .child(
                        agent_mark(BackendId::Codex)
                            .size(px(15.))
                            .text_color(rgb(c.text_secondary)),
                    )
                    .child("Codex")
                    .child(glyph(Glyph::ChevronDown, 12.))
                    .child(glyph(Glyph::SlidersHorizontal, 15.))
                    .child(div().flex_1())
                    .child(glyph(Glyph::Mic, 15.))
                    .child(
                        row()
                            .size(px(24.))
                            .rounded_full()
                            .bg(rgb(c.accent))
                            .text_color(rgb(c.background))
                            .justify_center()
                            .child(glyph(Glyph::ArrowUp, 15.)),
                    ),
            );
        card(cx).text_size(type_size(14.)).py(px(14.))
            .child(row().gap(px(6.)).text_size(type_size(11.)).text_color(rgb(c.text_secondary)).child(glyph(Glyph::MessagesSquare, 12.)).child(tr("会话预览", "Chat preview")))
            .child(column().items_end().child(sent).child(div().bubble(cx).max_w_full().px(px(14.)).py(px(9.))
                .child(tr("这三张插画，哪张更适合做旅行手册的封面？", "Which illustration works best as a travel guide cover?"))))
            .child(div().mt(px(8.)).child(tr("我会选第二张。灯塔的轮廓很清晰，左上角的天空正好可以放标题。", "I’d choose the second. The lighthouse stands out and the sky leaves space for a title.")))
            .child(column().child(draft).child(composer))
    }
}

fn sample_cards() -> Vec<crate::attachments::Card> {
    use crate::attachments::{Card, File};
    fn photo(id: u64, name: &str, data: &'static [u8]) -> Card {
        let file = File {
            path: name.into(),
            bytes: data.len() as u64,
            image: true,
            lines: None,
            clipboard: Some(data.into()),
        };
        Card {
            id,
            path: file.path.clone(),
            file: Some(file.into()),
        }
    }
    fn document(id: u64, name: &str, bytes: u64) -> Card {
        let file = File {
            path: name.into(),
            bytes,
            image: false,
            lines: None,
            clipboard: None,
        };
        Card {
            id,
            path: file.path.clone(),
            file: Some(file.into()),
        }
    }
    let train = photo(
        1,
        "train.jpg",
        include_bytes!("../../../../assets/gallery/train.jpg"),
    );
    let beacon = photo(
        2,
        "beacon.webp",
        include_bytes!("../../../../assets/gallery/beacon.webp"),
    );
    vec![
        train.clone(),
        beacon.clone(),
        photo(
            3,
            "cabin.webp",
            include_bytes!("../../../../assets/gallery/cabin.webp"),
        ),
        photo(
            1,
            "tower.jpg",
            include_bytes!("../../../../assets/gallery/tower.jpg"),
        ),
        document(2, "itinerary.md", 2468),
        photo(
            3,
            "moon.png",
            include_bytes!("../../../../assets/gallery/moon.png"),
        ),
        Card { id: 4, ..train },
        document(5, "assets.zip", 3250000),
        Card { id: 6, ..beacon },
    ]
}
