use super::*;
use crate::port::transcript::{Index, Source};
use crate::{desktop::Chat, port::Item};
use std::collections::HashMap;

mod replies;
pub(crate) use replies::ReplyImages;

const SOURCE_LIMIT: usize = 20 * 1024 * 1024;
const PIXEL_LIMIT: u32 = 32_000_000;
const GAP: f32 = 6.;

fn decode_source(bytes: &[u8]) -> Option<DynamicImage> {
    decode_limited(bytes, PIXEL_LIMIT, PIXEL_LIMIT)
}

enum Location {
    File(PathBuf),
    Web(url::Url),
}

struct Photo {
    location: Location,
    source: Arc<Vec<u8>>,
    image: Arc<RenderImage>,
    ratio: f32,
    copied: bool,
    copying: Option<Task<()>>,
}

impl Photo {
    fn load(cwd: &Path, path: &str) -> Option<Self> {
        let bytes = e_runtime::transcript_image::load(cwd, path, SOURCE_LIMIT)?;
        Self::from_bytes(Location::File(cwd.join(path)), bytes)
    }

    fn from_bytes(location: Location, bytes: Vec<u8>) -> Option<Self> {
        let source = decode_source(&bytes)?;
        let ratio = source.height() as f32 / source.width() as f32;
        let preview = if source.width() > 960 || source.height() > 1200 {
            source.thumbnail(960, 1200)
        } else {
            source
        };
        Some(Self {
            location,
            source: Arc::new(bytes),
            image: render_image(preview),
            ratio,
            copied: false,
            copying: None,
        })
    }

    fn resident_bytes(&self) -> usize {
        self.source.len() + self.image.as_bytes(0).map_or(0, <[u8]>::len)
    }

    fn install(self, w: &Window, cx: &mut Cx) -> Entity<Self> {
        let entity = cx.new(|cx| {
            cx.on_release_in(w, |photo: &mut Photo, w, cx| {
                cx.drop_image(photo.image.clone(), Some(w))
            })
            .detach();
            self
        });
        cx.observe(&entity, |_, _, cx| cx.notify()).detach();
        entity
    }
}

pub(super) trait TileSource: Sized + 'static {
    fn path(&self) -> Option<&Path> {
        None
    }
    fn copied(&self) -> bool;
    fn open_tile(entity: &Entity<Self>, desktop: &mut Desktop, w: &mut Window, cx: &mut Cx);
    fn copy_tile(&mut self, cx: &mut Context<Self>);
}

impl TileSource for Photo {
    fn path(&self) -> Option<&Path> {
        match &self.location {
            Location::File(path) => Some(path),
            Location::Web(_) => None,
        }
    }
    fn copied(&self) -> bool {
        self.copied
    }
    fn open_tile(entity: &Entity<Self>, s: &mut Desktop, w: &mut Window, cx: &mut Cx) {
        let bytes = entity.read(cx).source.clone();
        let picture = cx.new(|cx| {
            Picture::load_with(w, cx, move || Some(render_image(decode_source(&bytes)?)))
        });
        let title = match &entity.read(cx).location {
            Location::File(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Location::Web(url) => url.host_str().unwrap_or_default().to_owned(),
        };
        s.show_picture(title, picture, w, cx);
    }

    fn copy_tile(&mut self, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let decoders = cx.default_global::<ImageBudget>().decoders.clone();
        self.copying = Some(cx.spawn(async move |photo, cx| {
            let png = cx
                .background_spawn(async move {
                    let _permit = decoders.acquire().await.ok()?;
                    Some(Image::from_bytes(
                        ImageFormat::Png,
                        encode_png(decode_source(&source)?)?,
                    ))
                })
                .await;
            let Some(png) = png else { return };
            let _ = photo.update(cx, |photo, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&png));
                photo.copied = true;
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = photo.update(cx, |photo, cx| {
                photo.copied = false;
                cx.notify();
            });
        }));
    }
}

