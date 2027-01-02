//! Virtualized GitHub README block rendering for GPUI 0.3.0.
//!
//! Each [`Block`] emitted by `mdview::markdown::parse` renders independently inside GPUI's
//! `list()` container so multi-megabyte documents only lay out and highlight visible blocks.
//! All per-document caches (syntax highlights, flattened inline styles, horizontal code scroll
//! handles, and resolved local image paths) are strictly bounded with LRU eviction so memory
//! stays flat while scrolling indefinitely through large files.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, relative, rgb, rgba, AnyElement, App, ClipboardItem, FontFallbacks,
    FontStyle, FontWeight, HighlightStyle, Hsla, ObjectFit, ScrollHandle, SharedString, SharedUri,
    StrikethroughStyle, StyledText, UnderlineStyle, WeakEntity,
};
use mdview::highlight::{highlight_str, Language, TokenKind};
use mdview::markdown::{
    flatten_spans, Block, ChunkPosition, CodeBlockData, TableAlign, TableBlock, TextSpan,
};
use mdview::theme::{Rgb, Theme, ThemeMode};

use crate::app::{MdViewApp, SearchHighlights};
use crate::diagram::{RichKind, RichRenderCache, RichRenderEntry, RichRenderKey};
use crate::icons::{icon_svg, Icon};
use crate::inline_math::InlineMathFlow;
use crate::scrollbar::{HorizontalScrollbar, ScrollbarPalette};
use crate::selectable_text::{SelectableText, SelectionChangeHandler, TextSelection};
use crate::settings::with_font_fallbacks;

/// Maximum number of highlighted code chunks retained in memory per open document.
const HIGHLIGHT_CACHE_CAP: usize = 128;
/// Soft memory budget (bytes) for precomputed syntax highlight runs.
const HIGHLIGHT_CACHE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of flattened inline-span entries retained across scroll frames.
const INLINE_CACHE_CAP: usize = 512;
/// Maximum number of horizontal [`ScrollHandle`]s retained simultaneously (code, diagrams, tables).
const CODE_SCROLL_HANDLE_CAP: usize = 64;
/// Maximum number of resolved local image paths retained per open document.
const IMAGE_PATH_CACHE_CAP: usize = 512;
/// High-bit namespace offset so shared table `ScrollHandle` keys never collide with block indices.
pub(crate) const TABLE_SCROLL_KEY_BASE: usize = 1usize << (usize::BITS - 2);

/// Converts a core [`Rgb`] color into a GPUI [`Hsla`] value.
#[inline]
pub fn hsla_from_rgb(color: Rgb) -> Hsla {
    rgb(color.hex()).into()
}

/// Converts a core [`Rgb`] color with an 8-bit alpha channel into a GPUI [`Hsla`] value.
#[inline]
pub fn hsla_from_rgba(color: Rgb, alpha: u8) -> Hsla {
    rgba(color.with_alpha(alpha)).into()
}

/// Builds a deterministic, collision-free `u64` ID for a [`SelectableText`] element
/// belonging to document block `block_ix` and sub-element index `sub_ix`.
#[inline]
pub const fn selectable_text_id(block_ix: usize, sub_ix: u32) -> u64 {
    ((block_ix as u64) << 24) | ((sub_ix as u64) & 0x00FF_FFFF)
}

/// Cached syntax-highlighted code runs for a single rendered code chunk.
///
/// Precomputes non-plain GPUI [`HighlightStyle`] runs once per `(block_ix, theme_mode)` so
/// scrolling over visible code blocks performs zero per-frame tokenization or `Rgb -> Hsla`
/// conversion. Code text itself is shared zero-copy via `Arc<str>` -> [`SharedString`].
#[derive(Clone)]
pub struct CachedCodeHighlight {
    pub highlights: Arc<[(Range<usize>, HighlightStyle)]>,
    approx_bytes: usize,
}

/// Byte-budgeted, LRU syntax highlighting cache keyed by document block index.
pub struct HighlightCache {
    theme_mode: Option<ThemeMode>,
    entries: HashMap<usize, CachedCodeHighlight>,
    lru: VecDeque<usize>,
    total_bytes: usize,
}

impl Default for HighlightCache {
    fn default() -> Self {
        Self::new()
    }
}

impl HighlightCache {
    pub fn new() -> Self {
        Self {
            theme_mode: None,
            entries: HashMap::new(),
            lru: VecDeque::new(),
            total_bytes: 0,
        }
    }

