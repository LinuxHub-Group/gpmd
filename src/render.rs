//! Virtualized GitHub README block rendering for GPUI 0.3.0.
//!
//! Each [`Block`] emitted by `mdview::markdown::parse` renders independently inside GPUI's
//! `list()` container so multi-megabyte documents only lay out and highlight visible blocks.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, relative, rgb, rgba, AnyElement, ClipboardItem, FontStyle,
    FontWeight, HighlightStyle, Hsla, ObjectFit, ScrollHandle, SharedString, StrikethroughStyle,
    StyledText, UnderlineStyle, WeakEntity,
};
use mdview::highlight::{highlight_str, HighlightToken, Language};
use mdview::markdown::{flatten_spans, Block, TableAlign, TextSpan};
use mdview::theme::{Rgb, Theme};

use crate::app::MdViewApp;
use crate::icons::{icon_svg, Icon};
use crate::scrollbar::{HorizontalScrollbar, ScrollbarPalette};
use crate::selectable_text::{SelectableText, TextSelection};

/// Maximum number of highlighted code blocks retained in memory per open document.
const HIGHLIGHT_CACHE_CAP: usize = 256;
/// Compact height of the code block header bar (slimmer than the 36px window titlebar).
const CODE_HEADER_HEIGHT: f32 = 26.;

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

/// Cached syntax-highlighted code text and token spans for a single fenced code block.
///
/// Caching `text` as a [`SharedString`] eliminates redundant per-frame `code.to_string()`
/// allocations for both rendering and clipboard copy handlers during fast scrolling.
#[derive(Clone)]
pub struct CachedCodeHighlight {
    pub text: SharedString,
    pub tokens: Arc<Vec<HighlightToken>>,
}

/// Bounded, lazily-populated syntax highlighting cache keyed by document block index.
#[derive(Default)]
pub struct HighlightCache {
    entries: HashMap<usize, CachedCodeHighlight>,
    order: VecDeque<usize>,
}

impl HighlightCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all cached token arrays and strings (called when switching or reloading a document).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    /// Returns cached text and tokens for `block_ix`, computing them on demand on cache miss.
    pub fn get_or_highlight(
        &mut self,
        block_ix: usize,
        code: &str,
        language: Option<&str>,
    ) -> CachedCodeHighlight {
        if let Some(entry) = self.entries.get(&block_ix) {
            return entry.clone();
        }

        if self.entries.len() >= HIGHLIGHT_CACHE_CAP {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            }
        }

        let entry = CachedCodeHighlight {
            text: SharedString::from(code.to_string()),
            tokens: Arc::new(highlight_str(code, language)),
        };
        self.entries.insert(block_ix, entry.clone());
        self.order.push_back(block_ix);
        entry
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Shared rendering parameters cloned cheaply into GPUI's virtualized `list()` closure.
#[derive(Clone)]
pub struct RenderContext {
    pub theme: Theme,
    pub body_font: SharedString,
    pub mono_font: SharedString,
    pub font_size: f32,
    pub content_max_width: f32,
    pub code_wrap: bool,
    pub base_dir: Option<PathBuf>,
    pub copied_block_ix: Option<usize>,
    pub total_blocks: usize,
    pub highlight_cache: Rc<RefCell<HighlightCache>>,
    pub text_selection: TextSelection,
    pub code_scroll_handles: Rc<RefCell<HashMap<usize, ScrollHandle>>>,
    pub code_wrap_overrides: Rc<RefCell<HashMap<usize, bool>>>,
    pub image_path_cache: Rc<RefCell<HashMap<String, Option<PathBuf>>>>,
    pub app: WeakEntity<MdViewApp>,
}

