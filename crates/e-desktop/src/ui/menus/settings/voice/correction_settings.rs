use super::*;
use crate::{
    correction::{DEADLINE, Error as CorrectionError},
    ui::dictation::correction_reply,
};

impl Desktop {
    pub(super) fn correction_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let config = &self.voice.config.correction;
        let rules = tr("校正规则（可选）", "Correction rules (optional)");
        let key = tr("新的 DeepSeek API 密钥", "New DeepSeek API key");
        let busy = self.voice.correction_busy;
        let shown = self.voice.correction_worker.is_some();
        let (icon, title) = Group::Correction.heading();
        let picker = e_native_ui::components::input::select(
            &self.voice.correction_adapter,
            title,
            !shown,
            cx,
            |s| s,
        );
        let picker = div().w(rems(12.)).max_w_full().child(picker);
        if !config.enabled {
            return property(label(icon, title), picker, narrow, cx);
        }
        let help = tr(
            "即使离线识别，也会将识别文本、词典和规则发给 DeepSeek Flash。不发送音频或附件。远程会话只插入原文。",
            "DeepSeek Flash receives recognized text, vocabulary and rules even after offline recognition. No audio or attachments. Remote chats use recognition only.",
        );
        let page = surface::list().child(self.settings_view.parent(
            Group::Correction,
            Some(help),
            picker,
            narrow,
            cx,
        ));
        if !self.settings_view.expanded(Group::Correction) {
            return page;
        }
        let context_help = tr(
            "发送最近三轮已完成的对话和光标附近的草稿作为参考，不含摘要、工具结果或推理。",
            "Send the last three completed turns and nearby draft text. No summaries, tool output or reasoning.",
        );
        let context = toggle(
            "voice-correction-context",
            Glyph::FileText,
            tr("使用近期对话和草稿", "Include recent dialogue and draft"),
            Some(context_help),
            config.use_context,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, _| {
                s.voice.config.correction.use_context = !s.voice.config.correction.use_context;
            }),
        );
        let editor = form_textarea(&self.voice.rules, cx, |editor| {
            editor
                .aria_label(rules)
                .context_menu(text_context(cx, self.voice.rules.clone()))
        });
        let rules = property_row(
            label(Glyph::FileText, rules),
            div().w(rems(21.)).max_w_full().child(editor),
            narrow,
        );
        let mut rows = vec![context.into_any_element(), rules.into_any_element()];
        if !self.demo {
            let help = tr(
                "密钥仅存于系统凭据库，优先于 DEEPSEEK_API_KEY 环境变量。移除已保存密钥后可使用环境变量。",
                "The OS credential store takes precedence over DEEPSEEK_API_KEY. Remove the saved key to use the environment variable.",
            );
            let secret = input(&self.voice.correction_key, cx, |i| i.aria_label(key));
            rows.push(
                property_row(
                    explained(Glyph::Lock, key, help, cx),
                    div().w(rems(21.)).max_w_full().child(secret),
                    narrow,
                )
                .into_any_element(),
            );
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
        let status = self.voice.correction_status.unwrap_or_else(|| {
            if self.demo {
                tr("演示不访问网络或系统凭据。连接测试只使用示例文本，不发送对话、草稿、词典或规则。",
                    "Demo mode uses sample text only. No network or credential access.")
            } else {
                tr("连接测试只发送示例文本，不发送对话、草稿、词典或规则。",
                    "The connection test sends only a built-in example, not your dialogue, draft, vocabulary or rules.")
            }
        });
        page.child(branch(
            grouped(rows, cx).child(actions.child(description(status, cx))),
            cx,
        ))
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
