use super::*;
mod gallery;
pub(crate) use gallery::Gallery;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Semaphore;

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const BAR_HEIGHT: f32 = 44.;
static DECODERS: Semaphore = Semaphore::const_new(2);

fn decode(path: &Path, small: bool) -> Option<Arc<RenderImage>> {
    if !path.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
    ) {
        return None;
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut source = decode_bytes(bytes)?;
    if small {
        // Crop before resizing so a narrow panorama cannot inflate the intermediate bitmap.
        let (w, h) = (source.width(), source.height());
        let cw = w.min(h * 3 / 2);
        let ch = h.min((w * 2 / 3).max(1));
        source = source
            .crop((w - cw) / 2, (h - ch) / 2, cw, ch)
            .thumbnail_exact(192, 128);
    }
    Some(render_image(source))
}

fn render_image(source: DynamicImage) -> Arc<RenderImage> {
    let mut pixels = source.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

pub(super) fn decode_bytes(bytes: Vec<u8>) -> Option<DynamicImage> {
    decode_limited(&bytes, 8192, 16 * 1024 * 1024)
}

fn decode_limited(bytes: &[u8], edge: u32, pixels: u32) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !crate::attachments::image_format(reader.format()?) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(edge);
    limits.max_image_height = Some(edge);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if !(1..=pixels).contains(&width.checked_mul(height)?) {
        return None;
    }
    let orientation = decoder.orientation().ok();
    let mut source = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        source.apply_orientation(orientation);
    }
    Some(source)
}

enum Picture {
    Loading { _task: Task<()> },
    Ready(Arc<RenderImage>),
    Unavailable,
}

impl Picture {
    fn load(path: Arc<Path>, small: bool, w: &Window, cx: &mut Context<Self>) -> Self {
        Self::load_with(w, cx, move || decode(&path, small))
    }

    fn load_with(
        w: &Window,
        cx: &mut Context<Self>,
        load: impl FnOnce() -> Option<Arc<RenderImage>> + Send + std::panic::UnwindSafe + 'static,
    ) -> Self {
        cx.on_release_in(w, |picture, w, cx| {
            if let Self::Ready(image) = picture {
                cx.drop_image(image.clone(), Some(w));
            }
        })
        .detach();
        let work = cx.background_spawn(async move {
            let _permit = DECODERS.acquire().await.ok()?;
            std::panic::catch_unwind(load).ok().flatten()
        });
        let load = cx.spawn(async move |entity, cx| {
            let result = work.await;
            let _ = entity.update(cx, |picture, cx| {
                *picture = result.map_or(Self::Unavailable, Self::Ready);
                cx.notify();
            });
        });
        Self::Loading { _task: load }
    }

    fn placeholder(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        row()
            .size_full()
            .justify_center()
            .text_size(super::type_size(12.))
            .text_color(rgb(colors.text_secondary))
            .child(if matches!(self, Self::Loading { .. }) {
                tr("加载中…", "Loading…")
            } else {
                tr("图片不可用", "Unavailable")
            })
    }
}

#[derive(IntoElement)]
struct Thumbnail(Arc<Path>);

#[derive(Default)]
struct ThumbnailCount(usize);
impl Global for ThumbnailCount {}

impl RenderOnce for Thumbnail {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let count = &mut cx.default_global::<ThumbnailCount>().0;
        if *count >= 128 {
            return div()
                .text_color(rgb(colors.text_secondary))
                .child(tr("预览受限", "Preview limit"))
                .into_any_element();
        }
        *count += 1;
        if *count == 1 {
            cx.defer(|cx| cx.default_global::<ThumbnailCount>().0 = 0);
        }
        let picture = w.use_keyed_state(self.0.clone(), cx, |w, cx| {
            Picture::load(self.0, true, w, cx)
        });
        let picture = picture.read(cx);
        match picture {
            Picture::Ready(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            _ => picture.placeholder(cx).into_any_element(),
        }
    }
}

pub(super) fn thumbnail(path: &Path) -> AnyElement {
    Thumbnail(path.into()).into_any_element()
}

#[derive(Clone)]
pub(crate) struct Viewer {
    name: String,
    picture: Entity<Picture>,
    zoom: Option<f32>,
    previous: Option<FocusHandle>,
}

