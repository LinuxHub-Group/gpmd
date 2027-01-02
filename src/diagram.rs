//! Lazy, pure-Rust LaTeX display math (`RaTeX`) and Mermaid diagram (`mermaid-rs-renderer`)
//! rasterizer with a strictly bounded LRU [`RichRenderCache`] for GPUI [`RenderImage`].
//!
//! Architecture & performance guarantees:
//! - **Zero startup cost**: System fonts for Mermaid `<text>` rendering are loaded lazily once
//!   inside a [`OnceLock`] on the background worker thread when the first Mermaid diagram is
//!   actually rendered — never at application startup.
//! - **0% idle CPU/GPU**: Rendering is triggered strictly on demand for visible viewport blocks,
//!   deduplicated via `Pending` cache entries, executed off-thread on `cx.background_executor()`,
//!   and cached in a strictly bounded LRU (`RICH_CACHE_MAX_ENTRIES` / `RICH_CACHE_MAX_BYTES`).
//! - **GPUI BGRA & premultiplied alpha**: RaTeX PNG output (straight RGBA) is alpha-premultiplied
//!   before swapping R↔B into BGRA; `tiny-skia` Pixmap output (already premultiplied RGBA) is
//!   converted directly via `gpui::swap_rgba_pa_to_bgra`.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use gpui::RenderImage;
use mdview::theme::{Rgb, Theme, ThemeMode};
use smallvec::smallvec;

/// Maximum number of rasterized math/diagram entries retained simultaneously.
pub const RICH_CACHE_MAX_ENTRIES: usize = 256;

/// Maximum pixel buffer memory budget (bytes) retained in [`RichRenderCache`].
pub const RICH_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;

/// Default rasterization scale factor for crisp HiDPI rendering.
pub const RICH_RENDER_DPR: f32 = 2.0;

/// Safety clamp on rasterized pixel dimensions (width or height) so huge diagrams cannot OOM.
pub const MAX_RASTER_DIM: u32 = 2400;

/// Kind of rich rendered block stored in [`RichRenderCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RichKind {
    Math,
    InlineMath,
    Mermaid,
}

/// Content- and presentation-addressed cache key for rendered math/Mermaid blocks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RichRenderKey {
    pub kind: RichKind,
    pub source_hash: u64,
    pub source_len: usize,
    pub theme_mode: ThemeMode,
    /// Font size in tenths of a logical pixel (used for Math/InlineMath; `0` for Mermaid).
    pub font_size_tenths: u16,
}

impl RichRenderKey {
    /// Constructs a deterministic cache key for a math or Mermaid block.
    pub fn new(kind: RichKind, source: &str, theme_mode: ThemeMode, font_size: f32) -> Self {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        let font_size_tenths = match kind {
            RichKind::Math | RichKind::InlineMath => {
                (font_size.clamp(8.0, 48.0) * 10.0).round() as u16
            }
            RichKind::Mermaid => 0,
        };
        Self {
            kind,
            source_hash: hasher.finish(),
            source_len: source.len(),
            theme_mode,
            font_size_tenths,
        }
    }
}

/// Lifecycle state of an entry in [`RichRenderCache`].
#[derive(Clone)]
pub enum RichRenderEntry {
    /// Background rasterization task is currently in flight (deduplicates concurrent requests).
    Pending,
    /// Rasterization completed and is ready to display via GPUI `img(image)` / `paint_image`.
    Ready {
        image: Arc<RenderImage>,
        logical_w: f32,
        logical_h: f32,
        /// Distance from the top of the logical raster box to the typographic baseline (px).
        baseline_px: f32,
        pixel_bytes: usize,
    },
    /// Rendering failed; UI falls back to raw source with a muted diagnostic notice.
    Error(String),
}

impl RichRenderEntry {
    fn byte_cost(&self) -> usize {
        match self {
            Self::Pending => 64,
            Self::Ready { pixel_bytes, .. } => (*pixel_bytes).max(64),
            Self::Error(msg) => msg.len().max(64),
        }
    }
}

