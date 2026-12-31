//! Embedded monochrome SVG icons served through GPUI's [`AssetSource`].
//!
//! GPUI rasterizes SVG assets as alpha masks via `usvg`/`resvg` and tints them using the
//! active inherited `text_color`, giving crisp, platform-independent icons at any DPI scale
//! without adding any extra Cargo dependencies.

use std::borrow::Cow;

use gpui::{px, svg, AssetSource, Hsla, Result, SharedString, Styled, Svg};

/// Bundled vector icons rendered inside application chrome and content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    PanelLeft,
    PanelLeftOpen,
    Folder,
    FileText,
    File,
    Markdown,
    ListTree,
    CollapseAll,
    ExternalLink,
    Edit,
    Sun,
    Moon,
    WindowMinimize,
    WindowMaximize,
    WindowRestore,
    WindowClose,
    Check,
    Copy,
    WrapText,
    Code,
    Eye,
    RotateCcw,
    Search,
    Plus,
    More,
    ChevronDown,
    ChevronRight,
    FolderOpen,
    Back,
    Forward,
    Save,
    Split,
    History,
    Bookmark,
    Shelf,
    Trash,
    Table,
    Link,
    FolderPlus,
    List,
    Tag,
    Image,
}

impl Icon {
    /// All bundled icons exposed through [`Icons`].
    pub const ALL: &'static [Icon] = &[
        Self::PanelLeft,
        Self::PanelLeftOpen,
        Self::Folder,
        Self::FileText,
        Self::File,
        Self::Markdown,
        Self::ListTree,
        Self::CollapseAll,
        Self::ExternalLink,
        Self::Edit,
        Self::Sun,
        Self::Moon,
        Self::WindowMinimize,
        Self::WindowMaximize,
        Self::WindowRestore,
        Self::WindowClose,
        Self::Check,
        Self::Copy,
        Self::WrapText,
        Self::Code,
        Self::Eye,
        Self::RotateCcw,
        Self::Search,
        Self::Plus,
        Self::More,
        Self::ChevronDown,
        Self::ChevronRight,
        Self::FolderOpen,
        Self::Back,
        Self::Forward,
        Self::Save,
        Self::Split,
        Self::History,
        Self::Bookmark,
        Self::Shelf,
        Self::Trash,
        Self::Table,
        Self::Link,
        Self::FolderPlus,
        Self::List,
        Self::Tag,
        Self::Image,
    ];

    /// Asset path used by [`gpui::Svg::path`] and [`AssetSource::load`].
    #[inline]
    pub const fn path(self) -> &'static str {
        match self {
            Self::PanelLeft => "icons/panel-left.svg",
            Self::PanelLeftOpen => "icons/panel-left-open.svg",
            Self::Folder => "icons/folder.svg",
            Self::FileText => "icons/file-text.svg",
            Self::File => "icons/file.svg",
            Self::Markdown => "icons/markdown.svg",
            Self::ListTree => "icons/list-tree.svg",
            Self::CollapseAll => "icons/collapse-all.svg",
            Self::ExternalLink => "icons/external-link.svg",
            Self::Edit => "icons/edit.svg",
            Self::Sun => "icons/sun.svg",
            Self::Moon => "icons/moon.svg",
            Self::WindowMinimize => "icons/window-minimize.svg",
            Self::WindowMaximize => "icons/window-maximize.svg",
            Self::WindowRestore => "icons/window-restore.svg",
            Self::WindowClose => "icons/window-close.svg",
            Self::Check => "icons/check.svg",
            Self::Copy => "icons/copy.svg",
            Self::WrapText => "icons/wrap-text.svg",
            Self::Code => "icons/code.svg",
            Self::Eye => "icons/eye.svg",
            Self::RotateCcw => "icons/rotate-ccw.svg",
            Self::Search => "icons/search.svg",
            Self::Plus => "icons/plus.svg",
            Self::More => "icons/more.svg",
            Self::ChevronDown => "icons/chevron-down.svg",
            Self::ChevronRight => "icons/chevron-right.svg",
            Self::FolderOpen => "icons/folder-open.svg",
            Self::Back => "icons/back.svg",
            Self::Forward => "icons/forward.svg",
            Self::Save => "icons/save.svg",
            Self::Split => "icons/split.svg",
            Self::History => "icons/history.svg",
            Self::Bookmark => "icons/bookmark.svg",
            Self::Shelf => "icons/shelf.svg",
            Self::Trash => "icons/trash.svg",
            Self::Table => "icons/table.svg",
            Self::Link => "icons/link.svg",
            Self::FolderPlus => "icons/folder-plus.svg",
            Self::List => "icons/list.svg",
            Self::Tag => "icons/tag.svg",
            Self::Image => "icons/image.svg",
        }
    }

    #[inline]
    const fn bytes(self) -> &'static [u8] {
        match self {
            Self::PanelLeft => include_bytes!("../assets/icons/panel-left.svg"),
            Self::PanelLeftOpen => include_bytes!("../assets/icons/panel-left-open.svg"),
            Self::Folder => include_bytes!("../assets/icons/folder.svg"),
            Self::FileText => include_bytes!("../assets/icons/file-text.svg"),
            Self::File => include_bytes!("../assets/icons/file.svg"),
            Self::Markdown => include_bytes!("../assets/icons/markdown.svg"),
            Self::ListTree => include_bytes!("../assets/icons/list-tree.svg"),
            Self::CollapseAll => include_bytes!("../assets/icons/collapse-all.svg"),
            Self::ExternalLink => include_bytes!("../assets/icons/external-link.svg"),
            Self::Edit => include_bytes!("../assets/icons/edit.svg"),
            Self::Sun => include_bytes!("../assets/icons/sun.svg"),
            Self::Moon => include_bytes!("../assets/icons/moon.svg"),
            Self::WindowMinimize => include_bytes!("../assets/icons/window-minimize.svg"),
            Self::WindowMaximize => include_bytes!("../assets/icons/window-maximize.svg"),
            Self::WindowRestore => include_bytes!("../assets/icons/window-restore.svg"),
            Self::WindowClose => include_bytes!("../assets/icons/window-close.svg"),
            Self::Check => include_bytes!("../assets/icons/check.svg"),
            Self::Copy => include_bytes!("../assets/icons/copy.svg"),
            Self::WrapText => include_bytes!("../assets/icons/wrap-text.svg"),
            Self::Code => include_bytes!("../assets/icons/code.svg"),
            Self::Eye => include_bytes!("../assets/icons/eye.svg"),
            Self::RotateCcw => include_bytes!("../assets/icons/rotate-ccw.svg"),
            Self::Search => include_bytes!("../assets/icons/search.svg"),
            Self::Plus => include_bytes!("../assets/icons/plus.svg"),
            Self::More => include_bytes!("../assets/icons/more.svg"),
            Self::ChevronDown => include_bytes!("../assets/icons/chevron-down.svg"),
            Self::ChevronRight => include_bytes!("../assets/icons/chevron-right.svg"),
            Self::FolderOpen => include_bytes!("../assets/icons/folder-open.svg"),
            Self::Back => include_bytes!("../assets/icons/back.svg"),
            Self::Forward => include_bytes!("../assets/icons/forward.svg"),
            Self::Save => include_bytes!("../assets/icons/save.svg"),
            Self::Split => include_bytes!("../assets/icons/split.svg"),
            Self::History => include_bytes!("../assets/icons/history.svg"),
            Self::Bookmark => include_bytes!("../assets/icons/bookmark.svg"),
            Self::Shelf => include_bytes!("../assets/icons/shelf.svg"),
            Self::Trash => include_bytes!("../assets/icons/trash.svg"),
            Self::Table => include_bytes!("../assets/icons/table.svg"),
            Self::Link => include_bytes!("../assets/icons/link.svg"),
            Self::FolderPlus => include_bytes!("../assets/icons/folder-plus.svg"),
            Self::List => include_bytes!("../assets/icons/list.svg"),
            Self::Tag => include_bytes!("../assets/icons/tag.svg"),
            Self::Image => include_bytes!("../assets/icons/image.svg"),
        }
    }

    fn from_path(path: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|icon| icon.path() == path)
    }
}