impl Desktop {
    pub(crate) fn open_image(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let picture = cx.new(|cx| Picture::load(path.into(), false, w, cx));
        self.show_picture(name, picture, w, cx);
    }

    fn show_picture(
        &mut self,
        name: String,
        picture: Entity<Picture>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        cx.observe(&picture, |_, _, cx| cx.notify()).detach();
        self.viewer = Some(Viewer {
            name,
            picture,
            zoom: None,
            previous: w.focused(cx),
        });
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn close_image(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(previous) = self.viewer.take().and_then(|v| v.previous) {
            w.focus(&previous, cx);
        }
        cx.notify();
    }

    pub(super) fn image_overlay(&self, w: &mut Window, cx: &Cx) -> Option<Div> {
        let colors = crate::theme::colors(cx);
        let (viewer, t, active) =
            effects::presence("viewer-motion", self.viewer.clone(), 150., w, cx)?;
        let picture = viewer.picture.read(cx);
        let mut bar = row()
            .h(px(BAR_HEIGHT))
            .flex_shrink_0()
            .px(px(10.))
            .gap(px(4.))
            .bg(rgb(colors.panel))
            .text_size(super::type_size(13.))
            .text_color(rgb(colors.text))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(viewer.name.clone()),
            );
        let body = if let Picture::Ready(image) = picture {
            let viewport = w.viewport_size();
            let size = image.size(0).map(|d| px(d.0 as f32 / w.scale_factor()));
            let fit = (viewport.width / size.width)
                .min((viewport.height - px(BAR_HEIGHT)).max(px(1.)) / size.height)
                .min(1.);
            let zoom = viewer.zoom.unwrap_or(fit);
            let scale = w.with_element_namespace(format!("image-zoom:{viewport:?}"), |w| {
                effects::scalar(("scale", viewer.picture.entity_id()), zoom, 150., w, cx)
            });
            let set_zoom = |level| {
                click(cx, move |s, _, _| {
                    if let Some(viewer) = &mut s.viewer {
                        viewer.zoom = level;
                    }
                })
            };
            if active {
                bar = bar
                    .child(
                        button(w, cx, "image-out")
                            .aria_label(tr("缩小", "Zoom out"))
                            .child(glyph(Glyph::Minus, 15.))
                            .on_click(set_zoom(Some((zoom / 1.25).max(fit.min(0.05))))),
                    )
                    .child(
                        row()
                            .justify_center()
                            .w(px(52.))
                            .text_color(rgb(colors.text_secondary))
                            .child(format!("{:.0}%", zoom * 100.)),
                    )
                    .child(
                        button(w, cx, "image-in")
                            .aria_label(tr("放大", "Zoom in"))
                            .child(glyph(Glyph::Plus, 15.))
                            .on_click(set_zoom(Some((zoom * 1.25).min(8.)))),
                    )
                    .child(
                        button(w, cx, "image-fit")
                            .child(tr("适应窗口", "Fit"))
                            .on_click(set_zoom(None)),
                    )
                    .child(
                        button(w, cx, "image-actual")
                            .child(tr("实际大小", "Actual size"))
                            .on_click(set_zoom(Some(1.))),
                    );
            }
            div()
                .id("image-viewport")
                .min_h_0()
                .flex_1()
                .when(active, |v| v.overflow_scroll())
                .when(!active, |v| v.overflow_hidden())
                .child(
                    row()
                        .flex_shrink_0()
                        .min_w_full()
                        .min_h_full()
                        .w(size.width * scale)
                        .h(size.height * scale)
                        .justify_center()
                        .child(
                            img(image.clone())
                                .flex_shrink_0()
                                .w(size.width * scale)
                                .h(size.height * scale),
                        ),
                )
                .into_any_element()
        } else {
            picture.placeholder(cx).flex_1().into_any_element()
        };
        if active {
            bar = bar.child(
                button(w, cx, "image-close")
                    .child(tr("关闭", "Close"))
                    .on_click(click(cx, Self::close_image)),
            );
        }
        Some(
            div().absolute().inset_0().child(
                column()
                    .size_full()
                    .opacity(if active { 0.45 + 0.55 * t } else { t })
                    .when(active, |el| el.occlude())
                    .bg(rgb(colors.background))
                    .child(bar)
                    .child(body),
            ),
        )
    }
}