/// Renders a single virtualized Markdown block inside the centered GitHub README column.
pub fn render_block(block_ix: usize, block: &Block, ctx: &RenderContext) -> AnyElement {
    let inner = match block {
        Block::Heading { level, spans, .. } => render_heading(block_ix, *level, spans, ctx),
        Block::Paragraph { spans } => render_paragraph(block_ix, spans, ctx),
        Block::CodeBlock {
            language,
            code,
            line_count,
        } => render_code_block(block_ix, language.as_deref(), code, *line_count, ctx),
        Block::BlockQuote { depth, spans } => render_blockquote(block_ix, *depth, spans, ctx),
        Block::ListItem {
            depth,
            ordered,
            checked,
            spans,
        } => render_list_item(block_ix, *depth, *ordered, *checked, spans, ctx),
        Block::Table {
            headers,
            alignments,
            rows,
        } => render_table(block_ix, headers, alignments, rows, ctx),
        Block::ThematicBreak => render_thematic_break(ctx),
        Block::Image { alt, url, title } => render_image(block_ix, alt, url, title, ctx),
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
            div()
                .w_full()
                .min_w_0()
                .max_w(px(ctx.content_max_width))
                .px(px(36.))
                .font_family(ctx.body_font.clone())
                .text_color(hsla_from_rgb(ctx.theme.markdown.text))
                .child(inner),
        )
        .into_any_element()
}