/// Asset path for the embedded full-color application icon PNG (`assets/icon.png`).
pub const APP_ICON_PATH: &str = "icon.png";

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// Zero-size [`AssetSource`] serving embedded monochrome SVG icons and the app icon PNG from memory.
#[derive(Debug, Default, Clone, Copy)]
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON_PATH {
            return Ok(Some(Cow::Borrowed(APP_ICON_PNG)));
        }
        Ok(Icon::from_path(path).map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let prefix = path.trim_end_matches('/');
        let mut items: Vec<SharedString> = Icon::ALL
            .iter()
            .filter(|icon| prefix.is_empty() || icon.path().starts_with(prefix))
            .map(|icon| SharedString::from(icon.path()))
            .collect();
        if prefix.is_empty() || APP_ICON_PATH.starts_with(prefix) {
            items.push(SharedString::from(APP_ICON_PATH));
        }
        Ok(items)
    }
}

/// Creates a square [`Svg`] icon element sized in logical pixels with an explicit tint color.
///
/// GPUI's [`Svg`] element checks its own `style.text.color` (not inherited parent `text_color`)
/// before painting, so every call site must pass an explicit color (and optionally chain
/// `.group_hover(...)` for hover tinting).
#[inline]
pub fn icon_svg(icon: Icon, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::SvgRenderer;

    use super::*;

    #[test]
    fn all_icons_load_and_rasterize_non_empty_pixels() {
        let renderer = SvgRenderer::new(Arc::new(Icons));
        for &icon in Icon::ALL {
            assert_eq!(Icon::from_path(icon.path()), Some(icon));
            let loaded = Icons
                .load(icon.path())
                .expect("asset load should succeed")
                .expect("icon bytes should exist");
            let text = std::str::from_utf8(&loaded).expect("icon SVG must be valid UTF-8");
            assert!(
                text.contains("<svg") && text.contains("</svg>"),
                "invalid SVG content for {}",
                icon.path()
            );

            let rendered = renderer
                .render_single_frame(&loaded, 2.0)
                .unwrap_or_else(|err| panic!("failed to rasterize {}: {err}", icon.path()));
            let frame_size = rendered.size(0);
            assert!(
                frame_size.width.0 > 0 && frame_size.height.0 > 0,
                "zero-sized rasterization for {}",
                icon.path()
            );
            let bytes = rendered.as_bytes(0).expect("rendered frame bytes");
            assert!(
                bytes.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
                "rasterized SVG has no visible alpha pixels for {}",
                icon.path()
            );
        }
    }

    #[test]
    fn unknown_asset_returns_none_and_list_includes_icons() {
        assert!(Icons.load("icons/does-not-exist.svg").unwrap().is_none());
        let listed = Icons.list("icons").unwrap();
        assert_eq!(listed.len(), Icon::ALL.len());
    }

    #[test]
    fn app_icon_png_loads_from_asset_source() {
        let bytes = Icons
            .load(APP_ICON_PATH)
            .expect("app icon load should succeed")
            .expect("app icon bytes should exist");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(Icons
            .list("")
            .unwrap()
            .contains(&SharedString::from(APP_ICON_PATH)));
    }
}
