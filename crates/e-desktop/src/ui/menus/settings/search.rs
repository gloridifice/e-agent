use super::*;
use crate::i18n::{action_name, scope_name};

struct Hit {
    page: usize,
    label: String,
    group: Option<Group>,
    shortcut: Option<String>,
}

impl Desktop {
    pub(super) fn settings_search(&self, cx: &Cx) -> impl IntoElement {
        let filter = &self.settings_view.filter;
        search_field(filter, tr("搜索设置", "Search settings"), cx, |i| {
            i.context_menu(text_context(cx, filter.clone()))
        })
    }

    fn settings_hits(&self, query: &str) -> Vec<Hit> {
        let mut hits = Vec::new();
        let pages = pages();
        for (page, (_, title)) in pages.iter().enumerate() {
            if title.to_lowercase().contains(query) {
                hits.push(Hit {
                    page,
                    label: title.to_string(),
                    group: None,
                    shortcut: None,
                });
            }
        }
        for (page, group, zh, en) in [
            (GENERAL, None, "语言 · 初始设置", "Language · Initial setup"),
            (GENERAL, None, "隐私内容遮蔽", "Mask sensitive previews"),
            (GENERAL, None, "项目记忆", "Project memory"),
            (
                GENERAL,
                None,
                "粘贴 · 转为文本文件的阈值（字节）",
                "Paste · Text file threshold (bytes)",
            ),
            (GENERAL, None, "临时会话目录", "Temporary session directory"),
            (
                GENERAL,
                None,
                "工具权限 · 默认权限 · 审批",
                "Tool permissions · Default access · Approval",
            ),
            (
                GENERAL,
                Some(Group::Alerts),
                "通知 · 系统提示 · 声音 · 提示音 · 音量",
                "Notifications · System · Sound · Tone · Volume",
            ),
            (GENERAL, None, "服务", "Service"),
            (
                APPEARANCE,
                None,
                "外观 · 主题 · 深色 · 浅色",
                "Appearance · Theme · Ferra · Dark · Light",
            ),
            (
                APPEARANCE,
                Some(Group::Fonts),
                "常规字体 · 等宽字体 · 备用字体",
                "Regular font · Monospace · Fallback fonts",
            ),
            (
                APPEARANCE,
                Some(Group::Fonts),
                "缩放 · 全局 · 会话 · 预览 · 代码块",
                "Zoom · Global · Conversation · Preview · Code block",
            ),
            (
                APPEARANCE,
                Some(Group::Activity),
                "条目显示模式 · 标准 · 精简 · 显示操作图标 · 显示本轮文件变更（仅 Edit 类工具）",
                "Activity display · Standard · Compact · Show activity icons · Show file changes per turn (Edit tools only)",
            ),
            (
                APPEARANCE,
                None,
                "显示快捷键提示栏",
                "Show keyboard shortcut hints",
            ),
            (APPEARANCE, None, "减少动态效果", "Reduce motion"),
            (
                APPEARANCE,
                None,
                "工作区布局 · 左对齐会话 · 恢复默认布局",
                "Workspace layout · Left-align conversations · Reset layout",
            ),
            (
                ATTACHMENTS,
                None,
                "旋转附件卡片 · 水平对齐附件编号",
                "Rotate attachment cards · Align attachment badges",
            ),
            (ATTACHMENTS, None, "显示图片缩略图", "Image thumbnails"),
            (
                VOICE,
                Some(Group::Engine),
                "识别引擎 · 模型下载 · 镜像 · 云端 API · 转录接口 · 密钥环境变量",
                "Speech engine · Whisper · SenseVoice · Download · Mirror · Cloud API · Transcription URL · Key environment variable",
            ),
            (
                VOICE,
                None,
                "听写 · 长按空格说话 · 自定义词典",
                "Dictation · Hold Space · Vocabulary",
            ),
            (
                VOICE,
                Some(Group::Correction),
                "识别后校正 · 近期对话和草稿 · 规则 · 测试连接",
                "DeepSeek · Dictation correction · Recent dialogue and draft · Rules · Test connection",
            ),
            (
                TERMINAL,
                Some(Group::Shell),
                "默认 Shell · 自定义 · 可执行文件路径 · 启动参数",
                "Default shell · Custom · Executable path · Arguments",
            ),
            (
                PROMPTS,
                Some(Group::Prompts),
                "自定义提示词 · 通用提示词 · 桌面端提示词",
                "Custom prompts · Common prompt · Desktop prompt",
            ),
            (
                PROMPTS,
                Some(Group::Prompts),
                "内置提示词 · 子代理指导 · 后台工具指导 · 图表指导",
                "Built-in guidance · Subagents · Background tools · Charts",
            ),
            (
                UPDATES,
                None,
                "当前构建 · 安装来源 · 检查更新 · 查看发布版本",
                "Current build · Installed via · Check for updates · View releases",
            ),
        ] {
            let localized = tr(zh, en);
            if format!("{localized} {zh} {en}")
                .to_lowercase()
                .contains(query)
            {
                hits.push(Hit {
                    page,
                    label: localized.into(),
                    group,
                    shortcut: None,
                });
            }
        }
        for agent in BackendId::ALL {
            if !agent.available_for_selection() {
                continue;
            }
            if agent.display_name().to_lowercase().contains(query) || agent.name().contains(query) {
                hits.push(Hit {
                    page: AGENTS,
                    label: agent.display_name().into(),
                    group: None,
                    shortcut: None,
                });
            }
        }
        for (scope, action) in self.shortcuts.draft.entries() {
            let name = format!(
                "{} · {}  {}",
                scope_name(scope),
                action_name(action),
                self.shortcuts.draft.label(scope, action)
            );
            let key = format!("{}.{}", scope.name(), action.name());
            if name.to_lowercase().contains(query) || key.contains(query) {
                hits.push(Hit {
                    page: KEYS,
                    label: name,
                    group: None,
                    shortcut: Some(key),
                });
            }
        }
        hits
    }

