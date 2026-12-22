use super::*;
use crate::content::links::images;
use crate::port::Media;
use base::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
};
use e_runtime::remote_resources::Occurrence;
use markdown::mdast::Node;
use tokio::sync::OwnedSemaphorePermit;

mod linked;
mod web;

type Decoded = (images::Display, Vec<(DecodedPhoto, OwnedSemaphorePermit)>);

enum DecodedPhoto {
    Local(Photo),
    Remote(remote::Origin, Occurrence, Arc<RenderImage>),
}

enum Installed {
    Local(Entity<Photo>),
    Remote(Entity<remote::Thumbnail>, Arc<RenderImage>),
}

struct Loaded {
    display: images::Display,
    photos: Vec<(Installed, OwnedSemaphorePermit)>,
}

struct Reply {
    source: Source,
    cwd: PathBuf,
    media: Option<Media>,
    first: Option<Source>,
    input: SharedString,
    loaded: Option<Loaded>,
    task: Option<Task<()>>,
}

async fn decode(
    input: SharedString,
    cwd: PathBuf,
    row: WeakEntity<Reply>,
    budget: ImageBudget,
) -> Option<Decoded> {
    let owner = row.entity_id().as_u64();
    let mut photos = Vec::new();
    let mut files = HashMap::new();
    let mut requests = Vec::new();
    let mut retain = |photo: Photo| {
        let memory = budget
            .reply_bytes
            .clone()
            .try_acquire_many_owned(photo.resident_bytes().try_into().ok()?)
            .ok()?;
        let id = photos.len();
        photos.push((DecodedPhoto::Local(photo), memory));
        Some(id)
    };
    let fallback = {
        let _permit = budget.decoders.acquire().await.ok()?;
        images::prepare(
            &input,
            &cwd,
            owner,
            |path| {
                if !row.is_upgradable() {
                    return None;
                }
                let photo =
                    std::panic::catch_unwind(|| Photo::load(&cwd, path.to_str()?)).ok()??;
                let id = retain(photo)?;
                files.insert(path.to_owned(), id);
                Some(id)
            },
            |url| {
                requests.push(url.clone());
                None
            },
        )?
    };
    let mut available = HashMap::new();
    if !requests.is_empty() && row.is_upgradable() {
        let mut responses = web::fetch(requests);
        while let Some((url, bytes, _slot)) = responses.recv().await {
            if !row.is_upgradable() {
                return None;
            }
            let _permit = budget.decoders.acquire().await.ok()?;
            if let Ok(Some(photo)) =
                std::panic::catch_unwind(|| Photo::from_bytes(Location::Web(url.clone()), bytes))
                && let Some(id) = retain(photo)
            {
                available.insert(url, id);
            }
        }
    }
    let display = if available.is_empty() {
        fallback
    } else {
        images::prepare(
            &input,
            &cwd,
            owner,
            |path| files.get(path).copied(),
            |url| available.get(url).copied(),
        )?
    };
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
        let media = if chat.remote.is_some() {
            let Some(media) = chat.media.as_ref().filter(|m| !m.0.is_closed()) else {
                return (body, None);
            };
            Some(media)
        } else {
            None
        };
        let first = media.map(|_| chat.transcript.index.source(0));
        let init = || Reply {
            source,
            cwd: cwd.clone(),
            media: media.cloned(),
            first,
            input: body.clone(),
            loaded: None,
            task: None,
        };
        let row = w.use_keyed_state("reply-images", cx, |_, _| init());
        let state = row.read(cx);
        let same_channel = match (&state.media, media) {
            (None, None) => true,
            (Some(old), Some(new)) => old.0.same_channel(&new.0),
            _ => false,
        };
        if !same_channel
            || state.first != first
            || state.source != source
            || state.cwd != *cwd
            || state.input != body
        {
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
        let origin = row.read(cx).media.clone().map(|media| remote::Origin {
            key: k,
            source: row.read(cx).source,
            media,
        });
        let links = if let Some(origin) = &origin {
            let Some(desktop) = self.desktop.upgrade() else {
                return;
            };
            let Some(links) = linked::Links::for_reply(desktop.read(cx), origin.clone()) else {
                return;
            };
            Some(links)
        } else {
            None
        };
        row.update(cx, |reply, cx| {
            let source = reply.source;
            let budget = cx.default_global::<ImageBudget>().clone();
            let input = reply.input.clone();
            let cwd = reply.cwd.clone();
            let work = async move {
                match links {
                    Some(links) => links.decode(input, self.row, budget).await,
                    None => decode(input, cwd, self.row, budget).await,
                }
            };
            reply.task = Some(cx.spawn_in(w, async move |target, cx| {
                let result = cx.background_spawn(work).await;
                let (Some((display, photos)), Some(row)) = (result, target.upgrade()) else {
                    return;
                };
                let _ = self.desktop.update_in(cx, |desktop, w, cx| {
                    if origin.as_ref().is_some_and(|o| !o.current(desktop)) {
                        return None;
                    }
                    let chat = desktop.chats.get_mut(&k)?;
                    let index = chat.transcript.index.current(source)?;
                    if row.read(cx).source != source || row.read(cx).cwd != chat.session.info.cwd {
                        return None;
                    }
                    let loaded = Loaded {
                        display,
                        photos: photos
                            .into_iter()
                            .map(|(photo, memory)| {
                                let tile = match photo {
                                    DecodedPhoto::Local(photo) => {
                                        Installed::Local(photo.install(w, cx))
                                    }
                                    DecodedPhoto::Remote(origin, call, image) => Installed::Remote(
                                        remote::Thumbnail::install(
                                            origin,
                                            call,
                                            image.clone(),
                                            w,
                                            cx,
                                        ),
                                        image,
                                    ),
                                };
                                (tile, memory)
                            })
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
            .map(|&i| {
                let ratio = match &loaded.photos[i].0 {
                    Installed::Local(photo) => photo.read(cx).ratio,
                    Installed::Remote(_, image) => {
                        let size = image.size(0);
                        size.height.0 as f32 / size.width.0 as f32
                    }
                };
                (i as u64, ratio)
            })
            .collect();
        let (tiles, height) = masonry(self.width, &photos);
        let width = tiles.iter().map(|t| t.x + t.width).fold(0., f32::max);
        let mut gallery = div().relative().w(px(width)).h(px(height));
        for tile in tiles {
            let photo = &loaded.photos[tile.id as usize].0;
            gallery = gallery.child(match photo {
                Installed::Local(photo) => tile.render(photo, self.desktop.clone(), w, cx),
                Installed::Remote(entity, image) => {
                    tile.interactive(entity, image.clone(), self.desktop.clone(), w, cx)
                }
            });
        }
        Some(InlineElement::new(gallery))
    }
}