/// Builds a [`SelectableText`] element (with inline highlights, monospace overrides, and
/// clickable links preserved) from parsed Markdown [`TextSpan`]s.
pub fn render_spans(
    text_id: u64,
    spans: &[TextSpan],
    ctx: &RenderContext,
    base_weight: Option<FontWeight>,
    muted: bool,
) -> AnyElement {
    let (text, runs) = flatten_spans(spans);
    if text.is_empty() {
        return div().into_any_element();
    }

    let md = ctx.theme.markdown;
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut font_overrides: Vec<(Range<usize>, SharedString)> = Vec::new();
    let mut link_ranges: Vec<Range<usize>> = Vec::new();
    let mut link_urls: Vec<String> = Vec::new();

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
            font_overrides.push((range.clone(), ctx.mono_font.clone()));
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

    let mut styled = StyledText::new(text);
    if !highlights.is_empty() {
        styled = styled.with_highlights(highlights);
    }
    if !font_overrides.is_empty() {
        styled = styled.with_font_family_overrides(font_overrides);
    }

    let app_for_sel = ctx.app.clone();
    let mut selectable = SelectableText::new(
        text_id,
        styled,
        ctx.text_selection.clone(),
        hsla_from_rgb(ctx.theme.chrome.selection_bg),
    )
    .on_selection_change(move |_window, cx| {
        let _ = app_for_sel.update(cx, |_view, cx| {
            cx.notify();
        });
    });

    if !link_ranges.is_empty() {
        let app_for_link = ctx.app.clone();
        selectable = selectable.on_link_click(link_ranges, move |range_ix, window, cx| {
            if let Some(url) = link_urls.get(range_ix) {
                let target = url.clone();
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
        selectable_text_id(block_ix, 0),
        spans,
        ctx,
        Some(weight),
        muted,
    ))
    .into_any_element()
}

fn render_paragraph(block_ix: usize, spans: &[TextSpan], ctx: &RenderContext) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .mb(px(14.))
        .text_size(px(ctx.font_size))
        .line_height(px((ctx.font_size * 1.62).round()))
        .child(render_spans(
            selectable_text_id(block_ix, 0),
            spans,
            ctx,
            None,
            false,
        ))
        .into_any_element()
}

fn render_code_block(
    block_ix: usize,
    language: Option<&str>,
    code: &str,
    line_count: usize,
    ctx: &RenderContext,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let chrome = ctx.theme.chrome;
    let syntax = ctx.theme.syntax;

    let lang_label = code_language_label(language);
    let is_copied = ctx.copied_block_ix == Some(block_ix);
    let effective_wrap = ctx
        .code_wrap_overrides
        .borrow()
        .get(&block_ix)
        .copied()
        .unwrap_or(ctx.code_wrap);

    // Lazy syntax highlighting + SharedString cache: zero duplicate `code.to_string()` per frame.
    let (code_for_copy, code_body): (SharedString, AnyElement) = if code.is_empty() {
        (
            SharedString::new_static(""),
            div()
                .text_color(hsla_from_rgb(md.text_muted))
                .child(" ")
                .into_any_element(),
        )
    } else {
        let cached = ctx
            .highlight_cache
            .borrow_mut()
            .get_or_highlight(block_ix, code, language);
        let highlights = cached.tokens.iter().filter(|t| !t.is_empty()).map(|tok| {
            let style = HighlightStyle {
                color: Some(hsla_from_rgb(syntax.color_for(tok.kind))),
                ..Default::default()
            };
            (tok.range(), style)
        });
        let styled = StyledText::new(cached.text.clone()).with_highlights(highlights);
        let app_for_sel = ctx.app.clone();
        let selectable = SelectableText::new(
            selectable_text_id(block_ix, 0),
            styled,
            ctx.text_selection.clone(),
            hsla_from_rgb(chrome.selection_bg),
        )
        .on_selection_change(move |_window, cx| {
            let _ = app_for_sel.update(cx, |_view, cx| {
                cx.notify();
            });
        });
        (cached.text, selectable.into_any_element())
    };

    let code_size = (ctx.font_size * 0.88).clamp(11., 24.);
    let code_line_height = (code_size * 1.52).round();

    let app_for_wrap = ctx.app.clone();
    let wrap_btn = div()
        .id(SharedString::from(format!("wrap-code-{block_ix}")))
        .h(px(19.))
        .flex()
        .items_center()
        .justify_center()
        .px(px(7.))
        .rounded(px(4.))
        .text_size(px(11.))
        .line_height(px(11.))
        .cursor_pointer()
        .border_1()
        .border_color(hsla_from_rgb(if effective_wrap {
            chrome.accent
        } else {
            chrome.border_subtle
        }))
        .bg(hsla_from_rgb(if effective_wrap {
            chrome.active_bg
        } else {
            chrome.panel_bg
        }))
        .text_color(hsla_from_rgb(if effective_wrap {
            chrome.accent
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            s.bg(hsla_from_rgb(chrome.hover_bg))
                .text_color(hsla_from_rgb(chrome.text))
        })
        .on_click(move |_, _, cx| {
            let _ = app_for_wrap.update(cx, |view, cx| {
                view.toggle_block_code_wrap(block_ix, cx);
            });
        })
        .child("Wrap");

    let app_for_copy = ctx.app.clone();
    let copy_btn = div()
        .id(SharedString::from(format!("copy-code-{block_ix}")))
        .h(px(19.))
        .flex()
        .items_center()
        .justify_center()
        .px(px(7.))
        .rounded(px(4.))
        .text_size(px(11.))
        .line_height(px(11.))
        .cursor_pointer()
        .border_1()
        .border_color(hsla_from_rgb(if is_copied {
            chrome.accent
        } else {
            chrome.border_subtle
        }))
        .bg(hsla_from_rgb(if is_copied {
            chrome.active_bg
        } else {
            chrome.panel_bg
        }))
        .text_color(hsla_from_rgb(if is_copied {
            chrome.accent
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            s.bg(hsla_from_rgb(chrome.hover_bg))
                .text_color(hsla_from_rgb(chrome.text))
        })
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code_for_copy.to_string()));
            let _ = app_for_copy.update(cx, |view, cx| {
                view.mark_code_copied(block_ix, cx);
            });
        })
        .child(if is_copied { "Copied" } else { "Copy" });

    let line_meta = if line_count > 1 {
        format!("{line_count} lines")
    } else {
        "1 line".to_string()
    };

    let code_viewport: AnyElement = if effective_wrap {
        div()
            .id(SharedString::from(format!("code-wrap-{block_ix}")))
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .px(px(14.))
            .py(px(10.))
            .font_family(ctx.mono_font.clone())
            .text_size(px(code_size))
            .line_height(px(code_line_height))
            .text_color(hsla_from_rgb(syntax.plain))
            .child(code_body)
            .into_any_element()
    } else {
        let scroll_handle = ctx
            .code_scroll_handles
            .borrow_mut()
            .entry(block_ix)
            .or_default()
            .clone();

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
                div()
                    .id(SharedString::from(format!("code-scroll-{block_ix}")))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&scroll_handle)
                    .restrict_scroll_to_axis()
                    .whitespace_nowrap()
                    .font_family(ctx.mono_font.clone())
                    .text_size(px(code_size))
                    .line_height(px(code_line_height))
                    .text_color(hsla_from_rgb(syntax.plain))
                    .child(
                        div()
                            .flex_none()
                            .min_w(relative(1.0))
                            .px(px(14.))
                            .pt(px(10.))
                            .pb(px(2.))
                            .child(code_body),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(4.))
                    .pb(px(2.))
                    .child(HorizontalScrollbar::new(
                        SharedString::from(format!("code-hscroll-{block_ix}")),
                        scroll_handle,
                        ScrollbarPalette::from_chrome(&chrome),
                    )),
            )
            .into_any_element()
    };

    div()
        .w_full()
        .min_w_0()
        .mb(px(16.))
        .rounded(px(6.))
        .border_1()
        .border_color(hsla_from_rgb(md.code_block_border))
        .bg(hsla_from_rgb(md.code_block_bg))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .min_w_0()
                .h(px(CODE_HEADER_HEIGHT))
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.))
                .border_b_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .bg(hsla_from_rgb(chrome.titlebar_bg))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(hsla_from_rgb(md.code_lang_text))
                                .child(lang_label),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .line_height(px(14.))
                                .text_color(hsla_from_rgba(md.code_lang_text, 0xB0))
                                .child(line_meta),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(wrap_btn)
                        .child(copy_btn),
                ),
        )
        .child(code_viewport)
        .into_any_element()
}

