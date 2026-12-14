use super::*;
use crate::port::{Item, Suggestion};

const LOCAL: &[(&str, &str)] = &[
    ("/help", "打开帮助"),
    ("/settings", "打开设置"),
    ("/new", "在当前项目新建会话"),
    ("/resume", "搜索会话"),
    ("/model", "选择模型"),
    ("/effort", "选择推理强度"),
    ("/copy", "复制最近完成的回复"),
];

impl Desktop {
    pub(crate) fn suggestions(&self, k: Key) -> Vec<Suggestion> {
        let mut rows: Vec<_> = LOCAL
            .iter()
            .map(|&(value, description)| Suggestion {
                value: value.into(),
                description: description.into(),
                skill: false,
            })
            .collect();
        if let Some(directory) = self.chats.get(&k).and_then(|chat| chat.directory.as_ref()) {
            rows.extend(
                directory
                    .suggestions()
                    .filter(|row| !LOCAL.iter().any(|&(value, _)| value == row.value)),
            );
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
        if !LOCAL.iter().any(|&(value, _)| value == name) {
            return false;
        }
        let chat = self.chats.get_mut(&k).unwrap();
        if text.trim() != name {
            chat.error = Some(format!("{name} 不接受参数"));
            return true;
        }
        chat.error = None;
        match name {
            "/help" => self.popup(Menu::Help, w, cx),
            "/settings" => self.popup(Menu::Settings, w, cx),
            "/model" => self.open_picker(Menu::Models(k), w, cx),
            "/effort" => self.open_picker(Menu::Effort(k), w, cx),
            "/resume" => {
                self.activate(0, None, w, cx);
                cx.focus_view(&self.search, w);
            }
            "/new" => {
                let cwd = chat.info.cwd.clone();
                let route = chat.route().clone();
                let previous = self.current;
                self.create_with_route(cwd, None, route, w, cx);
                if previous == self.current {
                    return true;
                }
            }
            "/copy" => {
                let Some(Item::Answer(answer)) = chat.last_answer.and_then(|i| chat.items.get(i))
                else {
                    chat.error = Some("没有已完成的回复可复制".into());
                    return true;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()));
            }
            _ => unreachable!(),
        }
        if let Some(edit) = &self.chats[&k].editor
            && edit.read(cx).value().as_ref() == text
        {
            edit.update(cx, |e, cx| e.set_value("", w, cx));
        }
        true
    }
}
