use super::*;
use crate::i18n::tr;
use crate::port::{Item, Suggestion};

const QUIT: [&str; 3] = ["/quit", "/q", "/exit"];
const LOCAL: &[(&str, &str, &str)] = &[
    ("/help", "打开帮助", "Open help"),
    ("/settings", "打开设置", "Open settings"),
    ("/new", "在当前项目新建会话", "New session in this project"),
    ("/resume", "搜索会话", "Search sessions"),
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
    pub(crate) fn suggestions(&self, k: Key) -> Vec<Suggestion> {
        let mut rows: Vec<_> = LOCAL
            .iter()
            .map(|&(value, zh, en)| Suggestion {
                value: value.into(),
                description: tr(zh, en).into(),
                skill: false,
            })
            .collect();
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
        rows.extend(QUIT.map(|value| Suggestion {
            value: value.into(),
            description: close.into(),
            skill: false,
        }));
        if let Some(directory) = self
            .chats
            .get(&k)
            .and_then(|chat| chat.session.directory.as_ref())
        {
            rows.extend(directory.suggestions().filter(|row| !is_local(&row.value)));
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
        let chat = self.chats.get_mut(&k).unwrap();
        if text.trim() != name {
            chat.session.error = Some(format!(
                "{name} {}",
                tr("不接受参数", "does not accept arguments")
            ));
            return true;
        }
        if QUIT.contains(&name) && chat.blocks_shortcuts() {
            return true;
        }
        chat.session.error = None;
        match name {
            _ if QUIT.contains(&name) => {
                self.close_shortcut(k, w, cx);
                if self.is_open_chat(k) && self.menu.is_none() {
                    return true;
                }
            }
            "/help" => self.popup(Menu::Help, w, cx),
            "/settings" => self.popup(Menu::Settings, w, cx),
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
                    chat.session.error =
                        Some(tr("没有已完成的回复可复制", "No completed reply to copy").into());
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