enum Entry {
    Loading { _task: Task<()> },
    Ready(Entity<Photo>),
}

#[derive(Default)]
pub(crate) struct Gallery {
    seen: HashMap<u64, Source>,
    entries: HashMap<u64, Entry>,
    pub width: f32,
    pub dirty: bool,
    pub heights: HashMap<usize, f32>,
    pub viewport: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Tile {
    id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

pub(super) fn masonry(width: f32, photos: &[(u64, f32)]) -> (Vec<Tile>, f32) {
    let count = (((width + GAP) / (220. + GAP)).round() as usize)
        .min(photos.len())
        .max(1);
    let column = ((width + GAP) / count as f32 - GAP).clamp(1., 480.);
    let mut bottoms = vec![0f32; count];
    let mut tiles = Vec::with_capacity(photos.len());
    for &(id, ratio) in photos {
        let (i, bottom) = bottoms
            .iter_mut()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        let width = column.min(600. / ratio);
        let height = width * ratio;
        tiles.push(Tile {
            id,
            x: i as f32 * (column + GAP),
            y: *bottom,
            width,
            height,
        });
        *bottom += height + GAP;
    }
    (tiles, bottoms.into_iter().fold(0., f32::max))
}

impl Gallery {
    pub fn active(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn sync(
        &mut self,
        k: Key,
        items: &[Item],
        index: &Index,
        cwd: &Path,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Vec<u64> {
        let mut evicted = Vec::new();
        self.seen
            .retain(|_, source| index.current(*source).is_some());
        self.entries.retain(|id, _| self.seen.contains_key(id));
        self.dirty = true;
        self.heights.clear();
        for (i, read) in items
            .iter()
            .enumerate()
            .rev()
            .flat_map(|(i, item)| item.read_images().iter().map(move |read| (i, read)))
        {
            let id = read.id;
            let source = index.source(i);
            if self.seen.insert(id, source).is_some() {
                continue;
            }
            if self.entries.len() >= 64
                && let Some(oldest) = self.entries.keys().copied().min()
            {
                if oldest > id {
                    continue;
                }
                if let Some(Entry::Ready(_)) = self.entries.remove(&oldest) {
                    evicted.push(oldest);
                }
            }
            let cwd = cwd.to_owned();
            let path = read.path.clone();
            let decoders = cx.default_global::<ImageBudget>().decoders.clone();
            let task = cx.spawn_in(w, async move |view, cx| {
                let result = cx
                    .background_spawn(async move {
                        let _permit = decoders.acquire().await.ok()?;
                        std::panic::catch_unwind(|| Photo::load(&cwd, &path))
                            .ok()
                            .flatten()
                    })
                    .await;
                let _ = view.update_in(cx, |desktop, w, cx| {
                    let Some(chat) = desktop.chats.get_mut(&k) else {
                        return;
                    };
                    if chat.transcript.index.current(source).is_none()
                        || chat.gallery.seen.get(&id) != Some(&source)
                        || !matches!(chat.gallery.entries.get(&id), Some(Entry::Loading { .. }))
                    {
                        return;
                    }
                    chat.gallery.entries.remove(&id);
                    let Some(photo) = result else { return };
                    let entity = photo.install(w, cx);
                    chat.gallery.entries.insert(id, Entry::Ready(entity));
                    let mut bytes = 0;
                    let mut removed = Vec::new();
                    for r in chat
                        .transcript
                        .items
                        .iter()
                        .rev()
                        .flat_map(Item::read_images)
                    {
                        if let Some(Entry::Ready(photo)) = chat.gallery.entries.get(&r.id) {
                            bytes += photo.read(cx).resident_bytes();
                            if bytes > MAX_RESIDENT {
                                removed.push(r.id);
                            }
                        }
                    }
                    chat.evict_images(&removed);
                    chat.invalidate_images(&[id]);
                    cx.notify();
                });
            });
            self.entries.insert(id, Entry::Loading { _task: task });
        }
        evicted
    }

    fn tiles(&self, items: &[Item], cx: &App) -> (Vec<Tile>, f32) {
        if !self.active() || items.iter().all(|i| i.read_images().is_empty()) {
            return (Vec::new(), 0.);
        }
        let photos: Vec<_> = items
            .iter()
            .flat_map(Item::read_images)
            .filter_map(|r| {
                let Entry::Ready(photo) = self.entries.get(&r.id)? else {
                    return None;
                };
                Some((r.id, photo.read(cx).ratio))
            })
            .collect();
        masonry(self.width, &photos)
    }

    pub fn expired(&self, items: &[Item], remaining: f32, cx: &App, out: &mut Vec<u64>) {
        if remaining < 0. {
            out.extend(
                items
                    .iter()
                    .flat_map(Item::read_images)
                    .map(|r| r.id)
                    .filter(|id| self.entries.contains_key(id)),
            );
        } else {
            let (tiles, height) = self.tiles(items, cx);
            out.extend(
                tiles
                    .iter()
                    .filter(|t| height - t.y - t.height > remaining)
                    .map(|t| t.id),
            );
        }
    }

    pub fn render(&self, items: &[Item], w: &mut Window, cx: &Cx) -> Option<Div> {
        let (tiles, height) = self.tiles(items, cx);
        if tiles.is_empty() {
            return None;
        }
        let mut gallery = surface(height);
        for tile in tiles {
            let Entry::Ready(entity) = &self.entries[&tile.id] else {
                continue;
            };
            gallery = gallery.child(tile.render(entity, cx.weak_entity(), w, cx));
        }
        Some(gallery)
    }
}

pub(super) fn surface(height: f32) -> Div {
    div()
        .relative()
        .w_full()
        .flex_none()
        .mt(px(GAP))
        .h(px(height))
}

impl Tile {
    fn frame(self, button: Stateful<Div>, image: Arc<RenderImage>, cx: &App) -> Stateful<Div> {
        button
            .debug_selector(|| "gallery-image".into())
            .absolute()
            .left(px(self.x))
            .top(px(self.y))
            .w(px(self.width))
            .h(px(self.height))
            .rounded(px(6.))
            .overflow_hidden()
            .cursor_pointer()
            .child(
                img(image)
                    .size_full()
                    .rounded(px(6.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(crate::theme::colors(cx).border)),
            )
    }

    fn render(
        self,
        entity: &Entity<Photo>,
        view: WeakEntity<Desktop>,
        w: &mut Window,
        cx: &App,
    ) -> Stateful<Div> {
        self.interactive(entity, entity.read(cx).image.clone(), view, w, cx)
    }

    pub(super) fn interactive<T: TileSource>(
        self,
        entity: &Entity<T>,
        image: Arc<RenderImage>,
        view: WeakEntity<Desktop>,
        w: &mut Window,
        cx: &App,
    ) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        let copied = entity.read(cx).copied();
        let target = entity.clone();
        let menu_target = entity.clone();
        let menu_view = view.clone();
        let id = entity.entity_id();
        let (button, hover) = interactive(("gallery-image", id), w, cx);
        let copy = entity.downgrade();
        self.frame(button, image, cx)
            .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                cx.stop_propagation();
                let open = menu_target.clone();
                let copy = open.clone();
                let path = open
                    .read(cx)
                    .path()
                    .map(|p| p.to_string_lossy().into_owned());
                let _ = menu_view.update(cx, |s, cx| {
                    let mut rows = vec![
                        menus::Entry::new(tr("查看原图", "View image"), move |s, w, cx| {
                            T::open_tile(&open, s, w, cx)
                        })
                        .icon(Glyph::Image),
                        menus::Entry::new(tr("复制图片", "Copy image"), move |_, _, cx| {
                            copy.update(cx, T::copy_tile)
                        })
                        .icon(Glyph::Copy),
                    ];
                    if let Some(path) = path {
                        rows.push(
                            menus::Entry::copy(tr("复制图片路径", "Copy image path"), path)
                                .icon(Glyph::Link),
                        );
                    }
                    s.open_context(rows, w, cx)
                });
            })
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                let _ = view.update(cx, |s, cx| T::open_tile(&target, s, w, cx));
            })
            .when(hover > 0. || copied, |tile| {
                tile.child(
                    row()
                        .id(("copy-image", id))
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(26.))
                        .justify_center()
                        .rounded(px(6.))
                        .bg(rgb(colors.surface))
                        .opacity(if copied { 1. } else { hover })
                        .child(
                            glyph(if copied { Glyph::Check } else { Glyph::Copy }, 15.)
                                .text_color(rgb(if copied { colors.success } else { colors.text })),
                        )
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = copy.update(cx, T::copy_tile);
                        }),
                )
            })
    }
}

