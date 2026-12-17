use super::*;
use crate::content::links::images;
use base::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
};
use markdown::mdast::Node;
use tokio::sync::OwnedSemaphorePermit;

struct Loaded {
    display: images::Display,
    photos: Vec<(Entity<Photo>, OwnedSemaphorePermit)>,
}

struct Reply {
    source: Source,
    cwd: PathBuf,
    input: SharedString,
    loaded: Option<Loaded>,
    task: Option<Task<()>>,
}

async fn decode(
    input: SharedString,
    cwd: PathBuf,
    row: WeakEntity<Reply>,
    budget: ImageBudget,
) -> Option<(images::Display, Vec<(Photo, OwnedSemaphorePermit)>)> {
    let _permit = budget.decoders.acquire().await.ok()?;
    let mut photos = Vec::new();
    let display = images::prepare(&input, &cwd, row.entity_id().as_u64(), |path| {
        if !row.is_upgradable() {
            return None;
        }
        let photo = std::panic::catch_unwind(|| Photo::load(&cwd, path.to_str()?)).ok()??;
        let memory = budget
            .reply_bytes
            .clone()
            .try_acquire_many_owned(photo.resident_bytes().try_into().ok()?)
            .ok()?;
        let id = photos.len();
        photos.push((photo, memory));
        Some(id)
    })?;
    Some((display, photos))
}

// TextView can outlive a visible row. Only the row owns its decode task and pixels.
#[derive(Clone)]
pub(crate) struct ReplyImages {
    row: WeakEntity<Reply>,
    desktop: WeakEntity<Desktop>,
    width: f32,
}

impl ReplyImages {
    pub(crate) fn prepare(
        chat: &Chat,
        index: usize,
        body: SharedString,
        w: &mut Window,
        cx: &mut Cx,
    ) -> (SharedString, Option<Self>) {
        let source = chat.transcript.index.source(index);
        let cwd = &chat.session.info.cwd;
        let init = || Reply {
            source,
            cwd: cwd.clone(),
            input: body.clone(),
            loaded: None,
            task: None,
        };
        let row = w.use_keyed_state("reply-images", cx, |_, _| init());
        let state = row.read(cx);
        if state.source != source || state.cwd != *cwd || state.input != body {
            row.update(cx, |row, _| *row = init());
        }
        let images = Self {
            row: row.downgrade(),
            desktop: cx.weak_entity(),
            width: chat.gallery.width,
        };
        let state = row.read(cx);
        if let Some(Loaded { display, .. }) = &state.loaded {
            let visible = !display.groups.is_empty() || !display.tables.is_empty();
            (display.text.clone(), visible.then_some(images))
        } else {
            (body, state.task.is_none().then_some(images))
        }
    }

    pub(crate) fn table(&self, raw: &str, cx: &App) -> Option<(SharedString, Self)> {
        let row = self.row.upgrade()?;
        let (display, columns) = row.read(cx).loaded.as_ref()?.display.tables.get(raw)?;
        let mut images = self.clone();
        images.width = (self.width / (*columns).max(1) as f32 - 24.).max(1.);
        Some((display.clone(), images))
    }

    pub(crate) fn load(self, k: Key, w: &mut Window, cx: &mut App) {
        let Some(row) = self.row.upgrade() else {
            return;
        };
        if row.read(cx).task.is_some() {
            return;
        }
        row.update(cx, |reply, cx| {
            let source = reply.source;
            let budget = cx.default_global::<ImageBudget>().clone();
            let work = decode(reply.input.clone(), reply.cwd.clone(), self.row, budget);
            reply.task = Some(cx.spawn_in(w, async move |target, cx| {
                let result = cx.background_spawn(work).await;
                let (Some((display, photos)), Some(row)) = (result, target.upgrade()) else {
                    return;
                };
                let _ = self.desktop.update_in(cx, |desktop, w, cx| {
                    let chat = desktop.chats.get_mut(&k)?;
                    let index = chat.transcript.index.current(source)?;
                    if row.read(cx).source != source || row.read(cx).cwd != chat.session.info.cwd {
                        return None;
                    }
                    let loaded = Loaded {
                        display,
                        photos: photos
                            .into_iter()
                            .map(|(photo, memory)| (photo.install(w, cx), memory))
                            .collect(),
                    };
                    row.update(cx, |row, _| row.loaded = Some(loaded));
                    let at = chat
                        .transcript
                        .rows
                        .partition_point(|r| r.items.end <= index);
                    if let Some(list) = &chat.viewport.list {
                        list.remeasure_items(at..at + 1);
                    }
                    chat.gallery.heights.remove(&at);
                    chat.gallery.dirty = true;
                    cx.notify();
                    Some(())
                });
            }));
        });
    }
}

impl MarkdownPlugin for ReplyImages {
    fn name(&self) -> &str {
        "desktop-reply-images"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Image(image) = node else {
            return None;
        };
        let (owner, group) = image.url.strip_prefix("e:gallery/")?.split_once('/')?;
        let id = (owner.parse::<u64>().ok()?, group.parse::<usize>().ok()?);
        Some(MarkdownNode::new(self.name(), id).text(image.alt.clone()))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &InlineRenderContext,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let &(owner, group) = node.data::<(u64, usize)>()?;
        let row = self.row.upgrade()?;
        if owner != row.entity_id().as_u64() {
            return None;
        }
        let loaded = row.read(cx).loaded.as_ref()?;
        let photos: Vec<_> = loaded
            .display
            .groups
            .get(group)?
            .iter()
            .map(|&i| (i as u64, loaded.photos[i].0.read(cx).ratio))
            .collect();
        let (tiles, height) = masonry(self.width, &photos);
        let width = tiles.iter().map(|t| t.x + t.width).fold(0., f32::max);
        let mut gallery = div().relative().w(px(width)).h(px(height));
        for tile in tiles {
            let photo = &loaded.photos[tile.id as usize].0;
            gallery = gallery.child(tile.render(photo, self.desktop.clone(), w, cx));
        }
        Some(InlineElement::new(gallery))
    }
}