    /// Clears all cached highlight runs (called when switching or reloading a document).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.total_bytes = 0;
    }

    fn touch_lru(&mut self, block_ix: usize) {
        if self.lru.back() == Some(&block_ix) {
            return;
        }
        if let Some(pos) = self.lru.iter().position(|&k| k == block_ix) {
            self.lru.remove(pos);
        }
        self.lru.push_back(block_ix);
    }

    fn evict_if_needed(&mut self, incoming_bytes: usize) {
        while !self.entries.is_empty()
            && (self.entries.len() >= HIGHLIGHT_CACHE_CAP
                || self.total_bytes.saturating_add(incoming_bytes) > HIGHLIGHT_CACHE_MAX_BYTES)
        {
            if let Some(oldest) = self.lru.pop_front() {
                if let Some(removed) = self.entries.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
                }
            } else {
                break;
            }
        }
    }

    /// Returns cached non-plain GPUI highlight runs for `block_ix`, computing on demand on miss.
    pub fn get_or_highlight(
        &mut self,
        block_ix: usize,
        code: &str,
        language: Option<&str>,
        theme: Theme,
    ) -> Arc<[(Range<usize>, HighlightStyle)]> {
        if self.theme_mode != Some(theme.mode) {
            self.clear();
            self.theme_mode = Some(theme.mode);
        }

        if let Some(entry) = self.entries.get(&block_ix) {
            let highlights = Arc::clone(&entry.highlights);
            self.touch_lru(block_ix);
            return highlights;
        }

        let tokens = highlight_str(code, language);
        let syntax = theme.syntax;

        // Skip `TokenKind::Plain` because the code container already sets `text_color(syntax.plain)`.
        // Omitting plain runs slashes GPUI text-shaping run fragmentation by ~40–60%.
        let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(tokens.len() / 2 + 1);
        for tok in tokens {
            if tok.is_empty() || tok.kind == TokenKind::Plain {
                continue;
            }
            let style = HighlightStyle {
                color: Some(hsla_from_rgb(syntax.color_for(tok.kind))),
                ..Default::default()
            };
            runs.push((tok.range(), style));
        }

        let approx_bytes = runs
            .len()
            .saturating_mul(std::mem::size_of::<(Range<usize>, HighlightStyle)>())
            .max(64);
        let highlights: Arc<[(Range<usize>, HighlightStyle)]> = runs.into();

        self.evict_if_needed(approx_bytes);
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.entries.insert(
            block_ix,
            CachedCodeHighlight {
                highlights: Arc::clone(&highlights),
                approx_bytes,
            },
        );
        self.lru.push_back(block_ix);
        highlights
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Cached flattened text, GPUI highlight styles, monospace overrides, and link metadata
/// for a single rendered inline-span element (paragraph, heading, list item, blockquote, table cell).
#[derive(Clone)]
pub struct CachedInlineSpans {
    text: SharedString,
    highlights: Arc<[(Range<usize>, HighlightStyle)]>,
    font_overrides: Arc<[(Range<usize>, SharedString)]>,
    link_ranges: Arc<[Range<usize>]>,
    link_urls: Arc<[Arc<str>]>,
}

/// Bounded LRU cache avoiding repeated `flatten_spans` + `HighlightStyle` allocations while scrolling.
pub struct InlineRenderCache {
    theme_mode: Option<ThemeMode>,
    mono_font: SharedString,
    entries: HashMap<u64, CachedInlineSpans>,
    lru: VecDeque<u64>,
}

impl Default for InlineRenderCache {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineRenderCache {
    pub fn new() -> Self {
        Self {
            theme_mode: None,
            mono_font: SharedString::default(),
            entries: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
    }

    fn touch_lru(&mut self, key: u64) {
        if self.lru.back() == Some(&key) {
            return;
        }
        if let Some(pos) = self.lru.iter().position(|&k| k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_back(key);
    }

    pub fn get_or_build(
        &mut self,
        text_id: u64,
        spans: &[TextSpan],
        theme: Theme,
        mono_font: &SharedString,
        base_weight: Option<FontWeight>,
        muted: bool,
    ) -> CachedInlineSpans {
        if self.theme_mode != Some(theme.mode) || self.mono_font != *mono_font {
            self.clear();
            self.theme_mode = Some(theme.mode);
            self.mono_font = mono_font.clone();
        }

        if let Some(entry) = self.entries.get(&text_id) {
            let cloned = entry.clone();
            self.touch_lru(text_id);
            return cloned;
        }

        let (text, runs) = flatten_spans(spans);
        let md = theme.markdown;
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut font_overrides: Vec<(Range<usize>, SharedString)> = Vec::new();
        let mut link_ranges: Vec<Range<usize>> = Vec::new();
        let mut link_urls: Vec<Arc<str>> = Vec::new();

        for run in runs {
            if run.is_empty() {
                continue;
            }
            let range = run.range();
            let mut style = HighlightStyle::default();
            let mut has_style = false;

            if run.bold {
                style.font_weight = Some(FontWeight::BOLD);
                has_style = true;
            } else if let Some(weight) = base_weight {
                style.font_weight = Some(weight);
                has_style = true;
            }

            if run.italic {
                style.font_style = Some(FontStyle::Italic);
                has_style = true;
            }

            if run.strikethrough {
                style.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(hsla_from_rgb(md.text_muted)),
                });
                has_style = true;
            }

            if run.code {
                style.background_color = Some(hsla_from_rgb(md.inline_code_bg));
                style.color = Some(hsla_from_rgb(md.inline_code_text));
                font_overrides.push((range.clone(), mono_font.clone()));
                has_style = true;
            } else if run.math {
                style.font_style = Some(FontStyle::Italic);
                style.color = Some(hsla_from_rgb(md.text));
                has_style = true;
            }

            if let Some(url) = run.link {
                let link_color = hsla_from_rgb(md.link);
                style.color = Some(link_color);
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(hsla_from_rgba(md.link, 0x99)),
                    wavy: false,
                });
                link_ranges.push(range.clone());
                link_urls.push(url);
                has_style = true;
            } else if muted && !run.code {
                style.color = Some(hsla_from_rgb(md.blockquote_text));
                has_style = true;
            }

            if has_style {
                highlights.push((range, style));
            }
        }

        let entry = CachedInlineSpans {
            text: SharedString::from(text),
            highlights: highlights.into(),
            font_overrides: font_overrides.into(),
            link_ranges: link_ranges.into(),
            link_urls: link_urls.into(),
        };

        if self.entries.len() >= INLINE_CACHE_CAP {
            if let Some(oldest) = self.lru.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(text_id, entry.clone());
        self.lru.push_back(text_id);
        entry
    }
}

/// Bounded LRU pool of horizontal [`ScrollHandle`]s for unwrapped code blocks.
#[derive(Default)]
pub struct CodeScrollHandleCache {
    handles: HashMap<usize, ScrollHandle>,
    lru: VecDeque<usize>,
}

impl CodeScrollHandleCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.handles.clear();
        self.lru.clear();
    }

    pub fn get_or_insert(&mut self, block_ix: usize) -> ScrollHandle {
        if let Some(handle) = self.handles.get(&block_ix) {
            let cloned = handle.clone();
            if self.lru.back() != Some(&block_ix) {
                if let Some(pos) = self.lru.iter().position(|&k| k == block_ix) {
                    self.lru.remove(pos);
                }
                self.lru.push_back(block_ix);
            }
            return cloned;
        }

        if self.handles.len() >= CODE_SCROLL_HANDLE_CAP {
            if let Some(oldest) = self.lru.pop_front() {
                self.handles.remove(&oldest);
            }
        }
        let handle = ScrollHandle::new();
        self.handles.insert(block_ix, handle.clone());
        self.lru.push_back(block_ix);
        handle
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.handles.len()
    }
}

/// Bounded cache for local image path lookups so scrolling never repeatedly hits `fs::is_file()`.
#[derive(Default)]
pub struct ImagePathCache {
    entries: HashMap<String, Option<PathBuf>>,
    order: VecDeque<String>,
}

impl ImagePathCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn resolve(&mut self, url: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
        if let Some(cached) = self.entries.get(url) {
            return cached.clone();
        }
        let computed = resolve_local_image_path(url, base_dir);
        if self.entries.len() >= IMAGE_PATH_CACHE_CAP {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        let key = url.to_string();
        self.order.push_back(key.clone());
        self.entries.insert(key, computed.clone());
        computed
    }
}

