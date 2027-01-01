use super::*;
mod correction_settings;
use crate::{
    ui::dictation::size,
    voice::{
        Adapter, MODELS, Model,
        downloads::{Action, Phase, Progress, Resource},
    },
};
use e_native_ui::components::surface::ControlSize;

impl Desktop {
    fn engine_tabs(&self, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config;
        let adapters = [
            #[cfg(target_os = "macos")]
            (Adapter::MacOs, "macOS"),
            (Adapter::Whisper, "Whisper"),
            (Adapter::SenseVoice, "SenseVoice"),
            (Adapter::Cloud, tr("云端 API", "Cloud API")),
        ];
        let selected = adapters
            .iter()
            .position(|(a, _)| *a == config.adapter)
            .unwrap();
        let choices = Segments::settings("voice-engine", selected, w);
        let mut tabs = choices.container(cx);
        for (i, (adapter, label)) in adapters.into_iter().enumerate() {
            tabs = tabs.child(
                choices
                    .item(i, ("voice-mode", i), label, cx)
                    .on_click(click(cx, move |s, _, _| {
                        s.voice.config.adapter = adapter;
                        if s.voice.config.local_model().is_none() {
                            s.voice.mirror_expanded = false;
                        }
                        s.voice.message = None;
                        s.voice.confirm = None;
                    })),
            );
        }
        tabs
    }
    fn download_control(
        &self,
        model: &'static Model,
        resource: &Resource,
        transfer: Option<&Progress>,
        w: &mut Window,
        cx: &Cx,
    ) -> Option<AnyElement> {
        let c = theme::colors(cx);
        let (target, verb) = match transfer {
            Some(p) if matches!(p.phase, Phase::Failed(_)) => {
                (p.model, tr("重新下载", "Retry download"))
            }
            Some(p) if p.phase == Phase::Paused => (p.model, tr("继续下载", "Resume download")),
            Some(p) if p.pending() => {
                let label = if p.running() && (p.total > 0 || p.phase == Phase::Downloading) {
                    format!("{} {}%", p.label(), p.percent())
                } else {
                    p.label().to_owned()
                };
                return Some(
                    row()
                        .min_h(ControlSize::Default.height())
                        .text_color(p.color(cx))
                        .child(label)
                        .into_any_element(),
                );
            }
            _ if resource.installed => {
                return Some(
                    row()
                        .min_h(ControlSize::Default.height())
                        .gap(px(6.))
                        .text_color(rgb(c.success))
                        .child(glyph(Glyph::Check, 14.))
                        .child(tr("已下载", "Downloaded"))
                        .into_any_element(),
                );
            }
            _ if resource.engine_error.is_some() => return None,
            Some(p) if matches!(p.phase, Phase::Error(_)) => {
                (model, tr("重新下载", "Retry download"))
            }
            _ => (model, tr("下载模型", "Download model")),
        };
        let mb = target.size.div_ceil(1_000_000);
        Some(
            button_with(w, cx, "voice-download", Variant::Primary)
                .child(glyph(Glyph::Download, 14.))
                .child(format!("{verb} {mb} MB"))
                .on_click(click(cx, move |s, _, cx| {
                    if s.demo {
                        s.voice.message = Some(
                            tr("演示模式禁用下载", "Downloads are disabled in demo mode").into(),
                        );
                    } else {
                        s.voice.confirm = None;
                        s.voice.message = None;
                        s.voice.downloads.request(
                            target,
                            Action::Install,
                            s.voice.settings(cx).mirror,
                        );
                    }
                }))
                .into_any_element(),
        )
    }