/// Bounded LRU cache of asynchronously rendered LaTeX equations and Mermaid diagrams.
pub struct RichRenderCache {
    max_entries: usize,
    max_bytes: usize,
    entries: HashMap<RichRenderKey, RichRenderEntry>,
    lru: VecDeque<RichRenderKey>,
    total_bytes: usize,
}

impl Default for RichRenderCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RichRenderCache {
    /// Creates a cache with the default [`RICH_CACHE_MAX_ENTRIES`] and [`RICH_CACHE_MAX_BYTES`] caps.
    pub fn new() -> Self {
        Self::with_limits(RICH_CACHE_MAX_ENTRIES, RICH_CACHE_MAX_BYTES)
    }

    /// Creates a cache with custom entry and byte limits (useful for unit tests).
    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            entries: HashMap::new(),
            lru: VecDeque::new(),
            total_bytes: 0,
        }
    }

    /// Clears every entry and resets memory accounting (called on document switch).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.total_bytes = 0;
    }

    /// Drops in-flight `Pending` entries while keeping already-rasterized content-hashed
    /// `Ready` / `Error` entries intact (called on same-document live reload so unchanged
    /// math and Mermaid diagrams do not flicker or re-rasterize on every save).
    pub fn clear_pending(&mut self) {
        self.entries.retain(|_, entry| {
            if matches!(entry, RichRenderEntry::Pending) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.byte_cost());
                false
            } else {
                true
            }
        });
        self.lru.retain(|k| self.entries.contains_key(k));
    }

    /// Looks up `key`, promoting it to most-recently-used on hit.
    pub fn get(&mut self, key: &RichRenderKey) -> Option<RichRenderEntry> {
        let cloned = self.entries.get(key)?.clone();
        self.touch_lru(key);
        Some(cloned)
    }

    /// Return the cached state or schedule a single request on the first miss.
    pub fn get_or_request(
        &mut self,
        key: RichRenderKey,
        schedule: impl FnOnce(RichRenderKey),
    ) -> RichRenderEntry {
        if let Some(entry) = self.get(&key) {
            return entry;
        }
        if self.mark_pending(key.clone()) {
            schedule(key);
        }
        RichRenderEntry::Pending
    }

    /// Marks `key` as [`RichRenderEntry::Pending`] if absent, returning `true` when the caller
    /// should spawn a background render task and `false` if work is already cached or in flight.
    pub fn mark_pending(&mut self, key: RichRenderKey) -> bool {
        if self.entries.contains_key(&key) {
            return false;
        }
        self.insert_entry(key, RichRenderEntry::Pending);
        true
    }

    /// Stores a completed raster image in the cache, evicting oldest entries to honor budgets.
    pub fn insert_ready(
        &mut self,
        key: RichRenderKey,
        image: Arc<RenderImage>,
        logical_w: f32,
        logical_h: f32,
        baseline_px: f32,
        pixel_bytes: usize,
    ) {
        self.insert_entry(
            key,
            RichRenderEntry::Ready {
                image,
                logical_w,
                logical_h,
                baseline_px,
                pixel_bytes,
            },
        );
    }

    /// Stores a graceful render error in the cache so broken blocks do not retry endlessly.
    pub fn insert_error(&mut self, key: RichRenderKey, message: String) {
        self.insert_entry(key, RichRenderEntry::Error(message));
    }

    fn insert_entry(&mut self, key: RichRenderKey, entry: RichRenderEntry) {
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.byte_cost());
            self.remove_from_lru(&key);
        }

        let incoming = entry.byte_cost();
        self.evict_if_needed(incoming);

        self.total_bytes = self.total_bytes.saturating_add(incoming);
        self.entries.insert(key.clone(), entry);
        self.lru.push_back(key);
    }

    fn touch_lru(&mut self, key: &RichRenderKey) {
        if self.lru.back() == Some(key) {
            return;
        }
        self.remove_from_lru(key);
        self.lru.push_back(key.clone());
    }

    fn remove_from_lru(&mut self, key: &RichRenderKey) {
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
    }

    fn evict_if_needed(&mut self, incoming_bytes: usize) {
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(incoming_bytes) > self.max_bytes)
        {
            if let Some(oldest) = self.lru.pop_front() {
                if let Some(removed) = self.entries.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.byte_cost());
                }
            } else {
                break;
            }
        }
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