/// Shared rendering parameters cloned cheaply into GPUI's virtualized `list()` closure.
#[derive(Clone)]
pub struct RenderContext {
    pub theme: Theme,
    pub locale: mdview::i18n::Locale,
    pub body_font: SharedString,
    pub body_font_fallbacks: Option<FontFallbacks>,
    pub mono_font: SharedString,
    pub mono_font_fallbacks: Option<FontFallbacks>,
    pub font_size: f32,
    pub content_max_width: f32,
    pub code_wrap: bool,
    pub render_math: bool,
    pub render_mermaid: bool,
    pub load_remote_images: bool,
    pub base_dir: Option<PathBuf>,
    pub copied_code_group: Option<usize>,
    pub copied_rich_block: Option<usize>,
    pub total_blocks: usize,
    pub highlight_cache: Rc<RefCell<HighlightCache>>,
    pub inline_cache: Rc<RefCell<InlineRenderCache>>,
    pub text_selection: TextSelection,
    pub(crate) search: Option<SearchHighlights>,
    pub on_selection_change: SelectionChangeHandler,
    pub code_scroll_handles: Rc<RefCell<CodeScrollHandleCache>>,
    pub code_wrap_overrides: Rc<RefCell<HashMap<usize, bool>>>,
    pub rich_render_cache: Rc<RefCell<RichRenderCache>>,
    pub rich_source_overrides: Rc<RefCell<HashSet<usize>>>,
    pub image_path_cache: Rc<RefCell<ImagePathCache>>,
    pub app: WeakEntity<MdViewApp>,
}

/// Renders a single virtualized Markdown block inside the centered GitHub README column.
pub fn render_block(
    block_ix: usize,
    block: &Block,
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let inner = match block {
        Block::Heading { level, spans, .. } => {
            render_heading(block_ix, *level, spans, ctx, gpui_cx)
        }
        Block::Paragraph { spans } => render_paragraph(block_ix, spans, ctx, gpui_cx),
        Block::CodeBlock(data) => render_code_block(block_ix, data, ctx),
        Block::BlockQuote { depth, spans } => {
            render_blockquote(block_ix, *depth, spans, ctx, gpui_cx)
        }
        Block::ListItem {
            depth,
            ordered,
            checked,
            spans,
        } => render_list_item(block_ix, *depth, *ordered, *checked, spans, ctx, gpui_cx),
        Block::Table(table) => render_table(block_ix, table, ctx, gpui_cx),
        Block::ThematicBreak => render_thematic_break(ctx),
        Block::Image(image) => render_image(block_ix, &image.alt, &image.url, &image.title, ctx),
        Block::Math { source } => render_rich_card(
            block_ix,
            RichKind::Math,
            source,
            ctx.render_math,
            ctx,
            gpui_cx,
        ),
        Block::Mermaid { source } => render_rich_card(
            block_ix,
            RichKind::Mermaid,
            source,
            ctx.render_mermaid,
            ctx,
            gpui_cx,
        ),
    };

    let top_pad = if block_ix == 0 { px(28.) } else { px(0.) };
    let bottom_pad = if block_ix + 1 == ctx.total_blocks {
        px(56.)
    } else {
        px(0.)
    };

    div()
        .w_full()
        .min_w_0()
        .flex()
        .justify_center()
        .pt(top_pad)
        .pb(bottom_pad)
        .child(
            with_font_fallbacks(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(ctx.content_max_width))
                    .px(px(36.))
                    .font_family(ctx.body_font.clone()),
                ctx.body_font_fallbacks.clone(),
            )
            .text_color(hsla_from_rgb(ctx.theme.markdown.text))
            .child(inner),
        )
        .into_any_element()
}

/// Builds either an [`InlineMathFlow`] (when `render_math` is enabled and `spans` contains inline
/// LaTeX math) or a fast [`SelectableText`] element (with inline highlights, monospace overrides,
/// and clickable links preserved) from parsed Markdown [`TextSpan`]s.
#[allow(clippy::too_many_arguments)]
pub fn render_spans(
    block_ix: usize,
    text_id: u64,
    spans: &[TextSpan],
    font_size: f32,
    line_height: f32,
    ctx: &RenderContext,
    base_weight: Option<FontWeight>,
    muted: bool,
    gpui_cx: &mut App,
) -> AnyElement {
    if ctx.render_math && spans.iter().any(|s| s.math) {
        return InlineMathFlow::from_spans(
            SharedString::from(format!("inline-math-{text_id}")).into(),
            block_ix,
            text_id,
            spans,
            font_size,
            line_height,
            base_weight,
            muted,
            ctx,
            gpui_cx,
        )
        .into_any_element();
    }

    let cached = ctx.inline_cache.borrow_mut().get_or_build(
        text_id,
        spans,
        ctx.theme,
        &ctx.mono_font,
        base_weight,
        muted,
    );
    if cached.text.is_empty() {
        return div().into_any_element();
    }

    let mut styled = StyledText::new(cached.text);
    if !cached.highlights.is_empty() {
        styled = styled.with_highlights(cached.highlights.iter().cloned());
    }
    if !cached.font_overrides.is_empty() {
        styled = styled.with_font_family_overrides(cached.font_overrides.iter().cloned());
    }

    let mut selectable = SelectableText::new(
        text_id,
        styled,
        ctx.text_selection.clone(),
        hsla_from_rgb(ctx.theme.chrome.selection_bg),
    )
    .with_search(ctx.search.clone())
    .on_selection_change_shared(Rc::clone(&ctx.on_selection_change));

    if !cached.link_ranges.is_empty() {
        let app_for_link = ctx.app.clone();
        let link_urls = cached.link_urls;
        selectable =
            selectable.on_link_click(cached.link_ranges.to_vec(), move |range_ix, window, cx| {
                if let Some(url) = link_urls.get(range_ix) {
                    let target = url.to_string();
                    let _ = app_for_link.update(cx, |view, cx| {
                        view.handle_link(&target, window, cx);
                    });
                }
            });
    }

    selectable.into_any_element()
}

fn render_heading(
    block_ix: usize,
    level: u8,
    spans: &[TextSpan],
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let base = ctx.font_size;
    let (scale, weight, top_margin, bottom_margin, bottom_border, muted) = match level {
        1 => (1.95, FontWeight::BOLD, 22., 14., true, false),
        2 => (1.50, FontWeight::SEMIBOLD, 22., 12., true, false),
        3 => (1.25, FontWeight::SEMIBOLD, 18., 8., false, false),
        4 => (1.05, FontWeight::SEMIBOLD, 14., 6., false, false),
        5 => (0.92, FontWeight::SEMIBOLD, 12., 6., false, false),
        _ => (0.85, FontWeight::SEMIBOLD, 12., 6., false, true),
    };

    let size_px = (base * scale).round();
    let line_height_px = (size_px * 1.3).round();
    let mt = if block_ix == 0 { 0. } else { top_margin };

    let mut el = div()
        .w_full()
        .min_w_0()
        .mt(px(mt))
        .mb(px(bottom_margin))
        .text_size(px(size_px))
        .line_height(px(line_height_px))
        .font_weight(weight)
        .text_color(hsla_from_rgb(if muted {
            ctx.theme.markdown.text_muted
        } else {
            ctx.theme.markdown.text
        }));

    if bottom_border {
        el = el
            .pb(px(if level == 1 { 9. } else { 7. }))
            .border_b_1()
            .border_color(hsla_from_rgb(ctx.theme.markdown.heading_border));
    }

    el.child(render_spans(
        block_ix,
        selectable_text_id(block_ix, 0),
        spans,
        size_px,
        line_height_px,
        ctx,
        Some(weight),
        muted,
        gpui_cx,
    ))
    .into_any_element()
}

