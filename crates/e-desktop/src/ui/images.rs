use super::*;
use e_native_ui::components::motion::scalar_when;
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

#[derive(Default)]
struct BrandMarks(std::collections::HashMap<(u32, u32), Arc<RenderImage>>);

impl Global for BrandMarks {}

pub(super) fn brand_mark(size: f32, w: &Window, cx: &mut App) -> impl IntoElement {
    let accent = crate::theme::colors(cx).accent;
    let edge = (size * w.scale_factor()).round() as u32;
    let image = cx
        .default_global::<BrandMarks>()
        .0
        .entry((accent, edge))
        .or_insert_with(|| {
            let mut logo = image::load_from_memory(include_bytes!("../../../../readme/logo.png"))
                .expect("embedded e logo")
                .thumbnail_exact(edge, edge)
                .into_rgba8();
            let [_, r, g, b] = accent.to_be_bytes();
            for pixel in logo.pixels_mut() {
                pixel.0 = [r, g, b, pixel[3]];
            }
            render_image(DynamicImage::ImageRgba8(logo))
        });
    img(image.clone()).size(px(size)).flex_shrink_0()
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
    canvas: Option<u32>,
    zoom: Option<f32>,
    animate_zoom: bool,
    // Offset from the viewport center in unscaled image units.
    pan: Point<Pixels>,
    drag_at: Option<Point<Pixels>>,
    previous: Option<FocusHandle>,
}

#[derive(Clone, Copy)]
struct ImageViewport {
    image: Size<Pixels>,
    viewport: Size<Pixels>,
    fit: f32,
}

impl ImageViewport {
    fn new(image: Size<Pixels>, viewport: Size<Pixels>) -> Self {
        let fit = (viewport.width / image.width)
            .min(viewport.height / image.height)
            .min(1.);
        Self {
            image,
            viewport,
            fit,
        }
    }

    fn pan_limit(self, scale: f32) -> Point<Pixels> {
        point(
            ((self.image.width - self.viewport.width / scale) / 2.).max(px(0.)),
            ((self.image.height - self.viewport.height / scale) / 2.).max(px(0.)),
        )
    }

    fn clamp_pan(self, pan: Point<Pixels>, scale: f32) -> Point<Pixels> {
        let limit = self.pan_limit(scale);
        point(
            pan.x.clamp(-limit.x, limit.x),
            pan.y.clamp(-limit.y, limit.y),
        )
    }
}

impl Viewer {
    fn input_scale(&self, view: ImageViewport, painted_scale: f32) -> f32 {
        if self.animate_zoom {
            painted_scale
        } else {
            self.zoom.unwrap_or(view.fit)
        }
    }

    fn set_zoom(
        &mut self,
        view: ImageViewport,
        painted_scale: f32,
        level: Option<f32>,
        animate: bool,
    ) {
        let current = self.input_scale(view, painted_scale);
        self.zoom = level.map(|level| level.clamp(view.fit.min(0.05), 8.));
        self.pan = self.zoom.map_or(Point::default(), |target| {
            view.clamp_pan(
                self.pan,
                if animate {
                    current
                } else {
                    current.min(target)
                },
            )
        });
        self.animate_zoom = animate;
    }

    fn pan_by(&mut self, view: ImageViewport, painted_scale: f32, delta: Point<Pixels>) -> bool {
        let scale = self.input_scale(view, painted_scale);
        let old = view.clamp_pan(self.pan, scale);
        self.pan = view.clamp_pan(old + delta / scale, scale);
        if self.pan == old {
            return false;
        }
        self.zoom = Some(scale);
        self.animate_zoom = false;
        true
    }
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
                            s.local_error(tr("无法打开保存对话框", "Cannot open save dialog"));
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
                    s.local_error(tr(
                        "无法复制图片或保存为 PNG",
                        "Could not copy image or save as PNG",
                    ));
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

    pub(crate) fn open_svg(&mut self, image: Arc<RenderImage>, w: &mut Window, cx: &mut Cx) {
        let picture = cx.new(|_| Picture::Ready(image));
        self.show_picture("SVG".into(), picture, w, cx).canvas =
            Some(crate::theme::colors(cx).panel);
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
    ) -> &mut Viewer {
        cx.observe(&picture, |_, _, cx| cx.notify()).detach();
        let previous = w.focused(cx);
        w.focus(&self.focus, cx);
        cx.notify();
        self.viewer.insert(Viewer {
            canvas: None,
            remote: None,
            name,
            picture,
            zoom: None,
            animate_zoom: false,
            pan: Point::default(),
            drag_at: None,
            previous,
        })
    }

