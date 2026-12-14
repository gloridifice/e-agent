use super::*;
use crate::voice::MODELS;

impl Desktop {
    pub(super) fn voice_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let config = &self.voice.config;
        let mut modes = row().gap(px(8.));
        for (cloud, label) in [
            (false, tr("本地离线", "On device")),
            (true, tr("云端服务", "Cloud")),
        ] {
            modes = modes.child(
                button(w, cx, label)
                    .bg(rgb(c.panel))
                    .gap(px(6.))
                    .when(config.cloud == cloud, |b| b.child(glyph(Glyph::Check, 14.)))
                    .child(label)
                    .on_click(click(cx, move |s, _, _| {
                        s.voice.config.cloud = cloud;
                        s.voice.message = None;
                    })),
            );
        }
        let mut body = column()
            .gap(px(12.))
            .text_size(type_size(13.))
            .child(section(tr("识别方式", "Recognition"), cx))
            .child(modes);
        if config.cloud {
            let notice = tr(
                "停止录音后，音频和词典将发送到以下地址。填写环境变量名，不要粘贴密钥。",
                "Audio and vocabulary go to this endpoint after recording. Enter an environment variable name, not a secret.",
            );
            body = body.child(div().text_color(rgb(c.text_secondary)).child(notice));
            for (i, label) in [
                tr("转录接口完整地址", "Full transcription URL"),
                tr("模型", "Model"),
                tr("API 密钥环境变量", "API key environment variable"),
            ]
            .into_iter()
            .enumerate()
            {
                body = body.child(
                    column()
                        .gap(px(4.))
                        .child(label)
                        .child(Input::new(&self.voice.fields[i])),
                );
            }
        } else {
            body = body.child(div().text_color(rgb(c.text_secondary)).child(tr(
                "多语言模型 · 使用 CPU · 首次下载后可离线听写。模型来自 Hugging Face。",
                "Multilingual CPU models from Hugging Face. Dictate offline after downloading.",
            )));
            for (index, model) in MODELS.iter().enumerate() {
                let selected = config.model == model.id;
                let mut line = row().gap(px(8.)).child(div().flex_1().child(model.label));
                if !self.demo && model.installed(&self.voice.dir) {
                    line = line
                        .child(
                            button(w, cx, ("select-model", index))
                                .child(if selected {
                                    tr("已选择", "Selected")
                                } else {
                                    tr("选择", "Select")
                                })
                                .on_click(click(cx, move |s, _, _| {
                                    s.voice.config.model = model.id.into();
                                    s.voice.message = None;
                                })),
                        )
                        .child(
                            button(w, cx, ("remove-model", index))
                                .child(tr("删除", "Remove"))
                                .on_click(click(cx, move |s, _, _| {
                                    if let Err(error) = model.remove(&s.voice.dir) {
                                        s.voice.message = Some(error.to_string());
                                    } else if s.voice.config.model == model.id {
                                        s.voice.config.model.clear();
                                    }
                                })),
                        );
                } else if let Some((id, _, percent)) = &self.voice.download {
                    if *id == model.id {
                        line = line.child(format!("{percent}%")).child(
                            button(w, cx, "cancel-download")
                                .child(tr("取消", "Cancel"))
                                .on_click(click(cx, |s, _, _| {
                                    s.voice.download = None;
                                })),
                        );
                    }
                } else if !self.demo {
                    line = line.child(
                        button(w, cx, ("download-model", index))
                            .gap(px(5.))
                            .child(glyph(Glyph::Download, 14.))
                            .child(tr("下载并使用", "Download and use"))
                            .on_click(click(cx, move |s, w, cx| s.download_voice(model, w, cx))),
                    );
                }
                body = body.child(line);
            }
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
            el.child(div().text_color(rgb(c.text_secondary)).child(m))
        })
        .child(section(tr("听写", "Dictation"), cx))
        .child(row().justify_between().child(hold).child(
            toggle("voice-space", hold, config.hold_space, w, cx).on_click(click(cx, |s, _, _| {
                s.voice.config.hold_space = !s.voice.config.hold_space;
            })),
        ))
        .child(
            row()
                .justify_between()
                .child(tr("开始或停止听写", "Toggle dictation"))
                .child(edit),
        )
        .child(
            column()
                .gap(px(4.))
                .child(tr(
                    "自定义词典（用逗号分隔）",
                    "Vocabulary (comma-separated)",
                ))
                .child(Input::new(&self.voice.fields[3])),
        )
        .child(row().justify_between().child(refine).child(
            toggle("voice-refine", refine, config.refine, w, cx).on_click(click(cx, |s, _, _| {
                s.voice.config.refine = !s.voice.config.refine;
            })),
        ))
        .child(div().text_color(rgb(c.text_secondary)).child(notice))
    }
}