fn render_paragraph(
    block_ix: usize,
    spans: &[TextSpan],
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let line_height = (ctx.font_size * 1.62).round();
    div()
        .w_full()
        .min_w_0()
        .mb(px(14.))
        .text_size(px(ctx.font_size))
        .line_height(px(line_height))
        .child(render_spans(
            block_ix,
            selectable_text_id(block_ix, 0),
            spans,
            ctx.font_size,
            line_height,
            ctx,
            None,
            false,
            gpui_cx,
        ))
        .into_any_element()
}

/// Builds a compact `24x24` borderless, background-free icon button that blends directly into
/// code blocks, display math, and Mermaid diagrams.
fn floating_icon_btn(
    id: impl Into<SharedString>,
    icon: Icon,
    active: bool,
    chrome: mdview::theme::ChromePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let btn_id: SharedString = id.into();
    let icon_color = hsla_from_rgb(if active {
        chrome.accent
    } else {
        chrome.text_muted
    });
    let hover_color = hsla_from_rgb(if active { chrome.accent } else { chrome.text });
    div()
        .id(btn_id.clone())
        .group(btn_id.clone())
        .size(px(24.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hsla_from_rgba(chrome.hover_bg, 0x66)))
        .on_click(on_click)
        .child(
            icon_svg(icon, 14., icon_color).group_hover(btn_id, move |s| s.text_color(hover_color)),
        )
}

fn render_code_block(block_ix: usize, data: &CodeBlockData, ctx: &RenderContext) -> AnyElement {
    let md = ctx.theme.markdown;
    let chrome = ctx.theme.chrome;
    let syntax = ctx.theme.syntax;

    let group_id = data.group_id;
    let effective_wrap = ctx
        .code_wrap_overrides
        .borrow()
        .get(&group_id)
        .copied()
        .unwrap_or(ctx.code_wrap);

    // Zero-copy `Arc<str>` -> `SharedString` + precomputed non-plain syntax highlight cache.
    let code_body: AnyElement = if data.code.is_empty() {
        div()
            .text_color(hsla_from_rgb(md.text_muted))
            .child(" ")
            .into_any_element()
    } else {
        let highlights = ctx.highlight_cache.borrow_mut().get_or_highlight(
            block_ix,
            &data.code,
            data.language.as_deref(),
            ctx.theme,
        );
        let shared_code: SharedString = Arc::clone(&data.code).into();
        let mut styled = StyledText::new(shared_code);
        if !highlights.is_empty() {
            styled = styled.with_highlights(highlights.iter().cloned());
        }
        SelectableText::new(
            selectable_text_id(block_ix, 0),
            styled,
            ctx.text_selection.clone(),
            hsla_from_rgb(chrome.selection_bg),
        )
        .with_search(ctx.search.clone())
        .on_selection_change_shared(Rc::clone(&ctx.on_selection_change))
        .into_any_element()
    };

    let code_size = (ctx.font_size * 0.88).clamp(11., 24.);
    let code_line_height = (code_size * 1.54).round();

    let pt_px = if data.chunk.is_first() { 14. } else { 0. };
    let pb_wrap_px = if data.chunk.is_last() { 14. } else { 0. };
    let pb_scroll_px = if data.chunk.is_last() { 4. } else { 0. };

    let code_viewport: AnyElement = if effective_wrap {
        with_font_fallbacks(
            div()
                .id(SharedString::from(format!("code-wrap-{block_ix}")))
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .px(px(16.))
                .pt(px(pt_px))
                .pb(px(pb_wrap_px))
                .font_family(ctx.mono_font.clone()),
            ctx.mono_font_fallbacks.clone(),
        )
        .text_size(px(code_size))
        .line_height(px(code_line_height))
        .text_color(hsla_from_rgb(syntax.plain))
        .child(code_body)
        .into_any_element()
    } else {
        let scroll_handle = ctx
            .code_scroll_handles
            .borrow_mut()
            .get_or_insert(block_ix);

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                // Use a flex row container with a `flex_none()` child so Taffy measures
                // unwrapped text at MaxContent width instead of clamping it to the
                // container's stretch width (which happens in Display::Block and pins
                // `scroll_handle.max_offset().x` to 0). Keep padding on the inner child
                // so `max_offset.x` matches the full padded content width exactly.
                with_font_fallbacks(
                    div()
                        .id(SharedString::from(format!("code-scroll-{block_ix}")))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .overflow_x_scroll()
                        .track_scroll(&scroll_handle)
                        .restrict_scroll_to_axis()
                        .whitespace_nowrap()
                        .font_family(ctx.mono_font.clone()),
                    ctx.mono_font_fallbacks.clone(),
                )
                .text_size(px(code_size))
                .line_height(px(code_line_height))
                .text_color(hsla_from_rgb(syntax.plain))
                .child(
                    div()
                        .flex_none()
                        .min_w(relative(1.0))
                        .px(px(16.))
                        .pt(px(pt_px))
                        .pb(px(pb_scroll_px))
                        .child(code_body),
                ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(6.))
                    .pb(px(if data.chunk.is_last() { 4. } else { 0. }))
                    .child(HorizontalScrollbar::new(
                        SharedString::from(format!("code-hscroll-{block_ix}")),
                        scroll_handle,
                        ScrollbarPalette::from_chrome(&chrome),
                    )),
            )
            .into_any_element()
    };

    let group_name = SharedString::from(format!("code-grp-{block_ix}"));
    // Borderless, soft GitHub-style rounded code surface.
    let mut card = div()
        .relative()
        .group(group_name.clone())
        .w_full()
        .min_w_0()
        .bg(hsla_from_rgb(md.code_block_bg))
        .overflow_hidden()
        .flex()
        .flex_col();

    card = match data.chunk {
        ChunkPosition::Single => card.mb(px(16.)).rounded(px(8.)),
        ChunkPosition::First => card.rounded_t(px(8.)),
        ChunkPosition::Middle => card,
        ChunkPosition::Last => card.mb(px(16.)).rounded_b(px(8.)),
    };

    card = card.child(code_viewport);

    if data.chunk.is_first() {
        let lang_label = code_language_label(data.language.as_deref());
        let is_copied = ctx.copied_code_group == Some(group_id);
        let code_for_copy: SharedString = Arc::clone(data.copy_text()).into();

        // Subtle muted language badge at top-right that gently yields to hover controls.
        if lang_label != "Text" && !is_copied {
            card = card.child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(12.))
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla_from_rgba(md.code_lang_text, 0xB8))
                    .opacity(0.85)
                    .group_hover(group_name.clone(), |s| s.opacity(0.0))
                    .child(lang_label),
            );
        }

        let app_for_wrap = ctx.app.clone();
        let wrap_btn = floating_icon_btn(
            format!("wrap-code-{block_ix}"),
            Icon::WrapText,
            effective_wrap,
            chrome,
            move |_, _, cx| {
                let _ = app_for_wrap.update(cx, |view, cx| {
                    view.toggle_block_code_wrap(group_id, cx);
                });
            },
        );

        let app_for_copy = ctx.app.clone();
        let copy_btn = floating_icon_btn(
            format!("copy-code-{block_ix}"),
            if is_copied { Icon::Check } else { Icon::Copy },
            is_copied,
            chrome,
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code_for_copy.to_string()));
                let _ = app_for_copy.update(cx, |view, cx| {
                    view.mark_code_copied(group_id, cx);
                });
            },
        );

        let mut toolbar = div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(wrap_btn)
            .child(copy_btn);

        toolbar = if is_copied {
            toolbar.opacity(1.0)
        } else {
            toolbar
                .opacity(0.0)
                .group_hover(group_name, |s| s.opacity(1.0))
        };

        card = card.child(toolbar);
    }

    card.into_any_element()
}