/// Premultiplied BGRA pixel raster ready to wrap in a GPUI [`RenderImage`].
#[derive(Debug, Clone)]
pub struct RenderedRaster {
    pub width: u32,
    pub height: u32,
    pub logical_w: f32,
    pub logical_h: f32,
    /// Typographic baseline offset measured downward from the top of the logical box (px).
    pub baseline_px: f32,
    pub bgra_pixels: Vec<u8>,
}

impl RenderedRaster {
    /// Wraps this premultiplied BGRA buffer in an `Arc<gpui::RenderImage>`.
    pub fn into_render_image(self) -> Result<(Arc<RenderImage>, f32, f32, f32, usize), String> {
        let pixel_bytes = self.bgra_pixels.len();
        let rgba_buf = image::RgbaImage::from_raw(self.width, self.height, self.bgra_pixels)
            .ok_or_else(|| "Invalid raster dimensions for GPUI RenderImage".to_string())?;
        let frame = image::Frame::new(rgba_buf);
        let render_image = Arc::new(RenderImage::new(smallvec![frame]));
        Ok((
            render_image,
            self.logical_w,
            self.logical_h,
            self.baseline_px,
            pixel_bytes,
        ))
    }
}

/// Dispatches a pure-Rust math or Mermaid rasterization job (safe to run on a background thread).
pub fn render_rich_block(
    kind: RichKind,
    source: &str,
    theme: Theme,
    font_size: f32,
    dpr: f32,
) -> Result<RenderedRaster, String> {
    match kind {
        RichKind::Math => render_math_to_raster(source, theme, font_size, dpr),
        RichKind::InlineMath => render_inline_math_to_raster(source, theme, font_size, dpr),
        RichKind::Mermaid => render_mermaid_to_raster(source, theme, dpr),
    }
}

/// Renders a display LaTeX expression via `RaTeX` into a premultiplied BGRA [`RenderedRaster`].
pub fn render_math_to_raster(
    latex: &str,
    theme: Theme,
    font_size: f32,
    dpr: f32,
) -> Result<RenderedRaster, String> {
    render_math_with_style(latex, theme, font_size, dpr, false)
}

/// Renders an inline LaTeX expression via `RaTeX` (`MathStyle::Text`) with exact baseline metrics.
pub fn render_inline_math_to_raster(
    latex: &str,
    theme: Theme,
    font_size: f32,
    dpr: f32,
) -> Result<RenderedRaster, String> {
    render_math_with_style(latex, theme, font_size, dpr, true)
}

