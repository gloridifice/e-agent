use super::*;
use crate::port::Media;
use e_runtime::remote_resources::{Occurrence, ResourceKind};

#[derive(Clone)]
pub(super) struct Origin {
    pub(super) key: Key,
    pub(super) source: crate::port::transcript::Source,
    pub(super) media: Media,
}

impl Origin {
    pub(super) fn current(&self, desktop: &Desktop) -> bool {
        !self.media.0.is_closed()
            && desktop.chats.get(&self.key).is_some_and(|chat| {
                chat.media
                    .as_ref()
                    .is_some_and(|m| m.0.same_channel(&self.media.0))
                    && chat.transcript.index.current(self.source).is_some()
            })
    }
}

impl Desktop {
    pub(in crate::ui) fn retire_viewer(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(origin) = self.viewer.as_ref().and_then(|v| v.remote.as_ref()) else {
            return;
        };
        if !origin.current(self) {
            self.context_menu = None;
            self.context_origin = None;
            if self.chats.contains_key(&origin.key) {
                self.close_image(w, cx);
            } else {
                self.viewer = None;
            }
        }
    }
}

impl Picture {
    fn remote(
        media: Media,
        occurrence: Occurrence,
        kind: ResourceKind,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::release_on_drop(w, cx);
        let handle = w.window_handle();
        let decoders = cx.default_global::<ImageBudget>().decoders.clone();
        let task = cx.spawn(async move |picture, cx| {
            let bytes = media.read(occurrence, kind).await;
            let result = cx
                .background_spawn(async move {
                    let bytes = bytes?;
                    let _permit = decoders.acquire().await.ok()?;
                    let image = match kind {
                        ResourceKind::ThumbnailPng => decode_limited(&bytes, 256, 256 * 256)?,
                        ResourceKind::ImagePng => decode_limited(&bytes, 8192, 16 * 1024 * 1024)?,
                        ResourceKind::Preview => return None,
                    };
                    Some(render_image(image))
                })
                .await;
            if media.0.is_closed() {
                return;
            }
            if picture
                .update(cx, |state, cx| {
                    *state = result.map_or(Self::Unavailable, Self::Ready);
                    cx.notify();
                })
                .is_ok()
            {
                let _ = cx.update_window(handle, |_, window, _| window.refresh());
            }
        });
        Self::Loading { _task: task }
    }
}

pub(super) struct Thumbnail {
    origin: Origin,
    occurrence: Occurrence,
    picture: Entity<Picture>,
    desktop: WeakEntity<Desktop>,
    copying: Option<Task<()>>,
    copied: bool,
}

impl Thumbnail {
    pub(super) fn install(
        origin: Origin,
        occurrence: Occurrence,
        image: Arc<RenderImage>,
        w: &Window,
        cx: &mut Cx,
    ) -> Entity<Self> {
        let desktop = cx.weak_entity();
        let picture = cx.new(|cx| {
            Picture::release_on_drop(w, cx);
            Picture::Ready(image)
        });
        let entity = cx.new(|_| Self {
            origin,
            occurrence,
            picture,
            desktop,
            copying: None,
            copied: false,
        });
        cx.observe(&entity, |_, _, cx| cx.notify()).detach();
        entity
    }
}

impl gallery::TileSource for Thumbnail {
    fn copied(&self) -> bool {
        self.copied
    }

    fn open_tile(entity: &Entity<Self>, desktop: &mut Desktop, w: &mut Window, cx: &mut Cx) {
        let source = entity.read(cx);
        let origin = source.origin.clone();
        if !origin.current(desktop) {
            return;
        }
        let occurrence = source.occurrence.clone();
        let picture = cx.new(|cx| {
            Picture::remote(
                origin.media.clone(),
                occurrence,
                ResourceKind::ImagePng,
                w,
                cx,
            )
        });
        desktop.show_picture(tr("远程图片", "Remote image").into(), picture, w, cx);
        if let Some(viewer) = &mut desktop.viewer {
            viewer.remote = Some(origin);
        }
    }