    fn open_hit(&mut self, hit: &Hit, w: &mut Window, cx: &mut Cx) {
        w.focus(&self.focus, cx);
        self.select_settings_page(hit.page, w, cx);
        if let Some(group) = hit.group {
            self.settings_view.collapsed.remove(&group);
        }
        if hit.page == KEYS {
            self.key_filter.update(cx, |field, cx| {
                field.set_value(hit.shortcut.clone().unwrap_or_default(), w, cx)
            });
        }
    }

    pub(super) fn search_results(&self, query: &str, cx: &Cx) -> impl IntoElement {
        let hits = self.settings_hits(query);
        let colors = theme::colors(cx);
        let pages = pages();
        let mut list = column()
            .id("settings-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.settings_view.results);
        if hits.is_empty() {
            list = list.child(secondary_label(
                tr("未找到匹配的设置", "No matching settings"),
                cx,
            ));
        }
        let count = hits.len();
        for (index, hit) in hits.into_iter().enumerate() {
            let (icon, parent) = pages[hit.page];
            let entry = row()
                .id(("setting-hit", index))
                .flex_none()
                .cursor_pointer()
                .rounded(px(theme::radius(cx).md.into()))
                .px(surface::INSET)
                .min_h(surface::ROW_HEIGHT)
                .gap(px(12.))
                .when(index == self.settings_view.cursor, |el| {
                    el.bg(rgb(colors.accent).opacity(0.13))
                })
                .hover(|s| s.bg(rgb(colors.hover)))
                .child(
                    surface::leading(
                        setting_icon(icon),
                        column()
                            .gap(px(3.))
                            .child(hit.label.clone())
                            .when(hit.label != parent, |el| el.child(description(parent, cx))),
                    )
                    .flex_1(),
                )
                .child(glyph(Glyph::ChevronRight, 14.))
                .on_click(click(cx, move |s, w, cx| s.open_hit(&hit, w, cx)));
            list = list.child(
                surface::group_item(index == 0, index + 1 == count, surface::label_inset(), cx)
                    .child(entry),
            );
        }
        list
    }

    pub(in crate::ui::menus) fn settings_search_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let filter = self.settings_view.filter.read(cx);
        let query = filter.value().trim().to_lowercase();
        if query.is_empty() {
            if !filter.focus_handle(cx).is_focused(w) {
                return false;
            }
            match e.keystroke.key.as_str() {
                "escape" if !e.is_held && !e.keystroke.modifiers.modified() => {
                    self.dismiss_menu(w, cx);
                    cx.stop_propagation();
                    w.prevent_default();
                    cx.notify();
                }
                "tab" | "down" | "up" => {
                    w.focus(&self.focus, cx);
                    return false;
                }
                _ => {}
            }
            return true;
        }
        if e.keystroke.modifiers.modified()
            || !matches!(e.keystroke.key.as_str(), "up" | "down" | "enter" | "escape")
        {
            return true;
        }
        let hits = self.settings_hits(&query);
        let cursor = self.settings_view.cursor.min(hits.len().saturating_sub(1));
        match e.keystroke.key.as_str() {
            "escape" if !e.is_held => {
                self.settings_view.clear_search(w, cx);
                w.focus(&self.focus, cx);
            }
            "enter" if !e.is_held && !hits.is_empty() => self.open_hit(&hits[cursor], w, cx),
            "up" | "down" if !hits.is_empty() => {
                let delta = if e.keystroke.key == "up" {
                    hits.len() - 1
                } else {
                    1
                };
                self.settings_view.cursor = (cursor + delta) % hits.len();
                self.settings_view
                    .results
                    .scroll_to_item(self.settings_view.cursor);
            }
            _ => return true,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
        true
    }
}