fn render_blockquote(
    block_ix: usize,
    depth: u8,
    spans: &[TextSpan],
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let indent = f32::from(depth.saturating_sub(1)) * 16.;
    let line_height = (ctx.font_size * 1.58).round();

    div()
        .w_full()
        .min_w_0()
        .pl(px(indent))
        .mb(px(12.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .pl(px(14.))
                .py(px(3.))
                .border_l_4()
                .border_color(hsla_from_rgb(md.blockquote_border))
                .text_size(px(ctx.font_size))
                .line_height(px(line_height))
                .text_color(hsla_from_rgb(md.blockquote_text))
                .child(render_spans(
                    block_ix,
                    selectable_text_id(block_ix, 0),
                    spans,
                    ctx.font_size,
                    line_height,
                    ctx,
                    None,
                    true,
                    gpui_cx,
                )),
        )
        .into_any_element()
}

fn render_list_item(
    block_ix: usize,
    depth: u8,
    ordered: Option<u64>,
    checked: Option<bool>,
    spans: &[TextSpan],
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let indent = f32::from(depth) * 22.;
    let line_height = (ctx.font_size * 1.58).round();

    let marker_el: AnyElement = match checked {
        Some(is_checked) => {
            let box_size = (ctx.font_size * 0.93).round().clamp(13., 16.);
            let check_size = (box_size - 4.).max(9.);
            let mut checkbox = div()
                .size(px(box_size))
                .rounded(px(3.5))
                .border_1()
                .flex()
                .items_center()
                .justify_center();

            if is_checked {
                checkbox = checkbox
                    .bg(hsla_from_rgb(md.checkbox_checked))
                    .border_color(hsla_from_rgb(md.checkbox_checked))
                    .child(icon_svg(Icon::Check, check_size, rgb(0xFFFFFF).into()));
            } else {
                checkbox = checkbox
                    .bg(hsla_from_rgb(md.canvas_bg))
                    .border_color(hsla_from_rgb(md.checkbox_unchecked));
            }

            div()
                .w(px(box_size + 8.))
                .h(px(line_height))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_start()
                .child(checkbox)
                .into_any_element()
        }
        None => {
            let marker_text = match ordered {
                Some(num) => format!("{num}."),
                None => match depth % 3 {
                    0 => "•",
                    1 => "◦",
                    _ => "▪",
                }
                .to_string(),
            };
            let marker_width = if ordered.is_some() { 26. } else { 20. };

            div()
                .w(px(marker_width))
                .flex_shrink_0()
                .text_color(hsla_from_rgb(md.text_muted))
                .font_weight(FontWeight::MEDIUM)
                .child(marker_text)
                .into_any_element()
        }
    };

    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .pl(px(indent))
        .mb(px(6.))
        .text_size(px(ctx.font_size))
        .line_height(px(line_height))
        .child(marker_el)
        .child(div().flex_1().min_w_0().child(render_spans(
            block_ix,
            selectable_text_id(block_ix, 0),
            spans,
            ctx.font_size,
            line_height,
            ctx,
            None,
            false,
            gpui_cx,
        )))
        .into_any_element()
}

pub(crate) fn table_column_count(table: &TableBlock) -> usize {
    table
        .headers
        .len()
        .max(table.rows.iter().map(|r| r.len()).max().unwrap_or(0))
}

fn render_table(
    block_ix: usize,
    table_data: &TableBlock,
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let chrome = ctx.theme.chrome;
    let headers = table_data.headers.as_ref();
    let alignments = table_data.alignments.as_ref();
    let rows = table_data.rows.as_ref();

    let col_count = table_column_count(table_data);
    if col_count == 0 {
        return div().into_any_element();
    }

    let cell_font_size = (ctx.font_size * 0.93).clamp(11., 24.);
    let cell_line_height = (cell_font_size * 1.48).round();

    // Proportional column sizing with a safe minimum width so long data or many columns
    // gracefully activate horizontal scrolling instead of squeezing or clipping cells.
    let avail_w = (ctx.content_max_width - 72.0 - 2.0).max(260.0);
    let raw_widths: Vec<f32> = (0..col_count)
        .map(|ix| {
            let units = table_data.col_char_widths.get(ix).copied().unwrap_or(10);
            (f32::from(units) * cell_font_size * 0.60 + 26.0).clamp(96.0, 340.0)
        })
        .collect();
    let natural_total: f32 = raw_widths.iter().sum();
    let needs_fixed_scroll = natural_total > avail_w + 1.0;

    let scroll_handle = ctx
        .code_scroll_handles
        .borrow_mut()
        .get_or_insert(TABLE_SCROLL_KEY_BASE | table_data.group_id);

    let mut table_inner = div()
        .flex_none()
        .min_w(relative(1.0))
        .flex()
        .flex_col();
    if needs_fixed_scroll {
        table_inner = table_inner.w(px(natural_total));
    }

    let style_cell = |col_ix: usize, mut cell: gpui::Div| -> gpui::Div {
        let col_w = raw_widths[col_ix];
        if needs_fixed_scroll {
            cell = cell.w(px(col_w)).flex_shrink_0();
        } else {
            cell = cell.flex_1().min_w(px(col_w.min(220.0)));
        }
        cell
    };

    if !headers.is_empty() {
        let mut header_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .bg(hsla_from_rgb(md.table_header_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(md.table_border));

        for col_ix in 0..col_count {
            let cell_spans = headers.get(col_ix).map(Box::as_ref).unwrap_or(&[]);
            let align = alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            let mut cell = style_cell(
                col_ix,
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .text_size(px(cell_font_size))
                    .line_height(px(cell_line_height))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().w_full().min_w_0().child(render_spans(
                        block_ix,
                        selectable_text_id(block_ix, col_ix as u32),
                        cell_spans,
                        cell_font_size,
                        cell_line_height,
                        ctx,
                        Some(FontWeight::SEMIBOLD),
                        false,
                        gpui_cx,
                    ))),
            );
            cell = apply_table_align(cell, align);
            if col_ix + 1 < col_count {
                cell = cell
                    .border_r_1()
                    .border_color(hsla_from_rgb(md.table_border));
            }
            header_row = header_row.child(cell);
        }
        table_inner = table_inner.child(header_row);
    }

    for (row_ix, row) in rows.iter().enumerate() {
        let is_alt = (table_data.row_offset + row_ix) % 2 == 1;
        let is_last_row_in_table = row_ix + 1 == rows.len() && table_data.chunk.is_last();

        let mut row_el = div().w_full().min_w_0().flex();
        if is_alt {
            row_el = row_el.bg(hsla_from_rgb(md.table_row_alt_bg));
        }
        if !is_last_row_in_table {
            row_el = row_el
                .border_b_1()
                .border_color(hsla_from_rgb(md.table_border));
        }

        for col_ix in 0..col_count {
            let cell_spans = row.get(col_ix).map(Box::as_ref).unwrap_or(&[]);
            let align = alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            let sub_ix = ((row_ix + 1).saturating_mul(col_count) + col_ix) as u32;
            let mut cell = style_cell(
                col_ix,
                div()
                    .px(px(12.))
                    .py(px(7.))
                    .flex()
                    .text_size(px(cell_font_size))
                    .line_height(px(cell_line_height))
                    .child(div().w_full().min_w_0().child(render_spans(
                        block_ix,
                        selectable_text_id(block_ix, sub_ix),
                        cell_spans,
                        cell_font_size,
                        cell_line_height,
                        ctx,
                        None,
                        false,
                        gpui_cx,
                    ))),
            );
            cell = apply_table_align(cell, align);
            if col_ix + 1 < col_count {
                cell = cell
                    .border_r_1()
                    .border_color(hsla_from_rgb(md.table_border));
            }
            row_el = row_el.child(cell);
        }

        table_inner = table_inner.child(row_el);
    }

    let mut frame = div()
        .w_full()
        .min_w_0()
        .border_color(hsla_from_rgb(md.table_border))
        .overflow_hidden()
        .flex()
        .flex_col();

    frame = match table_data.chunk {
        ChunkPosition::Single => frame.rounded(px(6.)).border_1(),
        ChunkPosition::First => frame
            .rounded_t(px(6.))
            .border_t_1()
            .border_l_1()
            .border_r_1(),
        ChunkPosition::Middle => frame.border_l_1().border_r_1(),
        ChunkPosition::Last => frame
            .rounded_b(px(6.))
            .border_b_1()
            .border_l_1()
            .border_r_1(),
    };

    frame = frame.child(
        div()
            .id(SharedString::from(format!("table-scroll-{block_ix}")))
            .w_full()
            .min_w_0()
            .flex()
            .overflow_x_scroll()
            .track_scroll(&scroll_handle)
            .restrict_scroll_to_axis()
            .child(table_inner),
    );

    let mut wrapper = div().w_full().min_w_0().flex().flex_col().child(frame);
    if table_data.chunk.is_last() {
        wrapper = wrapper
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt(px(2.))
                    .px(px(2.))
                    .child(HorizontalScrollbar::new(
                        SharedString::from(format!("table-hscroll-{block_ix}")),
                        scroll_handle,
                        ScrollbarPalette::from_chrome(&chrome),
                    )),
            )
            .mb(px(16.));
    }

    wrapper.into_any_element()
}

