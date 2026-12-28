use super::*;
use crate::{
    attachments::{self, File},
    desktop::{Chat, Desktop},
    port::Key,
};
use base::{MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use markdown::mdast::{Link, Node};
use std::{collections::HashMap, path::Component};

mod status;
#[cfg(test)]
mod tests;
pub(crate) use status::StatusFiles;

const MAX_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Document {
    root: PathBuf,
    relative: PathBuf,
    pub file: Arc<File>,
}

fn project_file(root: &Path, relative: &Path) -> Option<Arc<File>> {
    let mut path = root.to_owned();
    // Reject redirects before following them, including junctions to network shares.
    for component in relative.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) => path.push(name),
            _ => return None,
        }
        let metadata = path.symlink_metadata().ok()?;
        if metadata.is_symlink() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return None;
            }
        }
    }
    let root = root.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    if !path.starts_with(&root) {
        return None;
    }
    let Target::File(path) = target::classify_canonical(path)? else {
        return None;
    };
    File::inspect(path, None).ok()
}

impl Document {
    fn resolve(root: &Path, url: &str) -> Option<Self> {
        if !root.is_absolute()
            || root.parent().is_none()
            || url.len() > 4096
            || url.contains([':', '#', '?', '\\'])
        {
            return None;
        }
        #[cfg(windows)]
        if !matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        {
            return None;
        }
        let relative = target::local_path(url)?;
        if relative.is_absolute() || relative.to_str()?.contains([':', '\\']) {
            return None;
        }
        let file = project_file(root, &relative)?;
        Some(Self {
            root: root.to_owned(),
            relative,
            file,
        })
    }

    pub(crate) fn recheck(&self) -> Option<PathBuf> {
        let current = project_file(&self.root, &self.relative)?;
        (current.path == self.file.path && current.bytes == self.file.bytes)
            .then(|| current.path.clone())
    }

    pub(crate) fn within_preview_limit(&self) -> bool {
        self.file.bytes <= MAX_PREVIEW_BYTES
    }

    // Revalidate on the worker, then give the existing attachment UI only bounded
    // bytes. Neither the viewer nor the preview menu should reopen a delayed path.
    pub(crate) fn read(&self) -> Option<Arc<File>> {
        if !self.within_preview_limit() || !self.file.supports_preview() {
            return None;
        }
        let path = self.recheck()?;
        let data = e_runtime::transcript_image::load(
            &self.root,
            path.to_str()?,
            self.file.bytes as usize,
        )?;
        if data.len() as u64 != self.file.bytes || self.recheck()? != path {
            return None;
        }
        Some(Arc::new(File {
            path,
            clipboard: Some(data.into()),
            bytes: self.file.bytes,
            lines: None,
            image: self.file.image,
        }))
    }
}

fn markers(node: &Node) -> Option<impl Iterator<Item = &Link>> {
    let Node::Paragraph(paragraph) = node else {
        return None;
    };
    let nodes = &paragraph.children;
    if !matches!(nodes.first(), Some(Node::Link(_)))
        || !matches!(nodes.last(), Some(Node::Link(_)))
        || !nodes.iter().all(|node| match node {
            Node::Link(link) => link.title.as_deref() == Some("attachment"),
            Node::Text(text) => text.value.trim().is_empty(),
            Node::Break(_) => true,
            _ => false,
        })
    {
        return None;
    }
    Some(nodes.iter().filter_map(|node| match node {
        Node::Link(link) => Some(link),
        _ => None,
    }))
}

// Resolve only original Markdown, never a gallery fallback or an icon's display
// syntax. The exact source span stays unchanged when nearby decorations shift it.
type Files = HashMap<String, Document>;

#[derive(Default)]
struct Delivery {
    files: Files,
    display: Option<SharedString>,
}

fn resolve_files(body: &str, root: &Path) -> Delivery {
    let mut files = Files::new();
    let display = visit_files(body, root, |source, file| {
        files.insert(source.to_owned(), file);
    });
    Delivery { files, display }
}

fn visit_files(
    body: &str,
    root: &Path,
    mut deliver: impl FnMut(&str, Document),
) -> Option<SharedString> {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    let Ok(Node::Root(doc)) = markdown::to_mdast(body, &options) else {
        return None;
    };
    let mut display = String::new();
    let mut cursor = 0;
    let mut previous = None;
    for link in doc
        .children
        .iter()
        .filter_map(markers)
        .flatten()
        .take(attachments::LIMIT)
    {
        let Some(span) = &link.position else { continue };
        let start = span.start.offset;
        let end = span.end.offset;
        let Some(file) = Document::resolve(root, &link.url) else {
            continue;
        };
        // One display paragraph gives the Markdown renderer one wrapping block.
        // Never join over other content, including a failed delivery or an image.
        if let Some(last) = previous
            && body[last..start].trim().is_empty()
        {
            display.push_str(&body[cursor..last]);
            display.push(' ');
            cursor = start;
        }
        deliver(&body[start..end], file);
        previous = Some(end);
    }
    (cursor != 0).then(|| {
        display.push_str(&body[cursor..]);
        display.into()
    })
}

