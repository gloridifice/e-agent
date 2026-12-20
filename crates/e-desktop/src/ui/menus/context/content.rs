use super::*;
use crate::{content, port::transcript::Source};
use base::{TextSelection, TextSelectionScopeId};

impl Desktop {
    pub(in crate::ui) fn copy_selection(
        &self,
        pane: TextSelectionScopeId,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Vec<Entry> {
        let mut rows = Vec::new();
        if self.selection_owner == Some(pane) && TextSelection::has_selection(w, cx) {
            let selection = TextSelection::selected_text(w, cx).trim().to_owned();
            if !selection.is_empty() {
                rows.push(
                    Entry::copy(tr("复制", "Copy"), selection)
                        .icon(Glyph::Copy)
                        .keys(primary_key!("C")),
                );
            }
        }
        rows
    }

    pub(crate) fn message_context(
        &mut self,
        key: Key,
        label: &'static str,
        body: SharedString,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(chat) = self.chats.get(&key) else {
            return;
        };
        if self.context_menu.is_some() {
            return;
        }
        let mut rows = self.copy_selection(chat.viewport.transcript_scope, w, cx);
        if let Some((icon, name, text)) = e_native_ui::components::copy::take_block_target(cx) {
            rows.push(Entry::copy(name, text).icon(icon));
        }
        let whole = Entry::copy(label, body);
        rows.push(if rows.is_empty() {
            whole.icon(Glyph::Copy)
        } else {
            whole
        });
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn preview_context(
        &mut self,
        key: Key,
        source: Source,
        path: Option<String>,
        remote: Option<content::RemoteCopy>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(chat) = self.chats.get(&key) else {
            return;
        };
        let Some(i) = chat.transcript.index.current(source) else {
            return;
        };
        let protected = content::protected(&chat.transcript.items[i]);
        if self.mask_sensitive_previews
            && protected
            && (!chat.preview.sensitive_revealed || chat.selected_index() != Some(i))
        {
            return;
        }
        let mut rows = self.copy_selection(chat.preview.preview_scope, w, cx);
        if let Some(path) = path {
            rows.push(Entry::copy(tr("复制路径", "Copy path"), path).icon(Glyph::Copy));
        } else if chat.remote.is_none()
            || remote.is_some()
            || !matches!(chat.transcript.items[i], crate::port::Item::Tool { .. })
        {
            rows.push(
                Entry::new(tr("复制原文", "Copy original text"), move |s, _, cx| {
                    if let Some(chat) = s.chats.get(&key) {
                        content::copy(chat, source, remote.as_ref(), cx);
                    }
                })
                .icon(Glyph::FileText),
            );
        }
        self.open_context(rows, w, cx);
        if protected && let Some(menu) = &mut self.context_menu {
            menu.protected_preview = Some((key, source));
        }
    }
}