fn render_math_with_style(
    latex: &str,
    theme: Theme,
    font_size: f32,
    dpr: f32,
    inline: bool,
) -> Result<RenderedRaster, String> {
    let trimmed = latex.trim();
    if trimmed.is_empty() {
        return Err("Empty math expression".to_string());
    }

    let nodes = ratex_parser::parse(trimmed).map_err(|err| format!("LaTeX parse error: {err}"))?;
    let fg_hex = rgb_to_hex(theme.markdown.text);
    let fg = ratex_types::color::Color::from_hex(&fg_hex)
        .unwrap_or_else(|| ratex_types::color::Color::new(0.9, 0.93, 0.95, 1.0));

    let math_style = if inline {
        ratex_types::MathStyle::Text
    } else {
        ratex_types::MathStyle::Display
    };
    let layout_opts = ratex_layout::LayoutOptions::default()
        .with_style(math_style)
        .with_color(fg);
    let lbox = ratex_layout::layout(&nodes, &layout_opts);
    let display_list = ratex_layout::to_display_list(&lbox);

    let effective_dpr = dpr.clamp(1.0, 3.0);
    let (math_font_size, padding) = if inline {
        ((font_size * 1.15).clamp(12.0, 34.0), 1.5_f32)
    } else {
        ((font_size * 1.18).clamp(13.0, 34.0), 6.0_f32)
    };
    let render_opts = ratex_render::RenderOptions {
        font_size: math_font_size,
        padding,
        background_color: ratex_types::color::Color::new(0.0, 0.0, 0.0, 0.0),
        font_dir: String::new(),
        device_pixel_ratio: effective_dpr,
    };

    let png_bytes = ratex_render::render_to_png(&display_list, &render_opts)
        .map_err(|err| format!("LaTeX render error: {err}"))?;

    let decoded = image::load_from_memory(&png_bytes)
        .map_err(|err| format!("Failed to decode rendered math PNG: {err}"))?
        .into_rgba8();

    let (orig_w, orig_h) = decoded.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return Err("LaTeX expression produced an empty image".to_string());
    }

    let (width, height, mut raw) = if orig_w > MAX_RASTER_DIM || orig_h > MAX_RASTER_DIM {
        let scale = (MAX_RASTER_DIM as f32 / orig_w as f32)
            .min(MAX_RASTER_DIM as f32 / orig_h as f32)
            .min(1.0);
        let new_w = ((orig_w as f32 * scale).round() as u32).max(1);
        let new_h = ((orig_h as f32 * scale).round() as u32).max(1);
        let resized = image::imageops::resize(
            &decoded,
            new_w,
            new_h,
            image::imageops::FilterType::Triangle,
        );
        (new_w, new_h, resized.into_raw())
    } else {
        (orig_w, orig_h, decoded.into_raw())
    };

    // RaTeX PNG output is straight (un-premultiplied) RGBA. Premultiply RGB by alpha and swap
    // R<->B into GPUI premultiplied BGRA so anti-aliased glyphs never halo on dark/light panels.
    for px in raw.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        let r = ((u16::from(px[0]) * a + 127) / 255) as u8;
        let g = ((u16::from(px[1]) * a + 127) / 255) as u8;
        let b = ((u16::from(px[2]) * a + 127) / 255) as u8;
        px[0] = b;
        px[1] = g;
        px[2] = r;
    }

    let logical_w = orig_w as f32 / effective_dpr;
    let logical_h = orig_h as f32 / effective_dpr;
    // RaTeX lays out `height` (ascent in em) above the math baseline and `depth` below it,
    // surrounded by `padding` logical px on each side.
    let baseline_px = (display_list.height as f32 * math_font_size + padding).clamp(0.0, logical_h);

    Ok(RenderedRaster {
        width,
        height,
        logical_w,
        logical_h,
        baseline_px,
        bgra_pixels: raw,
    })
}

static MERMAID_FONTDB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();

fn mermaid_fontdb() -> Arc<usvg::fontdb::Database> {
    Arc::clone(MERMAID_FONTDB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();

        #[cfg(target_os = "windows")]
        {
            // Fast-path: load core Latin + CJK fonts directly from %SYSTEMROOT%\Fonts so we avoid
            // scanning 500+ installed Windows fonts synchronously on the first Mermaid render.
            let sys_root = std::env::var_os("SYSTEMROOT")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
            let fonts_dir = sys_root.join("Fonts");
            for file in [
                "msyh.ttc",
                "msyhbd.ttc",
                "segoeui.ttf",
                "segoeuib.ttf",
                "arial.ttf",
                "arialbd.ttf",
                "consola.ttf",
                "simhei.ttf",
            ] {
                let path = fonts_dir.join(file);
                if path.is_file() {
                    let _ = db.load_font_file(&path);
                }
            }
            if db.is_empty() {
                db.load_system_fonts();
            }
            set_preferred_generic_families(
                &mut db,
                &[
                    "Microsoft YaHei UI",
                    "Microsoft YaHei",
                    "Segoe UI",
                    "Arial",
                    "SimHei",
                ],
                &["Consolas", "Courier New", "Microsoft YaHei UI"],
            );
        }

        #[cfg(not(target_os = "windows"))]
        {
            db.load_system_fonts();
            set_preferred_generic_families(
                &mut db,
                &[
                    "PingFang SC",
                    "Noto Sans CJK SC",
                    "Hiragino Sans GB",
                    "WenQuanYi Micro Hei",
                    "DejaVu Sans",
                    "Liberation Sans",
                    "Noto Sans",
                    "Arial",
                ],
                &["JetBrains Mono", "DejaVu Sans Mono", "Liberation Mono", "Menlo"],
            );
        }

        Arc::new(db)
    }))
}

