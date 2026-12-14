use std::{collections::VecDeque, sync::Arc};

use ratex_font::FontId;
use ratex_types::{color::Color, display_item::DisplayItem, math_style::MathStyle};
use yummy_gpui::kit::*;

const SCALE: f32 = 2.;
const MAX_ENTRIES: usize = 64;
const MAX_PIXELS: u32 = 192 * 1024;

pub(super) fn render(source: &str, display: bool) -> AnyElement {
    Formula {
        source: source.to_owned().into(),
        display,
    }
    .into_any_element()
}

#[derive(Clone, PartialEq, Eq, Hash, IntoElement)]
struct Formula {
    source: SharedString,
    display: bool,
}

impl RenderOnce for Formula {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let image = if self.source.len() <= 1024 && self.reserve(window, cx) {
            window.use_asset::<Self>(&self, cx).flatten()
        } else {
            None
        };
        let content = match image {
            Some(image) => {
                let size = image.size(0).map(|d| px(d.0 as f32 / SCALE));
                img(image)
                    .w(size.width)
                    .h(size.height)
                    .max_w_full()
                    .into_any_element()
            }
            None => div()
                .text_color(rgb(super::TEXT))
                .text_size(px(15.))
                .child(self.source)
                .into_any_element(),
        };
        if self.display {
            div()
                .flex()
                .justify_center()
                .w_full()
                .min_h(px(34.))
                .px(px(32.))
                .py(px(6.))
                .child(content)
                .into_any_element()
        } else {
            content
        }
    }
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Formula>,
    pinned: usize,
}

impl Global for Cache {}

impl Formula {
    fn reserve(&self, window: &mut Window, cx: &mut App) -> bool {
        let cache = cx.default_global::<Cache>();
        // Never evict an image used earlier in this draw, even in a very long transcript.
        if let Some(i) = cache.entries.iter().position(|key| key == self) {
            if i < cache.pinned {
                return true;
            }
            cache.entries.remove(i);
        } else if cache.pinned == MAX_ENTRIES {
            return false;
        }
        cache.entries.push_front(self.clone());
        cache.pinned += 1;
        let first = cache.pinned == 1;
        if cache.entries.len() > MAX_ENTRIES {
            let old = cache.entries.pop_back().unwrap();
            if let Some(Some(image)) = cx.fetch_asset::<Self>(&old) {
                cx.drop_image(image, Some(window));
            }
            cx.remove_asset::<Self>(&old);
        }
        if first {
            cx.defer(|cx| cx.default_global::<Cache>().pinned = 0);
        }
        true
    }
}

impl Asset for Formula {
    type Source = Self;
    type Output = Option<Arc<RenderImage>>;

    fn load(source: Self, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let Formula { source, display } = source;
        async move { std::panic::catch_unwind(|| raster(source.trim(), display)).unwrap_or_default() }
    }
}

fn raster(source: &str, display: bool) -> Option<Arc<RenderImage>> {
    if source.is_empty() || !admit(source) {
        return None;
    }
    let ast = ratex_parser::parse(source).ok()?;
    let layout = ratex_layout::layout(
        &ast,
        &ratex_layout::LayoutOptions {
            style: if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            },
            color: Color::from_hex(&format!("{:06x}", super::TEXT))?,
            ..Default::default()
        },
    );
    ratex_layout::validate_layout(&layout).ok()?;
    let list = ratex_layout::to_display_list(&layout);
    if list.items.is_empty() || list.items.len() > 1024 {
        return None;
    }
    for item in &list.items {
        if let DisplayItem::GlyphPath { font, .. } = item
            && matches!(
                FontId::parse(font)?,
                FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback
            )
        {
            return None;
        }
    }
    let options = ratex_render::RenderOptions {
        font_size: if display { 19. } else { 16. },
        padding: 2.,
        background_color: Color::new(0., 0., 0., 0.),
        device_pixel_ratio: SCALE,
        ..Default::default()
    };
    let pixels = |em: f64| {
        (em as f32 * options.font_size * SCALE + 2. * options.padding * SCALE).ceil() as u32
    };
    let (width, height) = (pixels(list.width), pixels(list.total_height()));
    if width > 4096 || height > 1024 || width.checked_mul(height)? > MAX_PIXELS {
        return None;
    }
    let png = ratex_render::render_to_png(&list, &options).ok()?;
    let mut buffer = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for pixel in buffer.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

fn admit(source: &str) -> bool {
    let mut chars = source.chars();
    let mut depth = 0;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let tail = chars.as_str();
                let n = tail.bytes().take_while(u8::is_ascii_alphabetic).count();
                if matches!(
                    &tail[..n],
                    "def"
                        | "gdef"
                        | "edef"
                        | "xdef"
                        | "let"
                        | "futurelet"
                        | "globallet"
                        | "globalfuture"
                        | "newcommand"
                        | "renewcommand"
                        | "providecommand"
                        | "includegraphics"
                ) {
                    return false;
                }
                if n == 0 {
                    chars.next();
                } else {
                    chars = tail[n..].chars();
                }
            }
            '{' if depth < 16 => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '{' | '}' | '%' => return false,
            c if c.is_control() && !c.is_ascii_whitespace() => return false,
            _ => {}
        }
    }
    depth == 0
}
