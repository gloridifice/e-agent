use super::*;
use crate::attachments::File;
use resvg::{
    tiny_skia::{ColorU8, FilterQuality, Pixmap, PixmapPaint, Transform},
    usvg,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{LazyLock, Weak},
};
use yummy_gpui::kit::base::ElementExt;

pub(in crate::ui) const WIDTH: f32 = 108.;
pub(in crate::ui) const HEIGHT: f32 = 96.;
const PAD: f32 = 8.;
const SCALE: u32 = 2;
const W: u32 = WIDTH as u32 * SCALE;
const H: u32 = HEIGHT as u32 * SCALE;

const MAX_PHOTOS: usize = 128;

struct CachedPhoto {
    file: Weak<File>,
    tilt: i32,
    picture: Entity<Picture>,
    visible: bool,
}

#[derive(Clone, Default)]
pub(crate) struct CardImages(Rc<RefCell<VecDeque<CachedPhoto>>>);

impl CardImages {
    pub(crate) fn begin_frame(&self, thumbnails: bool) {
        self.0.borrow_mut().retain_mut(|entry| {
            entry.visible = false;
            thumbnails && entry.file.strong_count() > 0
        });
    }

    fn get(&self, file: &Arc<File>, tilt: i32, w: &Window, cx: &mut Cx) -> Option<Entity<Picture>> {
        let mut cache = self.0.borrow_mut();
        // Draft, history and sent cards share an import, but reimporting a path can change its contents.
        let key = Arc::downgrade(file);
        let mut entry = if let Some(i) = cache
            .iter()
            .position(|e| e.file.ptr_eq(&key) && e.tilt == tilt)
        {
            cache.remove(i)?
        } else {
            if cache.len() >= MAX_PHOTOS {
                let oldest = cache.iter().position(|e| !e.visible)?;
                cache.remove(oldest);
            }
            let file = file.clone();
            let picture = cx.new(|cx| Picture::load_with(w, cx, move || photo(&file, tilt)));
            cx.observe(&picture, |_, _, cx| cx.notify()).detach();
            CachedPhoto {
                file: key,
                tilt,
                picture,
                visible: true,
            }
        };
        entry.visible = true;
        let picture = entry.picture.clone();
        cache.push_back(entry);
        Some(picture)
    }
}

#[derive(Clone, Copy, Hash)]
pub(in crate::ui) enum Sheet {
    Paper,
    Archive,
}

impl Sheet {
    pub(in crate::ui) fn for_path(path: &Path) -> Self {
        let ext = path.extension().unwrap_or_default().to_string_lossy();
        match ext.to_ascii_lowercase().as_str() {
            "zip" | "7z" | "rar" | "tar" | "tgz" | "gz" | "bz2" | "xz" | "zst" | "cab" => {
                Sheet::Archive
            }
            _ => Sheet::Paper,
        }
    }

    fn render(self, pixmap: &mut Pixmap, transform: Transform) -> Option<()> {
        let svg = match self {
            Sheet::Paper => include_str!("../../../assets/attachments/paper.svg"),
            Sheet::Archive => include_str!("../../../assets/attachments/archive.svg"),
        };
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        Some(())
    }

    fn placeholder_color(self) -> Rgba {
        rgb(match self {
            Sheet::Paper => 0xdce5f4,
            Sheet::Archive => 0xffd48c,
        })
    }
}

fn surface(tilt: i32) -> Option<(Pixmap, Transform)> {
    let pad = if tilt == 0 { 0 } else { PAD as u32 * SCALE };
    let pixels = Pixmap::new(W + 2 * pad, H + 2 * pad)?;
    let transform = if tilt == 0 {
        Transform::identity()
    } else {
        Transform::from_rotate_at(tilt as f32, W as f32 / 2., H as f32 / 2.)
            .post_translate(pad as f32, pad as f32)
    };
    Some((pixels, transform))
}

fn texture(pixels: Pixmap) -> Arc<RenderImage> {
    let bgra = image::RgbaImage::from_fn(pixels.width(), pixels.height(), |x, y| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        image::Rgba([p.blue(), p.green(), p.red(), p.alpha()])
    });
    Arc::new(RenderImage::new([image::Frame::new(bgra)]))
}