impl Chat {
    pub fn invalidate_images(&mut self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        for (index, row) in self.transcript.rows.iter().enumerate() {
            let Some(range) = row.gallery_range() else {
                continue;
            };
            if self.transcript.items[range]
                .iter()
                .flat_map(Item::read_images)
                .any(|r| ids.contains(&r.id))
            {
                if let Some(list) = &self.viewport.list {
                    list.remeasure_items(index..index + 1);
                }
                self.gallery.heights.remove(&index);
            }
        }
        self.gallery.dirty = true;
    }

    pub fn evict_images(&mut self, ids: &[u64]) {
        for id in ids {
            self.gallery.entries.remove(id);
        }
        self.invalidate_images(ids);
    }
}

#[cfg(test)]
mod tests {
    use super::{Photo, SOURCE_LIMIT, masonry};

    #[test]
    fn gallery_reflows_to_shortest_column_without_cropping() {
        let pictures = [(1, 2.), (2, 0.5), (3, 1.)];
        let (wide, height) = masonry(446., &pictures);
        assert_eq!((wide[0].width, wide[0].height), (220., 440.));
        assert_eq!((wide[1].x, wide[1].y), (226., 0.));
        assert_eq!((wide[2].x, wide[2].y), (226., 116.));
        assert_eq!(height, 446.);
        let (narrow, _) = masonry(180., &pictures);
        assert!(
            narrow
                .windows(2)
                .all(|p| p[1].x == 0. && p[1].y >= p[0].y + p[0].height + 6.)
        );
        assert_eq!(masonry(900., &pictures[1..2]).0[0].width, 480.);
    }