fn set_preferred_generic_families(
    db: &mut usvg::fontdb::Database,
    sans_candidates: &[&str],
    mono_candidates: &[&str],
) {
    let loaded_families: Vec<String> = db
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
        .collect();

    if let Some(sans) = sans_candidates
        .iter()
        .find(|cand| loaded_families.iter().any(|f| f.eq_ignore_ascii_case(cand)))
    {
        db.set_sans_serif_family(*sans);
    } else if let Some(first) = loaded_families.first() {
        db.set_sans_serif_family(first.clone());
    }

    if let Some(mono) = mono_candidates
        .iter()
        .find(|cand| loaded_families.iter().any(|f| f.eq_ignore_ascii_case(cand)))
    {
        db.set_monospace_family(*mono);
    }
}

fn build_mermaid_theme(theme: Theme) -> mermaid_rs_renderer::Theme {
    let md = theme.markdown;
    let chrome = theme.chrome;

    let mut mmd = match theme.mode {
        ThemeMode::Dark => mermaid_rs_renderer::Theme::dark(),
        ThemeMode::Light => mermaid_rs_renderer::Theme::modern(),
    };

    mmd.font_family = "Microsoft YaHei UI, Microsoft YaHei, PingFang SC, Noto Sans CJK SC, Segoe UI, -apple-system, BlinkMacSystemFont, Helvetica Neue, Arial, sans-serif".to_string();
    mmd.background = "transparent".to_string();
    mmd.text_color = rgb_to_hex(md.text);
    mmd.primary_text_color = rgb_to_hex(md.text);
    mmd.line_color = rgb_to_hex(chrome.text_muted);
    mmd.primary_border_color = rgb_to_hex(chrome.accent);
    mmd.cluster_border = rgb_to_hex(md.code_block_border);
    mmd.edge_label_background = rgb_to_hex(md.code_block_bg);

    mmd.pie_title_text_color = rgb_to_hex(md.text);
    mmd.pie_legend_text_color = rgb_to_hex(md.text);
    mmd.pie_section_text_color = "#ffffff".to_string();
    mmd.pie_stroke_color = rgb_to_hex(md.canvas_bg);
    mmd.pie_outer_stroke_color = rgb_to_hex(chrome.border);
    mmd.pie_opacity = 0.92;

    match theme.mode {
        ThemeMode::Dark => {
            mmd.primary_color = "#1f2937".to_string();
            mmd.secondary_color = "#161b22".to_string();
            mmd.tertiary_color = "#21262d".to_string();
            mmd.cluster_background = "#161b22".to_string();
            mmd.pie_colors = [
                "#58a6ff".to_string(),
                "#3fb950".to_string(),
                "#bc8cff".to_string(),
                "#d29922".to_string(),
                "#f85149".to_string(),
                "#39c5cf".to_string(),
                "#f0883e".to_string(),
                "#79c0ff".to_string(),
                "#56d364".to_string(),
                "#d2a8ff".to_string(),
                "#e3b341".to_string(),
                "#ff7b72".to_string(),
            ];
        }
        ThemeMode::Light => {
            mmd.primary_color = "#ddf4ff".to_string();
            mmd.secondary_color = "#f6f8fa".to_string();
            mmd.tertiary_color = "#eaeef2".to_string();
            mmd.cluster_background = "#f6f8fa".to_string();
            mmd.pie_colors = [
                "#0969da".to_string(),
                "#1a7f37".to_string(),
                "#8250df".to_string(),
                "#bf8700".to_string(),
                "#cf222e".to_string(),
                "#1b7c83".to_string(),
                "#bc4c00".to_string(),
                "#218bff".to_string(),
                "#2da44e".to_string(),
                "#a475f9".to_string(),
                "#d4a72c".to_string(),
                "#fa4549".to_string(),
            ];
        }
    }

    mmd
}