// Only the two bundled illustrations share the asset cache, never user files.
impl Asset for Sheet {
    type Source = (Sheet, i32);
    type Output = Option<Arc<RenderImage>>;

    fn load(
        (sheet, tilt): Self::Source,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            let (mut pixels, transform) = surface(tilt)?;
            sheet.render(&mut pixels, transform.pre_scale(SCALE as f32, SCALE as f32))?;
            Some(texture(pixels))
        }
    }
}

struct DeliveredSheet;

impl Asset for DeliveredSheet {
    type Source = (Sheet, u32, u32);
    type Output = Option<Arc<RenderImage>>;

    fn load(
        (sheet, width, height): Self::Source,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            let mut pixels = Pixmap::new(width, height)?;
            let mut samples = Pixmap::new(width.checked_mul(2)?, height.checked_mul(2)?)?;
            let transform = Transform::from_scale(
                samples.width() as f32 / WIDTH,
                samples.height() as f32 / HEIGHT,
            );
            sheet.render(&mut samples, transform)?;
            // An aligned half-scale averages 2×2 premultiplied samples per device pixel.
            pixels.draw_pixmap(
                0,
                0,
                samples.as_ref(),
                &PixmapPaint {
                    quality: FilterQuality::Bilinear,
                    ..Default::default()
                },
                Transform::from_scale(0.5, 0.5),
                None,
            );
            Some(texture(pixels))
        }
    }
}

fn photo(file: &File, tilt: i32) -> Option<Arc<RenderImage>> {
    let photo = cover(load_attachment(file)?, W, H);
    if tilt == 0 {
        return Some(render_image(photo));
    }
    static MASK: LazyLock<Option<Pixmap>> = LazyLock::new(|| {
        let mut art = Pixmap::new(W, H)?;
        let mask = include_str!("../../../assets/attachments/photo.svg");
        let tree = usvg::Tree::from_str(mask, &usvg::Options::default()).ok()?;
        resvg::render(
            &tree,
            Transform::from_scale(SCALE as f32, SCALE as f32),
            &mut art.as_mut(),
        );
        Some(art)
    });
    let mut art = MASK.as_ref()?.clone();
    for (dst, src) in art.pixels_mut().iter_mut().zip(photo.into_rgba8().pixels()) {
        let [r, g, b, a] = src.0;
        // Keep the white rim and rounded silhouette from the mask.
        let opacity = u32::from(a) * (255 - u32::from(dst.demultiply().red())) / 255;
        let blend = |v: u8| (255 - (255 - u32::from(v)) * opacity / 255) as u8;
        *dst = ColorU8::from_rgba(blend(r), blend(g), blend(b), dst.alpha()).premultiply();
    }
    let (mut pixels, transform) = surface(tilt)?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    pixels.draw_pixmap(0, 0, art.as_ref(), &paint, transform, None);
    Some(texture(pixels))
}

#[derive(Clone)]
enum ReadyArt {
    Photo(Entity<Picture>),
    File(Sheet, Option<Arc<RenderImage>>),
}

#[derive(Clone, IntoElement)]
pub(in crate::ui) struct CardArt(ReadyArt, i32);

