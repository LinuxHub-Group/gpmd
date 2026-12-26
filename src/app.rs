//! Main GPUI application view (`MdViewApp`), actions, keybindings, async file loader,
//! frameless Zed-style titlebar & categorized menus, outline sidebar, scrollbars,
//! text selection, Settings modal integration, and welcome showcase document.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, div, list, point, prelude::*, px, rgba, uniform_list, AnyElement, App, BoxShadow,
    ClipboardItem, Context, ExternalPaths, FocusHandle, Focusable, FontWeight, KeyBinding,
    KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Point, SharedString, Task, UniformListScrollHandle, Window,
    WindowControlArea,
};
use mdview::config::AppConfig;
use mdview::markdown::{self, plain_text, Block, Document};
use mdview::theme::{Rgb, Theme, ThemeMode};

use crate::about::{
    render_about_modal, render_shortcuts_modal, HelpModal, GITHUB_ISSUES_URL, GITHUB_REPO_URL,
};
use crate::icons::{icon_svg, Icon};
use crate::render::{
    hsla_from_rgb, render_block, CodeScrollHandleCache, HighlightCache, ImagePathCache,
    InlineRenderCache, RenderContext,
};
use crate::scrollbar::{
    HintedList, ListHintTracker, ListScrollbar, ScrollbarPalette, VerticalScrollbar,
    SCROLLBAR_TRACK_SIZE,
};
use crate::selectable_text::{SelectionChangeHandler, TextSelection};
use crate::settings::{render_settings_modal, SettingsCallbacks, SettingsState};

