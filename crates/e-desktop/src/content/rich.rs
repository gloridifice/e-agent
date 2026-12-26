use super::*;
use base::MarkdownExtensions;
use e_native_ui::content::rich::{self, BlockView};
use links::icons::Icons;
pub(super) use rich::{prose, thinking_excerpt};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Default)]
pub(crate) struct PendingLayout(Arc<AtomicBool>);

impl PendingLayout {
    pub(crate) fn ready(&self) -> bool {
        !self.0.load(Ordering::Relaxed)
    }

    pub(super) fn mark(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct ReplyBlocks {
    pub views: BTreeMap<usize, BlockView>,
    pub scroll: Option<ScrollHandle>,
}

pub(crate) fn reveal_line(scroll: Option<&ScrollHandle>, line: Bounds<Pixels>, w: &mut Window) {
    let Some(scroll) = scroll else {
        return;
    };
    let viewport = scroll.bounds();
    let delta = if line.top() < viewport.top() {
        viewport.top() - line.top()
    } else if line.bottom() > viewport.bottom() {
        viewport.bottom() - line.bottom()
    } else {
        px(0.)
    };
    if delta != px(0.) {
        let mut offset = scroll.offset();
        offset.y += delta;
        scroll.set_offset(offset);
        w.refresh();
    }
}

#[derive(Clone)]
struct Resources {
    cwd: Option<Arc<Path>>,
    images: Option<crate::ui::ReplyImages>,
    layout: Option<PendingLayout>,
    blocks: Option<WeakEntity<ReplyBlocks>>,
}

impl rich::Host for Resources {
    fn links(&self, view: base::TextView) -> base::TextView {
        let cwd = self.cwd.clone();
        view.link_tooltip(links::tooltip)
            .on_link_click(move |url, event, w, cx| links::click(url, event, cwd.as_deref(), w, cx))
    }

    fn block_view(&self, offset: usize, view: BlockView, cx: &mut App) {
        if let Some(blocks) = &self.blocks {
            let _ = blocks.update(cx, |blocks, _| {
                blocks.views.insert(offset, view);
            });
        }
    }

    fn reveal(&self, line: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let scroll = self
            .blocks
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .and_then(|blocks| blocks.read(cx).scroll.clone());
        reveal_line(scroll.as_ref(), line, window);
    }

    fn table_pending(&self) {
        if let Some(layout) = &self.layout {
            layout.mark();
        }
    }

    fn table(
        &self,
        raw: SharedString,
        extensions: MarkdownExtensions,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> (SharedString, MarkdownExtensions) {
        let (display, extensions) = match self
            .images
            .as_ref()
            .and_then(|images| images.table(&raw, cx))
        {
            Some((text, images)) => (text, extensions.plugin(images)),
            None => (raw, extensions),
        };
        let (display, icons) = links::icons::decorate(
            display,
            self.cwd.as_deref(),
            true,
            ("table-links", offset),
            window,
            cx,
        );
        (display, extensions.plugin(icons))
    }
}

#[derive(Clone)]
pub(super) struct ReplyMedia {
    pub images: Option<crate::ui::ReplyImages>,
    pub documents: Option<links::documents::Documents>,
}

pub(crate) struct MarkdownWorkspace {
    cwd: Option<Arc<Path>>,
    markdown: rich::Markdown<Resources>,
    no_links: rich::Markdown<Resources>,
}

impl MarkdownWorkspace {
    pub(crate) fn new(local_root: Option<&Path>) -> Self {
        let cwd = local_root.map(Arc::from);
        let markdown = rich::Markdown::new(Resources {
            cwd: cwd.clone(),
            images: None,
            layout: None,
            blocks: None,
        });
        let no_links = markdown.clone().plugin(Icons::default());
        Self {
            cwd,
            markdown,
            no_links,
        }
    }

    pub(super) fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub(super) fn view(
        &self,
        view: base::TextView,
        icons: Icons,
        images: Option<crate::ui::ReplyImages>,
        cx: &App,
    ) -> base::TextView {
        let media = ReplyMedia {
            images,
            documents: None,
        };
        self.reply(view, icons, media, None, None, cx)
    }

    pub(super) fn reply(
        &self,
        view: base::TextView,
        icons: Icons,
        ReplyMedia { images, documents }: ReplyMedia,
        layout: Option<PendingLayout>,
        blocks: Option<Entity<ReplyBlocks>>,
        cx: &App,
    ) -> base::TextView {
        let markdown = if images.is_some() || layout.is_some() || blocks.is_some() {
            let markdown = rich::Markdown::new(Resources {
                cwd: self.cwd.clone(),
                images: images.clone(),
                layout,
                blocks: blocks.as_ref().map(Entity::downgrade),
            })
            .plugin(icons);
            match images {
                Some(images) => markdown.plugin(images),
                None => markdown,
            }
        } else if icons.is_empty() {
            self.no_links.clone()
        } else {
            self.markdown.clone().plugin(icons)
        };
        match documents {
            Some(documents) => markdown.plugin(documents),
            None => markdown,
        }
        .view(view, cx)
    }
}
