use std::{collections::VecDeque, sync::Arc};

use crate::theme::{self, Preset};
use ratex_font::FontId;
use ratex_types::{color::Color, display_item::DisplayItem, math_style::MathStyle};
use yummy_gpui::kit::{base, *};

const SCALE: f32 = 2.;
const MAX_ENTRIES: usize = 64;
const MAX_PIXELS: u32 = 512 * 1024;

#[derive(Clone, PartialEq, Eq, Hash, IntoElement)]
pub(super) enum Graphic {
    Formula {
        source: SharedString,
        display: bool,
        preset: Preset,
    },
    Mermaid(SharedString, Preset),
    Svg(SharedString, Preset),
}

impl RenderOnce for Graphic {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (source, display, limit) = match &self {
            Self::Formula {
                source, display, ..
            } => (source, *display, 1024),
            Self::Mermaid(source, _) => (source, true, 8192),
            Self::Svg(source, _) => (source, true, super::svg::MAX_BYTES),
        };
        let image = if source.len() <= limit {
            self.image(window, cx).flatten()
        } else {
            None
        };
        let content = match image {
            Some(image) => {
                let size = image
                    .size(0)
                    .map(|d| window.rem_size() * (d.0 as f32 / SCALE / 16.));
                img(image)
                    .w(size.width)
                    .aspect_ratio(size.width / size.height)
                    .max_w_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            }
            None => div()
                .text_color(rgb(crate::theme::colors(cx).message))
                .text_size(super::type_size(15.))
                .child(source.clone())
                .into_any_element(),
        };
        if display {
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
    entries: VecDeque<Graphic>,
    pinned: usize,
}

impl Global for Cache {}

impl Graphic {
    pub(super) fn inline(source: &str, window: &mut Window, cx: &mut App) -> base::InlineElement {
        let key = Self::Formula {
            source: source.to_owned().into(),
            display: false,
            preset: theme::selected(cx),
        };
        if source.len() <= 1024
            && key.reserve(window, cx)
            && let Some((image, baseline)) = window.use_asset::<Self>(&key, cx).flatten()
        {
            let unit = window.rem_size() / 16.;
            let size = image.size(0).map(|d| unit * (d.0 as f32 / SCALE));
            return base::InlineElement::new(img(image).w(size.width).h(size.height))
                .with_baseline(unit * baseline);
        }
        base::InlineElement::new(div().child(source.to_owned()))
    }

    pub(super) fn image(
        &self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Arc<RenderImage>>> {
        if !self.reserve(window, cx) {
            return Some(None);
        }
        window
            .use_asset::<Self>(self, cx)
            .map(|asset| asset.map(|(image, _)| image))
    }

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
            if let Some(Some((image, _))) = cx.fetch_asset::<Self>(&old) {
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

impl Asset for Graphic {
    type Source = Self;
    type Output = Option<(Arc<RenderImage>, f32)>;

    fn load(source: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let preset = match &source {
            Self::Formula { preset, .. } | Self::Mermaid(_, preset) | Self::Svg(_, preset) => {
                *preset
            }
        };
        let colors = theme::palette(preset, cx);
        let render = move || match source {
            Self::Formula {
                source, display, ..
            } => raster(source.trim(), display, colors.message),
            Self::Svg(source, _) => {
                super::svg::raster(&source, SCALE, colors).map(|image| (image, 0.))
            }
            Self::Mermaid(source, _) => {
                super::svg::mermaid(source.trim(), SCALE, colors, preset == Preset::Light)
                    .map(|image| (image, 0.))
            }
        };
        async move { std::panic::catch_unwind(render).unwrap_or_default() }
    }
}

fn raster(source: &str, display: bool, foreground: u32) -> Option<(Arc<RenderImage>, f32)> {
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
            color: Color::from_hex(&format!("{foreground:06x}"))?,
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
    let baseline = options.padding + list.height as f32 * options.font_size;
    Some((
        Arc::new(RenderImage::new([image::Frame::new(buffer)])),
        baseline,
    ))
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

#[cfg(test)]
mod tests {
    #[test]
    fn boxed_rendering_equation_survives_markdown_headings_and_rasterizes() {
        let tex = r"\boxed{
L_o(x,\omega_o)
=
L_e(x,\omega_o) + \int_{\Omega^+(n)} f_r(x,\omega_i,\omega_o)\, L_i(x,\omega_i)\,
(\mathbf n\cdot\omega_i)\, \mathrm d\omega_i
}";
        let input = format!("渲染方程：\n\n\\[\n{tex}\n\\]\n\n- \\(x\\)：表面上的点");
        let display = super::super::rich::delimiters(&input);
        assert_eq!(
            display,
            format!("渲染方程：\n\n$$\n{tex}\n$$\n\n- $x$：表面上的点")
        );
        assert!(super::raster(tex, true, 0xffffff).is_some());
    }
}