/// Normalizes UTF-8 BOM and CRLF/CR line endings so Mermaid diagrams authored on Windows parse
/// cleanly across all diagram types.
fn normalize_mermaid_source(source: &str) -> String {
    let stripped = source.strip_prefix('\u{feff}').unwrap_or(source);
    let normalized = stripped.replace("\r\n", "\n").replace('\r', "\n");
    normalized.trim().to_string()
}

/// Renders a Mermaid diagram via `mermaid-rs-renderer` + `usvg`/`resvg`/`tiny-skia` into a
/// premultiplied BGRA [`RenderedRaster`].
pub fn render_mermaid_to_raster(
    source: &str,
    theme: Theme,
    dpr: f32,
) -> Result<RenderedRaster, String> {
    let normalized = normalize_mermaid_source(source);
    if normalized.is_empty() {
        return Err("Empty Mermaid diagram".to_string());
    }

    let mmd_theme = build_mermaid_theme(theme);
    let mmd_layout = mermaid_rs_renderer::LayoutConfig::default();
    let opts = mermaid_rs_renderer::RenderOptions {
        theme: mmd_theme.clone(),
        layout: mmd_layout.clone(),
    };
    let svg = match mermaid_rs_renderer::render_with_options(&normalized, opts) {
        Ok(svg) => svg,
        Err(strict_err) => {
            // Fall back to lenient `parse_mermaid` for valid diagrams with minor syntax quirks.
            let parsed = mermaid_rs_renderer::parse_mermaid(&normalized)
                .map_err(|err| format!("Mermaid parse error: {err} ({strict_err})"))?;
            let layout =
                mermaid_rs_renderer::compute_layout(&parsed.graph, &mmd_theme, &mmd_layout);
            mermaid_rs_renderer::render_svg(&layout, &mmd_theme, &mmd_layout)
        }
    };

    let tree = usvg::Tree::from_str(&svg, &offline_svg_options())
        .map_err(|err| format!("SVG parse error: {err}"))?;
    rasterize_svg(&tree, dpr)
}

/// Don't let generated diagrams or file previews load external or embedded images.
pub(crate) fn offline_svg_options() -> usvg::Options<'static> {
    usvg::Options {
        fontdb: mermaid_fontdb(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

pub(crate) fn rasterize_svg(tree: &usvg::Tree, dpr: f32) -> Result<RenderedRaster, String> {
    let svg_w = tree.size().width().max(1.0);
    let svg_h = tree.size().height().max(1.0);
    let effective_dpr = dpr.clamp(1.0, 3.0);

    // Clamp raster pixel dimensions to MAX_RASTER_DIM to guard against runaway memory usage.
    let max_scale_w = MAX_RASTER_DIM as f32 / svg_w;
    let max_scale_h = MAX_RASTER_DIM as f32 / svg_h;
    let raster_scale = effective_dpr.min(max_scale_w).min(max_scale_h);

    let width = ((svg_w * raster_scale).ceil() as u32).clamp(1, MAX_RASTER_DIM);
    let height = ((svg_h * raster_scale).ceil() as u32).clamp(1, MAX_RASTER_DIM);

    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("Failed to allocate {width}x{height} diagram surface"))?;

    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(raster_scale, raster_scale),
        &mut pixmap.as_mut(),
    );

    // `tiny-skia` outputs premultiplied RGBA; swap R<->B directly for GPUI BGRA.
    let mut bgra = pixmap.take();
    for px in bgra.as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(px);
    }

    Ok(RenderedRaster {
        width,
        height,
        logical_w: svg_w,
        logical_h: svg_h,
        baseline_px: svg_h,
        bgra_pixels: bgra,
    })
}

