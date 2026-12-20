use super::*;
use base::MarkdownExtensions;
use e_native_ui::content::rich;
use links::icons::Icons;
pub(super) use rich::{prose, thinking_excerpt};
use std::path::Path;

#[derive(Clone)]
struct Resources {
    cwd: Option<Arc<Path>>,
    images: Option<crate::ui::ReplyImages>,
}

impl rich::Host for Resources {
    fn links(&self, view: base::TextView) -> base::TextView {
        let cwd = self.cwd.clone();
        view.link_tooltip(links::tooltip)
            .on_link_click(move |url, event, w, cx| links::click(url, event, cwd.as_deref(), w, cx))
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
        let markdown = if let Some(images) = images {
            rich::Markdown::new(Resources {
                cwd: self.cwd.clone(),
                images: Some(images.clone()),
            })
            .plugin(icons)
            .plugin(images)
        } else if icons.is_empty() {
            self.no_links.clone()
        } else {
            self.markdown.clone().plugin(icons)
        };
        markdown.view(view, cx)
    }
}
