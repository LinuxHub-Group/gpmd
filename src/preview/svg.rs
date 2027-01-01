//! Static, self-contained SVG file tabs. This is not an HTML document or an
//! image importer: unsupported diagrams use the read-only source preview.
use super::raster::Raster;
use crate::diagram::{offline_svg_options, rasterize_svg};
use usvg::roxmltree::{Document, ParsingOptions};

const MAX_XML: usize = 512 * 1024;
const MAX_NODES: u32 = 4096;
const MAX_DEPTH: usize = 32;

pub(super) fn decode(source: &str) -> Option<Raster> {
    if source.len() > MAX_XML {
        return None;
    }
    let xml = Document::parse_with_options(
        source,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_NODES,
            ..Default::default()
        },
    )
    .ok()?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" {
        return None;
    }
    // Reject the entire drawing rather than silently omitting an unsupported
    // layer. No style sheets, nested images, animation, filters, recursive
    // references or external resources. Both usvg image resolvers are also off.
    for node in xml.descendants() {
        if node.is_pi() {
            return None;
        }
        if !node.is_element() {
            continue;
        }
        if node.tag_name().namespace() != Some("http://www.w3.org/2000/svg")
            || node.ancestors().take(MAX_DEPTH + 1).count() > MAX_DEPTH
            || (node != root
                && !matches!(
                    node.tag_name().name(),
                    "g" | "path"
                        | "line"
                        | "rect"
                        | "circle"
                        | "ellipse"
                        | "polyline"
                        | "polygon"
                        | "text"
                        | "tspan"
                        | "title"
                        | "desc"
                ))
        {
            return None;
        }
        for attribute in node.attributes() {
            let name = attribute.name();
            if name.starts_with("on")
                || name == "href"
                || name == "base"
                || attribute
                    .value()
                    .as_bytes()
                    .windows(4)
                    .any(|v| v.eq_ignore_ascii_case(b"url("))
            {
                return None;
            }
        }
    }
    let tree = usvg::Tree::from_xmltree(&xml, &offline_svg_options()).ok()?;
    let size = tree.size();
    if !tree.root().has_children() || size.width().max(size.height()) > 16_384. {
        return None;
    }
    let pixels = rasterize_svg(&tree, 1.).ok()?;
    let (image, _, _, _, _) = pixels.into_render_image().ok()?;
    Some(Raster {
        image,
        width: size.width().ceil() as u32,
        height: size.height().ceil() as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 240">{body}</svg>"#)
    }

    #[test]
    fn standalone_waveform_is_rendered_without_exposing_markup_to_markdown() {
        let source = drawing(
            r#"<g stroke="blue"><path d="M0 0H120V38H480"/><text x="24" y="80">电流 ADC</text></g>"#,
        );
        let preview = decode(&source).unwrap();
        assert_eq!((preview.width, preview.height), (640, 240));
        let (kind, text) =
            super::super::decode(std::path::Path::new("波形.SVG"), source.into_bytes()).unwrap();
        assert!(matches!(kind, super::super::Kind::Image(_)));
        assert!(text.is_empty());
    }

    #[test]
    fn unsupported_features_show_literal_source_instead_of_partial_drawings() {
        for tag in [
            r#"<image href="other.png"/>"#,
            r#"<image href="data:image/png;base64,AA=="/>"#,
            r#"<script>noop()</script>"#,
            r#"<g onclick="noop()"/>"#,
            r#"<use href="other.svg"/>"#,
            r#"<style>path { fill: red }</style>"#,
            r#"<g fill="url(other.svg)"/>"#,
            "<filter/>",
            "<foreignObject/>",
            "<animate/>",
        ] {
            let source = drawing(&format!(r#"<rect width="12" height="8"/>{tag}"#));
            let (kind, text) =
                super::super::decode(std::path::Path::new("test.svg"), source.as_bytes().to_vec())
                    .unwrap();
            assert!(matches!(kind, super::super::Kind::Text(_)));
            assert_eq!(text, source);
        }
    }

    #[test]
    fn xml_depth_size_and_node_limits_are_checked_before_rendering() {
        let rect = r#"<rect width="12" height="8"/>"#;
        assert!(decode(&drawing(&" ".repeat(MAX_XML))).is_none());
        assert!(decode(&drawing(&rect.repeat(MAX_NODES as usize))).is_none());
        assert!(decode(&drawing(&format!(
            "{}{rect}{}",
            "<g>".repeat(MAX_DEPTH),
            "</g>".repeat(MAX_DEPTH)
        )))
        .is_none());
        assert!(decode(&drawing(rect).replace("640", "65536")).is_none());
        assert!(decode(&format!(
            "<!DOCTYPE svg [<!ENTITY label 'x'>]>{}",
            drawing(rect)
        ))
        .is_none());
        assert!(decode("<svg/>").is_none());
    }
}