fn rgb_to_hex(color: Rgb) -> String {
    format!("#{:06x}", color.hex())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratex_renders_display_and_inline_math_with_valid_baselines() {
        let eq = r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}";
        let inline_eq = r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}";
        for theme in [Theme::dark(), Theme::light()] {
            let raster = render_math_to_raster(eq, theme, 16.0, RICH_RENDER_DPR)
                .expect("valid display LaTeX should render");
            assert!(raster.width > 10 && raster.height > 10);
            assert!(raster.logical_w > 5.0 && raster.logical_h > 5.0);
            assert!(raster.baseline_px > 0.0 && raster.baseline_px <= raster.logical_h);
            let visible_px = raster
                .bgra_pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] > 0)
                .count();
            assert!(visible_px > 50, "expected visible glyphs, got {visible_px}");
            let (img, lw, lh, baseline, bytes) = raster
                .into_render_image()
                .expect("should wrap in RenderImage");
            assert!(lw > 0.0 && lh > 0.0 && baseline > 0.0 && bytes > 0);
            assert_eq!(img.frame_count(), 1);

            let inline_raster = render_inline_math_to_raster(inline_eq, theme, 15.0, RICH_RENDER_DPR)
                .expect("valid inline LaTeX should render");
            assert!(inline_raster.logical_w > 10.0 && inline_raster.logical_h > 8.0);
            assert!(
                inline_raster.baseline_px > 2.0
                    && inline_raster.baseline_px < inline_raster.logical_h,
                "inline baseline {} should lie inside height {}",
                inline_raster.baseline_px,
                inline_raster.logical_h
            );
        }
    }

    #[test]
    fn mermaid_renders_cjk_crlf_and_pie_diagrams_in_dark_and_light_modes() {
        let diagrams = [
            "flowchart LR\r\n    A[用户] --> B{是否已登录?}\r\n    B -->|是| C[进入主页]\r\n    B -->|否| D[跳转登录页]\r\n    C --> E[结束]\r\n",
            "sequenceDiagram\r\n    autonumber\r\n    participant U as 用户\r\n    participant A as 认证服务\r\n    U->>A: 登录\r\n    alt 成功\r\n        A-->>U: Token\r\n    else 失败\r\n        A-->>U: 错误\r\n    end\r\n",
            "classDiagram\r\n    class 动物 {\r\n        +String 名称\r\n        +吃()\r\n    }\r\n    class 狗 {\r\n        +叫()\r\n    }\r\n    动物 <|-- 狗\r\n",
            "gantt\r\n    title 项目计划\r\n    dateFormat YYYY-MM-DD\r\n    section 开发\r\n    需求 :done, a1, 2026-01-01, 5d\r\n    编码 :active, a2, after a1, 7d\r\n",
            "\u{feff}pie showData\r\n    title 模块时间占比\r\n    \"前端\" : 40\r\n    \"后端\" : 35\r\n    \"测试\" : 25\r\n",
        ];

        for src in diagrams {
            for theme in [Theme::dark(), Theme::light()] {
                let raster = render_mermaid_to_raster(src, theme, RICH_RENDER_DPR)
                    .expect("valid Mermaid diagram should render");
                assert!(raster.width > 40 && raster.height > 20);
                assert!(raster.width <= MAX_RASTER_DIM && raster.height <= MAX_RASTER_DIM);
                let visible_px = raster
                    .bgra_pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|px| px[3] > 0)
                    .count();
                assert!(
                    visible_px > 200,
                    "expected visible diagram pixels, got {visible_px}"
                );
            }
        }
    }

    #[test]
    fn invalid_inputs_return_graceful_errors() {
        assert!(render_math_to_raster("", Theme::dark(), 15.0, 2.0).is_err());
        assert!(render_math_to_raster(r"\frac{1}{", Theme::dark(), 15.0, 2.0).is_err());
        assert!(render_inline_math_to_raster("", Theme::dark(), 15.0, 2.0).is_err());
        assert!(render_mermaid_to_raster("", Theme::dark(), 2.0).is_err());
    }

    #[test]
    fn rich_requests_only_schedule_on_miss_and_retry_after_pending_clear() {
        let mut cache = RichRenderCache::new();
        let key = RichRenderKey::new(RichKind::InlineMath, "x", ThemeMode::Dark, 17.5);
        let mut requests = Vec::new();
        for _ in 0..2 {
            let entry = cache.get_or_request(key.clone(), |k| requests.push(k));
            assert!(matches!(entry, RichRenderEntry::Pending));
        }
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0], key);
        cache.clear_pending();
        cache.get_or_request(key.clone(), |k| requests.push(k));
        assert_eq!(requests.len(), 2);

        cache.insert_error(key.clone(), "invalid math".into());
        let entry = cache.get_or_request(key, |_| panic!("cached errors must not retry"));
        assert!(matches!(entry, RichRenderEntry::Error(_)));
    }

    #[test]
    fn rich_render_cache_deduplicates_pending_and_evicts_lru() {
        let mut cache = RichRenderCache::with_limits(3, 4096);
        let dummy_img = {
            let raster = RenderedRaster {
                width: 4,
                height: 4,
                logical_w: 2.0,
                logical_h: 2.0,
                baseline_px: 1.5,
                bgra_pixels: vec![0xFF; 64],
            };
            raster.into_render_image().unwrap().0
        };

        let k0 = RichRenderKey::new(RichKind::Math, "a", ThemeMode::Dark, 15.0);
        let k1 = RichRenderKey::new(RichKind::InlineMath, "b", ThemeMode::Dark, 15.0);
        let k2 = RichRenderKey::new(RichKind::Math, "c", ThemeMode::Dark, 15.0);
        let k3 = RichRenderKey::new(RichKind::Math, "d", ThemeMode::Dark, 15.0);

        // Deduplicates pending registrations.
        assert!(cache.mark_pending(k0.clone()));
        assert!(!cache.mark_pending(k0.clone()));

        cache.insert_ready(k0.clone(), Arc::clone(&dummy_img), 2.0, 2.0, 1.5, 1024);
        cache.insert_ready(k1.clone(), Arc::clone(&dummy_img), 2.0, 2.0, 1.5, 1024);
        cache.insert_ready(k2.clone(), Arc::clone(&dummy_img), 2.0, 2.0, 1.5, 1024);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.total_bytes(), 3072);

        // Touch k0 so k1 becomes the LRU victim.
        assert!(matches!(cache.get(&k0), Some(RichRenderEntry::Ready { .. })));

        // Inserting k3 evicts k1 to honor max_entries = 3.
        cache.insert_ready(k3.clone(), Arc::clone(&dummy_img), 2.0, 2.0, 1.5, 1024);
        assert_eq!(cache.len(), 3);
        assert!(cache.get(&k1).is_none());
        assert!(cache.get(&k0).is_some());
        assert!(cache.get(&k3).is_some());

        // Inserting an entry that exceeds remaining byte budget evicts oldest entries.
        let k4 = RichRenderKey::new(RichKind::Mermaid, "big", ThemeMode::Light, 15.0);
        cache.insert_ready(k4.clone(), Arc::clone(&dummy_img), 10.0, 10.0, 10.0, 3500);
        assert!(cache.total_bytes() <= 4096);
        assert!(cache.get(&k4).is_some());

        // `clear_pending` drops only in-flight Pending entries and preserves Ready images.
        let k5 = RichRenderKey::new(RichKind::Math, "pending", ThemeMode::Dark, 15.0);
        assert!(cache.mark_pending(k5.clone()));
        let bytes_before = cache.total_bytes();
        cache.clear_pending();
        assert!(cache.get(&k5).is_none());
        assert!(cache.get(&k4).is_some());
        assert!(cache.total_bytes() < bytes_before);

        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }
}
