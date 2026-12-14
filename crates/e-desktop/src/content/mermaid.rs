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
    options.fontdb_mut().load_system_fonts();
    options
});

pub(super) fn raster(source: &str, scale: f32) -> Option<Arc<RenderImage>> {
    if source.lines().count() > 160 || source.matches('>').count() > 256 {
        return None;
    }
    let theme = Theme {
        font_family: "sans-serif".into(),
        bg: "#232225".into(),
        fg: "#dedade".into(),
        flow_node_fill: "#302e32".into(),
        flow_node_stroke: "#ffbc96".into(),
        flow_edge_stroke: "#c1bbc5".into(),
        flow_label_bg: "#232225".into(),
        actor_fill: "#302e32".into(),
        actor_stroke: "#ffbc96".into(),
        lifeline: "#6f5d63".into(),
        arrow_stroke: "#c1bbc5".into(),
        responsive: false,
        ..Theme::dark()
    };
    let diagram = mermaid_svg::parse(source).ok()?;
    let svg = mermaid_svg::render_diagram_with(&diagram, &theme).ok()?;
    if svg.len() > 1024 * 1024 {
        return None;
    }
    let tree = usvg::Tree::from_str(&svg, &OPTIONS).ok()?;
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