fn apply_table_align(el: gpui::Div, align: TableAlign) -> gpui::Div {
    match align {
        TableAlign::None | TableAlign::Left => el.justify_start(),
        TableAlign::Center => el.justify_center(),
        TableAlign::Right => el.justify_end(),
    }
}

fn render_thematic_break(ctx: &RenderContext) -> AnyElement {
    div()
        .w_full()
        .my(px(20.))
        .h(px(2.))
        .rounded(px(1.))
        .bg(hsla_from_rgb(ctx.theme.markdown.hr_color))
        .into_any_element()
}

fn render_image(
    block_ix: usize,
    alt: &str,
    url: &str,
    title: &str,
    ctx: &RenderContext,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let t = ctx.locale.strings();
    let caption = if !title.is_empty() {
        title
    } else if !alt.is_empty() {
        alt
    } else {
        url
    };

    let placeholder_bg = hsla_from_rgb(md.image_placeholder_bg);
    let placeholder_border = hsla_from_rgb(md.code_block_border);
    let placeholder_text = hsla_from_rgb(md.text_muted);

    // Bounded cache for local image path resolution so fast scrolling never hits `fs::is_file()`.
    let resolved_path = ctx
        .image_path_cache
        .borrow_mut()
        .resolve(url, ctx.base_dir.as_deref());

    let image_el: Option<AnyElement> = if let Some(local_path) = resolved_path {
        let fallback_alt = caption.to_string();
        Some(
            img(local_path)
                .id(SharedString::from(format!("img-{block_ix}")))
                .max_w_full()
                .max_h(px(480.))
                .rounded(px(6.))
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || {
                    render_image_placeholder(
                        &fallback_alt,
                        None,
                        placeholder_bg,
                        placeholder_border,
                        placeholder_text,
                    )
                })
                .into_any_element(),
        )
    } else if ctx.load_remote_images && is_remote_image_url(url) {
        let trimmed_url = url.trim().to_string();
        let loading_label = t.image_loading;
        let loading_hint = trimmed_url.clone();
        let fallback_alt = caption.to_string();
        let fallback_url = trimmed_url.clone();
        Some(
            img(SharedUri::from(trimmed_url))
                .id(SharedString::from(format!("img-remote-{block_ix}")))
                .max_w_full()
                .max_h(px(480.))
                .rounded(px(6.))
                .object_fit(ObjectFit::Contain)
                .with_loading(move || {
                    render_image_placeholder(
                        loading_label,
                        Some(&loading_hint),
                        placeholder_bg,
                        placeholder_border,
                        placeholder_text,
                    )
                })
                .with_fallback(move || {
                    render_image_placeholder(
                        &fallback_alt,
                        Some(&fallback_url),
                        placeholder_bg,
                        placeholder_border,
                        placeholder_text,
                    )
                })
                .into_any_element(),
        )
    } else {
        None
    };

    if let Some(image_el) = image_el {
        let mut container = div().w_full().mb(px(16.)).flex().flex_col().gap(px(6.));
        container = container.child(image_el);
        if !alt.is_empty() || !title.is_empty() {
            container = container.child(
                div()
                    .text_size(px(12.5))
                    .text_color(hsla_from_rgb(md.text_muted))
                    .child(caption.to_string()),
            );
        }
        return container.into_any_element();
    }

    div()
        .w_full()
        .mb(px(16.))
        .child(render_image_placeholder(
            caption,
            Some(url),
            placeholder_bg,
            placeholder_border,
            placeholder_text,
        ))
        .into_any_element()
}

