use super::*;
pub(super) mod deck;
mod gallery;
mod remote;
pub(crate) use gallery::{Gallery, ReplyImages};
use image::{DynamicImage, ImageDecoder, ImageReader};
pub(crate) use remote::activity_gallery;
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Semaphore;

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const BAR_HEIGHT: f32 = 44.;
const MAX_RESIDENT: usize = 192 * 1024 * 1024;

#[derive(Clone)]
struct ImageBudget {
    decoders: Arc<Semaphore>,
    reply_bytes: Arc<Semaphore>,
}

impl Global for ImageBudget {}

impl Default for ImageBudget {
    fn default() -> Self {
        Self {
            decoders: Arc::new(Semaphore::new(2)),
            reply_bytes: Arc::new(Semaphore::new(MAX_RESIDENT)),
        }
    }
}

fn load_attachment(file: &crate::attachments::File) -> Option<DynamicImage> {
    match &file.clipboard {
        Some(bytes) => decode_limited(bytes, 8192, 16 * 1024 * 1024),
        None => load_source(&file.path),
    }
}

fn load_source(path: &Path) -> Option<DynamicImage> {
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
    decode_limited(&bytes, 8192, 16 * 1024 * 1024)
}

fn cover(source: DynamicImage, width: u32, height: u32) -> DynamicImage {
    // Crop before resizing so a narrow panorama cannot inflate the intermediate bitmap.
    let (w, h) = (source.width(), source.height());
    let cw = w.min((h * width / height).max(1));
    let ch = h.min((w * height / width).max(1));
    source
        .crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch)
        .thumbnail_exact(width, height)
}