    fn transfer_details(&self, p: &Progress, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut body = column().flex_none().gap(px(7.));
        if let Phase::Error(ref msg) | Phase::Failed(ref msg) | Phase::CleanupFailed(ref msg) =
            p.phase
        {
            body = body.child(div().text_color(p.color(cx)).child(msg.clone()));
        } else if matches!(p.phase, Phase::Cancelled | Phase::Removed) {
            body = body.child(div().text_color(p.color(cx)).child(p.label()));
        }
        if !p.pending() {
            return body;
        }
        if p.total > 0 {
            let percent = p.percent();
            body = body
                .child(
                    div().h(px(5.)).rounded(px(3.)).bg(rgb(c.panel)).child(
                        div()
                            .h_full()
                            .rounded(px(3.))
                            .bg(p.color(cx))
                            .w(relative(percent as f32 / 100.)),
                    ),
                )
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(if p.running() {
                            format!("{} / {}", size(p.bytes), size(p.total))
                        } else {
                            format!("{percent}% · {} / {}", size(p.bytes), size(p.total))
                        })
                        .when(p.phase == Phase::Downloading, |r| {
                            r.child(div().text_color(p.color(cx)).child(format!(
                                "{}/s{}",
                                size(p.speed),
                                p.eta()
                            )))
                        }),
                );
        } else if p.bytes > 0 {
            body = body.child(size(p.bytes));
        }
        if p.running() {
            body = body.child(secondary_label(
                tr(
                    "关闭设置后仍会在后台下载。退出应用将暂停下载。",
                    "Downloads continue when you close Settings and pause on exit.",
                ),
                cx,
            ));
        }
        let mut controls = Vec::new();
        let model = p.model;
        for (show, action, label) in [
            (p.running(), Action::Pause, tr("暂停", "Pause")),
            (
                p.running() || matches!(p.phase, Phase::Paused | Phase::Failed(_)),
                Action::Cancel,
                tr("取消并清理", "Cancel and clean up"),
            ),
            (
                matches!(p.phase, Phase::CleanupFailed(_)),
                Action::Cancel,
                tr("重试清理", "Retry cleanup"),
            ),
        ] {
            if show {
                controls.push(button(w, cx, label).child(label).on_click(click(
                    cx,
                    move |s, _, cx| {
                        s.voice
                            .downloads
                            .request(model, action, s.voice.settings(cx).mirror)
                    },
                )));
            }
        }
        body.when(!controls.is_empty(), |el| {
            el.child(row().flex_wrap().gap(px(6.)).children(controls))
        })
    }

    fn mirror_settings(&self, cx: &Cx) -> yummy_gpui::CollapsiblePanel {
        let field = &self.voice.fields[4];
        let title = tr("HTTPS 镜像前缀（可选）", "HTTPS mirror prefix (optional)");
        let expanded = self.voice.mirror_expanded;
        let configured = !field.read(cx).value().trim().is_empty();
        let title = row()
            .flex_wrap()
            .min_w_0()
            .gap(px(8.))
            .text_size(type_size(13.))
            .text_color(rgb(theme::colors(cx).text_secondary))
            .child(title)
            .when(!expanded && configured, |label| {
                label.child(description(tr("已配置", "Configured"), cx))
            });
        disclosure("voice-mirror", title, expanded, cx, |s, open| {
            s.voice.mirror_expanded = open
        })
        .bg(transparent_black())
        .shadow(vec![])
        .px_0()
        .py(px(3.))
        .child(input(field, cx, |i| {
            i.context_menu(text_context(cx, field.clone()))
        }))
        .child(description(
            tr(
                "留空使用官方源。镜像前缀后会追加完整的原始 URL。",
                "Leave blank for official sources. The full source URL is appended to the prefix.",
            ),
            cx,
        ))
    }

    fn local_settings(&self, m: &'static Model, w: &mut Window, cx: &Cx) -> Div {
        let info = self.voice.downloads.resource(m);
        let mut body = surface::list();
        let mut models = choice_buttons();
        for item in MODELS.iter().filter(|x| x.engine() == m.engine()) {
            let installed = self.voice.downloads.resource(item).installed;
            let label = item.label.trim_start_matches("Whisper ");
            models = models.child(
                choice_button(item.id, label, item == m, w, cx)
                    .when(installed, |b| {
                        b.child(description(tr("已安装", "Installed"), cx))
                    })
                    .on_click(click(cx, move |s, _, _| {
                        if item.id != "sensevoice" {
                            s.voice.config.model = item.id.into();
                        }
                        s.voice.confirm = None;
                        s.voice.message = None;
                    })),
            );
        }
        let transfer = self
            .voice
            .downloads
            .snapshot()
            .filter(|p| p.model == m || p.pending());
        body = body.child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .justify_between()
                .child(models.min_w_0().max_w_full())
                .when_some(
                    self.download_control(m, &info, transfer.as_ref(), w, cx),
                    |line, control| line.child(div().flex_none().ml_auto().child(control)),
                ),
        );
        if let Some(error) = info.engine_error {
            body = body.child(div().text_color(rgb(theme::colors(cx).error)).child(error));
        }
        if info.usage > 0 {
            body = body.child(secondary_label(
                format!("{} {}", tr("已占用", "On disk"), size(info.usage)),
                cx,
            ));
        }
        if let Some(p) = &transfer {
            if p.model != m {
                body = body.child(secondary_label(p.model.label, cx));
            }
            if p.phase != Phase::Done {
                body = body.child(self.transfer_details(p, w, cx));
            }
        }
        if !transfer.as_ref().is_some_and(Progress::pending) {
            let mut controls = row().flex_wrap().gap(px(5.));
            let confirm = self.voice.confirm;
            for (show, action, label) in [
                (
                    info.installed,
                    Action::Remove,
                    tr("删除模型", "Remove model"),
                ),
                (
                    info.usage > 0 && (m.id != "sensevoice" || !info.installed),
                    Action::RemoveAll,
                    tr("删除此引擎的全部模型", "Remove all models for this engine"),
                ),
            ] {
                if !show {
                    continue;
                }
                controls = controls.child(
                    button_with(w, cx, label, Variant::Danger)
                        .child(label)
                        .on_click(click(cx, move |s, _, _| s.voice.confirm = Some(action))),
                );
            }
            if info.folder {
                controls = controls.child(
                    button(w, cx, "voice-open")
                        .child(tr("打开目录", "Open folder"))
                        .on_click(click(cx, |s, _, cx| cx.open_with_system(&s.voice.dir))),
                );
            }
            if info.installed || info.usage > 0 || info.folder {
                body = body.child(controls);
            }
            if let Some(action) = confirm {
                body = body.child(
                    row()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(if matches!(action, Action::RemoveAll) {
                            tr(
                                "确认删除此引擎的所有模型？",
                                "Remove all models for this engine?",
                            )
                        } else {
                            tr("确认删除所选模型？", "Remove selected model?")
                        })
                        .child(
                            button_with(w, cx, "voice-remove", Variant::DangerPrimary)
                                .child(tr("确认删除", "Confirm"))
                                .on_click(click(cx, move |s, _, _| {
                                    s.voice.confirm = None;
                                    s.voice.downloads.request(m, action, String::new());
                                })),
                        )
                        .child(
                            button(w, cx, "voice-keep")
                                .child(tr("取消", "Cancel"))
                                .on_click(click(cx, |s, _, _| s.voice.confirm = None)),
                        ),
                );
            }
        }
        body.child(self.mirror_settings(cx))
    }
    pub(super) fn voice_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config;
        let help = match config.adapter {
            Adapter::Cloud => tr(
                "录音结束后，音频和词典会发送到指定接口。仅填写环境变量名，不要粘贴密钥。",
                "Audio and vocabulary go to this endpoint after recording. Enter an environment variable name, not a secret.",
            ),
            Adapter::SenseVoice => tr(
                "中文、粤语、英语、日语和韩语 · 本地 CPU · 不使用自定义词典",
                "Chinese, Cantonese, English, Japanese and Korean · CPU · No vocabulary hints",
            ),
            Adapter::Whisper => tr(
                "多语言识别 · 本地 CPU · 支持自定义词典",
                "Multilingual · CPU · Supports vocabulary hints",
            ),
            #[cfg(target_os = "macos")]
            Adapter::MacOs => tr(
                "使用 macOS 默认语音语言和自定义词典。请在系统设置 → 键盘 → 听写中启用相应语言。",
                "Uses the default macOS speech language and vocabulary hints. Enable the language in System Settings → Keyboard → Dictation.",
            ),
        };
        let stacked = narrow || cfg!(target_os = "macos");
        let tabs = self
            .engine_tabs(w, cx)
            .when(!stacked, |r| r.w(rems(19.)))
            .max_w_full();
        let cloud = config.adapter == Adapter::Cloud;
        let engine =
            self.settings_view
                .parent_row(Group::Engine, cloud.then_some(help), tabs, stacked, cx);
        let engine = engine.when(!cloud, |row| self.settings_view.help.row(row, help, w, cx));
        let mut page = surface::list().child(card(cx).child(engine));
        if self.settings_view.expanded(Group::Engine) {
            let mut body = card(cx);
            if config.adapter == Adapter::Cloud {
                for (i, name) in [
                    tr("转录接口完整地址", "Full transcription URL"),
                    tr("模型", "Model"),
                    tr("API 密钥环境变量", "API key environment variable"),
                ]
                .into_iter()
                .enumerate()
                {
                    let icon = if i == 2 { Glyph::Lock } else { Glyph::Cloud };
                    let editor = input(&self.voice.fields[i], cx, |input| {
                        input
                            .aria_label(name)
                            .context_menu(text_context(cx, self.voice.fields[i].clone()))
                    });
                    body = body.child(surface::property_row(
                        label(icon, name),
                        div().w(rems(21.)).max_w_full().child(editor),
                        narrow,
                    ));
                }
            } else if let Some(model) = config.local_model() {
                body = body.child(self.local_settings(model, w, cx));
            }
            #[cfg(target_os = "macos")]
            if config.adapter == Adapter::MacOs {
                let online = toggle(
                    "voice-apple-online", Glyph::Cloud,
                    tr("允许 Apple 在线识别", "Allow online recognition by Apple"),
                    Some(tr(
                        "默认仅在本机识别。开启后，若本机识别不可用，录音期间音频和词典可能会发送给 Apple。",
                        "On-device only by default. If enabled and local recognition is unavailable, audio and vocabulary may go to Apple during recording.",
                    )),
                    config.allow_apple_online, cx,
                )
                .on_toggle(
                    w,
                    cx,
                    click(cx, |s, _, _| {
                        s.voice.config.allow_apple_online = !s.voice.config.allow_apple_online;
                    }),
                );
                body = body.child(online);
            }
            page = page.child(branch(body, cx));
        }
        let hold = tr("输入框内长按空格说话", "Hold Space in the composer to talk");
        let shortcut = self
            .shortcuts
            .hint(e_frontend::key_mapping::Action::ToggleVoice);
        let edit = button(w, cx, "voice-key")
            .child(tr("编辑快捷键", "Edit shortcut"))
            .child(
                div()
                    .rounded(px(4.))
                    .px(px(6.))
                    .font(mono_font(cx))
                    .bg(rgb(theme::colors(cx).background))
                    .child(shortcut),
            )
            .child(glyph(Glyph::ChevronRight, 12.))
            .on_click(click(cx, |s, w, cx| {
                s.select_settings_page(KEYS, w, cx);
                s.key_filter
                    .update(cx, |field, cx| field.set_value("toggle_voice", w, cx));
                w.focus(&s.focus, cx);
            }));
        let space = toggle(
            "voice-space",
            Glyph::Keyboard,
            hold,
            None,
            config.hold_space,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.voice.config.hold_space = !s.voice.config.hold_space
            }),
        );
        let mic = tr("开始或停止听写", "Toggle dictation");
        let shortcut = self.settings_view.help.row(
            property_row(label(Glyph::Mic, mic), edit, narrow)
                .id("dictation-shortcut")
                .aria_label(mic),
            tr(
                "使用系统默认麦克风，每次最多录制 2 分钟。",
                "Uses the default microphone, up to two minutes per recording.",
            ),
            w,
            cx,
        );
        let vocabulary = tr("自定义词典", "Vocabulary");
        let help = if config.adapter == Adapter::SenseVoice {
            tr(
                "用逗号分隔。SenseVoice 识别不使用词典，校正仍可使用。",
                "Comma-separated. SenseVoice ignores vocabulary, but correction can use it.",
            )
        } else {
            tr("用逗号分隔", "Comma-separated")
        };
        let words = text_input(
            &self.voice.fields[3],
            tr("例如：GPUI, Rust, e-agent", "Example: GPUI, Rust, e-agent"),
            InputSize::Small,
            cx,
            |i| {
                i.aria_label(vocabulary)
                    .context_menu(text_context(cx, self.voice.fields[3].clone()))
            },
        )
        .flat()
        .min_h(surface::CONTROL_HEIGHT);
        let words = self.settings_view.help.row(
            property_row(
                label(Glyph::BookOpen, vocabulary),
                div().w(rems(20.)).max_w_full().child(words),
                narrow,
            )
            .id("dictation-vocabulary")
            .aria_label(vocabulary),
            help,
            w,
            cx,
        );
        page.when_some(self.voice.message.clone(), |el, m| {
            el.child(secondary_label(m, cx))
        })
        .child(section(tr("听写", "Dictation"), cx).mt(px(8.)))
        .child(grouped([space, shortcut, words], cx))
        .child(self.correction_settings(narrow, w, cx))
    }
}