fn render_image_placeholder(
    alt: &str,
    source_hint: Option<&str>,
    bg: Hsla,
    border: Hsla,
    text_color: Hsla,
) -> AnyElement {
    let label = if alt.is_empty() {
        "[image]".to_string()
    } else {
        format!("[{alt}]")
    };

    let mut card = div()
        .w_full()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(div().text_size(px(13.)).text_color(text_color).child(label));

    if let Some(hint) = source_hint.filter(|s| !s.is_empty() && *s != alt) {
        card = card.child(
            div()
                .text_size(px(11.5))
                .text_color(text_color)
                .child(hint.to_string()),
        );
    }

    card.into_any_element()
}

fn render_rich_card(
    block_ix: usize,
    kind: RichKind,
    source: &Arc<str>,
    rendering_enabled: bool,
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let chrome = ctx.theme.chrome;

    let t = ctx.locale.strings();
    let pending_label = match kind {
        RichKind::Math | RichKind::InlineMath => t.rendering_equation,
        RichKind::Mermaid => t.rendering_diagram,
    };

    let force_source = ctx.rich_source_overrides.borrow().contains(&block_ix);
    let show_preview = rendering_enabled && !force_source;
    let is_copied = ctx.copied_rich_block == Some(block_ix);

    let mut showing_source_box = !show_preview;
    let body: AnyElement = if !show_preview {
        render_rich_source_body(block_ix, source, None, ctx)
    } else {
        let key = RichRenderKey::new(kind, source, ctx.theme.mode, ctx.font_size);
        let entry = {
            let mut cache = ctx.rich_render_cache.borrow_mut();
            match cache.get(&key) {
                Some(existing) => existing,
                None => {
                    if cache.mark_pending(key.clone()) {
                        let app = ctx.app.clone();
                        let src = Arc::clone(source);
                        let key_for_task = key.clone();
                        gpui_cx.defer(move |cx| {
                            let _ = app.update(cx, |view, cx| {
                                view.request_rich_render(block_ix, key_for_task, src, cx);
                            });
                        });
                    }
                    RichRenderEntry::Pending
                }
            }
        };

        match entry {
            RichRenderEntry::Pending => div()
                .w_full()
                .px(px(16.))
                .py(px(if kind == RichKind::Math { 16. } else { 26. }))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(hsla_from_rgb(md.text_muted))
                .child(pending_label)
                .into_any_element(),
            RichRenderEntry::Ready {
                image,
                logical_w,
                logical_h,
                ..
            } => {
                let scroll_handle = ctx
                    .code_scroll_handles
                    .borrow_mut()
                    .get_or_insert(block_ix);

                // Smart auto-fit for Mermaid diagrams so typical charts fit the reading column
                // without right-edge clipping, while truly wide diagrams remain scrollable.
                let avail_w = (ctx.content_max_width - 72.0 - 32.0).max(240.0);
                let scale = if kind == RichKind::Mermaid && logical_w > avail_w {
                    (avail_w / logical_w).clamp(0.70, 1.0)
                } else {
                    1.0
                };
                let display_w = logical_w * scale;
                let display_h = logical_h * scale;
                let pad_y = if kind == RichKind::Math { 10. } else { 16. };

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("rich-scroll-{block_ix}")))
                            .w_full()
                            .min_w_0()
                            .flex()
                            .overflow_x_scroll()
                            .track_scroll(&scroll_handle)
                            .restrict_scroll_to_axis()
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(relative(1.0))
                                    .px(px(if kind == RichKind::Math { 8. } else { 16. }))
                                    .pt(px(pad_y))
                                    .pb(px((pad_y - 2.).max(4.)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        img(image)
                                            .id(SharedString::from(format!("rich-img-{block_ix}")))
                                            .w(px(display_w))
                                            .h(px(display_h))
                                            .flex_shrink_0(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px(px(4.))
                            .pb(px(2.))
                            .child(HorizontalScrollbar::new(
                                SharedString::from(format!("rich-hscroll-{block_ix}")),
                                scroll_handle,
                                ScrollbarPalette::from_chrome(&chrome),
                            )),
                    )
                    .into_any_element()
            }
            RichRenderEntry::Error(err_msg) => {
                showing_source_box = true;
                render_rich_source_body(block_ix, source, Some(&err_msg), ctx)
            }
        }
    };

    let group_name = SharedString::from(format!("rich-grp-{block_ix}"));

    let source_for_copy: SharedString = Arc::clone(source).into();
    let app_for_copy = ctx.app.clone();
    let copy_btn = floating_icon_btn(
        format!("copy-rich-{block_ix}"),
        if is_copied { Icon::Check } else { Icon::Copy },
        is_copied,
        chrome,
        move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(source_for_copy.to_string()));
            let _ = app_for_copy.update(cx, |view, cx| {
                view.mark_rich_copied(block_ix, cx);
            });
        },
    );

    let mut toolbar = div()
        .absolute()
        .top(px(8.))
        .right(px(8.))
        .flex()
        .items_center()
        .gap(px(4.));

    if rendering_enabled {
        let app_for_toggle = ctx.app.clone();
        let toggle_icon = if show_preview { Icon::Code } else { Icon::Eye };
        let toggle_btn = floating_icon_btn(
            format!("toggle-rich-{block_ix}"),
            toggle_icon,
            force_source,
            chrome,
            move |_, _, cx| {
                let _ = app_for_toggle.update(cx, |view, cx| {
                    view.toggle_rich_source_view(block_ix, cx);
                });
            },
        );
        toolbar = toolbar.child(toggle_btn);
    }
    toolbar = toolbar.child(copy_btn);

    toolbar = if is_copied {
        toolbar.opacity(1.0)
    } else {
        toolbar
            .opacity(0.0)
            .group_hover(group_name.clone(), |s| s.opacity(1.0))
    };

    // Display LaTeX floats cleanly on the canvas with NO background color and NO border.
    // Mermaid and source/error fallbacks sit on a borderless soft rounded surface.
    let mut container = div()
        .relative()
        .group(group_name)
        .w_full()
        .min_w_0()
        .mb(px(16.))
        .flex()
        .flex_col();

    if showing_source_box {
        container = container
            .rounded(px(8.))
            .bg(hsla_from_rgb(md.code_block_bg))
            .overflow_hidden();
    } else if kind == RichKind::Mermaid {
        container = container
            .rounded(px(8.))
            .bg(hsla_from_rgba(md.code_block_bg, 0x99))
            .overflow_hidden();
    }

    container.child(body).child(toolbar).into_any_element()
}

