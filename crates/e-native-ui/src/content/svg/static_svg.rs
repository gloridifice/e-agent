use resvg::usvg::roxmltree::{Document, ParsingOptions};
use std::fmt::Write;
use svgtypes::{Paint, PathParser, ViewBox};

const NS: &str = "http://www.w3.org/2000/svg";

// Rewrite paint attributes only. Text, metadata and the retained copy source must not change.
pub(super) fn resolve(source: &str, colors: &[(&str, u32)]) -> Option<String> {
    if source.len() > super::MAX_BYTES {
        return None;
    }
    let doc = Document::parse_with_options(
        source,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 1024,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if !root.has_tag_name((NS, "svg")) {
        return None;
    }
    if let Some(view) = root.attribute("viewBox") {
        let view = view.parse::<ViewBox>().ok()?;
        if !bounded(view.w, view.h) {
            return None;
        }
    } else if !root.has_attribute("width") || !root.has_attribute("height") {
        return None;
    }
    let gradients: std::collections::HashSet<_> = doc
        .descendants()
        .filter(|n| matches!(n.tag_name().name(), "linearGradient" | "radialGradient"))
        .filter_map(|n| n.attribute("id"))
        .collect();
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0;
    let mut segments = 0;
    for node in doc.descendants() {
        if node.is_pi() {
            return None;
        }
        if !node.is_element() {
            continue;
        }
        let tag = node.tag_name();
        if tag.namespace() != Some(NS)
            || node.ancestors().take(25).count() >= 25
            || (node != root
                && !matches!(
                    tag.name(),
                    "g" | "defs"
                        | "title"
                        | "desc"
                        | "path"
                        | "rect"
                        | "circle"
                        | "ellipse"
                        | "line"
                        | "polygon"
                        | "polyline"
                        | "text"
                        | "tspan"
                        | "linearGradient"
                        | "radialGradient"
                        | "stop"
                ))
        {
            return None;
        }
        for attr in node.attributes() {
            if attr.namespace().is_some() {
                return None;
            }
            let value = attr.value().trim();
            match attr.name() {
                "fill" | "stroke" | "stop-color" | "color" => {
                    if let Some(args) = value.strip_prefix("var(--e-") {
                        let (key, fallback) = args.strip_suffix(')')?.split_once(',')?;
                        let hex = fallback.trim().strip_prefix('#')?;
                        if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                            return None;
                        }
                        let rgb = colors
                            .iter()
                            .find(|(role, _)| *role == key.trim())
                            .map(|(_, rgb)| *rgb)
                            .or_else(|| u32::from_str_radix(hex, 16).ok())?;
                        let range = attr.range_value();
                        output.push_str(source.get(cursor..range.start)?);
                        write!(output, "#{rgb:06x}").ok()?;
                        cursor = range.end;
                    } else if let Paint::FuncIRI(id, _) = Paint::from_str(value).ok()?
                        && !gradients.contains(id)
                    {
                        return None;
                    }
                }
                "d" => {
                    for segment in PathParser::from(value) {
                        segment.ok()?;
                        segments += 1;
                        if segments > 4096 {
                            return None;
                        }
                    }
                }
                "viewBox"
                | "width"
                | "height"
                | "preserveAspectRatio"
                | "id"
                | "role"
                | "aria-label"
                | "x"
                | "y"
                | "x1"
                | "y1"
                | "x2"
                | "y2"
                | "cx"
                | "cy"
                | "r"
                | "rx"
                | "ry"
                | "dx"
                | "dy"
                | "points"
                | "transform"
                | "fill-rule"
                | "fill-opacity"
                | "opacity"
                | "stroke-width"
                | "stroke-opacity"
                | "stroke-linecap"
                | "stroke-linejoin"
                | "stroke-miterlimit"
                | "font-size"
                | "font-family"
                | "font-weight"
                | "font-style"
                | "text-anchor"
                | "letter-spacing"
                | "dominant-baseline"
                | "alignment-baseline"
                | "text-decoration"
                | "offset"
                | "stop-opacity"
                | "gradientUnits"
                | "gradientTransform"
                | "fx"
                | "fy"
                | "spreadMethod" => (),
                _ => return None,
            }
        }
    }
    output.push_str(source.get(cursor..)?);
    Some(output)
}

pub(super) fn bounded(width: f64, height: f64) -> bool {
    (1.0..=16384.).contains(&width)
        && (1.0..=16384.).contains(&height)
        && (0.08..=20.).contains(&(width / height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(extra: &str) -> String {
        format!(
            r#"<svg xmlns="{NS}" viewBox="0 0 16 16"><rect width="16" height="16" fill="var(--e-accent, #112233)"/>{extra}</svg>"#
        )
    }

    #[test]
    fn resolved_pixels_follow_the_viewer_but_label_text_is_literal() {
        let source = svg("<title>var(--e-accent, #112233)</title>");
        for (roles, bgra) in [
            (&[("accent", 0x2468ac)][..], [0xac, 0x68, 0x24, 255]),
            (&[][..], [0x33, 0x22, 0x11, 255]),
        ] {
            let resolved = resolve(&source, roles).unwrap();
            assert!(resolved.contains("<title>var(--e-accent, #112233)</title>"));
            let image = super::super::raster::render(&resolved, 1.).unwrap();
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &bgra);
        }
    }

    #[test]
    fn rejects_active_external_broken_and_unbounded_documents_instead_of_partial_rendering() {
        for extra in [
            "<script/>",
            "<image href='file:///example'/>",
            "<g onclick='alert(1)'/>",
            "<foreignObject/>",
            "<style/>",
            "<animate/>",
            "<use href='#a'/>",
            "<g fill='url(https://example.com)'/>",
            "<path d='not a path'/>",
            "<g>",
            &"<g/>".repeat(1024),
            &format!("{}{}", "<g>".repeat(32), "</g>".repeat(32)),
        ] {
            assert!(resolve(&svg(extra), &[]).is_none(), "{extra}");
        }
        assert!(
            resolve(
                &format!("<!DOCTYPE svg [<!ENTITY x 'hi'>]>{}", svg("")),
                &[]
            )
            .is_none()
        );
        assert!(resolve(&svg("").replace("16 16", "999999 999999"), &[]).is_none());
    }
}
