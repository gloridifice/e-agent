use super::*;
use crate::{
    ui::dictation::size,
    voice::{
        MODELS,
        downloads::{Action, BUNDLED, Phase, Progress},
    },
};

impl Desktop {
    fn engine_tabs(&self, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config;
        let selected = if config.cloud {
            2
        } else {
            usize::from(config.sensevoice)
        };
        let choices = Segments::new("voice-engine", selected, w);
        let mut tabs = choices.container(cx);
        for (i, label) in ["Whisper", "SenseVoice", tr("云端 API", "Cloud API")]
            .into_iter()
            .enumerate()
        {
            tabs = tabs.child(
                choices
                    .item(i, ("voice-mode", i), label, cx)
                    .on_click(click(cx, move |s, _, _| {
                        s.voice.config.cloud = i == 2;
                        s.voice.config.sensevoice = i == 1;
                        s.voice.message = None;
                        s.voice.confirm = None;
                    })),
            );
        }
        tabs
    }
    fn transfer_status(&self, p: &Progress, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let mut body = column()
            .flex_none()
            .gap(px(7.))
            .child(div().text_color(p.color(cx)).child(p.label()));
        if let Phase::Error(ref msg)
        | Phase::Failed(ref msg)
        | Phase::CleanupFailed(ref msg)
        | Phase::Available(ref msg) = p.phase
        {
            body = body.child(secondary_label(msg.clone(), cx));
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
                        .child(format!(
                            "{percent}% · {} / {}",
                            size(p.bytes),
                            size(p.total)
                        ))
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
        let mut controls = row().flex_wrap().gap(px(6.));
        let model = p.model;
        for (show, action, label) in [
            (p.running(), Action::Pause, tr("暂停", "Pause")),
            (
                matches!(p.phase, Phase::Paused | Phase::Failed(_)),
                Action::Install,
                tr("继续下载", "Resume"),
            ),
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
                controls = controls.child(button(w, cx, label).child(label).on_click(click(
                    cx,
                    move |s, _, cx| {
                        s.voice
                            .downloads
                            .request(model, action, s.voice.settings(cx).mirror)
                    },
                )));
            }
        }
        body.child(controls)
    }
    fn local_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let m = self.voice.config.selected();
        let info = self.voice.downloads.resource(m);
        let mut body = column().flex_none().gap(px(9.)).child(secondary_label(
            if self.voice.config.sensevoice {
                tr(
                    "中文、粤语、英语、日语和韩语 · 本地 CPU · 不支持自定义词典",
                    "Chinese, Cantonese, English, Japanese and Korean · CPU · No vocabulary hints",
                )
            } else {
                tr(
                    "多语言识别 · 本地 CPU · 支持自定义词典",
                    "Multilingual · CPU · Supports vocabulary hints",
                )
            },
            cx,
        ));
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
        body = body.child(models);
        if self.demo {
            return body.child(tr(
                "演示模式禁用下载",
                "Downloads are disabled in demo mode",
            ));
        }
        let installed = info.installed;
        let engine = info.version;
        let usage = info.usage;
        let ready = info.ready;
        let note = match (ready, engine.is_some() || BUNDLED, installed) {
            (true, _, _) => tr("已安装", "Installed"),
            (_, true, true) if BUNDLED && engine.is_none() => {
                tr("可安装随附引擎", "Bundled engine available")
            }
            (_, true, _) => tr("需要下载模型", "Model download required"),
            (_, false, true) => tr("需要下载引擎", "Engine download required"),
            _ => tr("需要下载引擎和模型", "Engine and model download required"),
        };
        body = body.child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(note)
                .when_some(engine.clone(), |el, v| el.child(format!("v{v}")))
                .when(usage > 0, |el| {
                    el.child(secondary_label(
                        format!("{} {}", tr("已占用", "On disk"), size(usage)),
                        cx,
                    ))
                }),
        );
        if !ready && !(BUNDLED && installed && engine.is_none()) {
            let mb = if installed {
                0
            } else {
                m.size.div_ceil(1_000_000)
            } + if engine.is_some() || BUNDLED {
                0
            } else if m.id == "sensevoice" {
                18
            } else {
                3
            };
            body = body.child(secondary_label(
                format!("{} {mb} MB", tr("预计下载约", "Estimated download:")),
                cx,
            ));
        }
        let mut busy = false;
        let mut upgrade = false;
        if let Some(p) = self.voice.downloads.snapshot() {
            busy = p.pending();
            if p.model == m || busy {
                if p.model != m {
                    body = body.child(p.model.label);
                }
                upgrade = matches!(p.phase, Phase::Available(_));
                body = body.child(self.transfer_status(&p, w, cx));
            }
        }
        if !busy {
            let mut controls = row().flex_wrap().gap(px(5.));
            let confirm = self.voice.confirm;
            for (show, action, label) in [
                (
                    !ready || upgrade,
                    Action::Install,
                    if upgrade {
                        tr("更新引擎", "Update engine")
                    } else if BUNDLED && installed && engine.is_none() {
                        tr("安装随附引擎", "Install bundled engine")
                    } else {
                        tr("下载并安装", "Download and install")
                    },
                ),
                (
                    ready && !upgrade,
                    Action::Check,
                    tr("检查更新", "Check for updates"),
                ),
                (installed, Action::Remove, tr("删除模型", "Remove model")),
                (
                    usage > 0,
                    Action::Uninstall,
                    tr("卸载引擎和全部模型", "Uninstall engine and all its models"),
                ),
            ] {
                if !show {
                    continue;
                }
                let destructive = matches!(action, Action::Remove | Action::Uninstall);
                let variant = match action {
                    Action::Remove | Action::Uninstall => Variant::Danger,
                    Action::Install => Variant::Primary,
                    _ => Variant::Default,
                };
                controls =
                    controls.child(button_with(w, cx, label, variant).child(label).on_click(
                        click(cx, move |s, _, cx| {
                            if destructive {
                                s.voice.confirm = Some(action);
                                return;
                            }
                            s.voice.confirm = None;
                            s.voice.message = None;
                            s.voice
                                .downloads
                                .request(m, action, s.voice.settings(cx).mirror);
                        }),
                    ));
            }
            if info.folder {
                controls = controls.child(
                    button(w, cx, "voice-open")
                        .child(tr("打开目录", "Open folder"))
                        .on_click(click(cx, |s, _, cx| cx.open_with_system(&s.voice.dir))),
                );
            }
            body = body.child(controls);
            if let Some(action) = confirm {
                body = body.child(
                    row()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(if matches!(action, Action::Uninstall) {
                            tr(
                                "确认卸载此引擎及其所有模型？",
                                "Remove this engine and all its models?",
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
        body.child(field(tr("HTTPS 镜像前缀（可选）", "HTTPS mirror prefix (optional)"))
            .child(input(&self.voice.fields[4], cx))
            .child(description(tr("留空使用官方源。镜像前缀后会追加完整的原始 URL。", "Leave blank for official sources. The full source URL is appended to the prefix."), cx)))
    }
    pub(super) fn voice_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config;
        let mut body = column()
            .flex_none()
            .gap(px(12.))
            .text_size(type_size(13.))
            .child(section(tr("识别引擎", "Speech engine"), cx))
            .child(self.engine_tabs(w, cx));
        if config.cloud {
            body = body.child(secondary_label(
                tr(
                    "停止录音后，音频和词典将发送到以下地址。填写环境变量名，不要粘贴密钥。",
                    "Audio and vocabulary go to this endpoint after recording. Enter an environment variable name, not a secret.",
                ),
                cx,
            ));
            for (i, label) in [
                tr("转录接口完整地址", "Full transcription URL"),
                tr("模型", "Model"),
                tr("API 密钥环境变量", "API key environment variable"),
            ]
            .into_iter()
            .enumerate()
            {
                body = body.child(field(label).child(input(&self.voice.fields[i], cx)));
            }
        } else {
            body = body.child(self.local_settings(w, cx));
        }
        let hold = tr("输入框内长按空格说话", "Hold Space in the composer to talk");
        let refine = tr("使用当前模型润色", "Refine with current model");
        let shortcut = self
            .shortcuts
            .hint(e_frontend::key_mapping::Action::ToggleVoice);
        let notice = tr(
            "润色会将识别文本发送给当前模型，即使使用离线识别。仅已连接的 Pi 和 DSH WebSocket 支持；不可用时保留原文。使用系统默认麦克风，每次最多 2 分钟。",
            "Refinement sends text to the current model even with offline recognition. It requires a live Pi or DSH WebSocket session. Otherwise the original text is kept. Uses the default microphone, up to 2 minutes.",
        );
        let edit = button(w, cx, "voice-key")
            .child(format!("{}  {shortcut}", tr("编辑快捷键", "Edit shortcut")))
            .on_click(click(cx, |s, w, cx| {
                s.menu_index = 3;
                s.key_filter
                    .update(cx, |field, cx| field.set_value("toggle_voice", w, cx));
                w.focus(&s.focus, cx);
            }));
        body.when_some(self.voice.message.clone(), |el, m| {
            el.child(secondary_label(m, cx))
        })
        .child(section(tr("听写", "Dictation"), cx))
        .child(
            Toggle::new("voice-space", hold, config.hold_space).on_toggle(
                w,
                cx,
                click(cx, |s, _, _| {
                    s.voice.config.hold_space = !s.voice.config.hold_space;
                }),
            ),
        )
        .child(setting_row(tr("开始或停止听写", "Toggle dictation")).child(edit))
        .when(config.cloud || !config.sensevoice, |el| {
            el.child(
                field(tr(
                    "自定义词典（用逗号分隔）",
                    "Vocabulary (comma-separated)",
                ))
                .child(input(&self.voice.fields[3], cx)),
            )
        })
        .child(
            field(
                Toggle::new("voice-refine", refine, config.refine).on_toggle(
                    w,
                    cx,
                    click(cx, |s, _, _| {
                        s.voice.config.refine = !s.voice.config.refine;
                    }),
                ),
            )
            .child(description(notice, cx)),
        )
    }
}