fn render_image(source: DynamicImage) -> Arc<RenderImage> {
    let mut pixels = source.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

pub(super) fn decode_clipboard(bytes: &[u8]) -> Option<DynamicImage> {
    #[cfg(target_os = "macos")]
    if matches!(image::guess_format(bytes), Ok(image::ImageFormat::Tiff)) {
        return decode_image(bytes, image::ImageFormat::Tiff, 8192, 16 * 1024 * 1024);
    }
    decode_limited(bytes, 8192, 16 * 1024 * 1024)
}

fn decode_limited(bytes: &[u8], edge: u32, pixels: u32) -> Option<DynamicImage> {
    let format = image::guess_format(bytes).ok()?;
    if !crate::attachments::image_format(format) {
        return None;
    }
    decode_image(bytes, format, edge, pixels)
}

fn decode_image(
    bytes: &[u8],
    format: image::ImageFormat,
    edge: u32,
    pixels: u32,
) -> Option<DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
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

pub(super) enum Picture {
    Loading { _task: Task<()> },
    Ready(Arc<RenderImage>),
    Unavailable,
}

impl Picture {
    fn release_on_drop(w: &Window, cx: &mut Context<Self>) {
        cx.on_release_in(w, |picture, w, cx| {
            if let Self::Ready(image) = picture {
                cx.drop_image(image.clone(), Some(w));
            }
        })
        .detach();
    }

    fn load_with(
        w: &Window,
        cx: &mut Context<Self>,
        load: impl FnOnce() -> Option<Arc<RenderImage>> + Send + std::panic::UnwindSafe + 'static,
    ) -> Self {
        Self::release_on_drop(w, cx);
        let decoders = cx.default_global::<ImageBudget>().decoders.clone();
        let work = cx.background_spawn(async move {
            let _permit = decoders.acquire().await.ok()?;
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

    pub(super) fn placeholder(&self, cx: &App) -> Div {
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

#[derive(Clone)]
pub(crate) struct Viewer {
    remote: Option<remote::Origin>,
    name: String,
    picture: Entity<Picture>,
    zoom: Option<f32>,
    previous: Option<FocusHandle>,
}

fn encode_png(image: DynamicImage) -> Option<Vec<u8>> {
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

impl Desktop {
    fn export_image(
        &mut self,
        load: impl FnOnce() -> Option<DynamicImage> + Send + 'static,
        save: Option<&str>,
        origin: Option<remote::Origin>,
        cx: &mut Cx,
    ) {
        let prompt = save.map(|name| {
            let name = Path::new(name).with_extension("png");
            cx.prompt_for_new_path(&self.cwd(), name.to_str())
        });
        let decoders = cx.default_global::<ImageBudget>().decoders.clone();
        cx.spawn(async move |view, cx| {
            let destination = match prompt {
                None => None,
                Some(dialog) => match dialog.await {
                    Ok(Ok(Some(path))) => Some(path),
                    Ok(Ok(None)) => return,
                    _ => {
                        let _ = view.update(cx, |s, cx| {
                            s.error =
                                Some(tr("无法打开保存对话框", "Cannot open save dialog").into());
                            cx.notify();
                        });
                        return;
                    }
                },
            };
            if let Some(origin) = &origin
                && !view
                    .read_with(cx, |s, _| origin.current(s))
                    .unwrap_or(false)
            {
                return;
            }
            let result = cx
                .background_spawn(async move {
                    let _permit = decoders.acquire().await.ok()?;
                    let bytes = encode_png(load()?)?;
                    if let Some(mut path) = destination {
                        if path.extension().is_none() {
                            path.set_extension("png");
                            std::fs::File::create_new(&path)
                                .ok()
                                .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes).ok())?;
                        } else if path.extension()?.eq_ignore_ascii_case("png") {
                            std::fs::write(path, bytes).ok()?;
                        } else {
                            return None;
                        }
                        Some(None)
                    } else {
                        Some(Some(bytes))
                    }
                })
                .await;
            let _ = view.update(cx, |s, cx| match result {
                _ if origin.as_ref().is_some_and(|o| !o.current(s)) => (),
                Some(Some(bytes)) => cx.write_to_clipboard(ClipboardItem::new_image(
                    &Image::from_bytes(ImageFormat::Png, bytes),
                )),
                Some(None) => (),
                None => {
                    s.error = Some(
                        tr(
                            "无法复制图片或保存为 PNG",
                            "Could not copy image or save as PNG",
                        )
                        .into(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn export_attachment(
        &mut self,
        file: Arc<crate::attachments::File>,
        save: bool,
        cx: &mut Cx,
    ) {
        let name = file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.export_image(
            move || load_attachment(&file),
            save.then_some(&name),
            None,
            cx,
        );
    }

    pub(super) fn attachment_picture(
        file: Arc<crate::attachments::File>,
        w: &Window,
        cx: &mut Cx,
    ) -> Entity<Picture> {
        cx.new(|cx| Picture::load_with(w, cx, move || load_attachment(&file).map(render_image)))
    }

    pub(super) fn open_attachment(
        &mut self,
        file: Arc<crate::attachments::File>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let name = file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.show_picture(name, Self::attachment_picture(file, w, cx), w, cx);
    }

    fn viewer_context(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        let Picture::Ready(image) = viewer.picture.read(cx) else {
            return;
        };
        let rows = [
            (tr("复制图片", "Copy image"), false),
            (tr("另存为 PNG…", "Save as PNG…"), true),
        ]
        .into_iter()
        .map(|(label, save)| {
            let image = image.clone();
            let name = viewer.name.clone();
            let origin = viewer.remote.clone();
            Entry::new(label, move |s, _, cx| {
                if origin.as_ref().is_some_and(|o| !o.current(s)) {
                    return;
                }
                let image = image.clone();
                s.export_image(
                    move || {
                        let size = image.size(0);
                        let mut pixels = image.as_bytes(0)?.to_vec();
                        for pixel in pixels.as_chunks_mut::<4>().0 {
                            pixel.swap(0, 2);
                        }
                        Some(DynamicImage::ImageRgba8(image::RgbaImage::from_raw(
                            size.width.0 as u32,
                            size.height.0 as u32,
                            pixels,
                        )?))
                    },
                    save.then_some(name.as_str()),
                    origin.clone(),
                    cx,
                );
            })
            .icon(if save { Glyph::Save } else { Glyph::Copy })
        })
        .collect();
        self.open_context(rows, w, cx);
    }

    pub(crate) fn open_image(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let picture =
            cx.new(|cx| Picture::load_with(w, cx, move || load_source(&path).map(render_image)));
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
            remote: None,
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
        if viewer
            .remote
            .as_ref()
            .is_some_and(|origin| !origin.current(self))
        {
            return None;
        }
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
        let body = div()
            .id("image-viewport")
            .min_h_0()
            .flex_1()
            .when(active, |v| {
                v.overflow_scroll().on_click(click(cx, Self::close_image))
            })
            .when(!active, |v| v.overflow_hidden());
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
                        ghost_button(w, cx, "image-out")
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
                        ghost_button(w, cx, "image-in")
                            .debug_selector(|| "image-in".into())
                            .aria_label(tr("放大", "Zoom in"))
                            .child(glyph(Glyph::Plus, 15.))
                            .on_click(set_zoom(Some((zoom * 1.25).min(8.)))),
                    )
                    .child(
                        ghost_button(w, cx, "image-fit")
                            .child(tr("适应窗口", "Fit"))
                            .on_click(set_zoom(None)),
                    )
                    .child(
                        ghost_button(w, cx, "image-actual")
                            .child(tr("实际大小", "Actual size"))
                            .on_click(set_zoom(Some(1.))),
                    );
            }
            #[cfg(target_os = "macos")]
            let body = body.when(active, |body| {
                body.on_pinch(cx.listener(move |s, e: &PinchEvent, _, cx| {
                    if let Some(viewer) = &mut s.viewer {
                        let level = viewer.zoom.unwrap_or(fit) * (1. + e.delta);
                        viewer.zoom = Some(level.clamp(fit.min(0.05), 8.));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
            });
            body.child(
                row()
                    .flex_shrink_0()
                    .min_w_full()
                    .min_h_full()
                    .w(size.width * scale)
                    .h(size.height * scale)
                    .justify_center()
                    .child(
                        div()
                            .id("viewer-picture")
                            .when(active, |picture| {
                                picture
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|s, _, w, cx| {
                                            cx.stop_propagation();
                                            s.viewer_context(w, cx);
                                        }),
                                    )
                                    .on_click(|_, _, cx| cx.stop_propagation())
                            })
                            .flex_shrink_0()
                            .w(size.width * scale)
                            .h(size.height * scale)
                            .child(
                                img(image.clone())
                                    .debug_selector(|| "viewer-image".into())
                                    .size_full(),
                            ),
                    ),
            )
        } else {
            body.child(picture.placeholder(cx))
        };
        if active {
            bar = bar.child(
                ghost_button(w, cx, "image-close")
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
                    .bg(rgb(0).opacity(0.65))
                    .child(bar)
                    .child(body),
            ),
        )
    }
}
