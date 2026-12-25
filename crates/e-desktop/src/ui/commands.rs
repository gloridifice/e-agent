use super::completion::{Source, Suggestion};
use super::*;
use crate::i18n::tr;
use crate::port::Item;

pub(super) const QUIT: [&str; 3] = ["/quit", "/q", "/exit"];
const LOCAL: &[(&str, &str, &str)] = &[
    ("/help", "打开帮助", "Open help"),
    ("/settings", "打开设置", "Open settings"),
    (
        "/permissions",
        "切换会话工具权限",
        "Change session tool permissions",
    ),
    ("/new", "在当前项目新建会话", "New session in this project"),
    ("/resume", "搜索会话", "Search sessions"),
    (
        "/history",
        "打开会话使用统计",
        "Open conversation usage statistics",
    ),
    ("/model", "选择模型", "Choose a model"),
    ("/effort", "选择推理强度", "Choose reasoning effort"),
    (
        "/copy",
        "复制最近完成的回复",
        "Copy the last completed reply",
    ),
];

fn is_local(name: &str) -> bool {
    QUIT.contains(&name) || LOCAL.iter().any(|&(value, ..)| value == name)
}

impl Desktop {
    pub(crate) fn known_command(&self, k: Key, line: &str, name: &str) -> bool {
        let chat = &self.chats[&k];
        is_local(name)
            || name == "/btw"
            || chat.session.directory.as_ref().is_some_and(|directory| {
                name == "/compact"
                    || (chat.session.info.route.backend.compaction()
                        == e_runtime::CompactionKind::NativeWithOptions
                        && (name == "/reload" || directory.recognizes_invocation(line)))
            })
    }

    pub(super) fn suggestions(&self, k: Key) -> Vec<Suggestion> {
        let mut rows: Vec<_> = LOCAL
            .iter()
            .map(|&(value, zh, en)| Suggestion::new(Source::Local, value, tr(zh, en)))
            .collect();
        rows.push(Suggestion::new(
            Source::Local,
            "/btw",
            tr(
                "旁问：提示仅查看，不强制只读",
                "Ask on the side · inspect-only guidance, not enforced",
            ),
        ));
        let close = if self.chats.get(&k).is_some_and(|c| c.session.info.temporary) {
            tr(
                "关闭标签页，空闲时删除临时会话及工作区",
                "Close tab and delete the temporary session and workspace if idle",
            )
        } else {
            tr(
                "关闭标签页，空闲时隐藏会话",
                "Close tab and hide the conversation if idle",
            )
        };
        rows.push(Suggestion::new(Source::Local, QUIT[0], close));
        if let Some(directory) = self
            .chats
            .get(&k)
            .and_then(|chat| chat.session.directory.as_ref())
        {
            let kind = self.chats[&k].session.info.route.backend.compaction();
            if kind != e_runtime::CompactionKind::NativeWithOptions {
                let detail = if kind == e_runtime::CompactionKind::LocalHandoff {
                    tr(
                        "本地压缩，下次发送时启用新上下文",
                        "Compact locally; start fresh on the next send",
                    )
                } else {
                    tr("原生压缩上下文", "Compact native context")
                };
                rows.push(Suggestion::new(Source::Native, "/compact", detail));
                return rows;
            }
            rows.push(Suggestion::new(
                Source::Native,
                "/compact",
                tr(
                    "压缩上下文，可附加说明、set-model 或 unset-model",
                    "Compact context with optional instructions, set-model or unset-model",
                ),
            ));
            rows.push(Suggestion::new(
                Source::Native,
                "/reload",
                tr("重新加载 Pi 资源", "Reload Pi resources"),
            ));
            for command in directory.extensions() {
                let value = format!("/{}", command.name);
                if is_local(&value) {
                    continue;
                }
                let mut detail = command.description.clone();
                if let Some(hint) = command.input_hint.as_deref().filter(|s| !s.is_empty()) {
                    if !detail.is_empty() {
                        detail.push_str(" · ");
                    }
                    detail.push_str(hint);
                }
                rows.push(Suggestion::new(Source::Extension, value, detail));
            }
            rows.extend(directory.skills.iter().map(|skill| {
                Suggestion::new(
                    Source::Skill,
                    format!("/skill:{}", skill.name),
                    skill.description.clone(),
                )
            }));
        }
        rows
    }

    pub(crate) fn local_command(
        &mut self,
        k: Key,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(name) = text.split_whitespace().next() else {
            return false;
        };
        if !is_local(name) {
            return false;
        }
        if text.trim() != name {
            self.input_error(
                k,
                format!("{name} {}", tr("不接受参数", "does not accept arguments")),
            );
            return true;
        }
        let chat = self.chats.get_mut(&k).unwrap();
        if name == "/history" && chat.remote.is_some() {
            self.input_error(
                k,
                tr(
                    "会话使用统计仅适用于本地会话",
                    "Usage statistics are only available for local conversations",
                ),
            );
            return true;
        }
        chat.set_feedback(None);
        match name {
            _ if QUIT.contains(&name) => {
                self.close_shortcut(k, w, cx);
                if self.is_open_chat(k) && self.menu.is_none() {
                    return true;
                }
            }
            "/help" => self.popup(Menu::Help, w, cx),
            "/settings" => self.popup(Menu::Settings, w, cx),
            "/permissions" => {
                if chat.session.controller && chat.session.connected {
                    self.open_picker(Menu::Permissions(k), w, cx);
                } else {
                    self.input_error(
                        k,
                        tr(
                            "请先取得会话控制权",
                            "Take control of the conversation first",
                        ),
                    );
                    return true;
                }
            }
            "/history" => self.open_statistics(Some(k), w, cx),
            "/model" => self.open_picker(Menu::Models(k), w, cx),
            "/effort" => self.open_picker(Menu::Effort(k), w, cx),
            "/resume" => {
                self.activate(0, None, w, cx);
                cx.focus_view(&self.search, w);
            }
            "/new" => {
                if !self.new_from_tab(k, w, cx) || !self.chats.contains_key(&k) {
                    return true;
                }
            }
            "/copy" => {
                let Some(Item::Answer(answer)) = chat
                    .transcript
                    .last_answer
                    .and_then(|t| chat.transcript.index.resolve(t))
                    .and_then(|i| chat.transcript.items.get(i))
                else {
                    self.input_error(
                        k,
                        tr("没有已完成的回复可复制", "No completed reply to copy"),
                    );
                    return true;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(answer.text.clone()));
            }
            _ => unreachable!(),
        }
        if let Some(chat) = self.chats.get_mut(&k)
            && let Some(edit) = &chat.composer.editor
            && edit.read(cx).value().as_ref() == text
        {
            chat.composer
                .input_history
                .record(edit.read(cx), &chat.composer.attachments);
            edit.update(cx, |e, cx| e.set_value("", w, cx));
        }
        true
    }
}
