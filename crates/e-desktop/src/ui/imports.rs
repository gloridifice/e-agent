use super::*;
use crate::attachments::File;
use e_runtime::temp_paste;
use std::{io::Cursor, path::PathBuf, sync::Arc};

impl Desktop {
    pub(crate) fn paste_attachment(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        let Some(editor) = self
            .chats
            .get(&k)
            .and_then(|chat| chat.input_editor())
            .cloned()
        else {
            return;
        };
        let field = editor.read(cx);
        if !field.has_selection_focus(w, cx) || !field.is_editable() {
            return;
        }
        let draft = field.value();
        let command = draft.trim_start().starts_with('/');
        let leading = draft[..field.selected_range().start].trim().is_empty();
        let Some(item) = cx.read_from_clipboard() else {
            self.paste_error(k, cx);
            return;
        };
        if let Some(paths) = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            _ => None,
        }) {
            self.import_paths(k, paths, w, cx);
            return;
        }
        let remote = self.remote_workspace(k).is_some();
        let text = item.text();
        for entry in item.into_entries() {
            if let ClipboardEntry::Image(image) = entry {
                self.import_file(k, w, cx, move || import_image(image.bytes, remote));
                return;
            }
        }
        let Some(text) = text else { return };
        let threshold = self.paste_file_bytes;
        let starts_command = leading
            && text
                .trim_start()
                .strip_prefix('/')
                .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_alphabetic()));
        if threshold != 0 && !command && !starts_command {
            let Some(raw) = source_text(&text, threshold, cx) else {
                self.paste_error(k, cx);
                return;
            };
            if raw.len() > threshold {
                let raw = raw.into_owned();
                self.import_file(k, w, cx, move || {
                    let lines = Some(raw.lines().count());
                    if remote {
                        File::paste(raw.into_bytes(), lines)
                    } else {
                        File::inspect(temp_paste::save_text(&raw)?, lines)
                    }
                });
                return;
            }
        }
        editor.update(cx, |field, cx| field.replace(text, w, cx));
    }

    fn paste_error(&mut self, k: Key, cx: &mut Cx) {
        if let Some(chat) = self.chats.get_mut(&k) {
            chat.session.error = Some(
                tr(
                    "无法读取剪贴板，请重新粘贴",
                    "Cannot read clipboard. Try pasting again.",
                )
                .into(),
            );
            cx.notify();
        }
    }

    pub(crate) fn import_paths(
        &mut self,
        k: Key,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        for path in paths {
            if !self.import_file(k, w, cx, move || File::inspect(path, None)) {
                break;
            }
        }
    }

    fn import_file(
        &mut self,
        k: Key,
        w: &mut Window,
        cx: &mut Cx,
        load: impl FnOnce() -> Result<Arc<File>, String> + Send + 'static,
    ) -> bool {
        let Some(id) = self.reserve_attachment(k, w, cx) else {
            return false;
        };
        let job = cx.background_spawn(async move { load() });
        cx.spawn_in(w, async move |view, cx| {
            let result = job
                .await
                .map_err(|error| format!("{}: {error}", tr("添加附件失败", "Cannot attach file")));
            let _ = view.update_in(cx, |s, w, cx| s.finish_attachment(k, id, result, w, cx));
        })
        .detach();
        true
    }
}

fn source_text<'a>(
    text: &'a str,
    _threshold: usize,
    _cx: &App,
) -> Option<std::borrow::Cow<'a, str>> {
    // GPUI folds CRLF on Windows. Recover the original only when it could become a file.
    #[cfg(windows)]
    if !_cx.has_global::<crate::hidden::Hidden>()
        && text.len() * 2 > _threshold
        && text.contains('\n')
    {
        let raw = arboard::Clipboard::new().ok()?.get_text().ok()?;
        return (raw.replace("\r\n", "\n") == text).then(|| raw.into());
    }
    Some(text.into())
}

fn import_image(bytes: Vec<u8>, remote: bool) -> Result<Arc<File>, String> {
    let image = images::decode_clipboard(&bytes).ok_or_else(|| {
        tr(
            "剪贴板图片过大或格式不支持",
            "Clipboard image is too large or unsupported.",
        )
        .to_owned()
    })?;
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    if remote {
        File::paste(png.into_inner(), None)
    } else {
        File::inspect(temp_paste::save_png(png.get_ref())?, None)
    }
}
