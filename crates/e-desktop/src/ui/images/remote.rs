use super::*;
use crate::port::Media;
use e_runtime::remote_resources::{Occurrence, ResourceKind};

#[derive(Clone)]
pub(super) struct Origin {
    key: Key,
    source: crate::port::transcript::Source,
    media: Media,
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
        cx.on_release_in(w, |picture, w, cx| {
            if let Self::Ready(image) = picture {
                cx.drop_image(image.clone(), Some(w));
            }
        })
        .detach();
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

struct Thumbnail {
    media: Media,
    source: crate::port::transcript::Source,
    occurrence: Occurrence,
    picture: Entity<Picture>,
}

pub(crate) fn remote_thumbnail(
    key: Key,
    token: usize,
    source: crate::port::transcript::Source,
    media: &Media,
    occurrence: &Occurrence,
    w: &mut Window,
    cx: &mut Cx,
) -> AnyElement {
    if media.0.is_closed() {
        return div().into_any_element();
    }
    let load = |w: &mut Window, cx: &mut Context<Thumbnail>| Thumbnail {
        media: media.clone(),
        source,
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
    if !cached.media.0.same_channel(&media.0)
        || cached.source != source
        || cached.occurrence != *occurrence
    {
        thumbnail.update(cx, |state, cx| *state = load(w, cx));
    }
    let Picture::Ready(image) = thumbnail.read(cx).picture.read(cx) else {
        return div().into_any_element();
    };
    let image = image.clone();
    let origin = Origin {
        key,
        source,
        media: media.clone(),
    };
    let occurrence = occurrence.clone();
    div()
        .id(("open-remote", token))
        .debug_selector(|| "gallery-image".into())
        .w(px(224.))
        .h(px(160.))
        .max_w_full()
        .child(
            img(image)
                .size_full()
                .rounded(px(6.))
                .object_fit(ObjectFit::Contain),
        )
        .cursor_pointer()
        .on_click(click(cx, move |s, w, cx| {
            if !origin.current(s) {
                return;
            }
            let picture = cx.new(|cx| {
                Picture::remote(
                    origin.media.clone(),
                    occurrence.clone(),
                    ResourceKind::ImagePng,
                    w,
                    cx,
                )
            });
            s.show_picture(tr("远程图片", "Remote image").into(), picture, w, cx);
            if let Some(viewer) = &mut s.viewer {
                viewer.remote = Some(origin.clone());
            }
        }))
        .into_any_element()
}
