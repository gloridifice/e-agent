use super::*;
use crate::{
    correction::{DEADLINE, Error as CorrectionError},
    ui::dictation::correction_reply,
};

impl Desktop {
    pub(super) fn correction_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config.correction;
        let rules = tr("校正规则（可选）", "Correction rules (optional)");
        let key = tr("新的 DeepSeek API 密钥", "New DeepSeek API key");
        let busy = self.voice.correction_busy;
        let shown = self.voice.correction_worker.is_some();
        let label = tr("校正适配器", "Correction adapter");
        let picker = e_native_ui::components::input::select(
            &self.voice.correction_adapter,
            label,
            !shown,
            cx,
            |s| s,
        );
        let body = column()
            .flex_none()
            .gap(px(10.))
            .child(section(tr("识别后校正", "Dictation correction"), cx))
            .child(setting_row(label).child(div().w(rems(12.)).max_w_full().child(picker)));
        if !config.enabled {
            return body;
        }
        let mut body = body
            .child(description(tr(
                "即使使用离线识别，也会将识别文本、词典和自定义规则发送到 DeepSeek 官方 API，由 Flash 模型校正。不发送音频或附件，不需要 Agent。远程会话仅插入识别原文。",
                "DeepSeek Flash receives recognized text, vocabulary and custom rules via the official API, even with offline recognition. No audio, attachments or agent access. Remote chats use recognition only.",
            ), cx))
            .child(field(Toggle::new("voice-correction-context", tr("使用近期对话和草稿", "Include recent dialogue and draft"), config.use_context)
                    .on_toggle(w, cx, click(cx, |s, _, _| s.voice.config.correction.use_context = !s.voice.config.correction.use_context)))
                    .child(description(tr(
                        "校正时，将发送当前会话最近三轮内已完成的对话，以及光标附近的草稿，作为只读参考。不发送摘要、工具结果或推理。",
                        "While correcting, send finalized dialogue from the last three turns and draft text near the cursor as read-only reference. No summaries, tool output or reasoning.",
                    ), cx)))
            .child(field(rules).child(form_textarea(&self.voice.rules, cx, |editor| editor.aria_label(rules)
                    .context_menu(text_context(cx, self.voice.rules.clone())))));
        if !self.demo {
            body = body.child(field(key)
                .child(input(&self.voice.correction_key, cx, |i| i.aria_label(key)))
                .child(description(tr(
                    "密钥仅存于系统凭据库，优先于 DEEPSEEK_API_KEY 环境变量。移除已保存密钥后可使用环境变量。",
                    "The OS credential store takes precedence over DEEPSEEK_API_KEY. Remove the saved key to use the environment variable.",
                ), cx)));
        } else {
            body = body.child(description(
                tr(
                    "演示不会访问网络或系统凭据。",
                    "Fixtures never access the network or OS credentials.",
                ),
                cx,
            ));
        }
        let mut actions = row().flex_wrap().gap(px(8.));
        for (id, label, action) in [
            (
                "correction-save",
                tr("保存密钥", "Save key"),
                KeyAction::Save,
            ),
            (
                "correction-remove",
                tr("移除已保存密钥", "Remove saved key"),
                KeyAction::Remove,
            ),
            (
                "correction-check",
                tr("测试连接", "Test connection"),
                KeyAction::Check,
            ),
        ] {
            if self.demo && action != KeyAction::Check {
                continue;
            }
            if !shown || busy {
                actions =
                    actions.child(e_native_ui::components::action::disabled_button(cx, label));
            } else {
                actions = actions.child(
                    button_with(
                        w,
                        cx,
                        id,
                        if action == KeyAction::Remove {
                            Variant::Danger
                        } else {
                            Variant::Default
                        },
                    )
                    .child(label)
                    .on_click(click(cx, move |s, w, cx| {
                        s.correction_action(action, w, cx)
                    })),
                );
            }
        }
        body.child(actions.when_some(self.voice.correction_status, |el, label| el.child(secondary_label(label, cx))))
            .child(description(tr("连接测试只发送示例文本，不发送对话、草稿、词典或规则。", "The connection test sends only a built-in example, not your dialogue, draft, vocabulary or rules."), cx))
    }

    fn correction_action(&mut self, action: KeyAction, w: &mut Window, cx: &mut Cx) {
        if self.voice.correction_busy || (self.demo && action != KeyAction::Check) {
            return;
        }
        let Some(worker) = self.voice.correction_worker.as_ref() else {
            return;
        };
        let deadline = Instant::now() + DEADLINE;
        let result = match action {
            KeyAction::Check => worker.check(deadline),
            KeyAction::Save => {
                worker.save_key(self.voice.correction_key.read(cx).value().to_string())
            }
            KeyAction::Remove => worker.remove_key(),
        };
        if action == KeyAction::Save {
            w.focus(&self.focus, cx);
            self.voice.clear_key(w, cx);
        }
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.voice.correction_status = Some(correction_error(error));
                return;
            }
        };
        self.voice.correction_busy = true;
        self.voice.correction_status = Some(if action == KeyAction::Check {
            tr("正在测试连接…", "Testing connection…")
        } else {
            tr("正在更新系统凭据…", "Updating OS credentials…")
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = if action == KeyAction::Check {
                correction_reply(
                    result,
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now())),
                )
                .await
            } else {
                result
                    .recv()
                    .await
                    .unwrap_or(Err(CorrectionError::KeyStore))
            };
            let _ = view.update_in(cx, |s, _, cx| {
                s.voice.correction_busy = false;
                s.voice.correction_status =
                    Some(result.map_or_else(correction_error, |()| match action {
                        KeyAction::Check => tr("连接正常", "Connection verified"),
                        KeyAction::Save => tr("已存入系统凭据库", "Key saved in OS credentials"),
                        KeyAction::Remove => tr("已移除保存的密钥", "Saved key removed"),
                    }));
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyAction {
    Check,
    Save,
    Remove,
}

fn correction_error(error: CorrectionError) -> &'static str {
    match error {
        CorrectionError::MissingKey => tr(
            "请保存 DeepSeek 密钥或设置 DEEPSEEK_API_KEY。",
            "Save a DeepSeek key or set DEEPSEEK_API_KEY.",
        ),
        CorrectionError::InvalidKey => tr("密钥格式无效。", "The key format is invalid."),
        CorrectionError::KeyStore => tr("无法访问系统凭据库。", "Cannot access OS credentials."),
        CorrectionError::Busy => tr("校正服务暂不可用。", "Correction worker unavailable."),
        CorrectionError::Timeout => tr("连接测试超时。", "Connection test timed out."),
        CorrectionError::Connection => tr("无法连接 DeepSeek。", "Could not connect to DeepSeek."),
        CorrectionError::CredentialsRejected => {
            tr("DeepSeek 拒绝了此密钥。", "DeepSeek rejected the key.")
        }
        _ => tr(
            "DeepSeek 未返回有效的校正结果。",
            "DeepSeek did not return a valid correction.",
        ),
    }
}
