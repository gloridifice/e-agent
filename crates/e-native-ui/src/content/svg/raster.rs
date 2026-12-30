use std::sync::{Arc, LazyLock};

use mermaid_svg::Theme;
use resvg::{tiny_skia, usvg};
use yummy_gpui::kit::RenderImage;

static OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| {
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("WINDIR") {
        let fonts = std::path::PathBuf::from(root).join("Fonts");
        let db = options.fontdb_mut();
        if db.load_font_file(fonts.join("msyh.ttc")).is_ok() {
            let _ = db.load_font_file(fonts.join("msyhbd.ttc"));
            db.set_sans_serif_family("Microsoft YaHei");
            return options;
        }
    }
    // fontdb's Unix discovery does not cover iOS font locations.
    #[cfg(target_os = "ios")]
    {
        let db = options.fontdb_mut();
        db.load_font_data(crate::typography::INTER_REGULAR.to_vec());
        db.load_font_data(crate::typography::INTER_BOLD.to_vec());
        db.set_sans_serif_family(crate::typography::DEFAULT_REGULAR);
    }
    #[cfg(not(target_os = "ios"))]
    options.fontdb_mut().load_system_fonts();
    options
});

pub(in crate::content) fn mermaid(
    source: &str,
    scale: f32,
    colors: crate::theme::Colors,
    light: bool,
) -> Option<Arc<RenderImage>> {
    if source.lines().count() > 160 || source.matches('>').count() > 256 {
        return None;
    }
    let hex = |rgb: u32| format!("#{rgb:06x}").into();
    let theme = Theme {
        font_family: "sans-serif".into(),
        bg: hex(colors.panel),
        fg: hex(colors.message),
        flow_node_fill: hex(colors.surface),
        flow_node_stroke: hex(colors.accent),
        flow_edge_stroke: hex(colors.text_secondary),
        flow_label_bg: hex(colors.panel),
        actor_fill: hex(colors.surface),
        actor_stroke: hex(colors.accent),
        lifeline: hex(colors.activity_detail),
        arrow_stroke: hex(colors.text_secondary),
        responsive: false,
        ..if light {
            Theme::default_theme()
        } else {
            Theme::dark()
        }
    };
    let diagram = mermaid_svg::parse(source).ok()?;
    let svg = mermaid_svg::render_diagram_with(&diagram, &theme).ok()?;
    if svg.len() > 1024 * 1024 {
        return None;
    }
    paint(usvg::Tree::from_str(&svg, &OPTIONS).ok()?, scale)
}

pub(super) fn render(svg: &str, scale: f32) -> Option<Arc<RenderImage>> {
    let tree = usvg::Tree::from_str(svg, &OPTIONS).ok()?;
    if tree.root().children().is_empty() {
        return None;
    }
    let size = tree.size();
    if !super::static_svg::bounded(size.width().into(), size.height().into()) {
        return None;
    }
    paint(tree, scale)
}

fn paint(tree: usvg::Tree, scale: f32) -> Option<Arc<RenderImage>> {
    let size = tree.size();
    let scale = scale
        .min(3072. / size.width())
        .min(3072. / size.height())
        .min((1_500_000. / (size.width() * size.height())).sqrt());
    let (width, height) = (
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    );
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        let c = pixmap.pixel(x, y).unwrap().demultiply();
        image::Rgba([c.blue(), c.green(), c.red(), c.alpha()])
    });
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}