fn render_rich_source_body(
    block_ix: usize,
    source: &Arc<str>,
    error_message: Option<&str>,
    ctx: &RenderContext,
) -> AnyElement {
    let chrome = ctx.theme.chrome;
    let syntax = ctx.theme.syntax;
    let code_size = (ctx.font_size * 0.88).clamp(11., 24.);
    let code_line_height = (code_size * 1.54).round();
    let scroll_handle = ctx
        .code_scroll_handles
        .borrow_mut()
        .get_or_insert(block_ix);

    let shared_src: SharedString = Arc::clone(source).into();
    let selectable = SelectableText::new(
        selectable_text_id(block_ix, 0),
        StyledText::new(shared_src),
        ctx.text_selection.clone(),
        hsla_from_rgb(chrome.selection_bg),
    )
    .with_search(ctx.search.clone())
    .on_selection_change_shared(Rc::clone(&ctx.on_selection_change));

    let mut container = div().w_full().min_w_0().flex().flex_col();

    if let Some(err) = error_message {
        container = container.child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .bg(hsla_from_rgba(chrome.close_hover_bg, 0x1A))
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text))
                .child(err.to_string()),
        );
    }

    container
        .child(
            with_font_fallbacks(
                div()
                    .id(SharedString::from(format!("rich-src-scroll-{block_ix}")))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&scroll_handle)
                    .restrict_scroll_to_axis()
                    .whitespace_nowrap()
                    .font_family(ctx.mono_font.clone()),
                ctx.mono_font_fallbacks.clone(),
            )
            .text_size(px(code_size))
            .line_height(px(code_line_height))
            .text_color(hsla_from_rgb(syntax.plain))
            .child(
                div()
                    .flex_none()
                    .min_w(relative(1.0))
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(6.))
                    .child(selectable),
            ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .px(px(6.))
                .pb(px(4.))
                .child(HorizontalScrollbar::new(
                    SharedString::from(format!("rich-src-hscroll-{block_ix}")),
                    scroll_handle,
                    ScrollbarPalette::from_chrome(&chrome),
                )),
        )
        .into_any_element()
}

/// Returns `true` when `url` is an `http://` or `https://` URL with a non-empty host.
pub fn is_remote_image_url(url: &str) -> bool {
    let trimmed = url.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://").or_else(|| {
        trimmed
            .get(..8)
            .filter(|s| s.eq_ignore_ascii_case("https://"))
            .map(|_| &trimmed[8..])
    }) {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://").or_else(|| {
        trimmed
            .get(..7)
            .filter(|s| s.eq_ignore_ascii_case("http://"))
            .map(|_| &trimmed[7..])
    }) {
        r
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.chars().any(char::is_whitespace)
}

/// Resolves a Markdown image `url` against `base_dir` if it points to an existing local file.
/// Remote URLs (`http://`, `https://`, `data:`) return `None` here and are handled separately.
pub fn resolve_local_image_path(url: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || is_remote_image_url(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
    {
        return None;
    }

    let cleaned = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let candidate = Path::new(cleaned);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base_dir?.join(candidate)
    };

    if resolved.is_file() {
        Some(resolved)
    } else {
        None
    }
}

/// Formats a clean language label for the code block header bar.
pub fn code_language_label(language: Option<&str>) -> String {
    let Some(raw) = language.map(str::trim).filter(|s| !s.is_empty()) else {
        return "Text".to_string();
    };
    let parsed = Language::from_info(raw);
    if parsed != Language::Plain {
        return parsed.display_name().to_string();
    }
    raw.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '{')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Text")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_cache_evicts_oldest_beyond_capacity_and_tracks_bytes() {
        let mut cache = HighlightCache::new();
        let theme = Theme::dark();
        for ix in 0..(HIGHLIGHT_CACHE_CAP + 10) {
            let runs = cache.get_or_highlight(ix, "let x = 1;", Some("rust"), theme);
            assert!(!runs.is_empty());
        }
        assert!(cache.len() <= HIGHLIGHT_CACHE_CAP);
        assert!(cache.total_bytes() <= HIGHLIGHT_CACHE_MAX_BYTES);

        // Theme switch invalidates cached styles automatically.
        let light_runs = cache.get_or_highlight(0, "let x = 1;", Some("rust"), Theme::light());
        assert!(!light_runs.is_empty());
        assert_eq!(cache.len(), 1);

        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn code_scroll_handle_cache_is_bounded() {
        let mut pool = CodeScrollHandleCache::new();
        for ix in 0..(CODE_SCROLL_HANDLE_CAP + 20) {
            let _ = pool.get_or_insert(ix);
        }
        assert_eq!(pool.len(), CODE_SCROLL_HANDLE_CAP);
        pool.clear();
        assert_eq!(pool.len(), 0);
    }

    #[test]
    fn selectable_text_ids_are_unique_across_blocks_and_cells() {
        let b0_c0 = selectable_text_id(0, 0);
        let b0_c1 = selectable_text_id(0, 1);
        let b1_c0 = selectable_text_id(1, 0);
        let b42_c99 = selectable_text_id(42, 99);
        assert_ne!(b0_c0, b0_c1);
        assert_ne!(b0_c0, b1_c0);
        assert_ne!(b0_c1, b1_c0);
        assert_ne!(b1_c0, b42_c99);
    }

    #[test]
    fn resolve_local_image_rejects_remote_and_missing_paths() {
        assert_eq!(
            resolve_local_image_path("https://example.com/a.png", None),
            None
        );
        assert_eq!(
            resolve_local_image_path("data:image/png;base64,AAA", None),
            None
        );
        assert_eq!(
            resolve_local_image_path("nonexistent_image_12345.png", Some(Path::new("/tmp"))),
            None
        );
        assert!(is_remote_image_url("https://example.com/a.png"));
        assert!(is_remote_image_url("HTTP://127.0.0.1:8080/a.svg"));
        assert!(!is_remote_image_url("https://"));
        assert!(!is_remote_image_url("file:///tmp/a.png"));
        assert!(!is_remote_image_url("data:image/png;base64,AAA"));
        assert!(!is_remote_image_url("./assets/logo.png"));
    }

    #[test]
    fn language_label_normalizes_known_and_preserves_unknown() {
        assert_eq!(code_language_label(Some("rs")), "Rust");
        assert_eq!(code_language_label(Some("tsx")), "TypeScript");
        assert_eq!(code_language_label(Some("zig")), "zig");
        assert_eq!(code_language_label(None), "Text");
    }
}