    pub(super) fn close_image(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(previous) = self.viewer.take().and_then(|v| v.previous) {
            w.focus(&previous, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_image_drag(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            viewer.drag_at = None;
        }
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
        let corners = super::frame_corners(w, cx);
        // Keep the rectangular pan viewport clear of the curved bottom edge.
        let bottom = corners.bottom_left.max(corners.bottom_right);
        let mut bar = row()
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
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
            .mb(bottom)
            .relative()
            .min_h_0()
            .flex_1()
            .overflow_hidden()
            .when(active, |v| {
                v.on_click(cx.listener(|s, event: &ClickEvent, w, cx| {
                    if let ClickEvent::Mouse(event) = event
                        && (event.up.position - event.down.position).magnitude() <= 4.
                    {
                        s.close_image(w, cx);
                    }
                }))
            });
        let body = if let Picture::Ready(image) = picture {
            let viewport = crate::ui::client_bounds(w).size;
            let view = ImageViewport::new(
                image.size(0).map(|d| px(d.0 as f32 / w.scale_factor())),
                size(
                    viewport.width,
                    (viewport.height - px(BAR_HEIGHT) - bottom).max(px(1.)),
                ),
            );
            let zoom = viewer.zoom.unwrap_or(view.fit);
            let scale = w.with_element_namespace(format!("image-zoom:{viewport:?}"), |w| {
                scalar_when(
                    ("scale", viewer.picture.entity_id()),
                    zoom,
                    150.,
                    viewer.animate_zoom,
                    w,
                    cx,
                )
            });
            let set_zoom = |level| {
                click(cx, move |s, _, _| {
                    if let Some(viewer) = &mut s.viewer {
                        viewer.set_zoom(view, scale, level, true);
                    }
                })
            };
            if active {
                bar = bar
                    .child(
                        ghost_button(w, cx, "image-out")
                            .aria_label(tr("缩小", "Zoom out"))
                            .child(glyph(Glyph::Minus, 15.))
                            .on_click(set_zoom(Some(zoom / 1.25))),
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
                            .aria_label(tr("放大", "Zoom in"))
                            .child(glyph(Glyph::Plus, 15.))
                            .on_click(set_zoom(Some(zoom * 1.25))),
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
            let body = body.when(active, |body| {
                let on_move = cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                    if let Some(viewer) = &mut s.viewer
                        && let Some(last) = viewer.drag_at.take()
                        && e.dragging()
                    {
                        viewer.drag_at = Some(e.position);
                        if viewer.pan_by(view, scale, e.position - last) {
                            cx.notify();
                        }
                    }
                });
                let on_up = cx.listener(|s, _: &MouseUpEvent, _, _| s.cancel_image_drag());
                body.on_scroll(cx.listener(move |s, e: &ScrollEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(viewer) = &mut s.viewer {
                        match e.delta {
                            ScrollDelta::Lines(delta) if delta.y != 0. => {
                                let level =
                                    viewer.input_scale(view, scale) * 1.25_f32.powf(delta.y / 3.);
                                viewer.set_zoom(view, scale, Some(level), false);
                                cx.notify();
                            }
                            ScrollDelta::Pixels(delta) if viewer.pan_by(view, scale, delta) => {
                                cx.notify();
                            }
                            _ => {}
                        }
                    }
                }))
                .on_pinch(cx.listener(move |s, e: &PinchEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(viewer) = &mut s.viewer
                        && e.delta != 0.
                    {
                        let level = viewer.input_scale(view, scale) * (1. + e.delta);
                        viewer.set_zoom(view, scale, Some(level), false);
                        cx.notify();
                    }
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, w, _| {
                            // A drag can leave the picture and viewport before its release.
                            w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                                if phase.capture() {
                                    on_move(e, w, cx);
                                }
                            });
                            w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                                if phase.capture() && e.button == MouseButton::Left {
                                    on_up(e, w, cx);
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            });
            let pan = view.clamp_pan(viewer.pan, scale) * scale;
            let displayed = view.image.map(|side| side * scale);
            let can_pan = view.pan_limit(scale) != Point::default();
            body.child(
                div()
                    .id("viewer-picture")
                    .when_some(viewer.canvas, |v, bg| v.bg(rgb(bg)))
                    .absolute()
                    .left((view.viewport.width - displayed.width) / 2. + pan.x)
                    .top((view.viewport.height - displayed.height) / 2. + pan.y)
                    .w(displayed.width)
                    .h(displayed.height)
                    .when(active, |picture| {
                        picture
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                    // The backdrop must not see a click that starts on the picture.
                                    cx.stop_propagation();
                                    if let Some(viewer) = &mut s.viewer
                                        && can_pan
                                    {
                                        viewer.drag_at = Some(e.position);
                                    }
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|s, _, w, cx| {
                                    cx.stop_propagation();
                                    s.viewer_context(w, cx);
                                }),
                            )
                    })
                    .child(
                        img(image.clone())
                            .debug_selector(|| "viewer-image".into())
                            .size_full(),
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
                    .rounded_tl(corners.top_left)
                    .rounded_tr(corners.top_right)
                    .rounded_bl(corners.bottom_left)
                    .rounded_br(corners.bottom_right)
                    .bg(rgb(0).opacity(0.65))
                    .child(bar)
                    .child(body),
            ),
        )
    }
}
