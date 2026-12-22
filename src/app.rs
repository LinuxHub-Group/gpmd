//! Main GPUI application view (`MdViewApp`), actions, keybindings, async file loader,
//! outline sidebar, top/status chrome, and welcome showcase document.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    actions, div, list, prelude::*, px, uniform_list, AnyElement, App, Context, ExternalPaths,
    FocusHandle, Focusable, FontWeight, KeyBinding, ListAlignment, ListOffset, ListState,
    PathPromptOptions, SharedString, Task, UniformListScrollHandle, Window,
};
use mdview::config::AppConfig;
use mdview::markdown::{self, plain_text, Block, Document};
use mdview::theme::{Theme, ThemeMode};

use crate::render::{hsla_from_rgb, render_block, HighlightCache, RenderContext};
use crate::settings::{render_settings_drawer, FontPickerTab, SettingsState};

actions!(
    mdview,
    [
        OpenFile,
        ReloadFile,
        ToggleTheme,
        ToggleSettings,
        ToggleOutline,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ScrollToTop,
        CloseDrawer,
        Quit,
    ]
);

/// Registers cross-platform (`Ctrl` and `Cmd`) keyboard shortcuts for `mdview`.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-o", OpenFile, None),
        KeyBinding::new("cmd-o", OpenFile, None),
        KeyBinding::new("ctrl-r", ReloadFile, None),
        KeyBinding::new("cmd-r", ReloadFile, None),
        KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
        KeyBinding::new("cmd-shift-t", ToggleTheme, None),
        KeyBinding::new("ctrl-,", ToggleSettings, None),
        KeyBinding::new("cmd-,", ToggleSettings, None),
        KeyBinding::new("ctrl-shift-o", ToggleOutline, None),
        KeyBinding::new("cmd-shift-o", ToggleOutline, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ResetZoom, None),
        KeyBinding::new("cmd-0", ResetZoom, None),
        KeyBinding::new("home", ScrollToTop, None),
        KeyBinding::new("g", ScrollToTop, None),
        KeyBinding::new("escape", CloseDrawer, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

/// Built-in GitHub README welcome document shown when `mdview` is opened with no file argument.
pub const WELCOME_MARKDOWN: &str = r#"# mdview

A lightweight, read-only, Zed-styled Markdown viewer built with **Rust** and **GPUI**.

Jump directly to [Keyboard Shortcuts](#keyboard-shortcuts), [Syntax Highlighting](#syntax-highlighting), or [Tables & Lists](#tables--lists). Drop any `.md` file onto this window or press `Ctrl+O` / `Cmd+O` to open a document.

---

## Highlights

- **GitHub README aesthetic** in crisp Light and Dark modes, paired with minimal Zed-like chrome.
- **Virtualized rendering** via GPUI `ListState` so multi-megabyte documents scroll smoothly without laying out off-screen blocks.
- **On-demand syntax highlighting** computed lazily only for code blocks visible in the viewport.
- **Custom typography**: choose installed Display and Monospace fonts plus zoom level from the Settings drawer (`Ctrl+,` / `Cmd+,`).
- **0% idle CPU/GPU**: strictly event-driven rendering with background async file loading.

> **Tip:** Click the **Theme** button in the top bar or press `Ctrl+Shift+T` / `Cmd+Shift+T` to toggle between GitHub Dark and GitHub Light instantly.
>
> > Preferences are saved automatically to `~/.config/mdview/config.toml`.

## Syntax Highlighting

```rust
use mdview::{markdown, theme::Theme};

pub fn load_preview(source: &str) -> usize {
    let doc = markdown::parse(source);
    let _theme = Theme::dark();
    // Only visible blocks are laid out and highlighted by GPUI.
    doc.blocks.len()
}
```

```sh
# Launch mdview directly on a README or specification
mdview README.md
```

## Tables & Lists

### Release Checklist

- [x] GitHub Flavored Markdown headings, paragraphs, links, and inline `code`
- [x] Lazy syntax-highlighted fenced code blocks with one-click copy
- [x] Interactive heading outline and `#anchor` jump navigation
- [x] Drag-and-drop `.md` files and relative `.md` link navigation
- [ ] Optional live file watching in a future release

### Typography & Inline Formatting

Inline styles support **bold**, *italic*, ~~strikethrough~~, `inline_code()`, and links such as [GPUI](https://www.gpui.rs).

### Keyboard Shortcuts

| Action | Linux / Windows | macOS |
| :--- | :---: | ---: |
| Open Markdown file | `Ctrl+O` | `Cmd+O` |
| Reload current file | `Ctrl+R` | `Cmd+R` |
| Toggle Outline sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` |
| Open Settings drawer | `Ctrl+,` | `Cmd+,` |
| Zoom In / Out / Reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | `Cmd+=` / `Cmd+-` / `Cmd+0` |
| Scroll to Top | `Home` / `g` | `Home` / `g` |
| Close drawer | `Esc` | `Esc` |
| Quit | `Ctrl+Q` | `Cmd+Q` |
"#;

/// Single heading entry displayed in the Outline sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub block_ix: usize,
    pub level: u8,
    pub title: String,
    pub id: String,
}

/// Classification of a clicked Markdown link destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Anchor(String),
    External(String),
    LocalMarkdown { path: PathBuf, anchor: Option<String> },
    Ignored,
}

/// Root GPUI view for `mdview`.
pub struct MdViewApp {
    config: AppConfig,
    theme: Theme,
    document: Arc<Document>,
    current_path: Option<PathBuf>,
    outline: Arc<Vec<OutlineEntry>>,
    heading_anchors: HashMap<String, usize>,
    list_state: ListState,
    outline_scroll: UniformListScrollHandle,
    highlight_cache: Rc<RefCell<HighlightCache>>,
    settings: SettingsState,
    show_outline: bool,
    show_settings: bool,
    loading: bool,
    load_generation: u64,
    copied_block_ix: Option<usize>,
    status_notice: Option<String>,
    error_banner: Option<String>,
    focus_handle: FocusHandle,
    _load_task: Option<Task<()>>,
}

impl MdViewApp {
    /// Creates the root viewer entity, caching installed system fonts once and loading
    /// either `initial_path` (asynchronously) or the built-in showcase document.
    pub fn new(initial_path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = AppConfig::load();
        let theme = Theme::for_mode(config.theme_mode);
        let font_names = window.text_system().all_font_names();
        let settings = SettingsState::from_font_names(font_names);

        let initial_doc = if initial_path.is_some() {
            Document {
                blocks: Vec::new(),
                title: None,
                stats: Default::default(),
            }
        } else {
            markdown::parse(WELCOME_MARKDOWN)
        };

        let (outline, heading_anchors) = build_outline(&initial_doc);
        let list_state = ListState::new(initial_doc.blocks.len(), ListAlignment::Top, px(400.));
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut app = Self {
            config,
            theme,
            document: Arc::new(initial_doc),
            current_path: None,
            outline: Arc::new(outline),
            heading_anchors,
            list_state,
            outline_scroll: UniformListScrollHandle::new(),
            highlight_cache: Rc::new(RefCell::new(HighlightCache::new())),
            settings,
            show_outline: false,
            show_settings: false,
            loading: false,
            load_generation: 0,
            copied_block_ix: None,
            status_notice: None,
            error_banner: None,
            focus_handle,
            _load_task: None,
        };

        app.update_window_title(window);

        if let Some(path) = initial_path {
            app.open_path(path, None, window, cx);
        }

        app
    }

    /// Opens and parses a Markdown file on the background executor without blocking the UI.
    pub fn open_path(
        &mut self,
        path: PathBuf,
        anchor: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        self.loading = true;
        self.error_banner = None;
        self.status_notice = Some(format!(
            "Loading {}…",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("document")
        ));
        cx.notify();

        let path_for_bg = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let raw = std::fs::read_to_string(&path_for_bg)?;
                    Ok::<Document, std::io::Error>(markdown::parse(&raw))
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.load_generation != gen {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(doc) => {
                        view.apply_document(doc, Some(path), anchor.as_deref(), window);
                        view.status_notice = None;
                    }
                    Err(err) => {
                        view.error_banner = Some(format!(
                            "Could not open {}: {}",
                            path.display(),
                            err
                        ));
                        view.status_notice = Some("Open failed".to_string());
                    }
                }
                cx.notify();
            });
        });

        self._load_task = Some(task);
    }

    fn apply_document(
        &mut self,
        doc: Document,
        path: Option<PathBuf>,
        anchor: Option<&str>,
        window: &mut Window,
    ) {
        let (outline, heading_anchors) = build_outline(&doc);
        let block_count = doc.blocks.len();

        self.highlight_cache.borrow_mut().clear();
        self.copied_block_ix = None;
        self.error_banner = None;
        self.current_path = path;
        self.outline = Arc::new(outline);
        self.heading_anchors = heading_anchors;
        self.document = Arc::new(doc);
        self.list_state.reset(block_count);

        if self.outline.is_empty() {
            self.show_outline = false;
        }

        if let Some(target_anchor) = anchor {
            if !self.scroll_to_anchor(target_anchor) {
                self.list_state.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            }
        } else {
            self.list_state.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
        }

        self.update_window_title(window);
    }

    fn update_window_title(&self, window: &mut Window) {
        let title = if let Some(path) = &self.current_path {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Document");
            format!("{name} — mdview")
        } else if let Some(doc_title) = &self.document.title {
            format!("{doc_title} — mdview")
        } else {
            "mdview".to_string()
        };
        window.set_window_title(&title);
    }

    /// Opens the native OS file picker and loads the chosen Markdown file.
    pub fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open Markdown File".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |view, window, cx| {
                        view.open_path(path, None, window, cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Reloads the currently open file from disk.
    pub fn reload_current_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path.clone() {
            self.open_path(path, None, window, cx);
        }
    }

    /// Handles clicks on Markdown links (`#anchor`, external URLs, and relative `.md` files).
    pub fn handle_link(&mut self, raw_url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let base_dir = self
            .current_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok());

        match classify_link(raw_url, base_dir.as_deref()) {
            LinkTarget::Anchor(anchor) => {
                if self.scroll_to_anchor(&anchor) {
                    self.status_notice = Some(format!("Jumped to #{anchor}"));
                } else {
                    self.status_notice = Some(format!("Heading #{anchor} not found"));
                }
                cx.notify();
            }
            LinkTarget::External(url) => {
                cx.open_url(&url);
            }
            LinkTarget::LocalMarkdown { path, anchor } => {
                self.open_path(path, anchor, window, cx);
            }
            LinkTarget::Ignored => {}
        }
    }

    fn scroll_to_anchor(&self, anchor: &str) -> bool {
        let key = anchor.trim().trim_start_matches('#');
        if let Some(&block_ix) = self.heading_anchors.get(key) {
            self.list_state.scroll_to_reveal_item(block_ix);
            return true;
        }
        let lower = key.to_ascii_lowercase();
        if let Some(&block_ix) = self.heading_anchors.get(&lower) {
            self.list_state.scroll_to_reveal_item(block_ix);
            return true;
        }
        false
    }

    /// Records the most recently copied code block index for crisp button feedback.
    pub fn mark_code_copied(&mut self, block_ix: usize, cx: &mut Context<Self>) {
        self.copied_block_ix = Some(block_ix);
        self.status_notice = Some("Copied code block to clipboard".to_string());
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.set_theme_mode(self.config.theme_mode.toggle(), cx);
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.config.theme_mode == mode {
            return;
        }
        self.config.theme_mode = mode;
        self.theme = Theme::for_mode(mode);
        self.persist_config();
        cx.notify();
    }

    pub fn set_body_font(&mut self, font: String, cx: &mut Context<Self>) {
        if self.config.body_font == font {
            return;
        }
        self.config.body_font = font;
        self.persist_config();
        cx.notify();
    }

    pub fn set_mono_font(&mut self, font: String, cx: &mut Context<Self>) {
        if self.config.mono_font == font {
            return;
        }
        self.config.mono_font = font;
        self.persist_config();
        cx.notify();
    }

    pub fn set_font_picker_tab(&mut self, tab: FontPickerTab, cx: &mut Context<Self>) {
        if self.settings.active_tab == tab {
            return;
        }
        self.settings.active_tab = tab;
        cx.notify();
    }

    pub fn toggle_show_all_mono_fonts(&mut self, cx: &mut Context<Self>) {
        self.settings.show_all_for_mono = !self.settings.show_all_for_mono;
        cx.notify();
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        let prev = self.config.font_size;
        self.config.zoom_in();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.persist_config();
            cx.notify();
        }
    }

    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        let prev = self.config.font_size;
        self.config.zoom_out();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.persist_config();
            cx.notify();
        }
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        let prev = self.config.font_size;
        self.config.reset_zoom();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.persist_config();
            cx.notify();
        }
    }

    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        cx.notify();
    }

    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        if self.outline.is_empty() {
            return;
        }
        self.show_outline = !self.show_outline;
        cx.notify();
    }

    pub fn close_drawers(&mut self, cx: &mut Context<Self>) {
        let changed = self.show_settings || self.show_outline || self.error_banner.is_some();
        if self.show_settings {
            self.show_settings = false;
        } else if self.show_outline {
            self.show_outline = false;
        } else if self.error_banner.is_some() {
            self.error_banner = None;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn scroll_to_top(&mut self, cx: &mut Context<Self>) {
        self.list_state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    fn persist_config(&mut self) {
        if let Err(err) = self.config.save() {
            self.status_notice = Some(format!("Could not save settings: {err}"));
        }
    }

    fn handle_drop(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chosen) = pick_dropped_markdown_path(paths.paths()) {
            self.open_path(chosen, None, window, cx);
        }
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let has_file = self.current_path.is_some();
        let has_outline = !self.outline.is_empty();

        let (file_name, parent_hint) = match &self.current_path {
            Some(path) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Untitled")
                    .to_string();
                let parent = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string());
                (name, parent)
            }
            None => ("Welcome".to_string(), Some("Showcase".to_string())),
        };

        let theme_label = match self.config.theme_mode {
            ThemeMode::Dark => "Light",
            ThemeMode::Light => "Dark",
        };

        div()
            .w_full()
            .h(px(38.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border))
            // Left: document title + subtle parent directory label
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(hsla_from_rgb(chrome.active_bg))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla_from_rgb(chrome.text))
                            .child("MD"),
                    )
                    .when_some(parent_hint, |el, parent| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(hsla_from_rgb(chrome.text_muted))
                                .child(format!("{parent} /")),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla_from_rgb(chrome.text))
                            .child(file_name),
                    )
                    .when(self.loading, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(hsla_from_rgb(chrome.accent))
                                .child("Loading…"),
                        )
                    }),
            )
            // Right: minimal Zed-style action buttons
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(toolbar_button(
                        "toolbar-open",
                        "Open",
                        false,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.prompt_open_file(window, cx);
                        }),
                    ))
                    .when(has_file, |el| {
                        el.child(toolbar_button(
                            "toolbar-reload",
                            "Reload",
                            false,
                            self.theme,
                            cx.listener(|this, _, window, cx| {
                                this.reload_current_file(window, cx);
                            }),
                        ))
                    })
                    .when(has_outline, |el| {
                        el.child(toolbar_button(
                            "toolbar-outline",
                            "Outline",
                            self.show_outline,
                            self.theme,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_outline(cx);
                            }),
                        ))
                    })
                    .child(toolbar_button(
                        "toolbar-theme",
                        theme_label,
                        false,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_theme(cx);
                        }),
                    ))
                    .child(toolbar_button(
                        "toolbar-settings",
                        "Settings",
                        self.show_settings,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_settings(cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_outline_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let outline = Arc::clone(&self.outline);
        let count = outline.len();
        let list_state = self.list_state.clone();

        let outline_list = uniform_list("doc-outline-list", count, move |range, _window, _cx| {
            range
                .map(|ix| {
                    let entry = &outline[ix];
                    let indent = f32::from(entry.level.saturating_sub(1)) * 12.;
                    let block_ix = entry.block_ix;
                    let scroll_list = list_state.clone();
                    let is_top = entry.level <= 2;

                    div()
                        .id(SharedString::from(format!("outline-item-{ix}")))
                        .w_full()
                        .h(px(26.))
                        .pl(px(10. + indent))
                        .pr(px(10.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(hsla_from_rgb(chrome.hover_bg))
                                .text_color(hsla_from_rgb(chrome.text))
                        })
                        .on_click(move |_, _, _| {
                            scroll_list.scroll_to_reveal_item(block_ix);
                        })
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(if is_top { 12. } else { 11.5 }))
                                .font_weight(if entry.level == 1 {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(hsla_from_rgb(if is_top {
                                    chrome.text
                                } else {
                                    chrome.text_muted
                                }))
                                .child(entry.title.clone()),
                        )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.outline_scroll)
        .size_full();

        div()
            .w(px(230.))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(chrome.panel_bg))
            .border_r_1()
            .border_color(hsla_from_rgb(chrome.border))
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(hsla_from_rgb(chrome.border_subtle))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla_from_rgb(chrome.text_muted))
                            .child(format!("Outline ({count})")),
                    )
                    .child(
                        div()
                            .id("outline-close-btn")
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(hsla_from_rgb(chrome.text_muted))
                            .hover(move |s| {
                                s.bg(hsla_from_rgb(chrome.hover_bg))
                                    .text_color(hsla_from_rgb(chrome.text))
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_outline = false;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(6.))
                    .overflow_hidden()
                    .child(outline_list),
            )
            .into_any_element()
    }

    fn render_status_bar(&self) -> AnyElement {
        let chrome = self.theme.chrome;
        let stats = &self.document.stats;
        let stats_text = format!(
            "{} lines · {} words · {} blocks",
            stats.line_count, stats.word_count, stats.block_count
        );
        let theme_name = match self.config.theme_mode {
            ThemeMode::Dark => "GitHub Dark",
            ThemeMode::Light => "GitHub Light",
        };
        let zoom_text = format!("{}px", self.config.font_size.round() as i32);

        div()
            .w_full()
            .h(px(24.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .border_t_1()
            .border_color(hsla_from_rgb(chrome.border))
            .text_size(px(11.))
            .text_color(hsla_from_rgb(chrome.text_muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .child(div().flex_shrink_0().child(stats_text))
                    .when_some(self.status_notice.as_ref(), |el, notice| {
                        el.child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(hsla_from_rgb(chrome.accent))
                                .child(notice.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(zoom_text)
                    .child("·")
                    .child(theme_name),
            )
            .into_any_element()
    }

    fn render_document_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let md = self.theme.markdown;
        let doc = Arc::clone(&self.document);

        let render_ctx = RenderContext {
            theme: self.theme,
            body_font: self.settings.effective_body_font(&self.config),
            mono_font: self.settings.effective_mono_font(&self.config),
            font_size: self.config.font_size,
            base_dir: self
                .current_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
            copied_block_ix: self.copied_block_ix,
            total_blocks: doc.blocks.len(),
            highlight_cache: Rc::clone(&self.highlight_cache),
            app: cx.entity().downgrade(),
        };

        let content: AnyElement = if doc.blocks.is_empty() && !self.loading {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .text_color(hsla_from_rgb(md.text_muted))
                .child("Empty Markdown document")
                .into_any_element()
        } else {
            list(self.list_state.clone(), move |ix, _window, _cx| {
                match doc.blocks.get(ix) {
                    Some(block) => render_block(ix, block, &render_ctx),
                    None => div().into_any_element(),
                }
            })
            .size_full()
            .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(md.canvas_bg))
            .when_some(self.error_banner.as_ref(), |el, err_msg| {
                el.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(16.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .bg(hsla_from_rgb(chrome.active_bg))
                        .border_b_1()
                        .border_color(hsla_from_rgb(chrome.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(hsla_from_rgb(chrome.text))
                                .child(err_msg.clone()),
                        )
                        .child(
                            div()
                                .id("dismiss-error-btn")
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(hsla_from_rgb(chrome.text_muted))
                                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.error_banner = None;
                                    cx.notify();
                                }))
                                .child("Dismiss"),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().w_full().child(content))
            .into_any_element()
    }
}

impl Focusable for MdViewApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MdViewApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = self.theme.chrome;

        div()
            .id("mdview-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(chrome.window_bg))
            .text_color(hsla_from_rgb(chrome.text))
            .on_drop(cx.listener(Self::handle_drop))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| {
                this.prompt_open_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadFile, window, cx| {
                this.reload_current_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
                this.toggle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSettings, _, cx| {
                this.toggle_settings(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleOutline, _, cx| {
                this.toggle_outline(cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.zoom_in(cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.zoom_out(cx);
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, _, cx| {
                this.reset_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollToTop, _, cx| {
                this.scroll_to_top(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDrawer, _, cx| {
                this.close_drawers(cx);
            }))
            .child(self.render_top_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when(self.show_outline && !self.outline.is_empty(), |el| {
                        el.child(self.render_outline_sidebar(cx))
                    })
                    .child(self.render_document_canvas(cx))
                    .when(self.show_settings, |el| {
                        el.child(render_settings_drawer(
                            &self.settings,
                            &self.config,
                            self.theme,
                            cx,
                        ))
                    }),
            )
            .child(self.render_status_bar())
    }
}

fn toolbar_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .id(id)
        .h(px(24.))
        .px(px(9.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .bg(hsla_from_rgb(if active {
            chrome.active_bg
        } else {
            chrome.titlebar_bg
        }))
        .text_color(hsla_from_rgb(if active {
            chrome.text
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            s.bg(hsla_from_rgb(chrome.hover_bg))
                .text_color(hsla_from_rgb(chrome.text))
        })
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Extracts heading entries and an anchor-id-to-block-index lookup map from a parsed [`Document`].
pub fn build_outline(doc: &Document) -> (Vec<OutlineEntry>, HashMap<String, usize>) {
    let mut entries = Vec::with_capacity(doc.stats.heading_count);
    let mut anchors = HashMap::with_capacity(doc.stats.heading_count);

    for (block_ix, block) in doc.blocks.iter().enumerate() {
        if let Block::Heading { level, spans, id } = block {
            let title = plain_text(spans);
            if !id.is_empty() {
                anchors.entry(id.clone()).or_insert(block_ix);
            }
            entries.push(OutlineEntry {
                block_ix,
                level: *level,
                title,
                id: id.clone(),
            });
        }
    }

    (entries, anchors)
}

/// Classifies a Markdown link URL into an internal anchor, external URL, or relative `.md` file.
pub fn classify_link(raw_url: &str, base_dir: Option<&Path>) -> LinkTarget {
    let url = raw_url.trim();
    if url.is_empty() {
        return LinkTarget::Ignored;
    }

    if let Some(anchor) = url.strip_prefix('#') {
        return LinkTarget::Anchor(anchor.to_string());
    }

    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        return LinkTarget::External(url.to_string());
    }

    let (path_part, anchor_part) = match url.split_once('#') {
        Some((p, a)) if !a.is_empty() => (p, Some(a.to_string())),
        Some((p, _)) => (p, None),
        None => (url, None),
    };

    let clean_path = path_part.split('?').next().unwrap_or(path_part);
    let lower = clean_path.to_ascii_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".mdx") {
        let candidate = Path::new(clean_path);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else if let Some(dir) = base_dir {
            dir.join(candidate)
        } else {
            candidate.to_path_buf()
        };
        return LinkTarget::LocalMarkdown {
            path: resolved,
            anchor: anchor_part,
        };
    }

    LinkTarget::Ignored
}

/// Picks the best Markdown file from a list of dropped external paths.
pub fn pick_dropped_markdown_path(paths: &[PathBuf]) -> Option<PathBuf> {
    if let Some(md) = paths.iter().find(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "md" | "markdown" | "mdx" | "mkd" | "txt"
                )
            })
    }) {
        return Some(md.clone());
    }
    paths.first().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_markdown_parses_rich_showcase() {
        let doc = markdown::parse(WELCOME_MARKDOWN);
        assert!(doc.stats.heading_count >= 4);
        assert!(doc.stats.code_block_count >= 2);
        let (outline, anchors) = build_outline(&doc);
        assert_eq!(outline.len(), doc.stats.heading_count);
        assert!(anchors.contains_key("keyboard-shortcuts"));
        assert!(anchors.contains_key("syntax-highlighting"));
    }

    #[test]
    fn link_classification_handles_anchors_urls_and_relative_md() {
        let base = Path::new("/workspace/docs");
        assert_eq!(
            classify_link("#keyboard-shortcuts", Some(base)),
            LinkTarget::Anchor("keyboard-shortcuts".into())
        );
        assert_eq!(
            classify_link("https://www.gpui.rs", Some(base)),
            LinkTarget::External("https://www.gpui.rs".into())
        );
        assert_eq!(
            classify_link("../README.md#install", Some(base)),
            LinkTarget::LocalMarkdown {
                path: PathBuf::from("/workspace/docs/../README.md"),
                anchor: Some("install".into()),
            }
        );
        assert_eq!(classify_link("diagram.png", Some(base)), LinkTarget::Ignored);
    }

    #[test]
    fn dropped_path_picker_prefers_markdown_files() {
        let paths = vec![
            PathBuf::from("/tmp/image.png"),
            PathBuf::from("/tmp/notes.md"),
        ];
        assert_eq!(
            pick_dropped_markdown_path(&paths),
            Some(PathBuf::from("/tmp/notes.md"))
        );
    }
}