    #[test]
    fn gallery_decodes_supported_formats_and_uses_the_first_gif_frame() {
        use image::{Frame, RgbImage, Rgba, RgbaImage, codecs::gif::GifEncoder};
        let dir = tempfile::tempdir().unwrap();
        for name in ["image.png", "image.jpg", "image.webp", "image.bmp"] {
            RgbImage::new(8, 4).save(dir.path().join(name)).unwrap();
            let photo = Photo::load(dir.path(), name).unwrap();
            assert_eq!(photo.ratio, 0.5, "{name}");
        }
        let mut gif = Vec::new();
        let colors = [Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255])];
        GifEncoder::new(&mut gif)
            .encode_frames(colors.map(|color| Frame::new(RgbaImage::from_pixel(2, 2, color))))
            .unwrap();
        let frame = super::decode_source(&gif).unwrap().to_rgba8();
        assert_eq!(*frame.get_pixel(0, 0), colors[0]);
    }

    #[test]
    fn gallery_enforces_file_and_pixel_budgets_independently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.bmp");
        image::RgbImage::new(2, 2).save(&path).unwrap();
        assert!(Photo::load(dir.path(), "image.bmp").is_some());
        let bmp = std::fs::read(&path).unwrap();
        assert!(super::decode_limited(&bmp, 2, 4).is_some());
        assert!(super::decode_limited(&bmp, 2, 3).is_none());
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(SOURCE_LIMIT as u64 + 1)
            .unwrap();
        assert!(Photo::load(dir.path(), "image.bmp").is_none());
    }
}
