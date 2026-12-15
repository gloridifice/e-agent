use super::*;
use crate::port::transcript::{Index, Source};
use crate::{desktop::Chat, port::Item};
use std::collections::HashMap;

const SOURCE_LIMIT: usize = 20 * 1024 * 1024;
const PIXEL_LIMIT: u32 = 32_000_000;
const GAP: f32 = 6.;
const MAX_RESIDENT: usize = 192 * 1024 * 1024;

fn decode_source(bytes: &[u8]) -> Option<DynamicImage> {
    decode_limited(bytes, PIXEL_LIMIT, PIXEL_LIMIT)
}

struct Photo {
    source: Arc<Vec<u8>>,
    image: Arc<RenderImage>,
    ratio: f32,
    copied: bool,
    copying: Option<Task<()>>,
}

impl Photo {
    fn load(cwd: &Path, path: &str) -> Option<Self> {
        let bytes = e_runtime::transcript_image::load(cwd, path, SOURCE_LIMIT)?;
        let source = decode_source(&bytes)?;
        let ratio = source.height() as f32 / source.width() as f32;
        let preview = if source.width() > 960 || source.height() > 1200 {
            source.thumbnail(960, 1200)
        } else {
            source
        };
        Some(Self {
            source: Arc::new(bytes),
            image: render_image(preview),
            ratio,
            copied: false,
            copying: None,
        })
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let source = self.source.clone();
        self.copying = Some(cx.spawn(async move |photo, cx| {
            let png = cx
                .background_spawn(async move {
                    let _permit = DECODERS.acquire().await.ok()?;
                    let mut png = Cursor::new(Vec::new());
                    decode_source(&source)?
                        .write_to(&mut png, image::ImageFormat::Png)
                        .ok()?;
                    Some(Image::from_bytes(ImageFormat::Png, png.into_inner()))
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
struct Tile {
    id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

fn masonry(width: f32, photos: &[(u64, f32)]) -> (Vec<Tile>, f32) {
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
            let task = cx.spawn_in(w, async move |view, cx| {
                let result = cx
                    .background_spawn(async move {
                        let _permit = DECODERS.acquire().await.ok()?;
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
                    let entity = cx.new(|cx| {
                        cx.on_release_in(w, |photo: &mut Photo, w, cx| {
                            cx.drop_image(photo.image.clone(), Some(w))
                        })
                        .detach();
                        photo
                    });
                    cx.observe(&entity, |_, _, cx| cx.notify()).detach();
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
                            let p = photo.read(cx);
                            bytes += p.source.len() + p.image.as_bytes(0).map_or(0, <[u8]>::len);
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
        if !self.active() || items.first().is_none_or(|i| i.read_images().is_empty()) {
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
        let colors = crate::theme::colors(cx);
        let mut gallery = div()
            .relative()
            .w_full()
            .flex_none()
            .mt(px(GAP))
            .h(px(height));
        for tile in tiles {
            let id = tile.id;
            let Entry::Ready(entity) = &self.entries[&id] else {
                continue;
            };
            let photo = entity.read(cx);
            let image = photo.image.clone();
            let source = photo.source.clone();
            let copied = photo.copied;
            let path = &items
                .iter()
                .flat_map(Item::read_images)
                .find(|r| r.id == id)?
                .path;
            let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
            let (button, hover) = interactive(("read-image", id), w, cx);
            let copy = entity.downgrade();
            gallery = gallery.child(
                button
                    .absolute()
                    .left(px(tile.x))
                    .top(px(tile.y))
                    .w(px(tile.width))
                    .h(px(tile.height))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(click(cx, move |s, w, cx| {
                        let bytes = source.clone();
                        let picture = cx.new(|cx| {
                            Picture::load_with(w, cx, move || {
                                Some(render_image(decode_source(&bytes)?))
                            })
                        });
                        s.show_picture(name.clone(), picture, w, cx);
                    }))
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
                            .border_color(rgb(colors.border)),
                    )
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
                                        .text_color(rgb(if copied {
                                            colors.success
                                        } else {
                                            colors.text
                                        })),
                                )
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let _ = copy.update(cx, Photo::copy);
                                }),
                        )
                    }),
            );
        }
        Some(gallery)
    }
}

impl Chat {
    pub fn invalidate_images(&mut self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        for (index, row) in self.transcript.rows.iter().enumerate() {
            if self.transcript.items[row.items.clone()]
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