    fn copy_tile(&mut self, cx: &mut Context<Self>) {
        let origin = self.origin.clone();
        let occurrence = self.occurrence.clone();
        let desktop = self.desktop.clone();
        let decoders = cx.default_global::<ImageBudget>().decoders.clone();
        self.copying = Some(cx.spawn(async move |tile, cx| {
            if !desktop
                .read_with(cx, |s, _| origin.current(s))
                .unwrap_or(false)
            {
                return;
            }
            let Some(bytes) = origin.media.read(occurrence, ResourceKind::ImagePng).await else {
                return;
            };
            let png = cx
                .background_spawn(async move {
                    let _permit = decoders.acquire().await.ok()?;
                    encode_png(decode_limited(&bytes, 8192, 16 * 1024 * 1024)?)
                })
                .await;
            let Some(png) = png else {
                return;
            };
            if !desktop
                .read_with(cx, |s, _| origin.current(s))
                .unwrap_or(false)
            {
                return;
            }
            let _ = tile.update(cx, |tile, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                    ImageFormat::Png,
                    png,
                )));
                tile.copied = true;
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = tile.update(cx, |tile, cx| {
                tile.copied = false;
                cx.notify();
            });
        }));
    }
}

pub(crate) fn activity_gallery(
    chat: &crate::desktop::Chat,
    key: Key,
    range: std::ops::Range<usize>,
    w: &mut Window,
    cx: &mut Cx,
) -> Option<Div> {
    if chat.remote.is_none() {
        return chat.gallery.render(&chat.transcript.items[range], w, cx);
    }
    let media = chat.media.as_ref()?;
    let mut ready = Vec::new();
    let mut sizes = Vec::new();
    for i in range {
        let Some(occurrence) = chat.transcript.items[i].remote_image() else {
            continue;
        };
        let index = &chat.transcript.index;
        let Some((tile, image)) = thumbnail(
            key,
            index.token(i),
            index.source(i),
            media,
            occurrence,
            w,
            cx,
        ) else {
            continue;
        };
        let size = image.size(0);
        sizes.push((
            index.token(i) as u64,
            size.height.0 as f32 / size.width.0 as f32,
        ));
        ready.push((tile, image));
    }
    if ready.is_empty() {
        return None;
    }
    let (tiles, height) = gallery::masonry(chat.gallery.width, &sizes);
    let mut surface = gallery::surface(height);
    for (tile, (entity, image)) in tiles.into_iter().zip(ready) {
        surface = surface.child(tile.interactive(&entity, image, cx.weak_entity(), w, cx));
    }
    Some(surface)
}

fn thumbnail(
    key: Key,
    token: usize,
    source: crate::port::transcript::Source,
    media: &Media,
    occurrence: &Occurrence,
    w: &mut Window,
    cx: &mut Cx,
) -> Option<(Entity<Thumbnail>, Arc<RenderImage>)> {
    if media.0.is_closed() {
        return None;
    }
    let desktop = cx.weak_entity();
    let load = |w: &mut Window, cx: &mut Context<Thumbnail>| Thumbnail {
        desktop: desktop.clone(),
        copying: None,
        copied: false,
        origin: Origin {
            key,
            media: media.clone(),
            source,
        },
        occurrence: occurrence.clone(),
        picture: cx.new(|cx| {
            Picture::remote(
                media.clone(),
                occurrence.clone(),
                ResourceKind::ThumbnailPng,
                w,
                cx,
            )
        }),
    };
    let thumbnail = w.use_keyed_state(("remote-thumb", token), cx, load);
    let cached = thumbnail.read(cx);
    if !cached.origin.media.0.same_channel(&media.0)
        || cached.origin.source != source
        || cached.occurrence != *occurrence
    {
        thumbnail.update(cx, |state, cx| *state = load(w, cx));
    }
    let Picture::Ready(image) = thumbnail.read(cx).picture.read(cx) else {
        return None;
    };
    Some((thumbnail, image.clone()))
}
