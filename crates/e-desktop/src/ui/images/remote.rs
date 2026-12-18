use super::*;
use crate::port::Media;
use e_runtime::remote_resources::{Occurrence, ResourceKind};

impl Viewer {
    pub(crate) fn remote(&self) -> bool {
        self.remote.is_some()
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
                        ResourceKind::ImagePng => decode_bytes(bytes)?,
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

pub(crate) fn remote_thumbnail(
    token: usize,
    media: &Media,
    occurrence: &Occurrence,
    w: &mut Window,
    cx: &mut Cx,
) -> AnyElement {
    let thumbnail = w.use_keyed_state(("remote-thumb", token), cx, |w, cx| {
        Picture::remote(
            media.clone(),
            occurrence.clone(),
            ResourceKind::ThumbnailPng,
            w,
            cx,
        )
    });
    let Picture::Ready(image) = thumbnail.read(cx) else {
        return div().into_any_element();
    };
    let image = image.clone();
    let media = media.clone();
    let occurrence = occurrence.clone();
    div()
        .id(("open-remote", token))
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
            if media.0.is_closed() {
                return;
            }
            let picture = cx.new(|cx| {
                Picture::remote(
                    media.clone(),
                    occurrence.clone(),
                    ResourceKind::ImagePng,
                    w,
                    cx,
                )
            });
            s.show_picture(tr("远程图片", "Remote image").into(), picture, w, cx);
            if let Some(viewer) = &mut s.viewer {
                viewer.remote = Some(media.clone());
            }
        }))
        .into_any_element()
}