struct Row {
    input: SharedString,
    source: Source,
    root: PathBuf,
    delivery: Delivery,
    task: Option<Task<()>>,
}

#[derive(Clone)]
pub(in crate::content) struct Documents {
    desktop: WeakEntity<Desktop>,
    row: Option<WeakEntity<Row>>,
    thumbnails: bool,
}

impl Documents {
    pub(in crate::content) fn prepare(
        chat: &Chat,
        index: usize,
        input: &SharedString,
        thumbnails: bool,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Option<Self> {
        if !input.contains("attachment") || !input.contains("](") {
            return None;
        }
        let row = if chat.remote.is_none()
            && matches!(&chat.transcript.items[index], Item::Answer(a) if !a.unfinished)
        {
            let source = chat.transcript.index.source(index);
            let root = &chat.session.info.cwd;
            let init = || Row {
                input: input.clone(),
                source,
                root: root.clone(),
                delivery: Delivery::default(),
                task: None,
            };
            let row = w.use_keyed_state("delivered-files", cx, |_, _| init());
            let state = row.read(cx);
            if state.source != source || state.root != *root || state.input != *input {
                row.update(cx, |row, _| *row = init());
            }
            Some(row.downgrade())
        } else {
            None
        };
        Some(Self {
            desktop: cx.weak_entity(),
            row,
            thumbnails,
        })
    }

    pub(in crate::content) fn display(&self, cx: &App) -> Option<SharedString> {
        let row = self.row.as_ref()?.upgrade()?;
        row.read(cx).delivery.display.clone()
    }

    pub(in crate::content) fn load(self, key: Key, w: &mut Window, cx: &mut App) {
        let Some(row) = self.row.and_then(|r| r.upgrade()) else {
            return;
        };
        if row.read(cx).task.is_some() {
            return;
        }
        row.update(cx, |state, cx| {
            let input = state.input.clone();
            let root = state.root.clone();
            let source = state.source;
            state.task = Some(cx.spawn_in(w, async move |row, cx| {
                let delivery = cx
                    .background_spawn(async move { resolve_files(&input, &root) })
                    .await;
                if delivery.files.is_empty() {
                    return;
                }
                let _ = self.desktop.update_in(cx, |s, _, cx| {
                    let row = row.upgrade()?;
                    let c = s.chats.get_mut(&key)?;
                    let index = c.transcript.index.current(source)?;
                    if c.remote.is_some()
                        || row.read(cx).source != source
                        || row.read(cx).root != c.session.info.cwd
                    {
                        return None;
                    }
                    row.update(cx, |row, _| row.delivery = delivery);
                    let at = c.transcript.rows.partition_point(|r| r.items.end <= index);
                    if let Some(list) = &c.viewport.list {
                        list.remeasure_items(at..at + 1);
                    }
                    c.gallery.heights.remove(&at);
                    c.gallery.dirty = true;
                    cx.notify();
                    Some(())
                });
            }));
        });
    }
}

struct Marker {
    span: std::ops::Range<usize>,
    url: String,
    label: String,
}

impl MarkdownPlugin for Documents {
    fn name(&self) -> &str {
        "desktop-delivered-file"
    }
    fn is_block(&self) -> bool {
        true
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let start = node.position()?.start.offset;
        let mut items = Vec::new();
        let mut text = String::new();
        for link in markers(node)? {
            let pos = link.position.as_ref()?;
            let label = match link.children.as_slice() {
                [Node::Text(label)] => &label.value,
                [Node::InlineCode(label)] => &label.value,
                _ => &link.url,
            };
            if !items.is_empty() {
                text.push('\n');
            }
            text.push_str(label);
            items.push(Marker {
                span: pos.start.offset - start..pos.end.offset - start,
                url: link.url.clone(),
                label: label.clone(),
            });
        }
        Some(
            MarkdownNode::new(self.name(), items)
                .text(text)
                .markdown(cx.node_source(node)?.to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let start = node.source_range().map_or(0, |span| span.start);
        let row = self.row.as_ref().and_then(WeakEntity::upgrade);
        let mut grid = div()
            .flex()
            .flex_wrap()
            .w_full()
            .min_w_0()
            .gap_x(w.rem_size() * 0.875);
        for marker in node.data::<Vec<Marker>>().unwrap() {
            let offset = start + marker.span.start;
            let source = &node.as_markdown()[marker.span.clone()];
            if let Some(row) = &row
                && let Some(doc) = row.read(cx).delivery.files.get(source).cloned()
            {
                let scope = ("delivery-row", row.entity_id().as_u64());
                grid = grid.child(w.with_element_namespace(scope, |w| {
                    crate::ui::Deck::document(
                        doc,
                        offset,
                        self.thumbnails,
                        self.desktop.clone(),
                        w,
                        cx,
                    )
                }));
            } else {
                let url = marker.url.clone();
                grid = grid.child(
                    div()
                        .id(("unavailable-document", offset))
                        .w_full()
                        .text_color(rgb(crate::theme::colors(cx).link))
                        .tooltip(e_native_ui::components::tooltip(url.clone()))
                        .on_mouse_up(MouseButton::Right, move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                        })
                        .child(marker.label.clone()),
                );
            }
        }
        grid
    }
}