fn render_blockquote(
    block_ix: usize,
    depth: u8,
    spans: &[TextSpan],
    ctx: &RenderContext,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let indent = f32::from(depth.saturating_sub(1)) * 16.;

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
                .line_height(px((ctx.font_size * 1.58).round()))
                .text_color(hsla_from_rgb(md.blockquote_text))
                .child(render_spans(
                    selectable_text_id(block_ix, 0),
                    spans,
                    ctx,
                    None,
                    true,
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
            selectable_text_id(block_ix, 0),
            spans,
            ctx,
            None,
            false,
        )))
        .into_any_element()
}

fn render_table(
    block_ix: usize,
    headers: &[Vec<TextSpan>],
    alignments: &[TableAlign],
    rows: &[Vec<Vec<TextSpan>>],
    ctx: &RenderContext,
) -> AnyElement {
    let md = ctx.theme.markdown;
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return div().into_any_element();
    }

    let cell_font_size = (ctx.font_size * 0.93).clamp(11., 24.);
    let cell_line_height = (cell_font_size * 1.48).round();

    let mut table = div()
        .w_full()
        .min_w_0()
        .mb(px(16.))
        .rounded(px(6.))
        .border_1()
        .border_color(hsla_from_rgb(md.table_border))
        .overflow_hidden()
        .flex()
        .flex_col();

    if !headers.is_empty() {
        let mut header_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .bg(hsla_from_rgb(md.table_header_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(md.table_border));

        for col_ix in 0..col_count {
            let cell_spans = headers.get(col_ix).map(Vec::as_slice).unwrap_or(&[]);
            let align = alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            let mut cell = div()
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .text_size(px(cell_font_size))
                .line_height(px(cell_line_height))
                .font_weight(FontWeight::SEMIBOLD)
                .child(render_spans(
                    selectable_text_id(block_ix, col_ix as u32),
                    cell_spans,
                    ctx,
                    Some(FontWeight::SEMIBOLD),
                    false,
                ));
            cell = apply_table_align(cell, align);
            if col_ix + 1 < col_count {
                cell = cell
                    .border_r_1()
                    .border_color(hsla_from_rgb(md.table_border));
            }
            header_row = header_row.child(cell);
        }
        table = table.child(header_row);
    }

    for (row_ix, row) in rows.iter().enumerate() {
        let is_alt = row_ix % 2 == 1;
        let is_last = row_ix + 1 == rows.len();

        let mut row_el = div().w_full().min_w_0().flex();
        if is_alt {
            row_el = row_el.bg(hsla_from_rgb(md.table_row_alt_bg));
        }
        if !is_last {
            row_el = row_el
                .border_b_1()
                .border_color(hsla_from_rgb(md.table_border));
        }

        for col_ix in 0..col_count {
            let cell_spans = row.get(col_ix).map(Vec::as_slice).unwrap_or(&[]);
            let align = alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            let sub_ix = ((row_ix + 1).saturating_mul(col_count) + col_ix) as u32;
            let mut cell = div()
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .py(px(7.))
                .flex()
                .text_size(px(cell_font_size))
                .line_height(px(cell_line_height))
                .child(render_spans(
                    selectable_text_id(block_ix, sub_ix),
                    cell_spans,
                    ctx,
                    None,
                    false,
                ));
            cell = apply_table_align(cell, align);
            if col_ix + 1 < col_count {
                cell = cell
                    .border_r_1()
                    .border_color(hsla_from_rgb(md.table_border));
            }
            row_el = row_el.child(cell);
        }

        table = table.child(row_el);
    }

    table.into_any_element()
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
    let caption = if !title.is_empty() {
        title
    } else if !alt.is_empty() {
        alt
    } else {
        url
    };

    // Cache local image path resolution so fast scrolling never hits `fs::is_file()` repeatedly.
    let cached_path = {
        let cache = ctx.image_path_cache.borrow();
        cache.get(url).cloned()
    };
    let resolved_path = match cached_path {
        Some(existing) => existing,
        None => {
            let computed = resolve_local_image_path(url, ctx.base_dir.as_deref());
            ctx.image_path_cache
                .borrow_mut()
                .insert(url.to_string(), computed.clone());
            computed
        }
    };

    if let Some(local_path) = resolved_path {
        let fallback_alt = caption.to_string();
        let fallback_bg = hsla_from_rgb(md.image_placeholder_bg);
        let fallback_border = hsla_from_rgb(md.code_block_border);
        let fallback_text = hsla_from_rgb(md.text_muted);

        let image_el = img(local_path)
            .id(SharedString::from(format!("img-{block_ix}")))
            .max_w_full()
            .max_h(px(480.))
            .rounded(px(6.))
            .object_fit(ObjectFit::Contain)
            .with_fallback(move || {
                render_image_placeholder(
                    &fallback_alt,
                    None,
                    fallback_bg,
                    fallback_border,
                    fallback_text,
                )
            });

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
            hsla_from_rgb(md.image_placeholder_bg),
            hsla_from_rgb(md.code_block_border),
            hsla_from_rgb(md.text_muted),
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

/// Resolves a Markdown image `url` against `base_dir` if it points to an existing local file.
/// Remote URLs (`http://`, `https://`, `data:`) return `None` so the viewer stays offline-safe.
pub fn resolve_local_image_path(url: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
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
    fn highlight_cache_evicts_oldest_beyond_capacity() {
        let mut cache = HighlightCache::new();
        for ix in 0..(HIGHLIGHT_CACHE_CAP + 10) {
            let entry = cache.get_or_highlight(ix, "let x = 1;", Some("rust"));
            assert!(!entry.tokens.is_empty());
            assert_eq!(entry.text.as_ref(), "let x = 1;");
        }
        assert_eq!(cache.len(), HIGHLIGHT_CACHE_CAP);
        cache.clear();
        assert_eq!(cache.len(), 0);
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
    }

    #[test]
    fn language_label_normalizes_known_and_preserves_unknown() {
        assert_eq!(code_language_label(Some("rs")), "Rust");
        assert_eq!(code_language_label(Some("tsx")), "TypeScript");
        assert_eq!(code_language_label(Some("zig")), "zig");
        assert_eq!(code_language_label(None), "Text");
    }
}