impl CardArt {
    pub(in crate::ui) fn prepare(
        images: &CardImages,
        card: &crate::attachments::Card,
        tilt: i32,
        thumbnails: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<Self> {
        if thumbnails
            && let Some(file) = card.file.as_ref().filter(|file| file.image)
            && let Some(picture) = images.get(file, tilt, w, cx)
        {
            if matches!(picture.read(cx), Picture::Loading { .. }) {
                // Keep the previous angle visible while the new texture is prepared.
                let key = Arc::downgrade(file);
                let cache = images.0.borrow();
                let old = cache.iter().rev().find(|e| {
                    e.file.ptr_eq(&key) && matches!(e.picture.read(cx), Picture::Ready(_))
                })?;
                return Some(Self(ReadyArt::Photo(old.picture.clone()), old.tilt));
            }
            return Some(Self(ReadyArt::Photo(picture), tilt));
        }
        let sheet = Sheet::for_path(&card.path);
        let image = w.use_asset::<Sheet>(&(sheet, tilt), cx)?;
        Some(Self(ReadyArt::File(sheet, image), tilt))
    }

    pub(in crate::ui) fn delivered_file(sheet: Sheet) -> impl IntoElement {
        canvas(
            move |bounds, w, cx| {
                if !bounds.intersects(&w.content_mask().bounds) {
                    return None;
                }
                // GPUI snaps each edge when painting, so rounding just the size can be off by a pixel.
                let start = w.pixel_snap_point(bounds.origin);
                let end = w.pixel_snap_point(bounds.bottom_right());
                let scale = w.scale_factor();
                let width = (f32::from(end.x - start.x) * scale).round() as u32;
                let height = (f32::from(end.y - start.y) * scale).round() as u32;
                w.use_asset::<DeliveredSheet>(&(sheet, width, height), cx)
            },
            move |bounds, image, w, _| match image {
                Some(Some(image)) => {
                    let _ = w.paint_image(bounds, bounds, Corners::default(), image, 0, false);
                }
                Some(None) => w.paint_quad(
                    fill(bounds, sheet.placeholder_color())
                        .corner_radii(Corners::all(w.rem_size() / 2.)),
                ),
                None => {}
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    pub(in crate::ui) fn delivered_photo(
        document: &crate::content::links::documents::Document,
        offset: usize,
        thumbnails: bool,
        tilt: i32,
        w: &mut Window,
        cx: &mut App,
    ) -> Div {
        let frame = div().size_full().relative();
        let placeholder = |frame: Div, cx: &App| {
            frame.justify_center().items_center().flex().child(
                glyph(Glyph::Image, 24.).text_color(rgb(crate::theme::colors(cx).text_secondary)),
            )
        };
        if !thumbnails {
            return placeholder(frame, cx);
        }
        let state = w.use_keyed_state(("delivery-photo", offset), cx, |_, _| {
            None::<(Weak<File>, Entity<Picture>)>
        });
        let key = Arc::downgrade(&document.file);
        if let Some((old, picture)) = state.read(cx)
            && old.ptr_eq(&key)
        {
            if matches!(picture.read(cx), Picture::Ready(_)) {
                return frame.child(Self(ReadyArt::Photo(picture.clone()), tilt));
            }
            return placeholder(frame, cx);
        }
        // Measuring a long reply must not decode its offscreen images.
        let document = document.clone();
        placeholder(frame, cx).on_prepaint(move |bounds, w, cx| {
            if !bounds.intersects(&w.content_mask().bounds) {
                return;
            }
            state.update(cx, |cached, cx| {
                if cached.as_ref().is_some_and(|(old, _)| old.ptr_eq(&key)) {
                    return;
                }
                let picture = cx.new(|cx| {
                    Picture::load_with(w, cx, move || {
                        let bytes = document.read()?;
                        photo(&bytes, tilt)
                    })
                });
                cx.observe(&picture, |_, _, cx| cx.notify()).detach();
                *cached = Some((key, picture));
            });
        })
    }

    pub(in crate::ui) fn sheet(&self) -> Option<Sheet> {
        match self.0 {
            ReadyArt::File(sheet, _) => Some(sheet),
            ReadyArt::Photo(_) => None,
        }
    }
}

fn file_placeholder(sheet: Sheet) -> Div {
    div().size_full().rounded_lg().bg(sheet.placeholder_color())
}

impl RenderOnce for CardArt {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_photo = self.sheet().is_none();
        let image = match self.0 {
            ReadyArt::Photo(picture) => match picture.read(cx) {
                Picture::Ready(image) => image.clone(),
                other => {
                    return other
                        .placeholder(cx)
                        .rounded_lg()
                        .bg(rgb(crate::theme::colors(cx).surface))
                        .into_any_element();
                }
            },
            ReadyArt::File(_, Some(image)) => image,
            ReadyArt::File(sheet, None) => return file_placeholder(sheet).into_any_element(),
        };
        if self.1 == 0 {
            return div()
                .relative()
                .size_full()
                .child(
                    img(image)
                        .size_full()
                        .when(is_photo, |i| i.rounded(px(10.))),
                )
                .when(is_photo, |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(0xffffff).opacity(0.35)),
                    )
                })
                .into_any_element();
        }
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let padded = bounds.dilate(bounds.size.width * (PAD / WIDTH));
                let _ = w.paint_image(padded, padded, Corners::default(), image, 0, false);
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}