actions!(
    mdview,
    [
        OpenFile,
        ReloadFile,
        CopySelection,
        ToggleCodeWrap,
        ToggleTheme,
        ToggleSettings,
        ToggleOutline,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ScrollToTop,
        ScrollToBottom,
        PageDown,
        PageUp,
        ScrollLineDown,
        ScrollLineUp,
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
        KeyBinding::new("ctrl-c", CopySelection, None),
        KeyBinding::new("cmd-c", CopySelection, None),
        KeyBinding::new("alt-z", ToggleCodeWrap, None),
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
        // Scoped to `MdView` so typing inside the Settings font search box routes directly
        // to `SettingsState::handle_key_down`.
        KeyBinding::new("home", ScrollToTop, Some("MdView")),
        KeyBinding::new("g", ScrollToTop, Some("MdView")),
        KeyBinding::new("end", ScrollToBottom, Some("MdView")),
        KeyBinding::new("shift-g", ScrollToBottom, Some("MdView")),
        KeyBinding::new("pagedown", PageDown, Some("MdView")),
        KeyBinding::new("space", PageDown, Some("MdView")),
        KeyBinding::new("pageup", PageUp, Some("MdView")),
        KeyBinding::new("shift-space", PageUp, Some("MdView")),
        KeyBinding::new("down", ScrollLineDown, Some("MdView")),
        KeyBinding::new("j", ScrollLineDown, Some("MdView")),
        KeyBinding::new("up", ScrollLineUp, Some("MdView")),
        KeyBinding::new("k", ScrollLineUp, Some("MdView")),
        KeyBinding::new("escape", CloseDrawer, Some("MdView")),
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

- **GitHub README aesthetic** in crisp Light and Dark modes, paired with a frameless Zed-style titlebar and categorized menus.
- **Virtualized rendering** via GPUI `ListState` with visible Zed-style scrollbars so multi-megabyte documents scroll smoothly.
- **Real text selection & copy**: drag to select, double-click words, triple-click paragraphs or code blocks, and copy with `Ctrl+C` / `Cmd+C`.
- **On-demand syntax highlighting** with horizontal scrolling and per-block or global soft-wrap (`Alt+Z`).
- **Custom typography & reading width**: pick installed Display/Monospace fonts, theme, and column width from **Settings** (`Ctrl+,` / `Cmd+,`).
- **0% idle CPU/GPU**: strictly event-driven rendering with background async file loading.

> **Tip:** Click the theme toggle button in the top-right titlebar or press `Ctrl+Shift+T` / `Cmd+Shift+T` to toggle between GitHub Dark and GitHub Light instantly.
>
> > Preferences are saved automatically to `~/.config/mdview/config.toml`.

## Syntax Highlighting

```rust
use mdview::{markdown, theme::Theme};

pub fn load_preview(source: &str) -> usize {
    let doc = markdown::parse(source);
    let _theme = Theme::dark();
    // Only visible blocks are laid out and highlighted by GPUI; long lines scroll smoothly or wrap with Alt+Z.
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
- [x] Lazy syntax-highlighted fenced code blocks with horizontal scroll, soft-wrap, and one-click copy
- [x] Interactive text selection (`Ctrl+C` / `Cmd+C`) and `#anchor` jump navigation
- [x] Drag-and-drop `.md` files and relative `.md` link navigation
- [ ] Optional live file watching in a future release

### Typography & Inline Formatting

Inline styles support **bold**, *italic*, ~~strikethrough~~, `inline_code()`, and links such as [GPUI](https://www.gpui.rs).

### Keyboard Shortcuts

| Action | Linux / Windows | macOS |
| :--- | :---: | ---: |
| Open Markdown file | `Ctrl+O` | `Cmd+O` |
| Reload current file | `Ctrl+R` | `Cmd+R` |
| Copy selected text | `Ctrl+C` | `Cmd+C` |
| Toggle code line wrap | `Alt+Z` | `Alt+Z` |
| Toggle Outline sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` |
| Open Settings modal | `Ctrl+,` | `Cmd+,` |
| Zoom In / Out / Reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | `Cmd+=` / `Cmd+-` / `Cmd+0` |
| Scroll to Top | `Home` / `g` | `Home` / `g` |
| Close menu / modal / selection | `Esc` | `Esc` |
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
    LocalMarkdown {
        path: PathBuf,
        anchor: Option<String>,
    },
    Ignored,
}

/// Active top-bar dropdown menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopMenu {
    File,
    View,
    Help,
}

/// Platform modifier label for menu shortcut hints.
#[inline]
const fn mod_key_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

const TITLEBAR_HEIGHT: f32 = 36.;
const STATUS_BAR_HEIGHT: f32 = 24.;
const TITLEBAR_GAP: f32 = 4.;
const SIDEBAR_TOGGLE_WIDTH: f32 = 28.;
const FILE_MENU_WIDTH: f32 = 42.;
const VIEW_MENU_WIDTH: f32 = 46.;
const SETTINGS_MENU_WIDTH: f32 = 64.;
const HELP_MENU_WIDTH: f32 = 44.;
const WIN_CTRL_WIDTH: f32 = 46.;
const MENU_DROPDOWN_WIDTH: f32 = 252.;
const CONTEXT_MENU_WIDTH: f32 = 244.;
const CONTEXT_MENU_HEIGHT: f32 = 264.;
const POPUP_VIEWPORT_MARGIN: f32 = 8.;

/// Computes the un-clamped left edge `x` coordinate for a top-bar dropdown menu.
#[inline]
const fn menu_anchor_x(menu: TopMenu, is_macos: bool) -> f32 {
    let left_pad = if is_macos { 72. } else { 10. };
    let file_x = left_pad + SIDEBAR_TOGGLE_WIDTH + TITLEBAR_GAP;
    let view_x = file_x + FILE_MENU_WIDTH + TITLEBAR_GAP;
    let settings_x = view_x + VIEW_MENU_WIDTH + TITLEBAR_GAP;
    match menu {
        TopMenu::File => file_x,
        TopMenu::View => view_x,
        TopMenu::Help => settings_x + SETTINGS_MENU_WIDTH + TITLEBAR_GAP,
    }
}

/// Clamps a floating popup menu origin `(x, y)` so it stays within `(min_x..max_x, min_y..max_y)`.
#[inline]
fn clamp_popup_position(
    (x, y): (f32, f32),
    (popup_w, popup_h): (f32, f32),
    (min_x, min_y, max_bound_x, max_bound_y): (f32, f32, f32, f32),
    margin: f32,
) -> (f32, f32) {
    let max_x = (max_bound_x - popup_w - margin).max(min_x);
    let max_y = (max_bound_y - popup_h - margin).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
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
    list_hint_tracker: ListHintTracker,
    layout_generation: u64,
    estimated_item_height: f32,
    outline_scroll: UniformListScrollHandle,
    highlight_cache: Rc<RefCell<HighlightCache>>,
    inline_cache: Rc<RefCell<InlineRenderCache>>,
    text_selection: TextSelection,
    code_scroll_handles: Rc<RefCell<CodeScrollHandleCache>>,
    code_wrap_overrides: Rc<RefCell<HashMap<usize, bool>>>,
    image_path_cache: Rc<RefCell<ImagePathCache>>,
    settings: SettingsState,
    open_menu: Option<TopMenu>,
    context_menu: Option<Point<Pixels>>,
    active_help_modal: Option<HelpModal>,
    show_outline: bool,
    show_settings: bool,
    loading: bool,
    load_generation: u64,
    copied_code_group: Option<usize>,
    status_notice: Option<String>,
    status_notice_generation: u64,
    error_banner: Option<String>,
    focus_handle: FocusHandle,
    _load_task: Option<Task<()>>,
    _notice_task: Option<Task<()>>,
}

struct LoadedDocument {
    doc: Document,
    outline: Vec<OutlineEntry>,
    heading_anchors: HashMap<String, usize>,
    estimated_item_height: f32,
    lossy_utf8: bool,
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

        let estimated_item_height =
            initial_doc.estimate_mean_block_height(config.font_size, config.content_max_width);
        let (outline, heading_anchors) = build_outline(&initial_doc);
        let list_state = ListState::new(initial_doc.blocks.len(), ListAlignment::Top, px(480.))
            .with_uniform_item_height(px(estimated_item_height));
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
            list_hint_tracker: ListHintTracker::new(),
            layout_generation: 1,
            estimated_item_height,
            outline_scroll: UniformListScrollHandle::new(),
            highlight_cache: Rc::new(RefCell::new(HighlightCache::new())),
            inline_cache: Rc::new(RefCell::new(InlineRenderCache::new())),
            text_selection: TextSelection::new(),
            code_scroll_handles: Rc::new(RefCell::new(CodeScrollHandleCache::new())),
            code_wrap_overrides: Rc::new(RefCell::new(HashMap::new())),
            image_path_cache: Rc::new(RefCell::new(ImagePathCache::new())),
            settings,
            open_menu: None,
            context_menu: None,
            active_help_modal: None,
            show_outline: false,
            show_settings: false,
            loading: false,
            load_generation: 0,
            copied_code_group: None,
            status_notice: None,
            status_notice_generation: 0,
            error_banner: None,
            focus_handle,
            _load_task: None,
            _notice_task: None,
        };

        app.update_window_title(window);

        if let Some(path) = initial_path {
            app.open_path(path, None, window, cx);
        }

        app
    }

    /// Opens, parses, and builds the heading outline of a Markdown file entirely on the
    /// background executor without blocking the UI thread.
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
        self.dismiss_menus();
        self.active_help_modal = None;
        self.error_banner = None;
        self.status_notice = Some(format!(
            "Loading {}…",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("document")
        ));
        cx.notify();

        let path_for_bg = path.clone();
        let font_size = self.config.font_size;
        let max_width = self.config.content_max_width;
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = std::fs::read(&path_for_bg)?;
                    let (raw, lossy_utf8) = match String::from_utf8(bytes) {
                        Ok(s) => (s, false),
                        Err(err) => (
                            String::from_utf8_lossy(err.as_bytes()).into_owned(),
                            true,
                        ),
                    };
                    let doc = markdown::parse(&raw);
                    // Free the raw source buffer immediately before building outline metadata
                    // to keep peak RAM as low as possible on multi-megabyte documents.
                    drop(raw);
                    let (outline, heading_anchors) = build_outline(&doc);
                    let estimated_item_height =
                        doc.estimate_mean_block_height(font_size, max_width);
                    Ok::<LoadedDocument, std::io::Error>(LoadedDocument {
                        doc,
                        outline,
                        heading_anchors,
                        estimated_item_height,
                        lossy_utf8,
                    })
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.load_generation != gen {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(loaded) => {
                        let lossy = loaded.lossy_utf8;
                        view.apply_loaded_document(loaded, Some(path), anchor.as_deref(), window, cx);
                        if lossy {
                            view.set_transient_notice(
                                "Opened with non-UTF-8 characters replaced",
                                cx,
                            );
                        } else {
                            view.status_notice = None;
                        }
                    }
                    Err(err) => {
                        view.error_banner =
                            Some(format!("Could not open {}: {}", path.display(), err));
                        view.status_notice = Some("Open failed".to_string());
                    }
                }
                cx.notify();
            });
        });

        self._load_task = Some(task);
    }

    fn apply_loaded_document(
        &mut self,
        loaded: LoadedDocument,
        path: Option<PathBuf>,
        anchor: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let block_count = loaded.doc.blocks.len();
        let estimated_h = loaded.estimated_item_height;

        self.highlight_cache.borrow_mut().clear();
        self.inline_cache.borrow_mut().clear();
        self.text_selection.clear();
        self.code_scroll_handles.borrow_mut().clear();
        self.code_wrap_overrides.borrow_mut().clear();
        self.image_path_cache.borrow_mut().clear();
        self.outline_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
        self.copied_code_group = None;
        self.error_banner = None;
        self.current_path = path;
        self.estimated_item_height = estimated_h;
        self.layout_generation = self.layout_generation.wrapping_add(1);
        self.list_hint_tracker.invalidate();

        let old_outline = std::mem::replace(&mut self.outline, Arc::new(loaded.outline));
        let old_anchors = std::mem::replace(&mut self.heading_anchors, loaded.heading_anchors);
        let old_doc = std::mem::replace(&mut self.document, Arc::new(loaded.doc));

        // Drop previous large document structures off the UI thread so switching files stays instant.
        if old_doc.blocks.len() > 256 || old_outline.len() > 256 {
            cx.background_executor()
                .spawn(async move {
                    drop((old_doc, old_outline, old_anchors));
                })
                .detach();
        }

        self.list_state
            .reset_with_uniform_height(block_count, px(estimated_h));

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

    /// Recomputes estimated block heights and asks GPUI's `ListState` to remeasure items while
    /// preserving the current reading position (called after zoom, column width, font, or wrap changes).
    fn invalidate_document_layout(&mut self) {
        self.estimated_item_height = self
            .document
            .estimate_mean_block_height(self.config.font_size, self.config.content_max_width);
        self.layout_generation = self.layout_generation.wrapping_add(1);
        self.list_hint_tracker.invalidate();
        self.list_state.remeasure();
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
        self.dismiss_menus();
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
        self.dismiss_menus();
        if let Some(path) = self.current_path.clone() {
            self.open_path(path, None, window, cx);
        }
    }

    fn set_transient_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_notice = Some(message.into());
        self.status_notice_generation = self.status_notice_generation.wrapping_add(1);
        let gen = self.status_notice_generation;
        self._notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |view, cx| {
                if view.status_notice_generation == gen {
                    view.status_notice = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Copies the currently selected text range to the system clipboard, if non-empty.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.text_selection.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.set_transient_notice("Copied selection", cx);
            cx.notify();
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
                    self.set_transient_notice(format!("Jumped to #{anchor}"), cx);
                } else {
                    self.set_transient_notice(format!("Heading #{anchor} not found"), cx);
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

    /// Jumps directly to `block_ix`, placing it crisply at the top of the document viewport.
    pub fn jump_to_block(&mut self, block_ix: usize, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_to(ListOffset {
            item_ix: block_ix.min(self.document.blocks.len()),
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    fn scroll_to_anchor(&self, anchor: &str) -> bool {
        let key = anchor.trim().trim_start_matches('#');
        if let Some(&block_ix) = self.heading_anchors.get(key) {
            self.list_state.scroll_to(ListOffset {
                item_ix: block_ix,
                offset_in_item: px(0.),
            });
            return true;
        }
        let lower = key.to_ascii_lowercase();
        if let Some(&block_ix) = self.heading_anchors.get(&lower) {
            self.list_state.scroll_to(ListOffset {
                item_ix: block_ix,
                offset_in_item: px(0.),
            });
            return true;
        }
        false
    }

    /// Records the most recently copied code block group for crisp button feedback.
    pub fn mark_code_copied(&mut self, group_id: usize, cx: &mut Context<Self>) {
        self.copied_code_group = Some(group_id);
        self.set_transient_notice("Copied code block to clipboard", cx);
        cx.notify();
    }

    /// Toggles soft-wrap for a single code block (all chunks sharing `group_id`) without mutating
    /// the persistent default.
    pub fn toggle_block_code_wrap(&mut self, group_id: usize, cx: &mut Context<Self>) {
        let mut overrides = self.code_wrap_overrides.borrow_mut();
        let current = overrides
            .get(&group_id)
            .copied()
            .unwrap_or(self.config.code_wrap);
        let next = !current;
        if next == self.config.code_wrap {
            overrides.remove(&group_id);
        } else {
            overrides.insert(group_id, next);
        }
        drop(overrides);

        // Remeasure every chunk belonging to this code block group so cached heights stay accurate.
        let mut first_ix = None;
        let mut last_ix = None;
        for (ix, block) in self.document.blocks.iter().enumerate() {
            if let Block::CodeBlock(data) = block {
                if data.group_id == group_id {
                    if first_ix.is_none() {
                        first_ix = Some(ix);
                    }
                    last_ix = Some(ix);
                } else if first_ix.is_some() {
                    break;
                }
            } else if first_ix.is_some() {
                break;
            }
        }
        if let (Some(start), Some(end)) = (first_ix, last_ix) {
            self.list_state.remeasure_items(start..(end + 1));
        }
        cx.notify();
    }

    /// Sets the global code-block line wrapping preference and clears per-block overrides.
    pub fn set_code_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        let had_overrides = !self.code_wrap_overrides.borrow().is_empty();
        if self.config.code_wrap == wrap && !had_overrides {
            return;
        }
        self.config.code_wrap = wrap;
        self.code_wrap_overrides.borrow_mut().clear();
        self.invalidate_document_layout();
        self.set_transient_notice(
            if wrap {
                "Code line wrapping enabled"
            } else {
                "Code line wrapping disabled"
            },
            cx,
        );
        self.persist_config();
        cx.notify();
    }

    /// Toggles the global code-block line wrapping preference (`Alt+Z`).
    pub fn toggle_code_wrap(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.set_code_wrap(!self.config.code_wrap, cx);
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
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

    pub fn set_content_max_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let prev = self.config.content_max_width;
        self.config.set_content_max_width(width);
        if (self.config.content_max_width - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let prev = self.config.font_size;
        self.config.set_font_size(size);
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn set_body_font(&mut self, font: String, cx: &mut Context<Self>) {
        if self.config.body_font == font {
            return;
        }
        self.config.body_font = font;
        self.invalidate_document_layout();
        self.persist_config();
        cx.notify();
    }

    pub fn set_mono_font(&mut self, font: String, cx: &mut Context<Self>) {
        if self.config.mono_font == font {
            return;
        }
        self.config.mono_font = font;
        self.invalidate_document_layout();
        self.persist_config();
        cx.notify();
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let prev = self.config.font_size;
        self.config.zoom_in();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let prev = self.config.font_size;
        self.config.zoom_out();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let prev = self.config.font_size;
        self.config.reset_zoom();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    fn dismiss_menus(&mut self) {
        self.open_menu = None;
        self.context_menu = None;
    }

    fn close_settings_quiet(&mut self) {
        self.show_settings = false;
        self.settings.set_font_picker(None);
    }

    fn toggle_top_menu(&mut self, menu: TopMenu, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self.open_menu == Some(menu) {
            self.open_menu = None;
        } else {
            self.active_help_modal = None;
            self.close_settings_quiet();
            self.open_menu = Some(menu);
        }
        cx.notify();
    }

    /// Loads the built-in Welcome Guide showcase document and resets scroll/path state.
    pub fn open_welcome_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = false;
        self._load_task = None;
        self.dismiss_menus();
        self.active_help_modal = None;
        self.close_settings_quiet();
        self.status_notice = None;
        let doc = markdown::parse(WELCOME_MARKDOWN);
        let (outline, heading_anchors) = build_outline(&doc);
        let estimated_item_height =
            doc.estimate_mean_block_height(self.config.font_size, self.config.content_max_width);
        self.apply_loaded_document(
            LoadedDocument {
                doc,
                outline,
                heading_anchors,
                estimated_item_height,
                lossy_utf8: false,
            },
            None,
            None,
            window,
            cx,
        );
        cx.notify();
    }

    fn open_help_modal(&mut self, modal: HelpModal, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.close_settings_quiet();
        self.active_help_modal = Some(modal);
        cx.notify();
    }

    fn close_help_modal(&mut self, cx: &mut Context<Self>) {
        if self.active_help_modal.take().is_some() {
            cx.notify();
        }
    }

    fn open_context_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.active_help_modal = None;
        self.close_settings_quiet();
        self.context_menu = Some(position);
        cx.notify();
    }

    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        if self.show_settings {
            self.close_settings(cx);
        } else {
            self.active_help_modal = None;
            self.show_settings = true;
            cx.notify();
        }
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.show_settings {
            return;
        }
        self.close_settings_quiet();
        cx.notify();
    }

    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        if self.outline.is_empty() {
            return;
        }
        self.show_outline = !self.show_outline;
        cx.notify();
    }

    /// Handles `Escape` with strict precedence:
    /// 1. Font search focus (handled earlier via `on_key_down` / `SettingsState::handle_key_down`)
    /// 2. Context menu
    /// 3. Open top-bar menu dropdown
    /// 4. About / Keyboard Shortcuts modal
    /// 5. Settings modal
    /// 6. Active text selection
    /// 7. Error banner
    pub fn close_drawers(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some()
            || self.open_menu.take().is_some()
            || self.active_help_modal.take().is_some()
        {
            cx.notify();
        } else if self.show_settings {
            self.close_settings(cx);
        } else if self.text_selection.clear() || self.error_banner.take().is_some() {
            cx.notify();
        }
    }

    pub fn scroll_to_top(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_to_end();
        cx.notify();
    }

    fn scroll_by_px(&mut self, delta_px: f32, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_by(px(delta_px));
        cx.notify();
    }

    fn scroll_by_page(&mut self, direction: f32, cx: &mut Context<Self>) {
        let vp_h = f32::from(self.list_state.viewport_bounds().size.height);
        let page_px = if vp_h > 80.0 { vp_h * 0.85 } else { 520.0 };
        self.scroll_by_px(direction * page_px, cx);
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

    fn build_settings_callbacks(&self, cx: &Context<Self>) -> SettingsCallbacks {
        let entity = cx.entity().downgrade();

        let e_close = entity.clone();
        let e_tab = entity.clone();
        let e_theme = entity.clone();
        let e_width = entity.clone();
        let e_size = entity.clone();
        let e_zoom_in = entity.clone();
        let e_zoom_out = entity.clone();
        let e_reset_zoom = entity.clone();
        let e_body_font = entity.clone();
        let e_mono_font = entity.clone();
        let e_code_wrap = entity.clone();
        let e_picker = entity.clone();
        let e_mono_all = entity.clone();
        let e_clear_search = entity;

        SettingsCallbacks {
            on_close: Rc::new(move |_window, cx| {
                let _ = e_close.update(cx, |view, cx| view.close_settings(cx));
            }),
            on_select_tab: Rc::new(move |tab, _window, cx| {
                let _ = e_tab.update(cx, |view, cx| {
                    view.settings.set_active_tab(tab);
                    cx.notify();
                });
            }),
            on_select_theme: Rc::new(move |mode, _window, cx| {
                let _ = e_theme.update(cx, |view, cx| view.set_theme_mode(mode, cx));
            }),
            on_set_content_width: Rc::new(move |width, _window, cx| {
                let _ = e_width.update(cx, |view, cx| view.set_content_max_width(width, cx));
            }),
            on_set_font_size: Rc::new(move |size, _window, cx| {
                let _ = e_size.update(cx, |view, cx| view.set_font_size(size, cx));
            }),
            on_zoom_in: Rc::new(move |_window, cx| {
                let _ = e_zoom_in.update(cx, |view, cx| view.zoom_in(cx));
            }),
            on_zoom_out: Rc::new(move |_window, cx| {
                let _ = e_zoom_out.update(cx, |view, cx| view.zoom_out(cx));
            }),
            on_reset_zoom: Rc::new(move |_window, cx| {
                let _ = e_reset_zoom.update(cx, |view, cx| view.reset_zoom(cx));
            }),
            on_select_body_font: Rc::new(move |font, _window, cx| {
                let _ = e_body_font.update(cx, |view, cx| view.set_body_font(font, cx));
            }),
            on_select_mono_font: Rc::new(move |font, _window, cx| {
                let _ = e_mono_font.update(cx, |view, cx| view.set_mono_font(font, cx));
            }),
            on_toggle_code_wrap: Rc::new(move |wrap, _window, cx| {
                let _ = e_code_wrap.update(cx, |view, cx| view.set_code_wrap(wrap, cx));
            }),
            on_open_font_picker: Rc::new(move |target, _window, cx| {
                let _ = e_picker.update(cx, |view, cx| {
                    view.settings.set_font_picker(target);
                    cx.notify();
                });
            }),
            on_toggle_mono_show_all: Rc::new(move |_window, cx| {
                let _ = e_mono_all.update(cx, |view, cx| {
                    view.settings.toggle_mono_show_all();
                    cx.notify();
                });
            }),
            on_clear_font_search: Rc::new(move |_window, cx| {
                let _ = e_clear_search.update(cx, |view, cx| {
                    view.settings.clear_font_search();
                    cx.notify();
                });
            }),
        }
    }

    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let is_macos = cfg!(target_os = "macos");
        let left_pad = if is_macos { 72. } else { 10. };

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

        let file_active = self.open_menu == Some(TopMenu::File);
        let view_active = self.open_menu == Some(TopMenu::View);
        let help_active = self.open_menu == Some(TopMenu::Help);
        let has_outline = !self.outline.is_empty();
        let outline_active = self.show_outline && has_outline;
        let sidebar_icon = if outline_active {
            Icon::PanelLeftOpen
        } else {
            Icon::PanelLeft
        };
        let theme_icon = match self.config.theme_mode {
            ThemeMode::Dark => Icon::Sun,
            ThemeMode::Light => Icon::Moon,
        };
        let max_icon = if window.is_maximized() {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };

        let sidebar_fg = if !has_outline {
            hsla_from_rgb(chrome.text_muted).opacity(0.45)
        } else if outline_active {
            hsla_from_rgb(chrome.text)
        } else {
            hsla_from_rgb(chrome.text_muted)
        };
        let mut sidebar_icon_el = icon_svg(sidebar_icon, 16., sidebar_fg);
        if has_outline {
            sidebar_icon_el =
                sidebar_icon_el.group_hover("titlebar-sidebar-toggle", move |s| {
                    s.text_color(hsla_from_rgb(chrome.text))
                });
        }

        let mut sidebar_btn = div()
            .id("titlebar-sidebar-toggle")
            .group("titlebar-sidebar-toggle")
            .w(px(SIDEBAR_TOGGLE_WIDTH))
            .h(px(24.))
            .flex_shrink_0()
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla_from_rgb(if outline_active {
                chrome.active_bg
            } else {
                chrome.titlebar_bg
            }))
            .child(sidebar_icon_el);

        if has_outline {
            sidebar_btn = sidebar_btn
                .cursor_pointer()
                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_outline(cx);
                }));
        }

        let file_btn = menu_bar_button(
            "menu-btn-file",
            "File",
            Some(FILE_MENU_WIDTH),
            file_active,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_top_menu(TopMenu::File, cx);
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.open_menu.is_some() && this.open_menu != Some(TopMenu::File) {
                this.open_menu = Some(TopMenu::File);
                cx.notify();
            }
        }));

        let view_btn = menu_bar_button(
            "menu-btn-view",
            "View",
            Some(VIEW_MENU_WIDTH),
            view_active,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_top_menu(TopMenu::View, cx);
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.open_menu.is_some() && this.open_menu != Some(TopMenu::View) {
                this.open_menu = Some(TopMenu::View);
                cx.notify();
            }
        }));

        let settings_btn = menu_bar_button(
            "menu-btn-settings",
            "Settings",
            Some(SETTINGS_MENU_WIDTH),
            self.show_settings,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_settings(cx);
            }),
        );

        let help_btn = menu_bar_button(
            "menu-btn-help",
            "Help",
            Some(HELP_MENU_WIDTH),
            help_active,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_top_menu(TopMenu::Help, cx);
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.open_menu.is_some() && this.open_menu != Some(TopMenu::Help) {
                this.open_menu = Some(TopMenu::Help);
                cx.notify();
            }
        }));

        let left_controls = div()
            .flex_shrink_0()
            .h_full()
            .pl(px(left_pad))
            .flex()
            .items_center()
            .gap(px(TITLEBAR_GAP))
            .child(sidebar_btn)
            .child(file_btn)
            .child(view_btn)
            .child(settings_btn)
            .child(help_btn);

        let drag_region = div()
            .id("titlebar-drag-region")
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.open_menu.take().is_some() || this.context_menu.take().is_some() {
                        cx.notify();
                    }
                    // On Windows, `WindowControlArea::Drag` (`HTCAPTION`) natively handles both
                    // dragging and double-click maximize/restore via `DefWindowProcW`, whereas
                    // `window.zoom_window()` unconditionally calls `SW_MAXIMIZE`.
                    if !cfg!(target_os = "windows") {
                        if ev.click_count >= 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }
                }),
            )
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
            .when_some(parent_hint, |el, parent| {
                el.child(
                    div()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.5))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .child(format!("— {parent}")),
                )
            })
            .when(self.loading, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(hsla_from_rgb(chrome.accent))
                        .child("Loading…"),
                )
            });

        let theme_toggle_btn = div()
            .id("titlebar-theme-toggle")
            .group("titlebar-theme-toggle")
            .w(px(28.))
            .h(px(24.))
            .mr(px(if is_macos { 10. } else { 6. }))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_theme(cx);
            }))
            .child(
                icon_svg(theme_icon, 16., hsla_from_rgb(chrome.text_muted)).group_hover(
                    "titlebar-theme-toggle",
                    move |s| s.text_color(hsla_from_rgb(chrome.text)),
                ),
            );

        let mut right_controls = div()
            .flex_shrink_0()
            .h_full()
            .flex()
            .items_center()
            .child(theme_toggle_btn);

        if !is_macos {
            right_controls = right_controls
                .child(window_control_button(
                    "win-ctrl-min",
                    Icon::WindowMinimize,
                    WindowControlArea::Min,
                    chrome.text_muted,
                    chrome.hover_bg,
                    chrome.text,
                    |_, window, _| window.minimize_window(),
                ))
                .child(window_control_button(
                    "win-ctrl-max",
                    max_icon,
                    WindowControlArea::Max,
                    chrome.text_muted,
                    chrome.hover_bg,
                    chrome.text,
                    |_, window, _| window.zoom_window(),
                ))
                .child(window_control_button(
                    "win-ctrl-close",
                    Icon::WindowClose,
                    WindowControlArea::Close,
                    chrome.text_muted,
                    chrome.close_hover_bg,
                    chrome.close_hover_fg,
                    |_, window, _| window.remove_window(),
                ));
        }

        div()
            .w_full()
            .h(px(TITLEBAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border))
            .child(left_controls)
            .child(drag_region)
            .child(right_controls)
            .into_any_element()
    }

    fn render_menu_dropdown(
        &self,
        menu: TopMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.theme.chrome;
        let mod_key = mod_key_label();
        let viewport = window.viewport_size();
        let raw_anchor_x = menu_anchor_x(menu, cfg!(target_os = "macos"));
        let (anchor_x, _) = clamp_popup_position(
            (raw_anchor_x, TITLEBAR_HEIGHT + 1.),
            (MENU_DROPDOWN_WIDTH, 0.),
            (
                POPUP_VIEWPORT_MARGIN,
                TITLEBAR_HEIGHT + 1.,
                f32::from(viewport.width),
                f32::from(viewport.height),
            ),
            POPUP_VIEWPORT_MARGIN,
        );

        let mut panel = div()
            .id("top-menu-dropdown")
            .absolute()
            .top(px(TITLEBAR_HEIGHT + 1.))
            .left(px(anchor_x))
            .w(px(MENU_DROPDOWN_WIDTH))
            .py(px(4.))
            .rounded(px(6.))
            .bg(hsla_from_rgb(chrome.menu_bg))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .shadow(popup_shadows())
            .flex()
            .flex_col()
            .occlude();

        match menu {
            TopMenu::File => {
                let has_file = self.current_path.is_some();
                panel = panel
                    .child(menu_item(
                        "menu-file-open",
                        "Open File…",
                        Some(format!("{mod_key}+O")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.prompt_open_file(window, cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-file-reload",
                        "Reload",
                        Some(format!("{mod_key}+R")),
                        false,
                        has_file,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.reload_current_file(window, cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-file-quit",
                        "Quit",
                        Some(format!("{mod_key}+Q")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.dismiss_menus();
                            cx.quit();
                        }),
                    ));
            }
            TopMenu::View => {
                let has_outline = !self.outline.is_empty();
                let theme_switch_label = match self.config.theme_mode {
                    ThemeMode::Dark => "Switch to Light Theme",
                    ThemeMode::Light => "Switch to Dark Theme",
                };
                panel = panel
                    .child(menu_item(
                        "menu-view-outline",
                        "Outline Sidebar",
                        Some(format!("{mod_key}+Shift+O")),
                        self.show_outline && has_outline,
                        has_outline,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_outline(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-code-wrap",
                        "Wrap Code Lines",
                        Some("Alt+Z".to_string()),
                        self.config.code_wrap,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_code_wrap(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-view-theme",
                        theme_switch_label,
                        Some(format!("{mod_key}+Shift+T")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_theme(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-view-zoom-in",
                        "Zoom In",
                        Some(format!("{mod_key}+=")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.zoom_in(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-zoom-out",
                        "Zoom Out",
                        Some(format!("{mod_key}+-")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.zoom_out(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-reset-zoom",
                        "Reset Zoom",
                        Some(format!("{mod_key}+0")),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.reset_zoom(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-view-top",
                        "Scroll to Top",
                        Some("Home".to_string()),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.scroll_to_top(cx);
                        }),
                    ));
            }
            TopMenu::Help => {
                panel = panel
                    .child(menu_item(
                        "menu-help-welcome",
                        "Welcome Guide",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.open_welcome_guide(window, cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-help-shortcuts",
                        "Keyboard Shortcuts",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.open_help_modal(HelpModal::Shortcuts, cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-help-github",
                        "GitHub Repository",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.dismiss_menus();
                            cx.open_url(GITHUB_REPO_URL);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "menu-help-issue",
                        "Report an Issue",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.dismiss_menus();
                            cx.open_url(GITHUB_ISSUES_URL);
                            cx.notify();
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-help-about",
                        "About mdview",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.open_help_modal(HelpModal::About, cx);
                        }),
                    ));
            }
        }

        // Transparent backdrop starts below the 36px titlebar so hovering between `File`, `View`,
        // and `Help` switches menus smoothly while clicking anywhere in the document closes the menu.
        div()
            .id("top-menu-overlay")
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("top-menu-backdrop")
                    .absolute()
                    .top(px(TITLEBAR_HEIGHT))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.open_menu = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.open_menu = None;
                            cx.notify();
                        }),
                    ),
            )
            .child(panel)
            .into_any_element()
    }

    fn render_context_menu(
        &self,
        pos: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.theme.chrome;
        let mod_key = mod_key_label();
        let viewport = window.viewport_size();
        let (x, y) = clamp_popup_position(
            (f32::from(pos.x), f32::from(pos.y)),
            (CONTEXT_MENU_WIDTH, CONTEXT_MENU_HEIGHT),
            (
                POPUP_VIEWPORT_MARGIN,
                TITLEBAR_HEIGHT + 4.,
                f32::from(viewport.width),
                f32::from(viewport.height) - STATUS_BAR_HEIGHT,
            ),
            POPUP_VIEWPORT_MARGIN,
        );

        let has_selection = self.text_selection.has_selection();
        let has_file = self.current_path.is_some();
        let has_outline = !self.outline.is_empty();
        let theme_switch_label = match self.config.theme_mode {
            ThemeMode::Dark => "Switch to Light Theme",
            ThemeMode::Light => "Switch to Dark Theme",
        };

        let panel = div()
            .id("viewport-context-menu")
            .absolute()
            .top(px(y))
            .left(px(x))
            .w(px(CONTEXT_MENU_WIDTH))
            .py(px(4.))
            .rounded(px(6.))
            .bg(hsla_from_rgb(chrome.menu_bg))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .shadow(popup_shadows())
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(menu_item(
                "ctx-copy",
                "Copy",
                Some(format!("{mod_key}+C")),
                false,
                has_selection,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.copy_selection(cx);
                    cx.notify();
                }),
            ))
            .child(menu_separator(self.theme))
            .child(menu_item(
                "ctx-open-file",
                "Open File…",
                Some(format!("{mod_key}+O")),
                false,
                true,
                self.theme,
                cx.listener(|this, _, window, cx| {
                    this.prompt_open_file(window, cx);
                }),
            ))
            .child(menu_item(
                "ctx-reload",
                "Reload",
                Some(format!("{mod_key}+R")),
                false,
                has_file,
                self.theme,
                cx.listener(|this, _, window, cx| {
                    this.reload_current_file(window, cx);
                }),
            ))
            .child(menu_separator(self.theme))
            .child(menu_item(
                "ctx-outline",
                "Outline Sidebar",
                Some(format!("{mod_key}+Shift+O")),
                self.show_outline && has_outline,
                has_outline,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_outline(cx);
                }),
            ))
            .child(menu_item(
                "ctx-code-wrap",
                "Wrap Code Lines",
                Some("Alt+Z".to_string()),
                self.config.code_wrap,
                true,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_code_wrap(cx);
                }),
            ))
            .child(menu_item(
                "ctx-theme",
                theme_switch_label,
                Some(format!("{mod_key}+Shift+T")),
                false,
                true,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_theme(cx);
                }),
            ))
            .child(menu_separator(self.theme))
            .child(menu_item(
                "ctx-scroll-top",
                "Scroll to Top",
                Some("Home".to_string()),
                false,
                true,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.scroll_to_top(cx);
                }),
            ))
            .child(menu_item(
                "ctx-settings",
                "Settings…",
                Some(format!("{mod_key}+,")),
                false,
                true,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_settings(cx);
                }),
            ));

        div()
            .id("context-menu-overlay")
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("context-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.context_menu.take().is_some() {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            if this.context_menu.take().is_some() {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    )
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.context_menu.take().is_some() {
                            cx.notify();
                        }
                    })),
            )
            .child(panel)
            .into_any_element()
    }

    fn active_outline_index(&self) -> Option<usize> {
        if self.outline.is_empty() {
            return None;
        }
        let top_block = self.list_state.logical_scroll_top().item_ix;
        let idx = self.outline.partition_point(|e| e.block_ix <= top_block);
        Some(idx.saturating_sub(1))
    }

    fn scroll_progress_percent(&self) -> Option<u8> {
        let total_blocks = self.document.blocks.len();
        if total_blocks == 0 {
            return None;
        }
        let max_offset = f32::from(self.list_state.max_offset_for_scrollbar().y);
        if max_offset <= 1.0 {
            return None;
        }
        let scroll_pos = (-f32::from(self.list_state.scroll_px_offset_for_scrollbar().y))
            .clamp(0.0, max_offset);
        let pct = ((scroll_pos / max_offset) * 100.0).round().clamp(0.0, 100.0) as u8;
        Some(pct)
    }

    fn render_outline_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let count = self.outline.len();
        let outline = Arc::clone(&self.outline);
        let active_ix = self.active_outline_index();
        let app_weak = cx.entity().downgrade();

        let outline_list = uniform_list(
            "doc-outline-list",
            count,
            move |range, _window, _cx| {
                let mut items = Vec::with_capacity(range.len());
                for ix in range {
                    let Some(entry) = outline.get(ix) else {
                        continue;
                    };
                    let indent = f32::from(entry.level.saturating_sub(1)) * 12.;
                    let block_ix = entry.block_ix;
                    let is_top = entry.level <= 2;
                    let is_active = active_ix == Some(ix);
                    let app_for_click = app_weak.clone();

                    items.push(
                        div()
                            .id(SharedString::from(format!("outline-item-{ix}")))
                            .w_full()
                            .h(px(26.))
                            .pl(px(10. + indent))
                            .pr(px(8.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(hsla_from_rgb(if is_active {
                                chrome.active_bg
                            } else {
                                chrome.panel_bg
                            }))
                            .hover(move |s| {
                                s.bg(hsla_from_rgb(chrome.hover_bg))
                                    .text_color(hsla_from_rgb(chrome.text))
                            })
                            .on_click(move |_, _, cx| {
                                let _ = app_for_click.update(cx, |view, cx| {
                                    view.jump_to_block(block_ix, cx);
                                });
                            })
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(if is_top { 12. } else { 11.5 }))
                                    .font_weight(if entry.level == 1 || is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(hsla_from_rgb(if is_active {
                                        chrome.accent
                                    } else if is_top {
                                        chrome.text
                                    } else {
                                        chrome.text_muted
                                    }))
                                    .child(entry.title.clone()),
                            ),
                    );
                }
                items
            },
        )
        .size_full()
        .p(px(6.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 4.))
        .track_scroll(&self.outline_scroll);

        let base_outline_scroll = self.outline_scroll.0.borrow().base_handle.clone();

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
                            .group("outline-close-btn")
                            .w(px(22.))
                            .h(px(22.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_outline = false;
                                cx.notify();
                            }))
                            .child(
                                icon_svg(Icon::WindowClose, 10., hsla_from_rgb(chrome.text_muted))
                                    .group_hover("outline-close-btn", move |s| {
                                        s.text_color(hsla_from_rgb(chrome.text))
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(outline_list)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(SCROLLBAR_TRACK_SIZE))
                            .child(VerticalScrollbar::new(
                                "outline-vertical-scrollbar",
                                base_outline_scroll,
                                ScrollbarPalette::from_chrome(&chrome),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_status_bar(&self) -> AnyElement {
        let chrome = self.theme.chrome;
        let stats = &self.document.stats;
        let size_label = format_byte_size(stats.byte_len);
        let stats_text = format!(
            "{} · {} lines · {} words · {} blocks",
            size_label, stats.line_count, stats.word_count, stats.block_count
        );
        let progress_text = self.scroll_progress_percent().map(|pct| format!("{pct}%"));
        let theme_name = match self.config.theme_mode {
            ThemeMode::Dark => "GitHub Dark",
            ThemeMode::Light => "GitHub Light",
        };
        let zoom_text = format!("{}px", self.config.font_size.round() as i32);

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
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
                    .when_some(progress_text, |el, pct| el.child(pct).child("·"))
                    .when(self.config.code_wrap, |el| el.child("Wrap").child("·"))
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
        let app_weak = cx.entity().downgrade();
        let app_for_sel = app_weak.clone();
        let on_selection_change: SelectionChangeHandler = Rc::new(move |_window, cx| {
            let _ = app_for_sel.update(cx, |_view, cx| {
                cx.notify();
            });
        });

        let render_ctx = RenderContext {
            theme: self.theme,
            body_font: self.settings.effective_body_font(&self.config),
            mono_font: self.settings.effective_mono_font(&self.config),
            font_size: self.config.font_size,
            content_max_width: self.config.content_max_width,
            code_wrap: self.config.code_wrap,
            base_dir: self
                .current_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
            copied_code_group: self.copied_code_group,
            total_blocks: doc.blocks.len(),
            highlight_cache: Rc::clone(&self.highlight_cache),
            inline_cache: Rc::clone(&self.inline_cache),
            text_selection: self.text_selection.clone(),
            on_selection_change,
            code_scroll_handles: Rc::clone(&self.code_scroll_handles),
            code_wrap_overrides: Rc::clone(&self.code_wrap_overrides),
            image_path_cache: Rc::clone(&self.image_path_cache),
            app: app_weak,
        };

        let viewport: AnyElement = if doc.blocks.is_empty() && !self.loading {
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
            let list_el = list(self.list_state.clone(), move |ix, _window, _cx| {
                match doc.blocks.get(ix) {
                    Some(block) => render_block(ix, block, &render_ctx),
                    None => div().into_any_element(),
                }
            })
            .size_full();

            div()
                .relative()
                .size_full()
                .child(HintedList::new(
                    list_el,
                    self.list_state.clone(),
                    self.list_hint_tracker.clone(),
                    self.layout_generation,
                    px(self.estimated_item_height),
                ))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .w(px(SCROLLBAR_TRACK_SIZE))
                        .child(ListScrollbar::new(
                            "doc-vertical-scrollbar",
                            self.list_state.clone(),
                            ScrollbarPalette::from_chrome(&chrome),
                        )),
                )
                .into_any_element()
        };

        div()
            .id("doc-canvas")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(md.canvas_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.text_selection.clear() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.text_selection.end_drag();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(ev.position, cx);
                }),
            )
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.context_menu.take().is_some() {
                    cx.notify();
                }
            }))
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
            .child(div().flex_1().min_h_0().w_full().child(viewport))
            .into_any_element()
    }
}

impl Focusable for MdViewApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MdViewApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = self.theme.chrome;
        let key_ctx = if self.show_settings && self.settings.is_search_focused() {
            "SettingsSearch"
        } else {
            "MdView"
        };

        div()
            .id("mdview-root")
            .relative()
            .key_context(key_ctx)
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(chrome.window_bg))
            .text_color(hsla_from_rgb(chrome.text))
            .on_drop(cx.listener(Self::handle_drop))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if this.show_settings
                    && this.settings.is_search_focused()
                    && this.settings.handle_key_down(event)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| {
                this.prompt_open_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadFile, window, cx| {
                this.reload_current_file(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| {
                this.copy_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCodeWrap, _, cx| {
                this.toggle_code_wrap(cx);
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
            .on_action(cx.listener(|this, _: &ScrollToBottom, _, cx| {
                this.scroll_to_bottom(cx);
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                this.scroll_by_page(1.0, cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                this.scroll_by_page(-1.0, cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollLineDown, _, cx| {
                this.scroll_by_px(72.0, cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollLineUp, _, cx| {
                this.scroll_by_px(-72.0, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDrawer, _, cx| {
                this.close_drawers(cx);
            }))
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when(self.show_outline && !self.outline.is_empty(), |el| {
                        el.child(self.render_outline_sidebar(cx))
                    })
                    .child(self.render_document_canvas(cx)),
            )
            .child(self.render_status_bar())
            .when_some(self.open_menu, |el, menu| {
                el.child(self.render_menu_dropdown(menu, window, cx))
            })
            .when_some(self.context_menu, |el, pos| {
                el.child(self.render_context_menu(pos, window, cx))
            })
            .when_some(self.active_help_modal, |el, modal| {
                let close_entity = cx.entity().downgrade();
                let on_close = Rc::new(move |_window: &mut Window, cx: &mut App| {
                    let _ = close_entity.update(cx, |view, cx| view.close_help_modal(cx));
                });
                match modal {
                    HelpModal::About => {
                        let on_open_url =
                            Rc::new(|url: &'static str, _window: &mut Window, cx: &mut App| {
                                cx.open_url(url);
                            });
                        el.child(render_about_modal(self.theme, on_close, on_open_url))
                    }
                    HelpModal::Shortcuts => {
                        el.child(render_shortcuts_modal(self.theme, on_close))
                    }
                }
            })
            .when(self.show_settings, |el| {
                let callbacks = self.build_settings_callbacks(cx);
                el.child(render_settings_modal(
                    &self.settings,
                    &self.config,
                    self.theme,
                    callbacks,
                ))
            })
    }
}

fn window_control_button(
    id: &'static str,
    icon: Icon,
    area: WindowControlArea,
    fg: Rgb,
    hover_bg: Rgb,
    hover_fg: Rgb,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let mut btn = div()
        .id(id)
        .group(id)
        .w(px(WIN_CTRL_WIDTH))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .window_control_area(area)
        .hover(move |s| s.bg(hsla_from_rgb(hover_bg)))
        .child(
            icon_svg(icon, 12., hsla_from_rgb(fg))
                .group_hover(id, move |s| s.text_color(hsla_from_rgb(hover_fg))),
        );
    // On Windows, `gpui_platform_windows` handles `HTMINBUTTON`, `HTMAXBUTTON` (toggle maximize/
    // restore), and `HTCLOSE` natively in `WM_NCLBUTTONUP`. Attaching `on_click` here would
    // invoke `window.zoom_window()`, which unconditionally calls `SW_MAXIMIZE`.
    if !cfg!(target_os = "windows") {
        btn = btn.on_click(on_click);
    }
    btn
}

fn menu_bar_button(
    id: &'static str,
    label: &'static str,
    fixed_width: Option<f32>,
    active: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let chrome = theme.chrome;
    let mut el = div()
        .id(id)
        .h(px(24.))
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
        .child(label);

    if let Some(w) = fixed_width {
        el = el.w(px(w));
    } else {
        el = el.px(px(8.));
    }
    el
}

fn menu_item(
    id: &'static str,
    label: &'static str,
    shortcut: Option<String>,
    checked: bool,
    enabled: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    let text_color = if enabled {
        hsla_from_rgb(chrome.text)
    } else {
        hsla_from_rgb(chrome.text_muted)
    };

    let mut row = div()
        .id(id)
        .mx(px(4.))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .text_size(px(12.))
        .text_color(text_color)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    div()
                        .w(px(14.))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(hsla_from_rgb(chrome.accent))
                        .child(if checked { "✓" } else { "" }),
                )
                .child(label),
        )
        .when_some(shortcut, |el, hint| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.))
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child(hint),
            )
        });

    if enabled {
        row = row
            .cursor_pointer()
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .on_click(on_click);
    }

    row.into_any_element()
}

fn menu_separator(theme: Theme) -> AnyElement {
    div()
        .w_full()
        .my(px(4.))
        .h(px(1.))
        .bg(hsla_from_rgb(theme.chrome.border_subtle))
        .into_any_element()
}

fn popup_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x00000048).into(),
            offset: point(px(0.), px(10.)),
            blur_radius: px(24.),
            spread_radius: px(-2.),
            inset: false,
        },
        BoxShadow {
            color: rgba(0x00000024).into(),
            offset: point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}

/// Formats a byte length into a concise human-readable label (e.g. `512 B`, `42.3 KB`, `6.1 MB`).
pub fn format_byte_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Extracts heading entries and an anchor-id-to-block-index lookup map from a parsed [`Document`].
pub fn build_outline(doc: &Document) -> (Vec<OutlineEntry>, HashMap<String, usize>) {
    let mut entries = Vec::with_capacity(doc.stats.heading_count);
    let mut anchors = HashMap::with_capacity(doc.stats.heading_count);

    for (block_ix, block) in doc.blocks.iter().enumerate() {
        if let Block::Heading { level, spans, id } = block {
            let title = plain_text(spans);
            let id_str = id.to_string();
            if !id_str.is_empty() {
                anchors.entry(id_str.clone()).or_insert(block_ix);
            }
            entries.push(OutlineEntry {
                block_ix,
                level: *level,
                title,
                id: id_str,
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
        p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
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
        assert_eq!(
            classify_link("diagram.png", Some(base)),
            LinkTarget::Ignored
        );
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

    #[test]
    fn menu_anchor_x_aligns_file_view_and_help() {
        let file = menu_anchor_x(TopMenu::File, false);
        let view = menu_anchor_x(TopMenu::View, false);
        let help = menu_anchor_x(TopMenu::Help, false);
        assert_eq!(file, 10. + SIDEBAR_TOGGLE_WIDTH + TITLEBAR_GAP);
        assert_eq!(view, file + FILE_MENU_WIDTH + TITLEBAR_GAP);
        assert_eq!(
            help,
            view + VIEW_MENU_WIDTH + TITLEBAR_GAP + SETTINGS_MENU_WIDTH + TITLEBAR_GAP
        );

        assert_eq!(menu_anchor_x(TopMenu::File, true) - file, 62.);
        assert_eq!(menu_anchor_x(TopMenu::View, true) - view, 62.);
        assert_eq!(menu_anchor_x(TopMenu::Help, true) - help, 62.);
    }

    #[test]
    fn clamp_popup_position_keeps_menu_inside_viewport() {
        let usable_h = 760. - STATUS_BAR_HEIGHT;
        let bounds = (POPUP_VIEWPORT_MARGIN, TITLEBAR_HEIGHT + 4., 1060., usable_h);
        let menu_size = (CONTEXT_MENU_WIDTH, CONTEXT_MENU_HEIGHT);
        // Interior position stays unchanged.
        assert_eq!(
            clamp_popup_position((200., 180.), menu_size, bounds, POPUP_VIEWPORT_MARGIN),
            (200., 180.)
        );
        // Right/bottom edges clamp with uniform 8px margin inside the document viewport.
        assert_eq!(
            clamp_popup_position((1040., 750.), menu_size, bounds, POPUP_VIEWPORT_MARGIN),
            (
                1060. - CONTEXT_MENU_WIDTH - POPUP_VIEWPORT_MARGIN,
                usable_h - CONTEXT_MENU_HEIGHT - POPUP_VIEWPORT_MARGIN
            )
        );
        // Above titlebar or left of margin clamps to minimum safe origin.
        assert_eq!(
            clamp_popup_position((-10., 12.), menu_size, bounds, POPUP_VIEWPORT_MARGIN),
            (POPUP_VIEWPORT_MARGIN, TITLEBAR_HEIGHT + 4.)
        );
        // Tiny viewport smaller than menu still pins safely to min_x / min_y.
        let tiny_bounds = (POPUP_VIEWPORT_MARGIN, TITLEBAR_HEIGHT + 4., 180., 200.);
        assert_eq!(
            clamp_popup_position((100., 100.), menu_size, tiny_bounds, POPUP_VIEWPORT_MARGIN),
            (POPUP_VIEWPORT_MARGIN, TITLEBAR_HEIGHT + 4.)
        );
    }

    #[test]
    fn format_byte_size_formats_human_readable_units() {
        assert_eq!(format_byte_size(0), "0 B");
        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(1536), "1.5 KB");
        assert_eq!(format_byte_size(6 * 1024 * 1024 + 1024 * 100), "6.1 MB");
    }
}
